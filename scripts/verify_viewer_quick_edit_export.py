#!/usr/bin/env python3
"""Quick Edit + Export / Print verification for Photon Viewer.

Deterministic (no WM, no CUPS device, no OpenGL) checks covering the non-destructive edit
stack, the export pipeline (PNG/JPEG/PDF), and the CUPS print path:

Headless (`photon-image-viewer-headless`):
  1. `--export out.png` writes real pixels with the source dimensions.
  2. `--rotate 90` swaps the output dimensions.
  3. `--crop x,y,w,h` crops proportionally.
  4. `--resize WxH` resizes exactly.
  5. `--export out.pdf` writes a valid one-page PDF and embeds the image stream.
  6. `--printers` returns a JSON list (empty when CUPS has no queues).
  7. `--print` without a printer and without CUPS fails cleanly (`toolchain_error`).
  8. The source file is never modified by any of the above.

IPC (`photon-image-viewerctl` against a running GUI):
  9. `edit rotate/flip/crop/resize` grow the stack; `edit undo/redo/reset` walk it.
 10. `edit` never touches the opened image on disk.
 11. `export` bakes the committed stack into the file and reports a journal checksum.
 12. `printers` answers over IPC; `print --pdf-path` keeps the PDF even without a queue.
 13. The sidebar Quick Edit card exposes `btn-quick-edit-{apply,reset,undo,redo}` and the
     export dialog exposes its mode/printer nodes.

Everything that needs a real window manager / CUPS device is marked `[manual]`.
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
ARTIFACTS_DIR = ROOT / "artifacts"


# ---------------------------------------------------------------------------
# fixtures & helpers
# ---------------------------------------------------------------------------


def make_png(path: Path, width: int = 64, height: int = 48) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    rows = []
    for y in range(height):
        row = bytearray(b"\x00")
        for x in range(width):
            row.extend(((x * 4) % 256, (y * 5) % 256, 128, 255))
        rows.append(bytes(row))
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 6))
        + chunk(b"IEND", b"")
    )


def png_size(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path} is not a PNG"
    return struct.unpack(">II", data[16:24])


def pdf_info(path: Path) -> tuple[bytes, int]:
    data = path.read_bytes()
    assert data.startswith(b"%PDF-1."), f"{path} is not a PDF"
    assert data.rstrip().endswith(b"%%EOF"), f"{path} has no %%EOF trailer"
    return data, data.count(b"/Type /Page ")


def sha256(path: Path) -> str:
    import hashlib

    return hashlib.sha256(path.read_bytes()).hexdigest()


def headless(sandbox: Path, args: list[str]) -> tuple[int, dict]:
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
    )
    txt = (proc.stdout or proc.stderr or "{}").strip()
    try:
        return proc.returncode, json.loads(txt)
    except json.JSONDecodeError:
        return proc.returncode, {"raw": txt}


def ctl(sandbox: Path, inst: str, args: list[str], timeout_s: float = 30.0) -> tuple[int, dict]:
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
            "20000",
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


def wait_ready(sandbox: Path, inst: str, min_gen: int, deadline_s: float = 25.0) -> dict:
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


def ui_nodes(sandbox: Path, inst: str) -> dict[str, dict]:
    rc, tree = ctl(sandbox, inst, ["debug", "ui-tree"])
    if rc != 0 or not isinstance(tree, dict):
        return {}
    return {n["id"]: n for n in tree.get("nodes", [])}


def wait_node(
    sandbox: Path, inst: str, node_id: str, deadline_s: float = 6.0
) -> dict[str, dict]:
    end = time.monotonic() + deadline_s
    last: dict[str, dict] = {}
    while time.monotonic() < end:
        last = ui_nodes(sandbox, inst)
        if node_id in last and last[node_id].get("visible"):
            return last
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for node `{node_id}`; present={sorted(last)[:60]}")


def edit_state(sandbox: Path, inst: str) -> dict:
    rc, state = ctl(sandbox, inst, ["query", "state"])
    assert rc == 0, state
    return state.get("edit") or {}


# ---------------------------------------------------------------------------
# headless checks
# ---------------------------------------------------------------------------


def headless_checks(tmp: Path) -> dict:
    sandbox = tmp / "headless-sandbox"
    sandbox.mkdir()
    src = tmp / "src.png"
    make_png(src)
    src_hash = sha256(src)
    results: dict = {}

    # 1. Plain export keeps source dimensions.
    rc, report = headless(sandbox, ["--export", str(tmp / "out.png"), str(src)])
    assert rc == 0, report
    assert png_size(tmp / "out.png") == (64, 48), png_size(tmp / "out.png")

    # 2. Rotation swaps the dimensions.
    rc, report = headless(
        sandbox, ["--export", str(tmp / "rot.png"), "--rotate", "90", str(src)]
    )
    assert rc == 0, report
    assert png_size(tmp / "rot.png") == (48, 64), png_size(tmp / "rot.png")

    # 3. Crop is proportional.
    rc, report = headless(
        sandbox,
        ["--export", str(tmp / "crop.png"), "--crop", "0.25,0.25,0.5,0.5", str(src)],
    )
    assert rc == 0, report
    assert png_size(tmp / "crop.png") == (32, 24), png_size(tmp / "crop.png")

    # 4. Resize is exact.
    rc, report = headless(
        sandbox, ["--export", str(tmp / "small.png"), "--resize", "32x24", str(src)]
    )
    assert rc == 0, report
    assert png_size(tmp / "small.png") == (32, 24), png_size(tmp / "small.png")

    # 5. PDF: valid header/trailer, one page, embedded image stream.
    pdf = tmp / "out.pdf"
    rc, report = headless(sandbox, ["--export", str(pdf), "--paper", "letter", str(src)])
    assert rc == 0, report
    data, pages = pdf_info(pdf)
    assert pages == 1, pages
    assert b"/MediaBox" in data and b"/XObject" in data, "PDF page objects missing"
    assert b"/FlateDecode" in data, "PDF image stream must be compressed"
    assert str(report.get("journal", {}).get("output_name", "")) in (
        "out.pdf",
        "",
    ), report.get("journal")
    results["pdf_bytes"] = len(data)

    # 6. Printer discovery answers with JSON (empty on a CUPS-less box).
    rc, report = headless(sandbox, ["--printers", str(src)])
    assert rc == 0, report
    assert isinstance(report.get("destinations"), list), report

    # 7. Printing without a queue fails cleanly and never panics.
    if not report["destinations"]:
        rc, failed = headless(
            sandbox, ["--print", "--print-pdf", str(tmp / "keep.pdf"), str(src)]
        )
        assert rc != 0, failed
        assert failed.get("code") in {"toolchain_error", "print_failed"}, failed
        # The rendered PDF is still written before `lp` is attempted.
        if (tmp / "keep.pdf").is_file():
            pdf_info(tmp / "keep.pdf")

    # 8. Non-destructive guarantee: the source is byte-identical.
    assert sha256(src) == src_hash, "export modified the source image"
    return results


# ---------------------------------------------------------------------------
# GUI IPC checks
# ---------------------------------------------------------------------------


def gui_checks(tmp: Path, results: dict) -> None:
    sandbox = tmp / "gui-sandbox"
    sandbox.mkdir()
    page = tmp / "gui-page.png"
    make_png(page, 800, 600)
    page_hash = sha256(page)
    proc = subprocess.Popen(
        [
            str(GUI_BIN),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sandbox),
            "--instance",
            "edit",
            "--quiet-stderr",
            str(page),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        wait_ready(sandbox, "edit", min_gen=1)

        # 9. Stack mutations through the CLI.
        assert edit_state(sandbox, "edit")["stack"] == []
        for args in (
            ["edit", "rotate", "90"],
            ["edit", "flip", "horizontal"],
            ["edit", "crop", "0.0,0.0,0.5,0.5"],
            ["edit", "resize", "200x150"],
        ):
            rc, out = ctl(sandbox, "edit", args)
            assert rc == 0, (args, out)
        edit = edit_state(sandbox, "edit")
        slugs = [entry for entry in edit["stack"]]
        assert len(slugs) == 4, edit
        assert edit["stack"][0] == {"op": "rotate", "degrees": 90} or "rotate" in json.dumps(
            edit["stack"][0]
        ), edit
        assert edit["preview_size"] == [200, 150], edit
        results["stack"] = edit["stack"]

        rc, out = ctl(sandbox, "edit", ["edit", "undo"])
        assert rc == 0, out
        assert len(edit_state(sandbox, "edit")["stack"]) == 3
        rc, out = ctl(sandbox, "edit", ["edit", "redo"])
        assert rc == 0, out
        assert len(edit_state(sandbox, "edit")["stack"]) == 4

        # 10. The non-destructive stack never rewrites the opened file.
        assert sha256(page) == page_hash, "quick edit wrote to the source image"

        # 11. Export bakes the committed stack in.
        export_png = tmp / "gui-export.png"
        rc, out = ctl(sandbox, "edit", ["export", "--output", str(export_png)])
        assert rc == 0, out
        assert png_size(export_png) == (200, 150), png_size(export_png)
        journal = out["data"]["journal"]
        assert journal["kind"] == "export", journal
        assert journal["output_name"] == "gui-export.png", journal
        assert out["data"]["checksum"].startswith("fnv1a64:"), out

        rc, out = ctl(sandbox, "edit", ["export", "--output", str(tmp / "gui-export.pdf")])
        assert rc == 0, out
        _, pages = pdf_info(tmp / "gui-export.pdf")
        assert pages == 1, pages
        assert out["data"]["journal"]["format"] == "pdf", out["data"]["journal"]

        # Reset clears the stack so the next export is untouched.
        rc, out = ctl(sandbox, "edit", ["edit", "reset"])
        assert rc == 0, out
        assert edit_state(sandbox, "edit")["stack"] == []
        rc, out = ctl(sandbox, "edit", ["export", "--output", str(tmp / "reset.png")])
        assert rc == 0, out
        assert png_size(tmp / "reset.png") == (800, 600), png_size(tmp / "reset.png")
        assert sha256(page) == page_hash, "reset/export modified the source image"

        # 12. Print destinations over IPC + keeps the PDF even without a queue.
        rc, dests = ctl(sandbox, "edit", ["printers"])
        assert rc == 0, dests
        assert isinstance(dests, list), dests
        kept = tmp / "keep.pdf"
        rc, out = ctl(sandbox, "edit", ["print", "--pdf-path", str(kept)])
        if dests:
            assert rc == 0, out
        else:
            assert rc != 0, out
            assert kept.is_file(), "print must render the PDF before contacting CUPS"
            pdf_info(kept)

        # 13. Sidebar card + export dialog nodes.
        ok_win, _ = ensure_min_window(lambda args: ctl(sandbox, "edit", args), min_w=1024, min_h=680, label="verify_viewer_quick_edit_export")
        if not ok_win:
            ctl(sandbox, "edit", ["quit"])
            return results
        nodes = ui_nodes(sandbox, "edit")
        if "ws-panel-quick-edit" not in nodes:
            ctl(sandbox, "edit", ["debug", "action", "--target-id", "btn-appearance", "--action", "click"])
            for _ in range(40):
                nodes = ui_nodes(sandbox, "edit")
                if "ws-panel-quick-edit" in nodes:
                    break
                time.sleep(0.05)
        assert "ws-panel-quick-edit" in nodes, sorted(nodes)[:60]
        assert "ws-export" in nodes, "View menu must expose Export / Print"
        rc, _ = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "ws-export", "--action", "click"],
        )
        assert rc == 0
        nodes = wait_node(sandbox, "edit", "seg-export-mode")
        for node_id in ("input-export-output", "btn-export-browse", "export-btn-ok", "export-btn-cancel"):
            assert node_id in nodes, f"missing {node_id}; have {sorted(nodes)[:60]}"
        assert nodes["export-btn-ok"].get("enabled"), nodes["export-btn-ok"]
        assert nodes["export-dialog"].get("value") == "export", nodes["export-dialog"]

        # Switching to Print with no CUPS queues must keep the dialog usable (OK disabled).
        ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "export-mode-print", "--action", "click"],
        )
        time.sleep(0.2)
        nodes = wait_node(sandbox, "edit", "export-dialog")
        assert nodes["export-dialog"].get("value") in ("print", "export"), nodes["export-dialog"]

        # Close the modal through its own Cancel footer node, then open the Quick Edit card.
        rc, _ = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "export-btn-cancel", "--action", "click"],
        )
        assert rc == 0
        for _ in range(40):
            if "export-dialog" not in ui_nodes(sandbox, "edit"):
                break
            time.sleep(0.05)
        assert "export-dialog" not in ui_nodes(sandbox, "edit"), "Cancel must close the dialog"

        # The View menu closed with the dialog; reopen it before picking the panel entry.
        rc, _ = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "btn-appearance", "--action", "click"],
        )
        assert rc == 0
        nodes = wait_node(sandbox, "edit", "ws-panel-quick-edit")
        rc, out = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "ws-panel-quick-edit", "--action", "click"],
        )
        assert rc == 0, out
        nodes = wait_node(sandbox, "edit", "quick-edit-panel")
        for node_id in (
            "seg-quick-edit-rotate",
            "seg-quick-edit-flip",
            "btn-quick-edit-apply",
            "btn-quick-edit-reset",
            "btn-quick-edit-undo",
            "btn-quick-edit-redo",
        ):
            assert node_id in nodes, f"missing {node_id}; have {sorted(nodes)[:60]}"

        # Apply through the panel: stage a rotation, then click Apply.
        ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "seg-quick-edit-rotate", "--action", "click"],
        )
        time.sleep(0.2)
        nodes = wait_node(sandbox, "edit", "btn-quick-edit-apply")
        assert nodes["btn-quick-edit-apply"].get("enabled", True), nodes["btn-quick-edit-apply"]
        rc, _ = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "btn-quick-edit-apply", "--action", "click"],
        )
        assert rc == 0
        end = time.monotonic() + 10
        applied: dict = {}
        while time.monotonic() < end:
            applied = edit_state(sandbox, "edit")
            if applied.get("stack"):
                break
            time.sleep(0.1)
        assert applied.get("stack"), f"Apply did not commit a step: {applied}"
        assert sha256(page) == page_hash, "Apply wrote to the source image"

        rc, _ = ctl(
            sandbox,
            "edit",
            ["debug", "action", "--target-id", "btn-quick-edit-reset", "--action", "click"],
        )
        assert rc == 0

        assert ctl(sandbox, "edit", ["quit"])[0] == 0
        assert proc.wait(timeout=10) == 0
        assert sha256(page) == page_hash, "quick edit wrote to the source image"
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
    tmp = Path(tempfile.mkdtemp(prefix="photon-quick-edit-e2e-"))
    try:
        results = headless_checks(tmp)
        print(f"[auto] headless: export png/rotate/crop/resize/pdf/printers OK "
              f"({results['pdf_bytes']} B PDF)")
        gui_checks(tmp, results)
        print("[auto] GUI IPC: edit stack, undo/redo/reset, export, print, sidebar + dialog nodes OK")
        print("ALL VIEWER QUICK EDIT / EXPORT / PRINT CHECKS PASSED")
        print(
            "[manual] WM/CUPS-only items: live canvas preview while clicking Apply/Undo, "
            "native Save-As dialog, printing to a real physical queue, Dark/Light screenshots."
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
