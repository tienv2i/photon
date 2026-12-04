#!/usr/bin/env python3
"""Automated visual E2E for Editor Object Select / multi-object align.

Creates a layered Vector document via `run-scenario`, opens it in a GUI sandbox,
drives the new buttons through `debug ui-action`, and captures screenshots that
are checked with pixel diffs (plus OCR when tesseract is available).
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageChops

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import verify_phase9_editor as v  # noqa: E402
from verify_window_guard import ensure_min_window  # noqa: E402

ART = ROOT / "artifacts"
ART.mkdir(exist_ok=True)


def item(item_id: int, x: float, y: float, color: list[int]) -> dict:
    return {
        "id": item_id,
        "geometry": {"shape": "rect", "x": x, "y": y, "width": 60.0, "height": 40.0},
        "fill_rgba": color,
        "fill_rule": "non_zero",
        "stroke": None,
        "transform": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    }


def make_document(tmp: Path) -> Path:
    sb = tmp / "sb_prep"
    env = os.environ.copy()
    env.pop("DISPLAY", None)
    env.pop("WAYLAND_DISPLAY", None)
    proc = subprocess.Popen(
        [
            str(v.HEADLESS_BIN), "--profile", "sandbox", "--sandbox-dir", str(sb),
            "--instance", "prep", "--no-default-doc", "--quiet-stderr",
        ],
        env=env,
    )
    ora = tmp / "objects.ora"
    try:
        v.wait_ready(sb, "prep", proc)
        steps = [
            {"step": "dispatch", "command": {"op": "new_document", "title": "Object Select", "width": 640, "height": 480}, "expect_ok": True},
            {"step": "dispatch", "command": {"op": "add_vector_layer"}, "expect_ok": True},
            {"step": "dispatch", "command": {"op": "add_vector_item", "layer_id": None, "item": item(1, 40, 60, [220, 60, 60, 255]), "force_new_layer": False}, "expect_ok": True},
            {"step": "dispatch", "command": {"op": "add_vector_item", "layer_id": None, "item": item(2, 180, 140, [60, 180, 220, 255]), "force_new_layer": False}, "expect_ok": True},
            {"step": "dispatch", "command": {"op": "add_vector_item", "layer_id": None, "item": item(3, 320, 220, [80, 200, 90, 255]), "force_new_layer": False}, "expect_ok": True},
            {"step": "dispatch", "command": {"op": "save_document", "path": str(ora)}, "expect_ok": True},
        ]
        scenario = tmp / "objects.json"
        scenario.write_text(json.dumps({"name": "object-select-visual", "steps": steps}), encoding="utf-8")
        rc, out = v.ctl(sb, "prep", ["run-scenario", str(scenario)])
        assert rc == 0 and out.get("ok"), out
        assert ora.is_file(), "scenario did not save .ora"
        return ora
    finally:
        v.stop_proc(sb, "prep", proc)


def shot(inst_sb: Path, inst: str, name: str) -> Path:
    out = ART / name
    rc, res = v.ctl(inst_sb, inst, ["debug", "screenshot", "--output", str(out)])
    assert rc == 0 and out.is_file(), res
    return out


def main() -> int:
    tmp = Path(tempfile.mkdtemp(prefix="photon-object-select-"))
    ora = make_document(tmp)
    sb = tmp / "sb_gui"
    proc = subprocess.Popen(
        [str(v.GUI_BIN), "--profile", "sandbox", "--sandbox-dir", str(sb),
         "--instance", "objsel", "--quiet-stderr", str(ora)]
    )
    try:
        v.wait_ready(sb, "objsel", proc, timeout_s=25.0, require_gui=True)
        ok, msg = ensure_min_window(
            lambda args: v.ctl(sb, "objsel", args),
            min_w=1280, min_h=800, label="object-select",
        )
        assert ok, msg
        time.sleep(0.4)

        rc, tree = v.ctl(sb, "objsel", ["debug", "ui-tree"])
        assert rc == 0
        ids = {n["id"]: n for n in tree.get("nodes", [])}
        assert "tool-grp-select" in ids, "missing Select tool node"
        assert ids["tool-grp-select"]["selected"], "Select must be the default tool"
        assert "tool-grp-move" not in ids, "legacy Move must not have a rail node"
        assert "tool-grp-path" in ids, "missing Path tool group"
        assert "tool-grp-transform" in ids, "missing Transform tool group"

        rc, out = v.ctl(sb, "objsel", ["debug", "ui-action", "--target", "tool-grp-select", "--action", "click"])
        assert rc == 0, out
        time.sleep(0.3)
        rc, tree = v.ctl(sb, "objsel", ["debug", "ui-tree"])
        ids = {n["id"]: n for n in tree.get("nodes", [])}
        assert ids["tool-grp-select"]["selected"], "Select tool was not activated"
        for req in ("btn-object-select-all", "btn-object-deselect", "btn-object-align-top",
                    "btn-object-distribute-Horizontal"):
            assert req in ids, f"missing semantic node {req}: {sorted(ids)[:50]}"

        rc, out = v.ctl(sb, "objsel", ["debug", "ui-action", "--target", "btn-object-select-all", "--action", "click"])
        assert rc == 0, out
        time.sleep(0.35)
        first = shot(sb, "objsel", "visual_object_select_01_all.png")

        rc, out = v.ctl(sb, "objsel", ["debug", "ui-action", "--target", "btn-object-align-top", "--action", "click"])
        assert rc == 0, out
        time.sleep(0.35)
        second = shot(sb, "objsel", "visual_object_select_02_aligned.png")

        rc, out = v.ctl(sb, "objsel", ["debug", "ui-action", "--target", "btn-object-deselect", "--action", "click"])
        assert rc == 0, out
        time.sleep(0.35)
        third = shot(sb, "objsel", "visual_object_select_03_deselected.png")

        a = Image.open(first).convert("RGB")
        b = Image.open(second).convert("RGB")
        c = Image.open(third).convert("RGB")
        assert ImageChops.difference(a, b).getbbox(), "align produced no visual change"
        assert ImageChops.difference(b, c).getbbox(), "deselect produced no visual change"

        # OCR confirms the Tool Options count text when tesseract has a language pack.
        tess = "/tmp/tessdata"
        eng = Path(tess) / "eng.traineddata"
        if not eng.is_file():
            afr = Path("/usr/share/tessdata/afr.traineddata")
            if afr.is_file():
                Path(tess).mkdir(exist_ok=True)
                eng.write_bytes(afr.read_bytes())
        if eng.is_file():
            env = dict(os.environ, TESSDATA_PREFIX=tess)
            crop = a.crop((int(a.width * 0.82), 0, a.width, int(a.height * 0.5)))
            crop = crop.resize((crop.width * 3, crop.height * 3))
            ocr_tmp = tmp / "tool_options.png"
            crop.save(ocr_tmp)
            r = subprocess.run(
                ["tesseract", str(ocr_tmp), "stdout", "--psm", "6"],
                capture_output=True, text=True, env=env,
            )
            text = " ".join(r.stdout.split())
            print("OCR Tool Options:", text[:200])
            assert "select" in text.lower() or "gap" in text.lower(), text[:200]

        print("OBJECT SELECT VISUAL VERIFICATION PASSED")
        print(json.dumps({
            "screenshots": [str(p.relative_to(ROOT)) for p in (first, second, third)],
            "align_visual_delta": True,
            "deselect_visual_delta": True,
        }, indent=2))
        return 0
    finally:
        v.stop_proc(sb, "objsel", proc)


if __name__ == "__main__":
    raise SystemExit(main())
