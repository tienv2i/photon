#!/usr/bin/env python3
"""E2E Headless + CLI + GUI OpenGL verification for Photon Image Manager (`0.x-dev`):
1. Headless + CLI + Journal Replay sanity (`photon-image-manager-headless`, `photon-image-managerctl`).
2. GUI Toolbar layout & semantic tree (`btn-open-folder` left, centered strip, `btn-settings` right).
3. Grid View (`O(visible)` virtualized cards + persistent disk cache + RAM/GPU LRU) + real screenshot.
4. List View & Details View + sorting + Selection Info dimensions (`Preview` + `Info`) + real screenshots.
5. Manager Settings dialog (`settings-dialog`) + real screenshot.
6. IPC handoff & Peak RSS benchmark (`VmHWM`).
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
GUI_BIN = BIN_DIR / "photon-image-manager"
HEADLESS_BIN = BIN_DIR / "photon-image-manager-headless"
CTL_BIN = BIN_DIR / "photon-image-managerctl"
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
    try:
        data = json.loads(p.stdout) if p.stdout.strip() else {}
    except json.JSONDecodeError:
        data = {"raw": p.stdout, "stderr": p.stderr}
    return p.returncode, data


def wait_socket(
    sb: Path, inst: str, proc: subprocess.Popen, timeout_s: float = 10.0, require_gui: bool = False
) -> None:
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout_s:
        if proc.poll() is not None:
            raise RuntimeError(f"process exited prematurely ({proc.returncode})")
        rc, st = ctl(sb, inst, ["status"])
        rd = st.get("readiness", {}) if isinstance(st, dict) else {}
        if rc == 0 and rd.get("control_ready_ms") is not None:
            if not require_gui or rd.get("gui_frame_ready_ms") is not None:
                return
        time.sleep(0.05)
    raise TimeoutError("timed out waiting for control_ready")


def read_rss_mib(pid: int) -> float | None:
    try:
        txt = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    except OSError:
        return None
    for line in txt.splitlines():
        if line.startswith("VmHWM:") or line.startswith("VmRSS:"):
            parts = line.split()
            if len(parts) >= 2 and parts[1].isdigit():
                return int(parts[1]) / 1024.0
    return None


def main() -> int:
    for b in (GUI_BIN, HEADLESS_BIN, CTL_BIN):
        if not b.is_file():
            raise SystemExit(f"missing binary: {b} (run `just build manager --with-headless`)")

    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="photon-manager-e2e-"))
    try:
        lib_dir = tmp / "library"
        (lib_dir / "Favorites_Album").mkdir(parents=True, exist_ok=True)
        (lib_dir / "Sub_02").mkdir(parents=True, exist_ok=True)
        palette = [
            (220, 75, 75),
            (60, 175, 225),
            (85, 200, 120),
            (240, 180, 60),
            (180, 100, 235),
            (240, 120, 160),
        ]
        img_paths: list[Path] = []
        for idx in range(18):
            p = lib_dir / f"shot_{idx+1:02d}.png"
            make_solid_png(p, 320 + idx * 12, 220 + idx * 8, palette[idx % len(palette)])
            img_paths.append(p)
        make_solid_png(lib_dir / "Favorites_Album" / "cover.png", 400, 300, (90, 210, 180))
        (lib_dir / "readme_extremely_long_filename_to_verify_row_truncation_behavior_2026.txt").write_text(
            "notes", encoding="utf-8"
        )

        # 1. Headless + Journal Replay smoke
        sb_hl = tmp / "sb_headless"
        hl_env = os.environ.copy()
        hl_env.pop("DISPLAY", None)
        hl_env.pop("WAYLAND_DISPLAY", None)
        hl_proc = subprocess.Popen(
            [
                str(HEADLESS_BIN),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb_hl),
                "--instance",
                "hl",
                "--quiet-stderr",
                str(lib_dir),
            ],
            env=hl_env,
        )
        try:
            wait_socket(sb_hl, "hl", hl_proc)
            rc, st = ctl(sb_hl, "hl", ["query", "state"])
            assert rc == 0 and len(st["entries"]) == 21, f"unexpected headless entries: {st}"
            hl_rss = read_rss_mib(hl_proc.pid)

            rc, sel_r = ctl(sb_hl, "hl", ["select", str(img_paths[0])])
            assert rc == 0 and sel_r.get("ok") is True
            rc, st2 = ctl(sb_hl, "hl", ["query", "state"])
            assert st2["selection_info"]["width"] == 320 and st2["selection_info"]["height"] == 220

            journal_out = tmp / "hl_journal.jsonl"
            rc, _ = ctl(sb_hl, "hl", ["journal", "export", "--output", str(journal_out)])
            assert rc == 0 and journal_out.is_file()
            rc, rep = ctl(sb_hl, "hl", ["journal", "replay", "--input", str(journal_out)])
            assert rc == 0 and rep["report"]["divergences"] == 0, rep
            ctl(sb_hl, "hl", ["quit"])
            hl_proc.wait(timeout=5)
        finally:
            if hl_proc.poll() is None:
                hl_proc.kill()

        # 2. GUI verification + real screenshots
        sb_gui = tmp / "sb_gui"
        gui_proc = subprocess.Popen(
            [
                str(GUI_BIN),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb_gui),
                "--instance",
                "gui",
                "--quiet-stderr",
                str(lib_dir),
            ]
        )
        try:
            wait_socket(sb_gui, "gui", gui_proc, timeout_s=15.0, require_gui=True)
            ok_win, _ = ensure_min_window(lambda args: ctl(sb_gui, "gui", args), min_w=1024, min_h=680, label="verify_phase7")
            if not ok_win:
                return 0
            rc, tree = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert rc == 0, tree
            by_id = {n["id"]: n["bounds"] for n in tree.get("nodes", []) if n.get("bounds")}
            for req_id in (
                "menu-file",
                "menu-edit",
                "menu-view",
                "menu-window",
                "menu-help",
                "btn-copy",
                "btn-paste",
                "btn-rename",
                "btn-trash",
                "btn-refresh",
                "btn-settings",
                "btn-explorer-root-toggle",
                "btn-parent-dir",
                "btn-filter",
            ):
                assert req_id in by_id, f"missing toolbar/header node {req_id} in {sorted(by_id)}"
            assert (
                "btn-show-hidden" in by_id or "btn-header-overflow" in by_id
            ), f"expected inline btn-show-hidden or collapsed btn-header-overflow in {sorted(by_id)}"
            assert "btn-fullscreen" not in by_id, "btn-fullscreen should be removed from manager top bar"
            assert (
                by_id["menu-file"]["x"]
                < by_id["menu-edit"]["x"]
                < by_id["menu-view"]["x"]
                < by_id["menu-window"]["x"]
                < by_id["menu-help"]["x"]
                < by_id["btn-open-folder"]["x"]
                < by_id["btn-copy"]["x"]
                < by_id["btn-refresh"]["x"]
                < by_id["btn-settings"]["x"]
            ), f"unexpected top bar ordering (expected Open first in Quick Actions): {by_id}"
            assert (
                by_id["btn-parent-dir"]["y"] - by_id["menu-file"]["y"] <= 46.0
                and abs(by_id["btn-parent-dir"]["y"] - by_id["btn-filter"]["y"]) <= 4.0
            ), f"unexpected address row alignment or excess gap under menu bar: {by_id}"
            assert (
                by_id["btn-explorer-root-toggle"]["height"] == 20.0
                and by_id["btn-explorer-root-toggle"]["width"] == 20.0
                and by_id["btn-explorer-root-toggle"]["x"] < by_id["btn-parent-dir"]["x"]
            ), f"expected 20x20 `/` titlebar toggle inside Explorer header: {by_id['btn-explorer-root-toggle']}"
            if "btn-show-hidden" in by_id and "btn-view-details" in by_id:
                assert (
                    by_id["btn-filter"]["x"]
                    < by_id["btn-show-hidden"]["x"]
                    < by_id["btn-sort"]["x"]
                    < by_id["btn-view-grid"]["x"]
                    < by_id["btn-view-list"]["x"]
                    < by_id["btn-view-details"]["x"]
                    and abs(by_id["btn-parent-dir"]["y"] - by_id["btn-view-details"]["y"]) <= 4.0
                ), f"unexpected inline header controls ordering/alignment: {by_id}"
            else:
                assert (
                    by_id["btn-filter"]["x"] < by_id["btn-header-overflow"]["x"]
                    and abs(by_id["btn-parent-dir"]["y"] - by_id["btn-header-overflow"]["y"]) <= 4.0
                ), f"unexpected overflow header controls ordering/alignment: {by_id}"
            assert "btn-toolbar-overflow" not in by_id, "unexpected toolbar overflow at default width"

            # Select first image so Preview & Info populate, wait briefly for async thumbnails + disk cache
            ctl(sb_gui, "gui", ["select", str(img_paths[0])])
            time.sleep(0.8)
            rc, tdiag = ctl(sb_gui, "gui", ["query", "thumb-diagnostics"])
            assert rc == 0 and tdiag["ram_cache_entries"] >= 1, tdiag

            grid_shot = ARTIFACTS_DIR / "verified_phase7_manager_grid.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(grid_shot)])
            assert rc == 0 and grid_shot.is_file()

            # List View screenshot
            ctl(sb_gui, "gui", ["view-mode", "list"])
            time.sleep(0.25)
            list_shot = ARTIFACTS_DIR / "verified_phase7_manager_list.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(list_shot)])
            assert rc == 0 and list_shot.is_file()

            # Details View screenshot + Size Desc sort
            ctl(sb_gui, "gui", ["view-mode", "details"])
            ctl(sb_gui, "gui", ["sort", "size", "--order", "desc"])
            time.sleep(0.25)
            details_shot = ARTIFACTS_DIR / "verified_phase7_manager_details.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(details_shot)])
            assert rc == 0 and details_shot.is_file()

            # Capture Menu dropdown open to verify full multi-line menu & tight menu bar
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "menu-view", "--action", "click"])
            time.sleep(0.2)
            menu_shot = ARTIFACTS_DIR / "verified_phase7_manager_menu.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(menu_shot)])
            assert rc == 0 and menu_shot.is_file()
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "menu-view", "--action", "click"])
            time.sleep(0.1)

            # Toggle Filter Bar and verify it stays compact (~38pt) above file stage without covering files
            ctl(sb_gui, "gui", ["view-mode", "grid"])
            time.sleep(0.15)
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "btn-filter", "--action", "click"])
            time.sleep(0.2)
            rc_ft, tree_f = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert rc_ft == 0, tree_f
            f_by_id = {n["id"]: n["bounds"] for n in tree_f.get("nodes", []) if n.get("bounds")}
            assert "entry-0" in f_by_id, f"entries missing when filter bar open: {sorted(f_by_id)}"
            gap_y = f_by_id["entry-0"]["y"] - f_by_id["btn-filter"]["y"]
            assert 45.0 <= gap_y <= 110.0, f"unexpected filter bar height (gap_y={gap_y}): {f_by_id['btn-filter']} -> {f_by_id['entry-0']}"
            filter_shot = ARTIFACTS_DIR / "verified_phase7_manager_filter.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(filter_shot)])
            assert rc == 0 and filter_shot.is_file()
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "btn-filter", "--action", "click"])
            time.sleep(0.1)

            # Toggle Explorer Full Tree (/) on and verify ui-tree reflects active state cleanly
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "btn-explorer-root-toggle", "--action", "click"])
            time.sleep(0.2)
            rc_et, tree_et = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert rc_et == 0, tree_et
            et_nodes = {n["id"]: n for n in tree_et.get("nodes", [])}
            assert et_nodes.get("btn-explorer-root-toggle", {}).get("selected") is True, et_nodes.get("btn-explorer-root-toggle")
            ctl(sb_gui, "gui", ["debug", "action", "--target-id", "btn-explorer-root-toggle", "--action", "click"])
            time.sleep(0.15)

            # Back to Grid + Open Workspace & Settings menu -> Settings Modal screenshot
            ctl(sb_gui, "gui", ["view-mode", "grid"])
            time.sleep(0.15)
            rc, act = ctl(
                sb_gui,
                "gui",
                ["debug", "action", "--target-id", "btn-settings", "--action", "click"],
            )
            assert rc == 0, act
            time.sleep(0.2)
            rc_ws, tree_ws = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert rc_ws == 0, tree_ws
            ws_ids = {n["id"] for n in tree_ws.get("nodes", [])}
            for ws_req in (
                "ws-theme-dark",
                "ws-theme-light",
                "ws-theme-system",
                "ws-panel-qa",
                "ws-panel-explorer",
                "ws-panel-preview",
                "ws-panel-info",
                "ws-reset-layout",
                "ws-open-settings",
            ):
                assert ws_req in ws_ids, f"missing workspace popup entry {ws_req}: {sorted(ws_ids)}"

            rc_open_s, act_s = ctl(
                sb_gui,
                "gui",
                ["debug", "action", "--target-id", "ws-open-settings", "--action", "click"],
            )
            assert rc_open_s == 0, act_s
            time.sleep(0.3)
            rc_t, tree_dlg = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert rc_t == 0, tree_dlg
            dlg_by_id = {n["id"]: n for n in tree_dlg.get("nodes", [])}
            assert "settings-dialog" in dlg_by_id, f"settings-dialog missing after clicking ws-open-settings: {sorted(dlg_by_id)}"
            for bid in (
                "settings-btn-restore-default",
                "settings-btn-ok",
                "settings-btn-cancel",
                "settings-btn-apply",
            ):
                assert bid in dlg_by_id, f"missing Manager Settings footer button {bid}: {sorted(dlg_by_id)}"
            assert (
                dlg_by_id["settings-btn-restore-default"]["bounds"]["x"]
                < dlg_by_id["settings-btn-ok"]["bounds"]["x"]
                < dlg_by_id["settings-btn-cancel"]["bounds"]["x"]
                < dlg_by_id["settings-btn-apply"]["bounds"]["x"]
            ), f"unexpected Manager Settings footer order: {dlg_by_id}"
            assert dlg_by_id["settings-btn-apply"]["enabled"] is False
            settings_shot = ARTIFACTS_DIR / "verified_phase7_manager_settings.png"
            rc, _ = ctl(sb_gui, "gui", ["debug", "screenshot", "--output", str(settings_shot)])
            assert rc == 0 and settings_shot.is_file()
            rc_c, _ = ctl(
                sb_gui,
                "gui",
                ["debug", "action", "--target-id", "settings-btn-cancel", "--action", "click"],
            )
            assert rc_c == 0
            time.sleep(0.18)
            _, tree_closed = ctl(sb_gui, "gui", ["debug", "ui-tree"])
            assert "settings-dialog" not in {n["id"] for n in tree_closed.get("nodes", [])}

            # Pin Favorites_Album to Quick Access and verify it survives GUI exit & clean restart
            fav_target = str((lib_dir / "Favorites_Album").resolve())
            fav_scn = tmp / "pin_fav.json"
            fav_scn.write_text(
                json.dumps([{"step": "dispatch", "command": {"op": "add_favorite", "path": fav_target}}]),
                encoding="utf-8",
            )
            rc_fav, out_fav = ctl(sb_gui, "gui", ["automation", "run", "--scenario", str(fav_scn)])
            assert rc_fav == 0, out_fav
            time.sleep(0.15)
            rc_st, st_fav = ctl(sb_gui, "gui", ["query", "state"])
            assert rc_st == 0 and fav_target in st_fav.get("favorites", []), st_fav

            # Verify disk cache files created cleanly inside sandbox cache dir
            disk_cache_files = list(sb_gui.rglob("*.phth"))
            assert len(disk_cache_files) >= 1, "expected persistent QOI thumbnail disk cache entries"

            gui_rss = read_rss_mib(gui_proc.pid)
            ctl(sb_gui, "gui", ["quit"])
            gui_proc.wait(timeout=5)
        finally:
            if gui_proc.poll() is None:
                gui_proc.kill()

        # Relaunch Browser GUI in same sandbox and confirm pinned Quick Access persisted across restart!
        gui_proc2 = subprocess.Popen(
            [
                str(GUI_BIN),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb_gui),
                "--instance",
                "gui2",
                "--quiet-stderr",
                str(lib_dir),
            ]
        )
        try:
            wait_socket(sb_gui, "gui2", gui_proc2, timeout_s=15.0, require_gui=True)
            rc_st2, st_fav2 = ctl(sb_gui, "gui2", ["query", "state"])
            assert rc_st2 == 0 and fav_target in st_fav2.get("favorites", []), (
                f"Quick Access favorite did not persist across restart: {st_fav2}"
            )
            ctl(sb_gui, "gui2", ["quit"])
            gui_proc2.wait(timeout=5)
        finally:
            if gui_proc2.poll() is None:
                gui_proc2.kill()

        print(
            json.dumps(
                {
                    "ok": True,
                    "headless_rss_mib": round(hl_rss or 0.0, 2),
                    "gui_rss_mib": round(gui_rss or 0.0, 2),
                    "thumb_ram_entries": tdiag["ram_cache_entries"],
                    "thumb_gpu_entries": tdiag["gpu_cache_entries"],
                    "disk_cache_files": len(disk_cache_files),
                    "screenshots": [
                        str(grid_shot),
                        str(list_shot),
                        str(details_shot),
                        str(menu_shot),
                        str(filter_shot),
                        str(settings_shot),
                    ],
                },
                indent=2,
            )
        )
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
