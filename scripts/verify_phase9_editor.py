#!/usr/bin/env python3
"""E2E Headless + CLI + GUI OpenGL verification and 4K/8K/16K benchmark suite for Photon Image Editor (Phase 9E).

Defaults to dev build (`target/debug`). Pass `--release` only when explicitly benchmarking release.
"""

from __future__ import annotations

import json
import os
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
import zlib
from pathlib import Path

from verify_window_guard import ensure_min_window

ROOT = Path(__file__).resolve().parents[1]
BUILD_PROFILE = (
    "release"
    if ("--release" in sys.argv[1:] or os.environ.get("PHOTON_BUILD_PROFILE") == "release")
    else "debug"
)
BIN_DIR = ROOT / "target" / BUILD_PROFILE
GUI_BIN = BIN_DIR / "photon-image-editor"
HEADLESS_BIN = BIN_DIR / "photon-image-editor-headless"
CTL_BIN = BIN_DIR / "photon-image-editorctl"
ARTIFACTS_DIR = ROOT / "artifacts"


def make_patterned_png(
    path: Path, width: int, height: int, base_rgba: tuple[int, int, int, int], compress_level: int = 1
) -> None:
    """Create a deterministic patterned RGBA8 PNG (varying stripe per row so tiles are non-uniform)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    r0, g0, b0, a0 = base_rgba
    raw_chunks = bytearray()
    row_even = b"\x00" + bytes([r0, g0, b0, a0]) * width
    row_odd = b"\x00" + bytes([(r0 + 35) & 0xFF, (g0 + 19) & 0xFF, (b0 + 51) & 0xFF, a0]) * width
    for y in range(height):
        raw_chunks.extend(row_even if (y & 31) < 16 else row_odd)

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw_chunks), compress_level)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")
    path.write_bytes(png)


def make_synthetic_psd(path: Path, width: int, height: int) -> None:
    """Create a deterministic 2-layer clipped+Multiply PSD matching psd-0.3.5 expectations."""
    plane_len = width * height
    ch_len = 2 + plane_len
    specs = [
        (b"mul ", 128, 1, 0x02, b"Accent", (40, 120, 220, 255)),
        (b"norm", 255, 0, 0x02, b"Base", (220, 60, 40, 255)),
    ]

    out = bytearray()
    out.extend(b"8BPS")
    out.extend(struct.pack(">H6sHIIHH", 1, b"\x00" * 6, 4, height, width, 8, 3))
    out.extend(struct.pack(">II", 0, 0))

    layer_info = bytearray()
    layer_info.extend(struct.pack(">h", len(specs)))
    channels = bytearray()
    for blend, opacity, clipping, flags, name, rgba in specs:
        layer_info.extend(struct.pack(">iiiiH", 0, 0, height, width, 4))
        for cid, val in ((-1, rgba[3]), (0, rgba[0]), (1, rgba[1]), (2, rgba[2])):
            layer_info.extend(struct.pack(">hI", cid, ch_len))
            channels.extend(struct.pack(">H", 0))
            channels.extend(bytes([val]) * plane_len)
        layer_info.extend(b"8BIM")
        layer_info.extend(blend)
        layer_info.extend(struct.pack(">BBBB", opacity, clipping, flags, 0))
        pad = (4 - ((len(name) + 1) % 4)) % 4
        layer_info.extend(struct.pack(">III", 8 + 1 + len(name) + pad, 0, 0))
        layer_info.append(len(name))
        layer_info.extend(name)
        layer_info.extend(b"\x00" * pad)
    layer_info.extend(channels)

    section = bytearray()
    section.extend(struct.pack(">I", len(layer_info)))
    section.extend(layer_info)
    section.extend(struct.pack(">I", 0))
    out.extend(struct.pack(">I", len(section)))
    out.extend(section)

    out.extend(struct.pack(">H", 0))
    for c in (220, 60, 40, 255):
        out.extend(bytes([c]) * plane_len)
    path.write_bytes(bytes(out))


def ctl(sb: Path, inst: str, args: list[str], timeout_s: float = 20.0) -> tuple[int, dict]:
    p = subprocess.run(
        [
            str(CTL_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            inst,
            "--timeout-ms",
            "15000",
            *args,
        ],
        capture_output=True,
        text=True,
        timeout=timeout_s,
    )
    try:
        data = json.loads(p.stdout) if p.stdout.strip() else {}
    except json.JSONDecodeError:
        data = {"raw": p.stdout, "stderr": p.stderr}
    return p.returncode, data


def wait_ready(
    sb: Path, inst: str, proc: subprocess.Popen, timeout_s: float = 15.0, require_gui: bool = False
) -> dict:
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout_s:
        if proc.poll() is not None:
            raise RuntimeError(f"process exited prematurely with code {proc.returncode}")
        rc, st = ctl(sb, inst, ["status"])
        rd = st.get("readiness", {}) if isinstance(st, dict) else {}
        if rc == 0 and rd.get("control_ready_ms") is not None:
            if not require_gui or rd.get("gui_frame_ready_ms") is not None:
                return st
        time.sleep(0.05)
    raise TimeoutError(f"timed out waiting for instance {inst} ready")


def read_rss_mib(pid: int) -> tuple[float | None, float | None]:
    """Returns (VmHWM_MiB, VmRSS_MiB)."""
    try:
        txt = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    except OSError:
        return None, None
    hwm = None
    rss = None
    for line in txt.splitlines():
        if line.startswith("VmHWM:"):
            parts = line.split()
            if len(parts) >= 2 and parts[1].isdigit():
                hwm = round(int(parts[1]) / 1024.0, 2)
        elif line.startswith("VmRSS:"):
            parts = line.split()
            if len(parts) >= 2 and parts[1].isdigit():
                rss = round(int(parts[1]) / 1024.0, 2)
    return hwm, rss


def get_diag(sb: Path, inst: str) -> dict:
    rc, resp = ctl(sb, inst, ["query", "diagnostics"])
    assert rc == 0, f"diagnostics failed: {resp}"
    return resp.get("data", resp)


def get_state(sb: Path, inst: str) -> dict:
    rc, resp = ctl(sb, inst, ["query", "state"])
    assert rc == 0, f"query state failed: {resp}"
    return resp.get("data", resp)


def stop_proc(sb: Path, inst: str, proc: subprocess.Popen) -> None:
    try:
        ctl(sb, inst, ["shutdown"], timeout_s=5.0)
        proc.wait(timeout=5.0)
    except Exception:
        proc.terminate()
        try:
            proc.wait(timeout=3.0)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def run_headless_e2e(tmp: Path) -> dict:
    print("[1/3] Running Headless + CLI E2E Persistence & Invariant Suite...")
    sb = tmp / "sb_headless_e2e"
    hl_env = os.environ.copy()
    hl_env.pop("DISPLAY", None)
    hl_env.pop("WAYLAND_DISPLAY", None)

    png_a = tmp / "layer_a.png"
    png_b = tmp / "layer_b.png"
    psd_file = tmp / "stack.psd"
    ora_file = tmp / "project.ora"
    export_png = tmp / "exported.png"
    make_patterned_png(png_a, 320, 240, (220, 60, 50, 255))
    make_patterned_png(png_b, 200, 160, (40, 140, 230, 220))
    make_synthetic_psd(psd_file, 160, 120)

    proc = subprocess.Popen(
        [
            str(HEADLESS_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "e2e",
            "--no-default-doc",
            "--quiet-stderr",
        ],
        env=hl_env,
    )
    try:
        st_boot = wait_ready(sb, "e2e", proc)
        cold_core_ms = st_boot["readiness"].get("core_ready_ms")
        cold_ctrl_ms = st_boot["readiness"].get("control_ready_ms")

        # 1. 16K sparse empty layer -> ZERO tile allocation
        rc, r = ctl(sb, "e2e", ["new-doc", "--title", "Sparse16K", "--width", "16384", "--height", "16384"])
        assert rc == 0 and r.get("ok"), r
        d16 = get_diag(sb, "e2e")
        assert d16["allocated_layer_tiles"] == 0, f"expected 0 tiles on 16K empty doc: {d16}"
        assert d16["layer_tile_bytes"] == 0, f"expected 0 bytes on 16K empty doc: {d16}"

        # 2. Open PNG, Import Layer, Move, Opacity, Blend, Mask, Clip, Undo, Redo
        rc, r = ctl(sb, "e2e", ["open", str(png_a)])
        assert rc == 0 and r.get("ok"), r
        rc, r = ctl(sb, "e2e", ["import-layer", str(png_b)])
        assert rc == 0 and r.get("ok"), r
        st = get_state(sb, "e2e")
        doc = next(d for d in st["documents"] if d["id"] == st["active_doc_id"])
        assert len(doc["layers"]) == 2
        top_id = doc["layers"][1]["id"]

        rc, _ = ctl(sb, "e2e", ["move-layer", str(top_id), "24", "-12", "--gesture-id", "mv1"])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["set-opacity", str(top_id), "0.75", "--gesture-id", "op1"])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["set-blend-mode", str(top_id), "multiply"])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["add-mask", str(top_id)])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["set-clipped", str(top_id), "true"])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["undo"])
        assert rc == 0
        rc, _ = ctl(sb, "e2e", ["redo"])
        assert rc == 0

        # 3. RenameLayer -> ZERO compositing
        d_before_rename = get_diag(sb, "e2e")
        rc, _ = ctl(sb, "e2e", ["rename-layer", str(top_id), "RenamedOverlay"])
        assert rc == 0
        d_after_rename = get_diag(sb, "e2e")
        assert (
            d_after_rename["composite_tiles_computed"] == d_before_rename["composite_tiles_computed"]
        ), "RenameLayer triggered unexpected compositing"

        # 4. Save .ora twice -> verifies atomic save + .bak backup + dirty=false
        rc, r = ctl(sb, "e2e", ["save", "--path", str(ora_file)])
        assert rc == 0 and r.get("ok"), r
        rc, _ = ctl(sb, "e2e", ["save"])
        assert rc == 0
        bak_file = Path(f"{ora_file}.bak")
        assert ora_file.is_file() and bak_file.is_file(), "expected .ora and .bak"
        with zipfile.ZipFile(ora_file, "r") as zf:
            names = zf.namelist()
            assert names[0] == "mimetype" and zf.read("mimetype") == b"image/openraster"
            assert "stack.xml" in names and "mergedimage.png" in names and "Thumbnails/thumbnail.png" in names

        # 5. Export flatten gate + source-overwrite guard + confirmed export
        rc, r_no_flat = ctl(sb, "e2e", ["export", str(export_png)])
        assert rc != 0 and r_no_flat.get("error", {}).get("code") == "flatten_confirmation_required", r_no_flat
        rc, r_ovw = ctl(sb, "e2e", ["export", str(ora_file), "--confirm-flatten"])
        assert rc != 0 and r_ovw.get("error", {}).get("code") == "cannot_overwrite_source", r_ovw
        rc, r_exp = ctl(sb, "e2e", ["export", str(export_png), "--confirm-flatten"])
        assert rc == 0 and r_exp.get("ok"), r_exp
        assert export_png.is_file() and export_png.stat().st_size > 100

        # 6. Reload .ora and verify stack fidelity
        rc, r = ctl(sb, "e2e", ["open", str(ora_file)])
        assert rc == 0 and r.get("ok"), r
        st_ora = get_state(sb, "e2e")
        doc_ora = next(d for d in st_ora["documents"] if d["id"] == st_ora["active_doc_id"])
        assert len(doc_ora["layers"]) == 2
        assert doc_ora["layers"][1]["name"] == "RenamedOverlay"
        assert doc_ora["layers"][1]["offset_x"] == 24 and doc_ora["layers"][1]["offset_y"] == -12
        assert doc_ora["layers"][1]["clipped_to_below"] is True
        assert doc_ora["layers"][1]["has_mask"] is True

        # 7. Open synthetic .psd stack -> 2 layers with Multiply + clipping
        rc, r = ctl(sb, "e2e", ["open", str(psd_file)])
        assert rc == 0 and r.get("ok"), r
        st_psd = get_state(sb, "e2e")
        doc_psd = next(d for d in st_psd["documents"] if d["id"] == st_psd["active_doc_id"])
        assert len(doc_psd["layers"]) == 2
        assert doc_psd["layers"][1]["blend_mode"] == "multiply"
        assert doc_psd["layers"][1]["clipped_to_below"] is True

        # 8. Journal export + deterministic replay (0 divergences)
        journal_file = tmp / "e2e_journal.jsonl"
        rc, r_j = ctl(sb, "e2e", ["journal", "export", "--output", str(journal_file)])
        assert rc == 0 and r_j.get("ok") and journal_file.is_file(), r_j
        rc, rep = ctl(sb, "e2e", ["journal", "replay", "--input", str(journal_file), "--stop-on-error"])
        assert rc == 0 and rep["report"]["divergences"] == 0, rep

        hwm_mib, _ = read_rss_mib(proc.pid)
        return {
            "cold_core_ready_ms": cold_core_ms,
            "cold_control_ready_ms": cold_ctrl_ms,
            "sparse_16k_empty_tiles": d16["allocated_layer_tiles"],
            "sparse_16k_empty_bytes": d16["layer_tile_bytes"],
            "rename_composited_delta": 0,
            "journal_records_replayed": rep["report"]["replayed"],
            "journal_divergences": rep["report"]["divergences"],
            "headless_vmhwm_mib": hwm_mib,
        }
    finally:
        stop_proc(sb, "e2e", proc)


def run_benchmark_case(
    tmp: Path,
    name: str,
    width: int,
    height: int,
    layers: int,
    mode: str,
    src_png: Path | None,
    patch_png: Path,
    cpu_cache_mib: int = 512,
) -> dict:
    """Benchmark 1 case (`dense` vs `sparse`) via isolated headless instance."""
    sb = tmp / f"sb_bench_{name}"
    cfg_path = tmp / f"cfg_{name}.json"
    cfg_path.write_text(
        json.dumps(
            {
                "performance": {
                    "cpu_tile_cache_mib": cpu_cache_mib,
                    "gpu_tile_budget_mib": 256,
                    "undo_max_steps": 64,
                    "undo_budget_mib": 512,
                }
            }
        ),
        encoding="utf-8",
    )
    hl_env = os.environ.copy()
    hl_env.pop("DISPLAY", None)
    hl_env.pop("WAYLAND_DISPLAY", None)
    proc = subprocess.Popen(
        [
            str(HEADLESS_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            name,
            "--config",
            str(cfg_path),
            "--no-default-doc",
            "--quiet-stderr",
        ],
        env=hl_env,
    )
    try:
        st_boot = wait_ready(sb, name, proc)
        t_start = time.perf_counter()
        budget_triggered = False

        if mode == "dense":
            assert src_png is not None
            rc, r = ctl(sb, name, ["open", str(src_png)], timeout_s=60.0)
            assert rc == 0 and r.get("ok"), r
            # Import distinct dense layers up to `layers` (for 4K 1/10/50 or 8K 1/10)
            for idx in range(1, layers):
                rc, r_imp = ctl(sb, name, ["import-layer", str(src_png)], timeout_s=60.0)
                if rc != 0:
                    if r_imp.get("error", {}).get("code") == "ram_budget_exceeded":
                        budget_triggered = True
                        break
                    raise AssertionError(f"import-layer failed unexpectedly at {idx}: {r_imp}")
        else:
            # Sparse: create 16K/8K/4K doc with 0-tile base + 1 small 256x256 patch + sparse layers
            rc, r = ctl(sb, name, ["new-doc", "--title", name, "--width", str(width), "--height", str(height)])
            assert rc == 0 and r.get("ok"), r
            rc, r = ctl(sb, name, ["import-layer", str(patch_png)])
            assert rc == 0 and r.get("ok"), r
            for idx in range(2, layers):
                rc, r = ctl(sb, name, ["add-layer", "--name", f"Sparse_{idx}"])
                assert rc == 0 and r.get("ok"), r

        setup_ms = round((time.perf_counter() - t_start) * 1000.0, 2)
        st = get_state(sb, name)
        doc = next(d for d in st["documents"] if d["id"] == st["active_doc_id"])
        active_layer = doc["layers"][1]["id"] if len(doc["layers"]) > 1 else doc["layers"][0]["id"]

        # Measure Layer Move latency
        t0 = time.perf_counter()
        rc, _ = ctl(sb, name, ["move-layer", str(active_layer), "32", "24", "--gesture-id", "bench-mv"])
        assert rc == 0
        move_ms = round((time.perf_counter() - t0) * 1000.0, 2)

        # Measure Opacity Drag (5 coalesced updates)
        t0 = time.perf_counter()
        for step in range(5):
            op = 0.2 + step * 0.15
            rc, _ = ctl(sb, name, ["set-opacity", str(active_layer), f"{op:.2f}", "--gesture-id", "bench-op"])
            assert rc == 0
        opacity_drag_ms = round((time.perf_counter() - t0) * 1000.0, 2)

        diag = get_diag(sb, name)
        hwm_mib, rss_mib = read_rss_mib(proc.pid)
        return {
            "case": name,
            "width": width,
            "height": height,
            "requested_layers": layers,
            "actual_layers": len(doc["layers"]),
            "mode": mode,
            "budget_enforced": budget_triggered,
            "cold_core_ms": st_boot["readiness"].get("core_ready_ms"),
            "setup_ms": setup_ms,
            "move_layer_ipc_ms": move_ms,
            "opacity_drag_5steps_ipc_ms": opacity_drag_ms,
            "allocated_layer_tiles": diag["allocated_layer_tiles"],
            "unique_layer_tiles": diag["unique_layer_tiles"],
            "layer_tile_mib": round(diag["layer_tile_bytes"] / (1024 * 1024), 2),
            "undo_entries": diag["undo_entries"],
            "vmhwm_mib": hwm_mib,
            "vmrss_mib": rss_mib,
        }
    finally:
        stop_proc(sb, name, proc)


def run_gui_e2e_and_screenshots(tmp: Path, png_4k: Path, patch_png: Path) -> dict | None:
    if not (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")):
        print("[3/3] Skipping live GUI screenshots (no WAYLAND_DISPLAY or DISPLAY).")
        return None

    print("[3/3] Running Live GUI E2E, Pan/Zoom, Idle GPU Upload & OpenGL Screenshots...")
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)

    # Create a rich 320x240 layered .ora for clean workspace screenshot
    ora_demo = tmp / "gui_demo.ora"
    sb_prep = tmp / "sb_prep"
    hl_env = os.environ.copy()
    hl_env.pop("DISPLAY", None)
    hl_env.pop("WAYLAND_DISPLAY", None)
    prep_proc = subprocess.Popen(
        [
            str(HEADLESS_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb_prep),
            "--instance",
            "prep",
            "--no-default-doc",
            "--quiet-stderr",
        ],
        env=hl_env,
    )
    try:
        wait_ready(sb_prep, "prep", prep_proc)
        bg = tmp / "gui_bg.png"
        fg = tmp / "gui_fg.png"
        make_patterned_png(bg, 480, 320, (215, 75, 55, 255))
        make_patterned_png(fg, 240, 180, (45, 165, 225, 230))
        ctl(sb_prep, "prep", ["open", str(bg)])
        ctl(sb_prep, "prep", ["import-layer", str(fg)])
        st_p = get_state(sb_prep, "prep")
        lid = st_p["documents"][0]["layers"][1]["id"]
        ctl(sb_prep, "prep", ["move-layer", str(lid), "96", "56"])
        ctl(sb_prep, "prep", ["set-opacity", str(lid), "0.82"])
        ctl(sb_prep, "prep", ["set-blend-mode", str(lid), "screen"])
        ctl(sb_prep, "prep", ["save", "--path", str(ora_demo)])
    finally:
        stop_proc(sb_prep, "prep", prep_proc)

    sb = tmp / "sb_gui"
    proc = subprocess.Popen(
        [
            str(GUI_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "gui",
            "--quiet-stderr",
            str(ora_demo),
        ]
    )
    try:
        st_boot = wait_ready(sb, "gui", proc, timeout_s=20.0, require_gui=True)
        ok_win, _ = ensure_min_window(lambda args: ctl(sb, "gui", args), min_w=1024, min_h=680, label="verify_phase9")
        if not ok_win:
            return {}
        time.sleep(0.45)

        shot_ws = ARTIFACTS_DIR / "verified_phase9_editor_workspace.png"
        rc, sh1 = ctl(sb, "gui", ["debug", "screenshot", "--output", str(shot_ws)])
        assert rc == 0 and shot_ws.is_file(), sh1

        # Verify Editor Settings modal uses Restore Default ------- OK | Cancel | Apply
        assert ctl(sb, "gui", ["debug", "ui-action", "--target", "btn-appearance-settings", "--action", "click"])[0] == 0
        time.sleep(0.18)
        assert ctl(sb, "gui", ["debug", "ui-action", "--target", "open-settings", "--action", "click"])[0] == 0
        time.sleep(0.25)
        rc_ed_s, tree_ed_s = ctl(sb, "gui", ["debug", "ui-tree"])
        assert rc_ed_s == 0, tree_ed_s
        ed_by_id = {n["id"]: n for n in tree_ed_s.get("nodes", [])}
        assert "settings-dialog" in ed_by_id, f"missing Editor settings-dialog: {sorted(ed_by_id)}"
        for bid in (
            "settings-btn-restore-default",
            "settings-btn-ok",
            "settings-btn-cancel",
            "settings-btn-apply",
        ):
            assert bid in ed_by_id, f"missing Editor Settings button {bid}: {sorted(ed_by_id)}"
        assert (
            ed_by_id["settings-btn-restore-default"]["bounds"]["x"]
            < ed_by_id["settings-btn-ok"]["bounds"]["x"]
            < ed_by_id["settings-btn-cancel"]["bounds"]["x"]
            < ed_by_id["settings-btn-apply"]["bounds"]["x"]
        )
        assert ed_by_id["settings-btn-apply"]["enabled"] is False
        assert ctl(sb, "gui", ["debug", "ui-action", "--target", "settings-btn-cancel", "--action", "click"])[0] == 0
        time.sleep(0.18)
        _, tree_ed_closed = ctl(sb, "gui", ["debug", "ui-tree"])
        assert "settings-dialog" not in {n["id"] for n in tree_ed_closed.get("nodes", [])}

        # Wait stable idle, verify idle_gpu_uploads == 0
        time.sleep(0.35)
        diag_idle1 = get_diag(sb, "gui")
        time.sleep(0.30)
        diag_idle2 = get_diag(sb, "gui")
        assert (
            diag_idle2["idle_gpu_uploads"] == diag_idle1["idle_gpu_uploads"] == 0
        ), f"unexpected idle GPU uploads: {diag_idle1} -> {diag_idle2}"

        # Pan & Zoom via DebugUiAction -> ZERO document recompositing
        comp_before_pz = diag_idle2["composite_tiles_computed"]
        rc, _ = ctl(sb, "gui", ["debug", "ui-action", "--target", "editor-canvas-stage", "--action", "zoom_by:1.33"])
        assert rc == 0
        rc, _ = ctl(sb, "gui", ["debug", "ui-action", "--target", "editor-canvas-stage", "--action", "pan:110,-65"])
        assert rc == 0
        time.sleep(0.25)
        diag_pz = get_diag(sb, "gui")
        assert (
            diag_pz["composite_tiles_computed"] == comp_before_pz
        ), f"pan/zoom caused recompositing: {comp_before_pz} -> {diag_pz['composite_tiles_computed']}"

        shot_pz = ARTIFACTS_DIR / "verified_phase9_editor_zoom_pan.png"
        rc, sh2 = ctl(sb, "gui", ["debug", "screenshot", "--output", str(shot_pz)])
        assert rc == 0 and shot_pz.is_file(), sh2

        # Open 4K dense image in live GUI -> measure GPU uploads & frame percentiles
        t_open_4k = time.perf_counter()
        rc, r_4k = ctl(sb, "gui", ["open", str(png_4k)], timeout_s=30.0)
        assert rc == 0 and r_4k.get("ok"), r_4k
        open_4k_ms = round((time.perf_counter() - t_open_4k) * 1000.0, 2)
        time.sleep(0.55)
        diag_4k = get_diag(sb, "gui")

        # Open 16K sparse doc + small patch in live GUI & capture screenshot
        rc, _ = ctl(sb, "gui", ["new-doc", "--title", "16K_Sparse", "--width", "16384", "--height", "16384"])
        rc, _ = ctl(sb, "gui", ["import-layer", str(patch_png)])
        st_16 = get_state(sb, "gui")
        d16_sum = next(d for d in st_16["documents"] if d["id"] == st_16["active_doc_id"])
        lid_16 = d16_sum["layers"][1]["id"]
        ctl(sb, "gui", ["move-layer", str(lid_16), "2048", "1536"])
        time.sleep(0.45)
        shot_16k = ARTIFACTS_DIR / "verified_phase9_editor_16k_sparse.png"
        rc, sh3 = ctl(sb, "gui", ["debug", "screenshot", "--output", str(shot_16k)])
        assert rc == 0 and shot_16k.is_file(), sh3
        diag_16k = get_diag(sb, "gui")

        hwm_mib, rss_mib = read_rss_mib(proc.pid)
        return {
            "readiness": st_boot["readiness"],
            "idle_gpu_uploads": diag_idle2["idle_gpu_uploads"],
            "pan_zoom_recomposite_delta": diag_pz["composite_tiles_computed"] - comp_before_pz,
            "pan_after": diag_pz["pan"],
            "zoom_after": diag_pz["zoom"],
            "open_4k_ms": open_4k_ms,
            "gpu_uploads_after_4k": diag_4k["gpu_uploads"],
            "gpu_uploaded_mib_total": round(diag_16k["gpu_uploaded_bytes"] / (1024 * 1024), 2),
            "frame_time_ms_p50": diag_16k["frame_time_ms_p50"],
            "frame_time_ms_p95": diag_16k["frame_time_ms_p95"],
            "frame_time_ms_p99": diag_16k["frame_time_ms_p99"],
            "gui_vmhwm_mib": hwm_mib,
            "gui_vmrss_mib": rss_mib,
            "screenshots": [str(shot_ws.relative_to(ROOT)), str(shot_pz.relative_to(ROOT)), str(shot_16k.relative_to(ROOT))],
        }
    finally:
        stop_proc(sb, "gui", proc)


def main() -> int:
    for b in (GUI_BIN, HEADLESS_BIN, CTL_BIN):
        if not b.is_file():
            raise SystemExit(f"missing binary: {b} (run `just build editor --with-headless`)")

    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="photon-editor-phase9-"))
    try:
        e2e_summary = run_headless_e2e(tmp)

        print("[2/3] Running 4K / 8K / 16K (1 / 10 / 50 layers, Dense vs Sparse) Benchmarks...")
        png_4k = tmp / "bench_4k.png"
        png_8k = tmp / "bench_8k.png"
        patch_png = tmp / "sparse_patch_256.png"
        make_patterned_png(png_4k, 3840, 2160, (55, 130, 210, 255), compress_level=1)
        make_patterned_png(png_8k, 7680, 4320, (190, 95, 50, 255), compress_level=1)
        make_patterned_png(patch_png, 256, 256, (235, 195, 45, 255), compress_level=1)

        benchmarks = [
            run_benchmark_case(tmp, "4k_dense_1", 3840, 2160, 1, "dense", png_4k, patch_png),
            run_benchmark_case(tmp, "4k_dense_10", 3840, 2160, 10, "dense", png_4k, patch_png),
            run_benchmark_case(tmp, "4k_dense_50", 3840, 2160, 50, "dense", png_4k, patch_png, cpu_cache_mib=512),
            run_benchmark_case(tmp, "8k_dense_1", 7680, 4320, 1, "dense", png_8k, patch_png),
            run_benchmark_case(tmp, "8k_dense_10_budget", 7680, 4320, 10, "dense", png_8k, patch_png, cpu_cache_mib=256),
            run_benchmark_case(tmp, "16k_sparse_1", 16384, 16384, 1, "sparse", None, patch_png),
            run_benchmark_case(tmp, "16k_sparse_10", 16384, 16384, 10, "sparse", None, patch_png),
            run_benchmark_case(tmp, "16k_sparse_50", 16384, 16384, 50, "sparse", None, patch_png),
        ]

        # Assert RAM budget enforcement triggered cleanly on 10 dense 8K layers (> 1024 MiB budget)
        b_8k_10 = next(b for b in benchmarks if b["case"] == "8k_dense_10_budget")
        assert b_8k_10["budget_enforced"] is True, f"expected RAM budget enforcement on 8K-10: {b_8k_10}"
        # Assert 16K sparse 50 layers allocates only 1 tile (from 256x256 patch) instead of 204,800 tiles
        b_16k_50 = next(b for b in benchmarks if b["case"] == "16k_sparse_50")
        assert b_16k_50["allocated_layer_tiles"] <= 4, f"expected sparse 16K-50 <=4 tiles: {b_16k_50}"

        gui_summary = run_gui_e2e_and_screenshots(tmp, png_4k, patch_png)

        report = {
            "build_profile": BUILD_PROFILE,
            "e2e_headless": e2e_summary,
            "benchmarks": benchmarks,
            "gui_e2e": gui_summary,
        }
        out_json = ARTIFACTS_DIR / "phase9_editor_bench.json"
        out_json.write_text(json.dumps(report, indent=2), encoding="utf-8")
        print(f"VERIFICATION PASSED -> {out_json.relative_to(ROOT)}")
        print(json.dumps(report, indent=2))
        return 0
    finally:
        import shutil

        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
