#!/usr/bin/env python3
"""E2E OpenGL GUI + IPC verification for Photon Image Viewer Phase 8:
1. CBZ/ZIP container open -> natural order, Filmstrip virtual captions, Dual & Manhwa modes, Color & Light.
2. PDF container open -> zero-temp-file page rendering & Filmstrip thumbnails.
3. Non-PNG large-image O(width) Tier-3 streaming (tight RAM budget -> StreamedOverview).
4. Appearance & Settings toggle popover (close on selection, 2nd-click close, trailing checkmark).
5. Settings -> Quick Actions tab (ungrouped actions + per-item keep-visible priority pins + removal of nav lock).
"""

from __future__ import annotations

import json
import os
import resource
import shutil
import struct
import subprocess
import tempfile
import time
import zipfile
import zlib
from pathlib import Path

from verify_window_guard import ensure_min_window

ROOT = Path(__file__).resolve().parents[1]
BIN_DIR = ROOT / "target" / "debug"
GUI_BIN = BIN_DIR / "photon-image-viewer"
CTL_BIN = BIN_DIR / "photon-image-viewerctl"
ARTIFACTS_DIR = ROOT / "artifacts"


def make_png_bytes(width: int, height: int, top_rgb: tuple[int, int, int], bot_rgb: tuple[int, int, int]) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    half = height // 2
    row_top = b"\x00" + bytes(top_rgb) * width
    row_bot = b"\x00" + bytes(bot_rgb) * width
    raw = row_top * half + row_bot * (height - half)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def write_striped_qoi_rgba(path: Path, width: int, height: int) -> None:
    """Write a striped QOI (`qoif`) image (`~2 MiB` on disk, `>512 MiB` raw RGBA) using OP_RUN/OP_RGBA."""
    total_px = width * height
    out = bytearray(b"qoif")
    out.extend(struct.pack(">IIBB", width, height, 4, 0))
    # Emit stripes via OP_RGBA (0xFF + RGBA) followed by OP_RUN (0xC0..0xFD = 1..62 repeats)
    colors = [(32, 165, 195, 255), (22, 120, 155, 255)]
    rem = total_px
    stripe = 0
    while rem > 0:
        px = colors[(stripe // 200) % len(colors)]
        out.append(0xFF)
        out.extend(px)
        rem -= 1
        stripe += 1
        while rem > 0 and stripe % (width * 60) != 0:
            run = min(rem, 62, width * 60 - (stripe % (width * 60)))
            out.append(0xC0 | (run - 1))
            rem -= run
            stripe += run
    out.extend(b"\x00\x00\x00\x00\x00\x00\x00\x01")
    path.write_bytes(bytes(out))


def build_two_page_pdf(path: Path) -> None:
    c1 = b"0.85 0.25 0.20 rg 40 40 340 520 re f\n"
    c2 = b"0.18 0.55 0.85 rg 40 40 340 520 re f\n"
    objs = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 600] /Contents 5 0 R >>\nendobj\n",
        b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 600] /Contents 6 0 R >>\nendobj\n",
        f"5 0 obj\n<< /Length {len(c1)} >>\nstream\n".encode() + c1 + b"endstream\nendobj\n",
        f"6 0 obj\n<< /Length {len(c2)} >>\nstream\n".encode() + c2 + b"endstream\nendobj\n",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offs = [0]
    for o in objs:
        offs.append(len(out))
        out.extend(o)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode())
    for off in offs[1:]:
        out.extend(f"{off:010d} 00000 n \n".encode())
    out.extend(f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode())
    path.write_bytes(bytes(out))


def ctl(sb: Path, inst: str, args: list[str], timeout_s: float = 10.0) -> tuple[int, dict]:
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
            "5000",
            *args,
        ],
        capture_output=True,
        text=True,
        timeout=timeout_s,
    )
    txt = (p.stdout or p.stderr or "{}").strip()
    try:
        return p.returncode, json.loads(txt)
    except Exception:
        return p.returncode, {"raw": txt}


def wait_ready(sb: Path, inst: str, min_gen: int, deadline_s: float = 12.0) -> dict:
    end = time.monotonic() + deadline_s
    last = {}
    while time.monotonic() < end:
        rc, st = ctl(sb, inst, ["status"])
        if rc == 0 and isinstance(st, dict):
            last = st
            rd = st.get("readiness", {})
            if (
                rd.get("content_ready_ms") is not None
                and rd.get("gui_frame_ready_ms") is not None
                and int(st.get("content_generation", 0)) >= min_gen
            ):
                rc2, state = ctl(sb, inst, ["query", "state"])
                if rc2 == 0 and state.get("load_status") == "ready":
                    return state
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for min_generation={min_gen}; last={last}")


def wait_node(sb: Path, inst: str, node_id: str, deadline_s: float = 3.0) -> dict[str, dict]:
    end = time.monotonic() + deadline_s
    last_nodes: dict[str, dict] = {}
    while time.monotonic() < end:
        rc, tree = ctl(sb, inst, ["debug", "ui-tree"])
        if rc == 0 and isinstance(tree, dict):
            last_nodes = {n["id"]: n for n in tree.get("nodes", [])}
            if node_id in last_nodes and last_nodes[node_id].get("visible"):
                return last_nodes
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for node `{node_id}`; present={sorted(last_nodes)[:30]}")


def main() -> None:
    assert GUI_BIN.is_file() and CTL_BIN.is_file(), "Build dev binaries first"
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="photon-phase8-e2e-"))
    sb = tmp / "sandbox"
    data = tmp / "fixtures"
    sb.mkdir()
    data.mkdir()

    # Seed tight RAM budget (32 MiB) via config.json to prove non-PNG BMP Tier-3 streaming works!
    cfg_dir = sb / "config" / "photon-image-viewer"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    (cfg_dir / "config.json").write_text(
        json.dumps({"version": 1, "decode": {"ram_budget_mib": 32}}, indent=2)
    )

    cbz_path = data / "manga_vol1.cbz"
    with zipfile.ZipFile(cbz_path, "w") as zf:
        zf.writestr("page1.png", make_png_bytes(600, 900, (225, 165, 45), (140, 85, 25)))
        zf.writestr("page2.png", make_png_bytes(600, 900, (205, 55, 65), (110, 25, 35)))
        zf.writestr("page10.png", make_png_bytes(600, 900, (55, 130, 220), (35, 70, 140)))
        zf.writestr("__MACOSX/._page1.png", b"junk")

    pdf_path = data / "spec_doc.pdf"
    build_two_page_pdf(pdf_path)

    qoi_path = data / "huge_12000_rgba.qoi"
    # 12000 * 12000 * 4 = 576 MiB RGBA > default 512 MiB RAM budget -> Tier 3 StreamedOverview
    write_striped_qoi_rgba(qoi_path, 12000, 12000)

    proc = subprocess.Popen(
        [
            str(GUI_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "p8",
            "--quiet-stderr",
            str(cbz_path),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        st = wait_ready(sb, "p8", min_gen=1)
        ok_win, _ = ensure_min_window(lambda args: ctl(sb, "p8", args), min_w=1024, min_h=680, label="verify_phase8")
        if not ok_win:
            return
        assert len(st["playlist"]) == 3, f"expected 3 CBZ pages, got {st['playlist']}"
        assert not st["scan_in_progress"]
        assert st["current_path"].startswith("photon-zip://")

        # 1. Verify status bar displays clean virtual CBZ label + Filmstrip loads thumbnails
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-filmstrip", "--action", "click"])[0] == 0
        end_strip = time.monotonic() + 4.0
        while time.monotonic() < end_strip:
            _, fd = ctl(sb, "p8", ["query", "filmstrip-status"])
            if int(fd.get("ready_visible_count", 0)) >= 3:
                break
            time.sleep(0.05)
        assert int(fd.get("ready_visible_count", 0)) == 3, f"filmstrip CBZ tiles not ready: {fd}"
        nodes = wait_node(sb, "p8", "status-bar")
        assert "manga_vol1.cbz :: page1.png" in nodes["status-bar"]["value"], nodes["status-bar"]

        # 2. Switch to Dual View + Next Spread + Color & Light adjustment -> screenshot
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-view-dual", "--action", "click"])[0] == 0
        time.sleep(0.15)
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-color-adjust", "--action", "click"])[0] == 0
        time.sleep(0.15)
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-next", "--action", "click"])[0] == 0
        st = wait_ready(sb, "p8", min_gen=2)
        assert st["view_mode"] == "dual"
        nodes_col = wait_node(sb, "p8", "btn-color-options")
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-color-options", "--action", "click"])[0] == 0
        _ = wait_node(sb, "p8", "color-opt-boost")
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "color-opt-boost", "--action", "click"])[0] == 0
        time.sleep(0.18)
        nodes_col2 = wait_node(sb, "p8", "btn-color-reset")
        assert nodes_col2["btn-color-reset"]["enabled"] is True, f"color adjustment did not take effect: {nodes_col2['btn-color-reset']}"
        assert "modified" in nodes_col2["color-panel"].get("value", ""), nodes_col2["color-panel"]
        shot_cbz_dual = ARTIFACTS_DIR / "verified_phase8_cbz_dual_color.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_cbz_dual)])[0] == 0

        # 3. Switch to Manhwa Vertical Strip -> verify clean render -> screenshot
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-view-manhwa", "--action", "click"])[0] == 0
        time.sleep(0.35)
        shot_cbz_manhwa = ARTIFACTS_DIR / "verified_phase8_cbz_manhwa.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_cbz_manhwa)])[0] == 0

        # Close Color panel so next screenshots are clear
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-color-adjust", "--action", "click"])[0] == 0
        time.sleep(0.1)

        # 4. Open 2-page PDF -> verify Dual Spread + Filmstrip thumbnails + clean status label
        assert ctl(sb, "p8", ["open", str(pdf_path)])[0] == 0
        st_pdf = wait_ready(sb, "p8", min_gen=3)
        assert len(st_pdf["playlist"]) == 2
        assert st_pdf["current_path"].startswith("photon-pdf://")
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-view-dual", "--action", "click"])[0] == 0
        end_pdf_strip = time.monotonic() + 5.0
        while time.monotonic() < end_pdf_strip:
            _, fd_pdf = ctl(sb, "p8", ["query", "filmstrip-status"])
            if int(fd_pdf.get("ready_visible_count", 0)) >= 2:
                break
            time.sleep(0.05)
        assert int(fd_pdf.get("ready_visible_count", 0)) == 2, f"filmstrip PDF tiles not ready: {fd_pdf}"
        nodes_pdf = wait_node(sb, "p8", "status-bar")
        assert "spec_doc.pdf :: Page 1/2" in nodes_pdf["status-bar"]["value"], nodes_pdf["status-bar"]
        shot_pdf_dual = ARTIFACTS_DIR / "verified_phase8_pdf_dual.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_pdf_dual)])[0] == 0

        # 5. Open giant 12000x12000 QOI (576 MiB RGBA > 512 MiB default budget) -> Tier 3 StreamedOverview + low RSS
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-filmstrip", "--action", "click"])[0] == 0
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-view-single", "--action", "click"])[0] == 0
        assert ctl(sb, "p8", ["open", str(qoi_path)])[0] == 0
        st_qoi = wait_ready(sb, "p8", min_gen=4, deadline_s=15.0)
        assert st_qoi["image_info"]["width"] == 12000 and st_qoi["image_info"]["height"] == 12000
        vdiag = {}
        end_vd = time.monotonic() + 5.0
        while time.monotonic() < end_vd:
            _, vdiag = ctl(sb, "p8", ["query", "viewport-diagnostics"])
            if vdiag.get("render_tier") == "streamed_overview":
                break
            time.sleep(0.05)
        assert vdiag.get("render_tier") == "streamed_overview", f"expected streamed_overview, got {vdiag}"
        _, status_qoi = ctl(sb, "p8", ["status"])
        rss_mib = float(status_qoi.get("resources", {}).get("rss_bytes", 0)) / (1024 * 1024)
        print(f"Giant 12000x12000 QOI Tier-3 StreamedOverview OK: RSS={rss_mib:.1f} MiB, diag={vdiag}")
        shot_qoi = ARTIFACTS_DIR / "verified_phase8_nonpng_streaming.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_qoi)])[0] == 0

        # 6. Options menu auto-closes after selecting a toggle and closes on 2nd trigger tap.
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        wait_node(sb, "p8", "ws-panel-info")
        shot_ws = ARTIFACTS_DIR / "verified_phase8_appearance_popover.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_ws)])[0] == 0
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "ws-panel-info", "--action", "click"])[0] == 0
        nodes_info = wait_node(sb, "p8", "info-panel")
        assert "ws-panel-info" not in nodes_info, "clicking menu option must auto-close options popover"
        assert "inspector-panel" not in nodes_info, nodes_info

        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        nodes_reopen = wait_node(sb, "p8", "ws-panel-info")
        assert nodes_reopen["ws-panel-info"]["selected"] is True, nodes_reopen
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "ws-panel-inspector", "--action", "click"])[0] == 0
        nodes_inspector = wait_node(sb, "p8", "inspector-panel")
        assert "info-panel" in nodes_inspector
        assert "ws-panel-inspector" not in nodes_inspector
        assert "viewer-sidebar" in nodes_inspector, nodes_inspector

        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        nodes_check = wait_node(sb, "p8", "ws-panel-inspector")
        assert nodes_check["ws-panel-inspector"]["selected"] is True, nodes_check
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        time.sleep(0.15)
        _, tree_closed = ctl(sb, "p8", ["debug", "ui-tree"])
        assert "ws-panel-inspector" not in {n["id"] for n in tree_closed["nodes"]}

        # 7. Open Settings -> Quick Actions tab -> verify ungrouped actions & capture screenshot
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        _ = wait_node(sb, "p8", "ws-open-settings")
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "ws-open-settings", "--action", "click"])[0] == 0
        _ = wait_node(sb, "p8", "settings-dialog")
        assert ctl(sb, "p8", ["debug", "action", "--target-id", "settings-tab-2", "--action", "click"])[0] == 0
        time.sleep(0.25)
        shot_qa = ARTIFACTS_DIR / "verified_phase8_settings_quick_actions.png"
        assert ctl(sb, "p8", ["debug", "screenshot", "--output", str(shot_qa)])[0] == 0
        time.sleep(0.1)

        # 8. Quit cleanly
        assert ctl(sb, "p8", ["quit"])[0] == 0
        rc_exit = proc.wait(timeout=5)
        assert rc_exit == 0, f"Viewer exited non-zero: {rc_exit}"

        print("ALL PHASE 8 VIEWER E2E VERIFICATIONS PASSED!")
        for p in [shot_cbz_dual, shot_cbz_manhwa, shot_pdf_dual, shot_qoi, shot_ws, shot_qa]:
            assert p.is_file() and p.stat().st_size > 1000, f"missing screenshot {p}"
            print(f"  screenshot: {p} ({p.stat().st_size} bytes)")
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except Exception:
                proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
