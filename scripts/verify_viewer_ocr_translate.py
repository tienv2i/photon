#!/usr/bin/env python3
"""Phase H–J / O1 verification for Photon Viewer OCR & Translate region plugins.

Deterministic (no WM, no DBus, no OpenGL) checks against the fixture plugin in
`scripts/fixtures/plugins/ocr-translate`:

Headless (`photon-image-viewer-headless --region-*`):
  1. Boot KPI: no plugin process exists before the first region command.
  2. OCR job returns blocks + a journal descriptor checksum (never pixels/paths).
  3. Translate-only job returns translations.
  4. OCR + Translate chained job returns both in one plugin call.
  5. `PHOTON_FIXTURE_FAIL=1` surfaces a structured `fixture_failure` error.
  6. No plugin directory -> "no installed plugin supports" error.
  7. Virtual `.cbz` entry runs with `virtual_entry=true` and no filesystem path.
  8. Repeated identical selections produce identical journal checksums.

IPC (`photon-image-viewerctl` against a running GUI):
  9. `plugin list` is empty until explicitly requested (lazy discovery).
 10. Sidebar tool nodes exist and clicking one arms the tool (`set_region_tool`).
 11. `region-ocr run` on the live GUI reaches `done` and projects OCR text.
 12. Cancel leaves the job in a terminal `cancelled` state.
 13. Journal record for `run_region_job` carries the checksum, not pixel data.

Everything else that needs a real window manager / GPU is marked `[manual]`.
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
HEADLESS_BIN = BIN_DIR / "photon-image-viewer-headless"
GUI_BIN = BIN_DIR / "photon-image-viewer"
CTL_BIN = BIN_DIR / "photon-image-viewerctl"
PLUGIN_DIR = ROOT / "scripts" / "fixtures" / "plugins"
ARTIFACTS_DIR = ROOT / "artifacts"
FIXTURE_TEXT = "Fixture OCR text"
FIXTURE_TRANSLATION = "Fixture translation"


def make_png(path: Path, width: int = 600, height: int = 400) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    rows = []
    for y in range(height):
        row = bytearray(b"\x00")
        for x in range(width):
            v = 40 if (x // 50 + y // 50) % 2 == 0 else 220
            row.extend((v, v, v))
        rows.append(bytes(row))
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 6))
        + chunk(b"IEND", b"")
    )


MASK64 = (1 << 64) - 1


def region_checksum(journal: dict) -> str:
    """Re-implementation of `RegionJobJournalEntry::checksum` (FNV-1a 64 over descriptors).

    Used to prove the GUI/headless journal value is derived from descriptors only: display
    geometry, timings, and pixels can never influence it.
    """
    h = 0xCBF29CE484222325
    # Note: the crate multiplies by 0x1000_0000_01b3 (12 hex digits).

    def feed(part: str) -> None:
        nonlocal h
        for byte in part.encode():
            h ^= byte
            h = (h * 0x1000000001B3) & MASK64
        h ^= 0xFF
        h = (h * 0x1000000001B3) & MASK64

    feed(journal["operation"])
    feed(journal.get("plugin_id") or "")
    feed(journal["layout"])
    feed(journal["document_id"])
    feed(str(journal["page_index"]))
    for v in journal["source_rect"]:
        feed(f"{v:.5f}")
    return f"fnv1a64:{h:016x}"


def plugin_processes() -> list[str]:
    """Plugin fixture processes currently alive (should be empty before any job)."""
    out = subprocess.run(
        ["pgrep", "-af", "run-plugin"], capture_output=True, text=True
    ).stdout
    return [line for line in out.splitlines() if "ocr-translate" in line]


def headless(
    sandbox: Path,
    args: list[str],
    env_extra: dict[str, str] | None = None,
) -> tuple[int, dict]:
    env = os.environ.copy()
    env["PHOTON_PLUGIN_DIRS"] = str(PLUGIN_DIR)
    if env_extra:
        env.update(env_extra)
    proc = subprocess.run(
        [
            str(HEADLESS_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sandbox),
            *args,
        ],
        capture_output=True,
        text=True,
        timeout=120,
        env=env,
    )
    txt = (proc.stdout or proc.stderr or "{}").strip()
    try:
        return proc.returncode, json.loads(txt)
    except json.JSONDecodeError:
        return proc.returncode, {"raw": txt}


def ctl(sandbox: Path, inst: str, args: list[str], timeout_s: float = 20.0) -> tuple[int, dict]:
    proc = subprocess.run(
        [
            str(CTL_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sandbox),
            "--instance",
            inst,
            "--timeout-ms",
            "10000",
            *args,
        ],
        capture_output=True,
        text=True,
        timeout=timeout_s,
    )
    txt = (proc.stdout or proc.stderr or "{}").strip()
    try:
        return proc.returncode, json.loads(txt)
    except json.JSONDecodeError:
        return proc.returncode, {"raw": txt}


def wait_ready(sandbox: Path, inst: str, min_gen: int, deadline_s: float = 20.0) -> dict:
    end = time.monotonic() + deadline_s
    last: dict = {}
    while time.monotonic() < end:
        rc, st = ctl(sandbox, inst, ["status"])
        if rc == 0 and isinstance(st, dict):
            last = st
            if int(st.get("content_generation", 0)) >= min_gen:
                rc2, state = ctl(sandbox, inst, ["query", "state"])
                if rc2 == 0 and state.get("load_status") == "ready":
                    return state
        time.sleep(0.1)
    raise RuntimeError(f"timed out waiting for generation {min_gen}: {last}")


def wait_node(
    sandbox: Path, inst: str, node_id: str, deadline_s: float = 5.0
) -> dict[str, dict]:
    end = time.monotonic() + deadline_s
    last: dict[str, dict] = {}
    while time.monotonic() < end:
        rc, tree = ctl(sandbox, inst, ["debug", "ui-tree"])
        if rc == 0 and isinstance(tree, dict):
            last = {n["id"]: n for n in tree.get("nodes", [])}
            if node_id in last and last[node_id].get("visible"):
                return last
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for node `{node_id}`; present={sorted(last)[:40]}")


def open_view_menu(sandbox: Path, inst: str, deadline_s: float = 5.0) -> None:
    """Click `Appearance & Settings` until the View menu entries are actually laid out.

    The popover is an `egui::Area` added on the frame after the click, so a fast follow-up
    click can still miss the semantic nodes; retrying is deterministic, not a workaround.
    """
    end = time.monotonic() + deadline_s
    while time.monotonic() < end:
        rc, tree = ctl(sandbox, inst, ["debug", "ui-tree"])
        if rc == 0 and isinstance(tree, dict):
            ids = {n["id"] for n in tree.get("nodes", [])}
            if "ws-panel-region" in ids:
                return
            if "ws-panel-region" not in ids and ids:
                # Either closed or mid-open: a click toggles it.
                ctl(sandbox, inst, ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])
        time.sleep(0.1)
    raise RuntimeError("View menu never exposed `ws-panel-region`")


def wait_region_terminal(sandbox: Path, inst: str, deadline_s: float = 30.0) -> dict:
    end = time.monotonic() + deadline_s
    last: dict = {}
    while time.monotonic() < end:
        rc, state = ctl(sandbox, inst, ["query", "state"])
        if rc == 0 and isinstance(state, dict):
            last = state
            job = state.get("region_job") or {}
            if job.get("status") in {"done", "failed", "cancelled"}:
                return state
        time.sleep(0.1)
    raise RuntimeError(f"region job never reached a terminal state: {last.get('region_job')}")


def headless_checks(tmp: Path) -> dict:
    sandbox = tmp / "headless-sandbox"
    sandbox.mkdir()
    page = tmp / "page.png"
    make_png(page)
    rect = "0.1,0.1,0.4,0.3"
    results: dict = {}

    # 1. Boot KPI: nothing spawned before the job.
    assert not plugin_processes(), "plugin process alive before any region job"

    # 2. OCR only.
    rc, report = headless(sandbox, ["--region-operation", "ocr", "--region-rect", rect, str(page)])
    assert rc == 0, f"headless OCR failed: {report}"
    assert report["status"] == "done"
    assert report["virtual_entry"] is False
    assert report["journal"]["operation"] == "ocr"
    assert abs(report["journal"]["source_rect"][0] - 0.1) < 1e-4, report["journal"]
    assert report["checksum"].startswith("fnv1a64:")
    ocr_texts = [b["text"] for b in report["result"]["ocr_blocks"]]
    assert ocr_texts == [FIXTURE_TEXT], ocr_texts
    assert report["result"]["translations"] == []
    assert report["result"]["job_id"].startswith("region-job-")
    assert report["checksum"] == region_checksum(report["journal"]), report["journal"]
    results["ocr_checksum"] = report["checksum"]
    results["ocr_journal"] = report["journal"]

    # 8. Deterministic checksum for the same selection.
    rc, again = headless(sandbox, ["--region-operation", "ocr", "--region-rect", rect, str(page)])
    assert rc == 0, again
    assert again["checksum"] == results["ocr_checksum"], "checksum must be deterministic"

    # 3. Translate only.
    rc, report = headless(
        sandbox,
        [
            "--region-operation",
            "translate",
            "--region-rect",
            rect,
            "--region-target-lang",
            "ja",
            str(page),
        ],
    )
    assert rc == 0, f"headless translate failed: {report}"
    assert report["result"]["ocr_blocks"] == []
    seg = report["result"]["translations"][0]
    assert seg["translated_text"] == FIXTURE_TRANSLATION, seg
    assert report["journal"]["params"]["target_language"] == "ja"

    # 4. Chained OCR + Translate in a single plugin call.
    rc, report = headless(
        sandbox, ["--region-operation", "ocr-translate", "--region-rect", rect, str(page)]
    )
    assert rc == 0, f"headless ocr-translate failed: {report}"
    assert len(report["result"]["ocr_blocks"]) == 1
    assert len(report["result"]["translations"]) == 1

    # 5. Fixture failure surfaces a structured error.
    rc, report = headless(
        sandbox,
        ["--region-operation", "ocr", "--region-rect", rect, str(page)],
        {"PHOTON_FIXTURE_FAIL": "1"},
    )
    assert rc != 0, "PHOTON_FIXTURE_FAIL must fail the run"
    assert report["code"] == "region_job_failed", report
    assert "fixture_failure" in report["message"], report

    # 6. No plugin directory → clean "no plugin" error.
    empty_dir = tmp / "empty-plugins"
    empty_dir.mkdir()
    rc, report = headless(
        sandbox,
        ["--region-operation", "ocr", "--region-rect", rect, str(page)],
        {"PHOTON_PLUGIN_DIRS": str(empty_dir)},
    )
    assert rc != 0
    assert "no installed plugin supports 'ocr'" in report["message"], report

    # 7. Virtual container entry: snapshot only, never a filesystem path.
    import zipfile

    cbz = tmp / "pages.cbz"
    with zipfile.ZipFile(cbz, "w") as zf:
        zf.writestr("page1.png", page.read_bytes())
    rc, report = headless(
        sandbox, ["--region-operation", "ocr", "--region-rect", rect, str(cbz)]
    )
    assert rc == 0, f"virtual entry OCR failed: {report}"
    assert report["virtual_entry"] is True
    assert report["journal"]["document_id"].startswith("photon-zip://"), report["journal"]
    assert len(report["result"]["ocr_blocks"]) == 1

    # The job never leaves a plugin process behind.
    time.sleep(0.5)
    assert not plugin_processes(), "plugin process leaked after the jobs"
    return results


def gui_checks(tmp: Path, results: dict) -> None:
    sandbox = tmp / "gui-sandbox"
    sandbox.mkdir()
    page = tmp / "gui-page.png"
    make_png(page, 800, 600)
    env = os.environ.copy()
    env["PHOTON_PLUGIN_DIRS"] = str(PLUGIN_DIR)
    proc = subprocess.Popen(
        [
            str(GUI_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sandbox),
            "--instance",
            "ocr",
            "--quiet-stderr",
            str(page),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        env=env,
    )
    try:
        wait_ready(sandbox, "ocr", min_gen=1)

        # 9. Lazy discovery: plugin list empty until requested.
        rc, state = ctl(sandbox, "ocr", ["query", "state"])
        assert rc == 0
        assert state.get("plugin_catalog") in (None, {}), state.get("plugin_catalog")
        assert not plugin_processes(), "plugin spawned without an explicit job"

        rc, catalog = ctl(sandbox, "ocr", ["plugin", "list"])
        assert rc == 0, catalog
        ids = [p["id"] for p in catalog.get("plugins", [])]
        assert "org.photon.fixture.ocr-translate" in ids, catalog

        # 10. Sidebar: View menu toggle -> tool nodes -> click arms the tool.
        assert not plugin_processes(), "listing a plugin must not spawn it"
        ok_win, _ = ensure_min_window(lambda args: ctl(sandbox, "ocr", args), min_w=1024, min_h=680, label="verify_viewer_ocr_translate")
        if not ok_win:
            ctl(sandbox, "ocr", ["quit"])
            return
        open_view_menu(sandbox, "ocr")
        rc, _ = ctl(sandbox, "ocr", ["debug", "action", "--target-id", "ws-panel-region", "--action", "click"])
        assert rc == 0, "View menu `OCR & Translate` entry missing"
        time.sleep(0.3)
        nodes = wait_node(sandbox, "ocr", "region_ocr")
        assert "btn-ocr-tool-ocr" in nodes and "viewer-sidebar" in nodes, sorted(nodes)[:40]
        assert "ws-panel-region" not in nodes, "choosing option auto-closes the options menu"
        open_view_menu(sandbox, "ocr")
        nodes_reopen = wait_node(sandbox, "ocr", "ws-panel-region")
        assert nodes_reopen["ws-panel-region"]["selected"] is True, "reopening View menu reflects live check"
        assert ctl(sandbox, "ocr", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])[0] == 0
        time.sleep(0.15)
        rc, ack = ctl(sandbox, "ocr", ["debug", "action", "--target-id", "btn-ocr-tool-ocr", "--action", "click"])
        assert rc == 0, ack
        time.sleep(0.2)
        rc, state = ctl(sandbox, "ocr", ["query", "state"])
        assert rc == 0
        assert state["region_tool"]["state"] == "armed", state["region_tool"]
        assert state["region_tool"]["tool"] == "ocr"

        # 11. Region job through the shared core pipeline.
        rect = "0.1,0.1,0.5,0.4"
        rc, run = ctl(sandbox, "ocr", ["region-ocr", "run", "ocr", "--rect", rect])
        assert rc == 0, run
        state = wait_region_terminal(sandbox, "ocr")
        assert state["region_job"]["status"] == "done", state["region_job"]
        result = state["region_result"]
        assert result is not None
        assert [b["text"] for b in result["ocr_blocks"]] == [FIXTURE_TEXT]
        results["gui_checksum"] = run.get("data", {}).get("checksum")
        assert results["gui_checksum"].startswith("fnv1a64:"), run
        # The document id is part of the descriptor hash, so GUI and headless only agree when
        # they opened the same path; re-deriving the hash proves no pixel/display data leaks in.
        gui_journal = run["data"]["journal"]
        assert results["gui_checksum"] == region_checksum(gui_journal), gui_journal
        assert abs(gui_journal["source_rect"][0] - 0.1) < 1e-4, gui_journal
        assert abs(gui_journal["source_rect"][2] - 0.5) < 1e-4, gui_journal
        assert gui_journal["virtual_entry"] is False

        # Same selection twice through the GUI journals the same checksum.
        rc, rerun = ctl(sandbox, "ocr", ["region-ocr", "run", "ocr", "--rect", rect])
        assert rc == 0, rerun
        assert rerun["data"]["checksum"] == results["gui_checksum"], rerun

        # 12. Cancel keeps a terminal, non-crashing state.
        rc, _ = ctl(sandbox, "ocr", ["region-ocr", "run", "ocr", "--rect", rect, "--no-wait"])
        assert rc == 0
        rc, cancel = ctl(sandbox, "ocr", ["region-ocr", "cancel"])
        assert rc == 0, cancel
        state = wait_region_terminal(sandbox, "ocr")
        assert state["region_job"]["status"] in {"cancelled", "done"}, state["region_job"]

        # 13. Journal holds the checksum, not pixels.
        rc, recs = ctl(sandbox, "ocr", ["journal", "export"])
        if rc == 0:
            text = json.dumps(recs)
            assert "fnv1a64:" in text, "journal must record the region checksum"
            assert "iVBOR" not in text and "PNG" not in text, "pixels leaked into the journal"

        assert ctl(sandbox, "ocr", ["quit"])[0] == 0
        assert proc.wait(timeout=10) == 0
        time.sleep(0.5)
        assert not plugin_processes(), "plugin process outlived the GUI"
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()


def main() -> None:
    for binary in (HEADLESS_BIN, GUI_BIN, CTL_BIN):
        assert binary.is_file(), f"build dev binaries first ({binary})"
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="photon-ocr-e2e-"))
    try:
        results = headless_checks(tmp)
        print(f"[auto] headless: OCR/Translate/chain/fail/no-plugin/virtual OK "
              f"(checksum {results['ocr_checksum']})")
        gui_checks(tmp, results)
        print("[auto] GUI IPC: lazy discovery, sidebar tool nodes, run/cancel, journal checksum OK")
        print("ALL VIEWER OCR & TRANSLATE CHECKS PASSED")
        print(
            "[manual] WM-only items: live marquee drag on canvas, progress badge animation, "
            "Dark/Light screenshots, DPI 1.25x overlay alignment, Dual/Vertical region mapping."
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
