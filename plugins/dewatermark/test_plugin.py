#!/usr/bin/env python3
"""Unit tests for the Photon Dewatermark (`photon.dewatermark`) plugin."""

from __future__ import annotations

import io
import json
import os
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
from PIL import Image, ImageDraw

PLUGIN_DIR = Path(__file__).resolve().parent
SHARED_DIR = PLUGIN_DIR.parent / "_shared"
for p in (PLUGIN_DIR, SHARED_DIR):
    if str(p) not in sys.path:
        sys.path.insert(0, str(p))

import dewatermark_worker  # noqa: E402
import photon_ai  # noqa: E402


def _make_gemini_watermarked_image(path: Path, size=(256, 256), bg_rgb=(40, 80, 120)) -> np.ndarray:
    """Create a synthetic image with a real Gemini 48x48 alpha-blended watermark."""
    w, h = size
    # Subtle textured background so detector doesn't classify as uniform plain solid.
    yy, xx = np.mgrid[0:h, 0:w]
    base = np.zeros((h, w, 3), dtype=np.float32)
    base[:, :, 0] = np.clip(bg_rgb[0] + (xx % 16) * 0.5, 0, 255)
    base[:, :, 1] = np.clip(bg_rgb[1] + (yy % 16) * 0.5, 0, 255)
    base[:, :, 2] = np.clip(bg_rgb[2] + ((xx + yy) % 16) * 0.4, 0, 255)
    clean_rgb = base.astype(np.uint8)

    engine = dewatermark_worker.GeminiReverseAlphaEngine()
    alpha = engine.get_alpha_map("small", 48, 48)
    wm_w, wm_h, margin = dewatermark_worker.GEMINI_SMALL
    x = w - wm_w - margin
    y = h - wm_h - margin

    watermarked = clean_rgb.copy().astype(np.float32)
    roi = watermarked[y : y + wm_h, x : x + wm_w]
    a3 = alpha[..., None]
    watermarked[y : y + wm_h, x : x + wm_w] = a3 * 255.0 + (1.0 - a3) * roi
    wm_u8 = np.clip(watermarked, 0, 255).astype(np.uint8)
    Image.fromarray(wm_u8, mode="RGB").save(path, format="PNG")
    return clean_rgb


def _make_normal_watermarked_image(path: Path, bg_rgb=(60, 70, 80), corner="bottom_left") -> None:
    img = Image.new("RGB", (128, 128), bg_rgb)
    draw = ImageDraw.Draw(img)
    cx, cy = (14, 114) if corner == "bottom_left" else (114, 114)
    draw.line([(cx - 5, cy), (cx + 5, cy)], fill=(250, 250, 250), width=2)
    draw.line([(cx, cy - 5), (cx, cy + 5)], fill=(250, 250, 250), width=2)
    img.save(path, format="PNG")


class DewatermarkPluginTests(unittest.TestCase):
    def test_manifest_schema_and_contributions(self) -> None:
        manifest = json.loads((PLUGIN_DIR / "plugin.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["id"], "photon.dewatermark")
        self.assertEqual(manifest["name"], "Dewatermark")
        self.assertEqual(manifest["apps"], ["viewer", "manager", "editor"])
        self.assertEqual(manifest["entrypoint"], "./run-plugin")
        self.assertTrue(manifest["runtime"]["keep_warm"])

        self.assertEqual(manifest["app_profiles"]["viewer"]["default_params"]["output_mode"], "overwrite")
        self.assertEqual(manifest["app_profiles"]["manager"]["default_params"]["output_mode"], "save_alongside")
        self.assertEqual(manifest["app_profiles"]["editor"]["default_params"]["output_mode"], "import_layer")

        model_ids = [m["id"] for m in manifest["models"]]
        self.assertEqual(model_ids, ["gemini_alpha", "lama_fp16"])

        params_by_key = {p["key"]: p for p in manifest["params"]}
        self.assertEqual(params_by_key["watermark_mode"]["options"], ["gemini", "normal"])
        self.assertEqual(params_by_key["watermark_mode"]["default"], "gemini")
        self.assertEqual(params_by_key["gemini_size"]["options"], ["auto", "small", "large"])
        self.assertEqual(params_by_key["force_remove"]["type"], "bool")
        self.assertEqual(params_by_key["output_mode"]["default"], "overwrite")

    def test_gemini_reverse_alpha_exact_recovery_and_viewer_backup_overwrite(self) -> None:
        worker = dewatermark_worker.DewatermarkWorker()
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            img_path = tmp_dir / "gemini_test.png"
            clean_rgb = _make_gemini_watermarked_image(img_path)
            orig_bytes = img_path.read_bytes()

            req = {
                "type": "invoke_action",
                "schema_version": 1,
                "job_id": "dw-gem-overwrite",
                "hook": "viewer.image_action",
                "app": "viewer",
                "action_id": "dewatermark_run",
                "params": {
                    "watermark_mode": "gemini",
                    "gemini_size": "auto",
                    "force_remove": True,
                    "output_mode": "overwrite",
                },
                "context": {"file_paths": [str(img_path)]},
            }
            stdout_buf = io.StringIO()
            rc = photon_ai.ndjson_loop(
                worker,
                stdin=[json.dumps(req) + "\n"],
                stdout=stdout_buf,
                cancel_tracker=worker.cancel_tracker,
            )
            self.assertEqual(rc, 0)
            events = [json.loads(line) for line in stdout_buf.getvalue().splitlines() if line.strip()]
            res = events[-1]["result"]
            self.assertTrue(res["reload_active_file"])

            bak_path = Path(f"{img_path}.bak")
            self.assertTrue(bak_path.is_file())
            self.assertEqual(bak_path.read_bytes(), orig_bytes)

            with Image.open(img_path) as restored:
                restored_arr = np.asarray(restored.convert("RGB"), dtype=np.int16)
            max_err = int(np.max(np.abs(restored_arr - clean_rgb.astype(np.int16))))
            # Reverse alpha blending recovers original pixels within tiny uint8 rounding error.
            self.assertLessEqual(max_err, 3)

    def test_warmup_normal_manager_editor_and_unload(self) -> None:
        worker = dewatermark_worker.DewatermarkWorker()
        created_temps: list[Path] = []

        try:
            with tempfile.TemporaryDirectory() as tmp:
                tmp_dir = Path(tmp)
                img_gemini = tmp_dir / "gemini_sample.png"
                img_normal = tmp_dir / "normal_sample.png"
                img_editor = tmp_dir / "editor_snap.png"
                shared_models = tmp_dir / "shared_models"
                shared_models.mkdir()
                (shared_models / "lama_fp16.onnx").write_bytes(b"fake-onnx")

                _make_gemini_watermarked_image(img_gemini)
                _make_normal_watermarked_image(img_normal, bg_rgb=(60, 70, 80), corner="bottom_left")
                _make_gemini_watermarked_image(img_editor)

                (tmp_dir / "gemini_sample_clean.png").write_bytes(b"existing")

                onnx_sessions_created = []

                class FakeInput:
                    def __init__(self, name: str, shape):
                        self.name = name
                        self.shape = shape

                class FakeInferenceSession:
                    def __init__(self, model_path: str, providers=None) -> None:
                        self.model_path = model_path
                        self.providers = providers
                        self.closed = False
                        onnx_sessions_created.append(self)

                    def get_inputs(self):
                        return [
                            FakeInput("image", [1, 3, 64, 64]),
                            FakeInput("mask", [1, 1, 64, 64]),
                        ]

                    def run(self, _output_names, feed):
                        h, w = feed["image"].shape[2], feed["image"].shape[3]
                        out = np.zeros((1, 3, h, w), dtype=np.float32)
                        out[0, 0, :, :] = 60.0 / 255.0
                        out[0, 1, :, :] = 70.0 / 255.0
                        out[0, 2, :, :] = 80.0 / 255.0
                        return [out]

                    def close(self) -> None:
                        self.closed = True

                fake_ort = types.SimpleNamespace(
                    get_available_providers=lambda: ["CPUExecutionProvider"],
                    InferenceSession=FakeInferenceSession,
                )

                requests = [
                    {
                        "type": "warmup",
                        "schema_version": 1,
                        "job_id": "dw-warm",
                        "params": {"watermark_mode": "gemini", "device": "cpu"},
                    },
                    {
                        "type": "invoke_action",
                        "schema_version": 1,
                        "job_id": "dw-normal",
                        "hook": "viewer.image_action",
                        "app": "viewer",
                        "action_id": "dewatermark_run",
                        "params": {
                            "watermark_mode": "normal",
                            "region_preset": "bottom_left",
                            "strength": 1.0,
                            "device": "cpu",
                            "output_mode": "save_alongside",
                        },
                        "context": {
                            "file_paths": [str(img_normal)],
                            "geometry": {
                                "source": {"x": 0.0, "y": 0.75, "width": 0.25, "height": 0.25},
                                "display": {"x": 0.0, "y": 0.0, "width": 32.0, "height": 32.0},
                                "layout": "single",
                                "page_rects": [],
                            },
                        },
                    },
                    {
                        "type": "invoke_action",
                        "schema_version": 1,
                        "job_id": "dw-manager",
                        "hook": "manager.entry_action.v1",
                        "app": "manager",
                        "action_id": "dewatermark_run",
                        "params": {
                            "watermark_mode": "gemini",
                            "force_remove": True,
                            "output_mode": "save_alongside",
                        },
                        "context": {"file_paths": [str(img_gemini)]},
                    },
                    {
                        "type": "invoke_action",
                        "schema_version": 1,
                        "job_id": "dw-editor",
                        "hook": "editor.document_action.v1",
                        "app": "editor",
                        "action_id": "dewatermark_run",
                        "params": {
                            "watermark_mode": "gemini",
                            "force_remove": True,
                        },
                        "context": {
                            "snapshot": {"path": str(img_editor), "format": "png", "width": 256, "height": 256}
                        },
                    },
                    {
                        "type": "unload",
                        "schema_version": 1,
                        "job_id": "dw-unload",
                        "model_ids": [],
                    },
                ]

                stdin_lines = [json.dumps(r) + "\n" for r in requests]
                stdout_buf = io.StringIO()
                with (
                    mock.patch.dict(os.environ, {"PHOTON_SHARED_MODELS_DIR": str(shared_models)}),
                    mock.patch.dict(sys.modules, {"onnxruntime": fake_ort}),
                ):
                    rc = photon_ai.ndjson_loop(
                        worker,
                        stdin=stdin_lines,
                        stdout=stdout_buf,
                        cancel_tracker=worker.cancel_tracker,
                    )
                self.assertEqual(rc, 0)

                events = [json.loads(line) for line in stdout_buf.getvalue().splitlines() if line.strip()]
                by_job = {}
                for ev in events:
                    by_job.setdefault(ev["job_id"], []).append(ev)

                self.assertEqual(by_job["dw-warm"][-1]["type"], "action_result")

                # Normal mode used mocked LaMa ONNX session and saved alongside.
                self.assertEqual(len(onnx_sessions_created), 1)
                normal_res = by_job["dw-normal"][-1]["result"]
                norm_out = Path(normal_res["open_paths"][0])
                with Image.open(norm_out) as nim:
                    r, g, b = nim.convert("RGB").getpixel((14, 114))
                    self.assertEqual((r, g, b), (60, 70, 80))

                # Manager batch produced non-overwriting _clean_1.png output.
                mgr_res = by_job["dw-manager"][-1]["result"]
                self.assertEqual(len(mgr_res["open_paths"]), 1)
                self.assertEqual(Path(mgr_res["open_paths"][0]).name, "gemini_sample_clean_1.png")

                # Editor produced RGBA layer import path.
                editor_res = by_job["dw-editor"][-1]["result"]
                layer_path = Path(editor_res["import_layer_paths"][0])
                created_temps.append(layer_path)
                self.assertTrue(layer_path.is_file())
                with Image.open(layer_path) as lim:
                    self.assertEqual(lim.mode, "RGBA")

                # Unload evicted active model session.
                self.assertEqual(worker.cache.active_model_ids(), [])
                self.assertTrue(onnx_sessions_created[0].closed)
        finally:
            for tp in created_temps:
                tp.unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
