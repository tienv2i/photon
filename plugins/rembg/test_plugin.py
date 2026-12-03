#!/usr/bin/env python3
"""Unit tests for the Photon Remove Background (`photon.rembg`) plugin."""

from __future__ import annotations

import io
import json
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image

PLUGIN_DIR = Path(__file__).resolve().parent
SHARED_DIR = PLUGIN_DIR.parent / "_shared"
for p in (PLUGIN_DIR, SHARED_DIR):
    if str(p) not in sys.path:
        sys.path.insert(0, str(p))

import photon_ai  # noqa: E402
import rembg_worker  # noqa: E402


def _make_fake_rembg():
    created_sessions = []

    class FakeSession:
        def __init__(self, model_name: str, providers: list[str]) -> None:
            self.model_name = model_name
            self.providers = providers
            self.closed = False

        def close(self) -> None:
            self.closed = True

    def new_session(model_name: str, providers=None):
        sess = FakeSession(model_name, list(providers or []))
        created_sessions.append(sess)
        return sess

    def remove(image, session=None, alpha_matting=False):
        rgba = image.convert("RGBA")
        # Zero out top-left corner alpha to simulate removed background.
        px = rgba.load()
        px[0, 0] = (0, 0, 0, 0)
        return rgba

    mod = types.SimpleNamespace(
        new_session=new_session,
        remove=remove,
        created_sessions=created_sessions,
    )
    return mod


class RembgPluginTests(unittest.TestCase):
    def test_manifest_schema_and_app_profiles(self) -> None:
        manifest = json.loads((PLUGIN_DIR / "plugin.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["id"], "photon.rembg")
        self.assertEqual(manifest["name"], "Remove Background")
        self.assertEqual(manifest["apps"], ["viewer", "manager", "editor"])
        self.assertEqual(manifest["entrypoint"], "./run-plugin")
        self.assertTrue(manifest["runtime"]["keep_warm"])

        self.assertEqual(manifest["app_profiles"]["viewer"]["default_params"]["output_mode"], "overwrite")
        self.assertEqual(manifest["app_profiles"]["manager"]["default_params"]["output_mode"], "save_alongside")
        self.assertEqual(manifest["app_profiles"]["editor"]["default_params"]["output_mode"], "import_layer")

        params_by_key = {p["key"]: p for p in manifest["params"]}
        self.assertEqual(
            params_by_key["background_fill"]["options"],
            ["transparent", "white", "black", "custom"],
        )
        self.assertEqual(params_by_key["fill_color"]["type"], "color")
        self.assertEqual(
            params_by_key["fill_color"]["visible_when"],
            {"key": "background_fill", "equals": "custom"},
        )

    def test_viewer_overwrite_backup_and_background_fill(self) -> None:
        fake_rembg = _make_fake_rembg()
        worker = rembg_worker.RembgWorker()
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            png_path = tmp_dir / "subject.png"
            jpg_path = tmp_dir / "portrait.jpg"
            Image.new("RGB", (16, 16), (120, 180, 220)).save(png_path, format="PNG")
            Image.new("RGB", (16, 16), (120, 180, 220)).save(jpg_path, format="JPEG")
            orig_png_bytes = png_path.read_bytes()
            orig_jpg_bytes = jpg_path.read_bytes()

            requests = [
                {
                    "type": "invoke_action",
                    "schema_version": 1,
                    "job_id": "j-png-custom",
                    "hook": "viewer.image_action",
                    "app": "viewer",
                    "action_id": "rembg_run",
                    "params": {
                        "model": "u2net",
                        "device": "cpu",
                        "background_fill": "custom",
                        "fill_color": "#10AA55",
                        "output_mode": "overwrite",
                    },
                    "context": {"file_paths": [str(png_path)]},
                },
                {
                    "type": "invoke_action",
                    "schema_version": 1,
                    "job_id": "j-jpg-white",
                    "hook": "viewer.image_action",
                    "app": "viewer",
                    "action_id": "rembg_run",
                    "params": {
                        "model": "u2net",
                        "device": "cpu",
                        "background_fill": "white",
                        "output_mode": "overwrite",
                    },
                    "context": {"file_paths": [str(jpg_path)]},
                },
            ]

            stdout_buf = io.StringIO()
            with mock.patch.dict(sys.modules, {"rembg": fake_rembg}):
                rc = photon_ai.ndjson_loop(
                    worker,
                    stdin=[json.dumps(r) + "\n" for r in requests],
                    stdout=stdout_buf,
                    cancel_tracker=worker.cancel_tracker,
                )
            self.assertEqual(rc, 0)
            events = [json.loads(line) for line in stdout_buf.getvalue().splitlines() if line.strip()]
            by_job = {}
            for ev in events:
                by_job.setdefault(ev["job_id"], []).append(ev)

            # PNG custom fill overwrote in-place + created .bak + requested reload.
            res_png = by_job["j-png-custom"][-1]["result"]
            self.assertTrue(res_png["reload_active_file"])
            self.assertEqual(Path(f"{png_path}.bak").read_bytes(), orig_png_bytes)
            with Image.open(png_path) as im:
                self.assertEqual(im.convert("RGB").getpixel((0, 0)), (0x10, 0xAA, 0x55))

            # JPG white fill overwrote in-place + created .bak + requested reload.
            res_jpg = by_job["j-jpg-white"][-1]["result"]
            self.assertTrue(res_jpg["reload_active_file"])
            self.assertEqual(Path(f"{jpg_path}.bak").read_bytes(), orig_jpg_bytes)
            with Image.open(jpg_path) as jim:
                r, g, b = jim.convert("RGB").getpixel((0, 0))
                self.assertGreater(r, 245)
                self.assertGreater(g, 245)
                self.assertGreater(b, 245)

    def test_warmup_manager_editor_and_unload(self) -> None:
        fake_rembg = _make_fake_rembg()
        worker = rembg_worker.RembgWorker()
        created_temps: list[Path] = []

        try:
            with tempfile.TemporaryDirectory() as tmp:
                tmp_dir = Path(tmp)
                src1 = tmp_dir / "photo1.png"
                src2 = tmp_dir / "photo2.png"
                snap = tmp_dir / "editor_snap.png"
                for p in (src1, src2, snap):
                    Image.new("RGB", (16, 16), (120, 180, 220)).save(p, format="PNG")

                existing_nobg = tmp_dir / "photo1_nobg.png"
                Image.new("RGBA", (4, 4), (0, 0, 0, 0)).save(existing_nobg, format="PNG")

                requests = [
                    {
                        "type": "warmup",
                        "schema_version": 1,
                        "job_id": "j-warm",
                        "params": {"model": "u2net", "device": "cpu"},
                    },
                    {
                        "type": "invoke_action",
                        "schema_version": 1,
                        "job_id": "j-manager",
                        "hook": "manager.entry_action.v1",
                        "app": "manager",
                        "action_id": "rembg_run",
                        "params": {"model": "u2net", "device": "cpu", "output_mode": "save_alongside"},
                        "context": {"file_paths": [str(src1), str(src2)]},
                    },
                    {
                        "type": "invoke_action",
                        "schema_version": 1,
                        "job_id": "j-editor",
                        "hook": "editor.document_action.v1",
                        "app": "editor",
                        "action_id": "rembg_run",
                        "params": {"model": "isnet-general-use", "device": "cpu", "alpha_matting": True},
                        "context": {"snapshot": {"path": str(snap), "format": "png", "width": 16, "height": 16}},
                    },
                    {
                        "type": "unload",
                        "schema_version": 1,
                        "job_id": "j-unload",
                        "model_ids": ["isnet-general-use"],
                    },
                ]

                stdout_buf = io.StringIO()
                with mock.patch.dict(sys.modules, {"rembg": fake_rembg}):
                    rc = photon_ai.ndjson_loop(
                        worker,
                        stdin=[json.dumps(r) + "\n" for r in requests],
                        stdout=stdout_buf,
                        cancel_tracker=worker.cancel_tracker,
                    )
                self.assertEqual(rc, 0)

                events = [json.loads(line) for line in stdout_buf.getvalue().splitlines() if line.strip()]
                by_job = {}
                for ev in events:
                    by_job.setdefault(ev["job_id"], []).append(ev)

                self.assertEqual(len(fake_rembg.created_sessions), 2)
                self.assertTrue(fake_rembg.created_sessions[0].closed)

                mgr_res = by_job["j-manager"][-1]["result"]
                self.assertEqual(Path(mgr_res["open_paths"][0]).name, "photo1_nobg_1.png")
                self.assertEqual(Path(mgr_res["open_paths"][1]).name, "photo2_nobg.png")

                editor_res = by_job["j-editor"][-1]["result"]
                layer_path = Path(editor_res["import_layer_paths"][0])
                created_temps.append(layer_path)
                with Image.open(layer_path) as lim:
                    self.assertEqual(lim.mode, "RGBA")

                self.assertEqual(worker.cache.active_model_ids(), [])
                self.assertTrue(fake_rembg.created_sessions[1].closed)
        finally:
            for tp in created_temps:
                tp.unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
