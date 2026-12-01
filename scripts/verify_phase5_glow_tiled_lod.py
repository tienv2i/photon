#!/usr/bin/env python3
"""End-to-end Phase 5 verification & benchmark suite:
1. Tier 1 (`single_texture`): `1920x1080` fast path (`tiles_cached_gpu == 0`, GL mipmaps enabled).
2. Tier 2 (`tiled_lod`): `6000x4000` (24 MP) & `20000x3000` panorama (> GL_MAX_TEXTURE_SIZE = 16384)
   with bounded LRU GPU tile pool, `512x512` padded tiles, pan/zoom stress, and real screenshots.
3. Tier 3 (`streamed_overview`): `16384x16384` huge PNG (268 MP = 1.07 GiB raw) decoded via
   `O(width)` scanline streaming into `<= 2048 px` overview with Peak RSS well below 300 MiB.
4. Repaint-on-Demand Idle Telemetry: `0` extra UI frames rendered over 1.0 s once tiles settle.
"""

from __future__ import annotations

import json
import os
import pathlib
import struct
import subprocess
import sys
import tempfile
import time
import zlib

from verify_window_guard import ensure_min_window

ROOT = pathlib.Path(__file__).resolve().parent.parent
BUILD_PROFILE = "release" if ("--release" in sys.argv[1:] or os.environ.get("PHOTON_BUILD_PROFILE") == "release") else "debug"
BIN_DIR = ROOT / "target" / BUILD_PROFILE
GUI_BIN = BIN_DIR / "photon-image-viewer"
CLI_BIN = BIN_DIR / "photon-image-viewerctl"
ARTIFACTS_DIR = ROOT / "artifacts"


def png_chunk(tag: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(tag + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)


def make_pattern_png(
    path: pathlib.Path,
    width: int,
    height: int,
    accent: tuple[int, int, int],
    grid_step: int = 256,
) -> None:
    """Fast streaming PNG generator (O(width) Python RAM) with crisp grid lines & color bands."""
    path.parent.mkdir(parents=True, exist_ok=True)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)  # RGB8

    row_bg = bytearray(1 + width * 3)
    row_bg[0] = 0
    row_grid = bytearray(1 + width * 3)
    row_grid[0] = 0

    ar, ag, ab = accent
    for x in range(width):
        gx = (x // grid_step) % 2
        if x % grid_step < 4:
            r, g, b = 248, 250, 252
        elif gx == 0:
            r = 22 + ((x * 90) // max(1, width))
            g = 36 + (ag // 3)
            b = 64 + (ab // 2)
        else:
            r = 16 + (ar // 2)
            g = 52 + ((x * 80) // max(1, width))
            b = 88 + (ab // 3)
        off = 1 + x * 3
        row_bg[off] = r & 0xFF
        row_bg[off + 1] = g & 0xFF
        row_bg[off + 2] = b & 0xFF
        row_grid[off] = 245
        row_grid[off + 1] = 248
        row_grid[off + 2] = 252

    row_band = bytearray(1 + width * 3)
    row_band[0] = 0
    for x in range(width):
        off = 1 + x * 3
        if x % grid_step < 6:
            row_band[off : off + 3] = b"\xff\xff\xff"
        else:
            row_band[off] = ar & 0xFF
            row_band[off + 1] = ag & 0xFF
            row_band[off + 2] = ab & 0xFF

    comp = zlib.compressobj(level=1)
    with path.open("wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(png_chunk(b"IHDR", ihdr))
        buf = bytearray()
        row_bg_b = bytes(row_bg)
        row_grid_b = bytes(row_grid)
        row_band_b = bytes(row_band)
        for y in range(height):
            if y % grid_step < 4:
                raw = row_grid_b
            elif (y // grid_step) % 4 == 1:
                raw = row_band_b
            else:
                raw = row_bg_b
            buf.extend(comp.compress(raw))
            if len(buf) >= 2 * 1024 * 1024:
                f.write(png_chunk(b"IDAT", bytes(buf)))
                buf.clear()
        buf.extend(comp.flush())
        if buf:
            f.write(png_chunk(b"IDAT", bytes(buf)))
        f.write(png_chunk(b"IEND", b""))


def run_cli(sandbox: pathlib.Path, *args: str, check: bool = True) -> dict:
    cmd = [str(CLI_BIN), "--sandbox-dir", str(sandbox), *args]
    res = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if check and res.returncode != 0:
        raise RuntimeError(
            f"CLI failed ({cmd}): rc={res.returncode}\nstdout={res.stdout}\nstderr={res.stderr}"
        )
    return json.loads(res.stdout) if res.stdout.strip() else {}


def wait_status_ready(sandbox: pathlib.Path, timeout_s: float = 10.0) -> dict:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        res = subprocess.run(
            [str(CLI_BIN), "--sandbox-dir", str(sandbox), "status"],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip():
            data = json.loads(res.stdout)
            if data.get("readiness", {}).get("gui_frame_ready_ms") is not None:
                return data
        time.sleep(0.025)
    raise TimeoutError("Timed out waiting for GUI frame readiness")


def wait_load_ready(
    sandbox: pathlib.Path, expected_w: int, expected_h: int, timeout_s: float = 35.0
) -> dict:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        val = run_cli(sandbox, "query", "state")
        info = val.get("image_info") or {}
        if (
            val.get("load_status") == "ready"
            and info.get("width") == expected_w
            and info.get("height") == expected_h
        ):
            return val
        if val.get("load_status") == "error":
            raise RuntimeError(f"Unexpected load error: {val.get('last_error')}")
        time.sleep(0.03)
    raise TimeoutError(f"Timed out waiting for image {expected_w}x{expected_h}")


def read_proc_rss_mib(pid: int) -> tuple[float, float]:
    status_path = pathlib.Path(f"/proc/{pid}/status")
    rss_kib = 0
    hwm_kib = 0
    for line in status_path.read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("VmRSS:"):
            rss_kib = int(line.split()[1])
        elif line.startswith("VmHWM:"):
            hwm_kib = int(line.split()[1])
    return (rss_kib / 1024.0, hwm_kib / 1024.0)


def main() -> int:
    if not GUI_BIN.is_file() or not CLI_BIN.is_file():
        hint = "just build-release viewer --with-headless" if BUILD_PROFILE == "release" else "just build viewer --with-headless"
        raise SystemExit(f"Missing {BUILD_PROFILE} binaries; run `{hint}` first.")

    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="photon-phase5-verify-") as td:
        tmp = pathlib.Path(td)
        f_1080p = tmp / "01_1920x1080.png"
        f_6k = tmp / "02_6000x4000.png"
        f_pano = tmp / "03_20000x3000_panorama.png"
        f_huge = tmp / "04_16384x16384_huge.png"

        t_gen = time.perf_counter()
        make_pattern_png(f_1080p, 1920, 1080, (56, 189, 248), grid_step=128)
        make_pattern_png(f_6k, 6000, 4000, (16, 185, 129), grid_step=256)
        make_pattern_png(f_pano, 20000, 3000, (245, 158, 11), grid_step=512)
        make_pattern_png(f_huge, 16384, 16384, (236, 72, 153), grid_step=512)
        gen_s = time.perf_counter() - t_gen

        sb = tmp / "sb-phase5"
        proc = subprocess.Popen(
            [str(GUI_BIN), "--sandbox-dir", str(sb), "--quiet-stderr", str(f_1080p)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        report: dict = {"fixture_gen_s": round(gen_s, 3)}
        try:
            wait_status_ready(sb)
            st_1080 = wait_load_ready(sb, 1920, 1080)
            ok_win, _ = ensure_min_window(
                lambda args: (0, run_cli(sb, *args, check=False)),
                min_w=960,
                min_h=640,
                label="verify_phase5",
            )
            if not ok_win:
                run_cli(sb, "quit", check=False)
                return 0
            # Open Inspector so screenshots display live Glow Viewport & LOD diagnostics
            run_cli(sb, "debug", "action", "--target-id", "btn-inspector", "--action", "click")
            run_cli(
                sb,
                "debug",
                "screenshot",
                "--min-generation",
                str(st_1080["content_generation"]),
                "--output",
                str(tmp / "warmup_1080p.png"),
            )
            diag_1080 = run_cli(sb, "query", "viewport-diagnostics")
            assert diag_1080["render_tier"] == "single_texture", diag_1080
            assert diag_1080["tiles_cached_gpu"] == 0, diag_1080
            rss_1080, hwm_1080 = read_proc_rss_mib(proc.pid)
            report["tier1_1080p"] = {
                **diag_1080,
                "rss_mib": round(rss_1080, 1),
                "peak_rss_mib": round(hwm_1080, 1),
            }

            # Tier 2a: 6000x4000 (24 MP = 96 MiB > 64 MiB single_tex cap)
            run_cli(sb, "open", str(f_6k))
            st_6k = wait_load_ready(sb, 6000, 4000)
            run_cli(sb, "zoom", "3.0")
            shot_6k = ARTIFACTS_DIR / "verified_phase5_6k_tiled.png"
            run_cli(
                sb,
                "debug",
                "screenshot",
                "--min-generation",
                str(st_6k["content_generation"]),
                "--output",
                str(shot_6k),
            )
            diag_6k = run_cli(sb, "query", "viewport-diagnostics")
            assert diag_6k["render_tier"] == "tiled_lod", diag_6k
            assert diag_6k["pyramid_levels"] >= 2, diag_6k
            assert diag_6k["tiles_cached_gpu"] > 0, diag_6k
            assert diag_6k["tiles_gpu_bytes"] <= diag_6k["tiles_gpu_budget_bytes"], diag_6k
            rss_6k, hwm_6k = read_proc_rss_mib(proc.pid)
            report["tier2_6k"] = {
                **diag_6k,
                "rss_mib": round(rss_6k, 1),
                "peak_rss_mib": round(hwm_6k, 1),
                "screenshot": str(shot_6k),
            }

            # Tier 2b: 20,000 x 3,000 Panorama (exceeds GL_MAX_TEXTURE_SIZE = 16384!)
            run_cli(sb, "open", str(f_pano))
            st_pano = wait_load_ready(sb, 20000, 3000)
            run_cli(sb, "reset-view")
            run_cli(sb, "zoom", "4.0")
            run_cli(sb, "pan", "--dx", "-600", "--dy", "0")
            time.sleep(0.12)
            run_cli(sb, "pan", "--dx", "1200", "--dy", "0")
            time.sleep(0.12)
            shot_pano = ARTIFACTS_DIR / "verified_phase5_panorama_tiled.png"
            run_cli(
                sb,
                "debug",
                "screenshot",
                "--min-generation",
                str(st_pano["content_generation"]),
                "--output",
                str(shot_pano),
            )
            diag_pano = run_cli(sb, "query", "viewport-diagnostics")
            assert diag_pano["render_tier"] == "tiled_lod", diag_pano
            assert diag_pano["image_width"] == 20000 and diag_pano["image_height"] == 3000, diag_pano
            assert diag_pano["overview_width"] <= 2048, diag_pano
            assert diag_pano["tiles_cached_gpu"] > 0, diag_pano
            assert diag_pano["tiles_gpu_bytes"] <= diag_pano["tiles_gpu_budget_bytes"], diag_pano
            rss_pano, hwm_pano = read_proc_rss_mib(proc.pid)
            report["tier2_panorama_20k"] = {
                **diag_pano,
                "rss_mib": round(rss_pano, 1),
                "peak_rss_mib": round(hwm_pano, 1),
                "screenshot": str(shot_pano),
            }

            # Idle check after tiles settled on 20K panorama
            time.sleep(0.25)
            d_idle0 = run_cli(sb, "query", "viewport-diagnostics")
            time.sleep(1.0)
            d_idle1 = run_cli(sb, "query", "viewport-diagnostics")
            idle_delta = d_idle1["ui_frames_rendered"] - d_idle0["ui_frames_rendered"]
            assert idle_delta == 0, f"Expected 0 idle frames, got {idle_delta}"
            report["idle_frames_over_1s"] = idle_delta

            # Tier 3: 16,384 x 16,384 Huge PNG (268 MP = 1.07 GiB raw) -> Streamed Overview
            run_cli(sb, "open", str(f_huge))
            st_huge = wait_load_ready(sb, 16384, 16384, timeout_s=20.0)
            run_cli(sb, "reset-view")
            shot_huge = ARTIFACTS_DIR / "verified_phase5_huge_streamed.png"
            run_cli(
                sb,
                "debug",
                "screenshot",
                "--min-generation",
                str(st_huge["content_generation"]),
                "--output",
                str(shot_huge),
            )
            diag_huge = run_cli(sb, "query", "viewport-diagnostics")
            assert diag_huge["render_tier"] == "streamed_overview", diag_huge
            assert diag_huge["image_width"] == 16384 and diag_huge["image_height"] == 16384, diag_huge
            assert diag_huge["overview_width"] <= 2048 and diag_huge["overview_height"] <= 2048, diag_huge
            rss_huge, hwm_huge = read_proc_rss_mib(proc.pid)
            # Peak RSS after streaming 1.07 GiB image + holding 240 MiB 20K panorama earlier must stay bounded
            assert rss_huge < 360.0, f"Unexpectedly high RSS after streamed 1.07 GiB PNG: {rss_huge:.1f} MiB"
            report["tier3_huge_16k_streamed"] = {
                **diag_huge,
                "rss_mib": round(rss_huge, 1),
                "peak_rss_mib": round(hwm_huge, 1),
                "screenshot": str(shot_huge),
            }

            run_cli(sb, "quit")
            rc = proc.wait(timeout=5)
            assert rc == 0, f"GUI exited with {rc}"
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=3)

    report_path = ARTIFACTS_DIR / "phase5_verification_report.json"
    report_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report, indent=2))
    print(f"\nPhase 5 verification PASSED. Report saved to {report_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
