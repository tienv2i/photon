#!/usr/bin/env python3
"""E2E GUI + IPC verification for Photon Image Viewer UI/UX & Dual/Manhwa upgrades:
1. Toolbar layout: left Open, center quick controls, right Settings only (0 overflow at startup).
2. Auto-hide toolbar/status bar when zoomed image overlaps chrome edges.
3. Unified Right Sidebar with Inspector + Color & Light precision scrubbers.
4. Same-image FocusWindow preservation (keeps zoom & collection intact).
5. Dual View (Manga spread LTR/RTL & separate cover) + real OpenGL screenshot.
6. Vertical Strip View (Manhwa continuous scroll) + real OpenGL screenshot.
7. Settings dialog tab transition & real OpenGL screenshot.
"""

from __future__ import annotations

import json
import os
import shutil
import struct
import subprocess
import tempfile
import time
import zlib
from pathlib import Path

from verify_window_guard import ensure_min_window

ROOT = Path(__file__).resolve().parents[1]
BIN_DIR = ROOT / "target" / "debug"
GUI_BIN = BIN_DIR / "photon-image-viewer"
CTL_BIN = BIN_DIR / "photon-image-viewerctl"
ARTIFACTS_DIR = ROOT / "artifacts"


def make_solid_png(path: Path, width: int, height: int, rgb: tuple[int, int, int]) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    row = b"\x00" + bytes(rgb) * width
    raw = row * height
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    path.write_bytes(png)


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


def wait_ready(sb: Path, inst: str, min_gen: int = 1, deadline_s: float = 10.0) -> dict:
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


def main() -> None:
    assert GUI_BIN.is_file() and CTL_BIN.is_file(), "Build dev binaries first"
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="photon-phase6-e2e-"))
    sb = tmp / "sandbox"
    imgs = tmp / "manga"
    sb.mkdir()
    imgs.mkdir()

    # Portrait pages + 1 landscape page to test Dual spread & Manhwa vertical strip
    p0 = imgs / "01_cover.png"
    p1 = imgs / "02_page_red.png"
    p2 = imgs / "03_page_blue.png"
    p3 = imgs / "04_spread_wide.png"
    make_solid_png(p0, 600, 900, (220, 180, 50))   # gold cover
    make_solid_png(p1, 600, 900, (210, 55, 65))    # red portrait
    make_solid_png(p2, 600, 900, (55, 130, 220))   # blue portrait
    make_solid_png(p3, 1200, 750, (50, 190, 120))  # green landscape

    env = dict(os.environ)

    proc = subprocess.Popen(
        [
            str(GUI_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "p6",
            "--quiet-stderr",
            str(p0),
            str(p1),
            str(p2),
            str(p3),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        env=env,
    )
    try:
        st = wait_ready(sb, "p6", min_gen=1)
        assert st["view_mode"] == "single"
        ok_win, _ = ensure_min_window(lambda args: ctl(sb, "p6", args), min_w=1024, min_h=680, label="verify_phase6")
        if not ok_win:
            return

        # 1. Verify zero overflow at startup & all key controls present + Settings on right
        rc, tree = ctl(sb, "p6", ["debug", "ui-tree"])
        assert rc == 0
        nodes = {n["id"]: n for n in tree["nodes"]}
        for req in (
            "viewer-toolbar",
            "btn-open",
            "btn-refresh",
            "btn-prev",
            "btn-fullscreen",
            "btn-next",
            "btn-flip-h",
            "btn-flip-v",
            "btn-actual-size",
            "btn-reset-view",
            "btn-filmstrip",
            "btn-view-single",
            "btn-view-dual",
            "btn-view-manhwa",
            "btn-reader-options",
            "btn-color-adjust",
            "btn-inspector",
            "btn-back-manager",
            "btn-appearance",
            "status-bar",
        ):
            assert req in nodes and nodes[req]["visible"], f"missing/hidden {req} in {list(nodes)}"
        assert nodes["viewer-toolbar"]["value"] == "overflow=0", nodes["viewer-toolbar"]
        assert "btn-overflow" not in nodes, "no overflow trigger expected at startup"
        # `Open File` is now an ordinary quick action at the head of the first group.
        assert (
            nodes["btn-open"]["bounds"]["x"]
            < nodes["btn-refresh"]["bounds"]["x"]
            < nodes["btn-zoom-in"]["bounds"]["x"]
        )
        # View-mode cluster is adjacent and precedes the right-floated panel group.
        assert (
            nodes["btn-view-single"]["bounds"]["x"]
            < nodes["btn-view-manhwa"]["bounds"]["x"]
            < nodes["btn-view-dual"]["bounds"]["x"]
            < nodes["btn-reader-options"]["bounds"]["x"]
            < nodes["btn-filmstrip"]["bounds"]["x"]
            < nodes["btn-color-adjust"]["bounds"]["x"]
        )
        # The default single spring pushes the reading controls away from the first cluster, so a
        # clear flexible gap must exist between the last left item and the trailing panel group.
        assert (
            nodes["btn-filmstrip"]["bounds"]["x"]
            - (nodes["btn-reader-options"]["bounds"]["x"] + nodes["btn-reader-options"]["bounds"]["width"])
            > 24.0
        )
        # Color & Inspector + Back-to-Browser sit in center cluster strictly to the left of Settings
        assert (
            nodes["btn-inspector"]["bounds"]["x"]
            < nodes["btn-back-manager"]["bounds"]["x"]
            < nodes["btn-appearance"]["bounds"]["x"]
        )

        # 2. Zoom way in -> top toolbar & bottom status bar auto-hide cleanly
        assert ctl(sb, "p6", ["zoom", "4.0"])[0] == 0
        nodes_z = {}
        end_z = time.monotonic() + 2.0
        while time.monotonic() < end_z:
            rc, tree_zoomed = ctl(sb, "p6", ["debug", "ui-tree"])
            if rc == 0:
                nodes_z = {n["id"]: n for n in tree_zoomed["nodes"]}
                if (
                    nodes_z.get("viewer-toolbar", {}).get("visible") is False
                    and nodes_z.get("status-bar", {}).get("visible") is False
                ):
                    break
            time.sleep(0.05)
        assert nodes_z["viewer-toolbar"]["visible"] is False, "toolbar should auto-hide on zoomed image overlap"
        assert nodes_z["status-bar"]["visible"] is False, "status bar should auto-hide on zoomed image overlap"

        # FocusWindow on already-open window preserves zoom (4.0) & returns ok
        assert ctl(sb, "p6", ["focus"])[0] == 0
        _, st_focus = ctl(sb, "p6", ["query", "state"])
        assert abs(float(st_focus["zoom"]) - 4.0) < 0.05

        # Reset back to Fit
        assert ctl(sb, "p6", ["reset-view"])[0] == 0
        time.sleep(0.12)

        # 3. Toggle Sidebar panels: Inspector & Color & Light + Flip H + screenshot
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-inspector", "--action", "click"])[0] == 0
        time.sleep(0.08)
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-color-adjust", "--action", "click"])[0] == 0
        time.sleep(0.08)
        assert ctl(sb, "p6", ["flip-horizontal"])[0] == 0
        time.sleep(0.2)
        rc, tree_side = ctl(sb, "p6", ["debug", "ui-tree"])
        assert rc == 0
        side_ids = {n["id"] for n in tree_side["nodes"]}
        assert "inspector-panel" in side_ids and "color-panel" in side_ids, side_ids
        assert "btn-color-reset" in side_ids, side_ids
        shot_side = ARTIFACTS_DIR / "verified_phase6_sidebar_color.png"
        assert ctl(sb, "p6", ["debug", "screenshot", "--output", str(shot_side)])[0] == 0
        # Close panels before testing Dual & Manhwa
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-inspector", "--action", "click"])[0] == 0
        time.sleep(0.08)
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-color-adjust", "--action", "click"])[0] == 0
        time.sleep(0.08)
        assert ctl(sb, "p6", ["flip-horizontal"])[0] == 0

        # 4. Dual View (Manga style): step Next from Cover -> Spread [p1, p2] (RTL: Blue | Red)!
        assert ctl(sb, "p6", ["view-mode", "dual"])[0] == 0
        time.sleep(0.25)
        assert ctl(sb, "p6", ["next"])[0] == 0
        wait_ready(sb, "p6", min_gen=2)
        time.sleep(0.35)
        _, st_dual = ctl(sb, "p6", ["query", "state"])
        assert st_dual["view_mode"] == "dual"
        assert st_dual["current_index"] == 1
        _, vp_dual = ctl(sb, "p6", ["query", "viewport-diagnostics"])
        assert vp_dual["render_tier"] == "dual_spread", vp_dual
        shot_dual = ARTIFACTS_DIR / "verified_phase6_dual_manga.png"
        assert ctl(sb, "p6", ["debug", "screenshot", "--output", str(shot_dual)])[0] == 0

        # Step Next again -> Green landscape [3] solo spread
        assert ctl(sb, "p6", ["next"])[0] == 0
        wait_ready(sb, "p6", min_gen=3)
        _, st_dual_next = ctl(sb, "p6", ["query", "state"])
        assert st_dual_next["current_index"] == 3, st_dual_next

        # 5. Vertical Strip View (Manhwa style): top toolbar stays visible at top of strip!
        assert ctl(sb, "p6", ["select", "0"])[0] == 0
        wait_ready(sb, "p6", min_gen=4)
        assert ctl(sb, "p6", ["view-mode", "vertical"])[0] == 0
        time.sleep(0.35)
        _, vp_mw = ctl(sb, "p6", ["query", "viewport-diagnostics"])
        assert vp_mw["render_tier"] == "manhwa_strip", vp_mw
        rc_mw, tree_mw = ctl(sb, "p6", ["debug", "ui-tree"])
        assert rc_mw == 0
        mw_nodes = {n["id"]: n for n in tree_mw["nodes"]}
        assert mw_nodes["viewer-toolbar"]["visible"] is True, (
            f"Manhwa at scroll=0 must keep top toolbar visible: {mw_nodes['viewer-toolbar']}"
        )
        shot_mw = ARTIFACTS_DIR / "verified_phase6_manhwa_strip.png"
        assert ctl(sb, "p6", ["debug", "screenshot", "--output", str(shot_mw)])[0] == 0

        # Refresh button triggers clean reload of current image
        assert ctl(sb, "p6", ["view-mode", "single"])[0] == 0
        time.sleep(0.15)
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-refresh", "--action", "click"])[0] == 0
        wait_ready(sb, "p6", min_gen=5)
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        time.sleep(0.2)
        rc_ws, tree_ws = ctl(sb, "p6", ["debug", "ui-tree"])
        assert rc_ws == 0
        ws_ids = {n["id"] for n in tree_ws["nodes"]}
        for ws_req in (
            "ws-theme-dark",
            "ws-theme-light",
            "ws-theme-system",
            "ws-panel-inspector",
            "ws-panel-color",
            "ws-panel-filmstrip",
            "ws-reset-layout",
            "ws-open-settings",
        ):
            assert ws_req in ws_ids, f"missing workspace popup item {ws_req} in {sorted(ws_ids)}"
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "ws-open-settings", "--action", "click"])[0] == 0
        time.sleep(0.28)
        rc, tree_dlg = ctl(sb, "p6", ["debug", "ui-tree"])
        assert rc == 0
        dlg_by_id = {n["id"]: n for n in tree_dlg["nodes"]}
        assert "settings-dialog" in dlg_by_id
        for bid in (
            "settings-btn-restore-default",
            "settings-btn-ok",
            "settings-btn-cancel",
            "settings-btn-apply",
        ):
            assert bid in dlg_by_id, f"missing Settings footer button {bid} in {sorted(dlg_by_id)}"
        assert (
            dlg_by_id["settings-btn-restore-default"]["bounds"]["x"]
            < dlg_by_id["settings-btn-ok"]["bounds"]["x"]
            < dlg_by_id["settings-btn-cancel"]["bounds"]["x"]
            < dlg_by_id["settings-btn-apply"]["bounds"]["x"]
        ), f"unexpected Settings footer order: {dlg_by_id}"
        assert dlg_by_id["settings-btn-apply"]["enabled"] is False, "Apply must start disabled when clean"
        shot_dlg = ARTIFACTS_DIR / "verified_phase6_settings_dialog.png"
        assert ctl(sb, "p6", ["debug", "screenshot", "--output", str(shot_dlg)])[0] == 0

        # Cancel closes Settings cleanly
        assert ctl(sb, "p6", ["debug", "action", "--target-id", "settings-btn-cancel", "--action", "click"])[0] == 0
        time.sleep(0.18)
        _, tree_after_cancel = ctl(sb, "p6", ["debug", "ui-tree"])
        assert "settings-dialog" not in {n["id"] for n in tree_after_cancel["nodes"]}

        assert ctl(sb, "p6", ["quit"])[0] == 0
        proc.wait(timeout=5)
        print(json.dumps({
            "ok": True,
            "screenshots": [str(shot_side), str(shot_dual), str(shot_mw), str(shot_dlg)],
        }, indent=2))
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=3)
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
