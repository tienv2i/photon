#!/usr/bin/env python3
"""Unit tests for the standalone Photon OCR & Translate Viewer plugin."""

from __future__ import annotations

import json
import struct
import tempfile
import time
import unittest
import zlib
from pathlib import Path
from typing import Any, Dict, List

import ocr_translate


PLUGIN_DIR = Path(__file__).resolve().parent


def make_minimal_png(path: Path, width: int, height: int) -> None:
    """Write a minimal valid 1-channel RGBA PNG of `width x height`."""
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    raw_rows = b"".join(b"\x00" + (b"\xff\xff\xff\xff" * width) for _ in range(height))
    idat = zlib.compress(raw_rows)
    png_bytes = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", idat)
        + chunk(b"IEND", b"")
    )
    path.write_bytes(png_bytes)


class FakeOcrBackend(ocr_translate.OcrBackend):
    def __init__(self, detections: List[ocr_translate.OcrDetection], delay_s: float = 0.0) -> None:
        super().__init__()
        self._detections = detections
        self._delay_s = delay_s
        self.calls: List[tuple[Path, str, str]] = []

    def run_ocr(
        self,
        image_path: Path,
        source_language: str,
        preferred_engine: str,
    ) -> tuple[str, List[ocr_translate.OcrDetection]]:
        self.calls.append((image_path, source_language, preferred_engine))
        if self._delay_s > 0:
            time.sleep(self._delay_s)
        return ("mock-ocr", list(self._detections))


class FakeTranslateBackend(ocr_translate.TranslateBackend):
    def __init__(self) -> None:
        self.calls: List[tuple[List[str], str, str]] = []

    def translate_texts(
        self,
        texts: List[str],
        source_lang: str,
        target_lang: str,
        **_: Any,
    ) -> List[str]:
        self.calls.append((list(texts), source_lang, target_lang))
        return [f"[{source_lang}->{target_lang}] {t}" for t in texts]


class OcrTranslatePluginTests(unittest.TestCase):
    def test_manifest_is_viewer_exclusive_and_declarative(self) -> None:
        manifest = json.loads((PLUGIN_DIR / "plugin.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["id"], "photon.ocr-translate")
        self.assertEqual(manifest["apps"], ["viewer"])
        self.assertIn("viewer.image_region_action.v1", manifest["hooks"])
        self.assertIn("viewer.image_action", manifest["hooks"])
        sidebar_panels = manifest["contributions"]["sidebar_panels"]
        self.assertEqual(len(sidebar_panels), 1)
        self.assertEqual(sidebar_panels[0]["id"], "ocr_translate")
        self.assertEqual(sidebar_panels[0]["tool_mode"], "region_select")
        self.assertEqual(sidebar_panels[0]["region_action_id"], "run_ocr_translate")

    def test_map_pixel_box_to_source_rect(self) -> None:
        det = ocr_translate.OcrDetection(x=20.0, y=10.0, width=40.0, height=20.0, text="Hello")
        # Crop covers [0.25, 0.50] with size [0.50, 0.25] inside page; crop is 100x40 px.
        mapped = ocr_translate.map_pixel_box_to_source_rect(
            det,
            image_w=100,
            image_h=40,
            geometry_source={"x": 0.25, "y": 0.50, "width": 0.50, "height": 0.25},
        )
        self.assertAlmostEqual(mapped["x"], 0.35, places=5)
        self.assertAlmostEqual(mapped["y"], 0.5625, places=5)
        self.assertAlmostEqual(mapped["width"], 0.20, places=5)
        self.assertAlmostEqual(mapped["height"], 0.125, places=5)

    def test_detect_script_language(self) -> None:
        self.assertEqual(ocr_translate.detect_script_language("Xin chào Việt Nam"), "vi")
        self.assertEqual(ocr_translate.detect_script_language("こんにちは世界"), "ja")
        self.assertEqual(ocr_translate.detect_script_language("안녕하세요"), "ko")
        self.assertEqual(ocr_translate.detect_script_language("你好世界"), "zh")
        self.assertEqual(ocr_translate.detect_script_language("Hello World"), "en")

    def test_invoke_action_translate_and_ocr_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            img_path = Path(tmp) / "crop.png"
            make_minimal_png(img_path, 100, 50)

            events: List[Dict[str, Any]] = []
            ocr_backend = FakeOcrBackend(
                [ocr_translate.OcrDetection(x=10.0, y=5.0, width=50.0, height=20.0, text="Hello Photon", confidence=0.95)]
            )
            translate_backend = FakeTranslateBackend()
            worker = ocr_translate.OcrTranslateWorker(
                emit_fn=events.append,
                ocr_backend=ocr_backend,
                translate_backend=translate_backend,
            )

            worker.handle_request(
                {
                    "type": "invoke_action",
                    "schema_version": 1,
                    "job_id": "job-1",
                    "hook": "viewer.image_region_action.v1",
                    "app": "viewer",
                    "action_id": "run_ocr_translate",
                    "panel_id": "ocr_translate",
                    "params": {
                        "mode": "translate",
                        "source_language": "auto",
                        "target_language": "vi",
                        "ocr_model": "",
                    },
                    "context": {
                        "file_paths": [],
                        "selection_count": 1,
                        "snapshot": {"path": str(img_path), "format": "png", "width": 100, "height": 50},
                        "geometry": {
                            "source": {"x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4},
                            "display": {"x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4},
                            "layout": "single",
                        },
                    },
                },
                async_exec=False,
            )

            action_results = [ev for ev in events if ev.get("type") == "action_result"]
            self.assertEqual(len(action_results), 1)
            res = action_results[0]["result"]
            self.assertEqual(res["notice"]["tone"], "success")
            reg = res["region_result"]
            self.assertEqual(reg["operation"], "ocr_translate")
            self.assertEqual(reg["source_language"], "en")
            self.assertEqual(reg["target_language"], "vi")
            self.assertEqual(len(reg["ocr_blocks"]), 1)
            self.assertAlmostEqual(reg["ocr_blocks"][0]["rect"]["x"], 0.15, places=5)
            self.assertEqual(reg["translations"][0]["translated_text"], "[en->vi] Hello Photon")

            # Now test mode=ocr skips translation backend entirely
            events.clear()
            translate_backend.calls.clear()
            worker.handle_request(
                {
                    "type": "invoke_action",
                    "schema_version": 1,
                    "job_id": "job-2",
                    "hook": "viewer.image_action",
                    "app": "viewer",
                    "action_id": "scan_full_image",
                    "panel_id": "ocr_translate",
                    "params": {"mode": "ocr", "source_language": "en", "target_language": "vi"},
                    "context": {"file_paths": [str(img_path)], "selection_count": 0},
                },
                async_exec=False,
            )
            action_results = [ev for ev in events if ev.get("type") == "action_result"]
            self.assertEqual(len(action_results), 1)
            self.assertEqual(translate_backend.calls, [])
            self.assertEqual(action_results[0]["result"]["region_result"]["operation"], "ocr")
            self.assertEqual(action_results[0]["result"]["region_result"]["translations"], [])

    def test_cancel_emits_cancelled_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            img_path = Path(tmp) / "crop.png"
            make_minimal_png(img_path, 40, 20)
            events: List[Dict[str, Any]] = []
            worker = ocr_translate.OcrTranslateWorker(
                emit_fn=events.append,
                ocr_backend=FakeOcrBackend(
                    [ocr_translate.OcrDetection(0, 0, 10, 10, "text")],
                    delay_s=0.1,
                ),
                translate_backend=FakeTranslateBackend(),
            )
            worker.handle_request(
                {
                    "type": "invoke_action",
                    "schema_version": 1,
                    "job_id": "job-cancel",
                    "hook": "viewer.image_action",
                    "app": "viewer",
                    "action_id": "scan_full_image",
                    "params": {"mode": "translate"},
                    "context": {"file_paths": [str(img_path)], "selection_count": 0},
                },
                async_exec=True,
            )
            worker.handle_request({"type": "cancel", "schema_version": 1, "job_id": "job-cancel"}, async_exec=True)
            worker.wait_all(timeout=5.0)
            errors = [ev for ev in events if ev.get("type") == "error"]
            self.assertEqual(len(errors), 1)
            self.assertEqual(errors[0]["code"], "cancelled")

    def test_missing_image_input_emits_structured_error(self) -> None:
        events: List[Dict[str, Any]] = []
        worker = ocr_translate.OcrTranslateWorker(emit_fn=events.append)
        worker.handle_request(
            {
                "type": "invoke_action",
                "schema_version": 1,
                "job_id": "job-missing",
                "hook": "viewer.image_action",
                "app": "viewer",
                "action_id": "scan_full_image",
                "params": {"mode": "ocr"},
                "context": {"file_paths": [], "selection_count": 0},
            },
            async_exec=False,
        )
        errors = [ev for ev in events if ev.get("type") == "error"]
        self.assertEqual(len(errors), 1)
        self.assertEqual(errors[0]["code"], "missing_image_input")

    def test_warmup_single_active_engine_and_unload(self) -> None:
        from unittest import mock

        events: List[Dict[str, Any]] = []
        worker = ocr_translate.OcrTranslateWorker(emit_fn=events.append)
        with mock.patch.object(
            worker.ocr_backend, "_ensure_rapidocr", side_effect=lambda: worker.ocr_backend._activate_engine("rapidocr", lambda: object())
        ), mock.patch.object(
            worker.ocr_backend, "_ensure_manga_ocr", side_effect=lambda: worker.ocr_backend._activate_engine("manga_ocr", lambda: object())
        ):
            worker.handle_request(
                {"type": "warmup", "schema_version": 1, "job_id": "w1", "params": {"ocr_model": "rapidocr"}},
                async_exec=False,
            )
            self.assertEqual(worker.ocr_backend._active_key, "rapidocr")
            self.assertIsNotNone(worker.ocr_backend._rapidocr_engine)

            worker.handle_request(
                {"type": "warmup", "schema_version": 1, "job_id": "w2", "params": {"ocr_model": "manga_ocr"}},
                async_exec=False,
            )
            self.assertEqual(worker.ocr_backend._active_key, "manga_ocr")
            self.assertIsNone(worker.ocr_backend._rapidocr_engine)
            self.assertIsNotNone(worker.ocr_backend._manga_ocr_engine)

            worker.handle_request(
                {"type": "unload", "schema_version": 1, "job_id": "u1", "model_ids": ["manga_ocr"]},
                async_exec=False,
            )
            self.assertIsNone(worker.ocr_backend._active_key)
            self.assertIsNone(worker.ocr_backend._manga_ocr_engine)
        results = [ev for ev in events if ev.get("type") == "action_result"]
        self.assertEqual(len(results), 3)

    def test_unscale_detections_and_small_crop_psm_fallback(self) -> None:
        from unittest import mock
        from PIL import Image

        unscaled = ocr_translate._unscale_detections(
            [ocr_translate.OcrDetection(x=50.0, y=50.0, width=120.0, height=60.0, text="FOR", confidence=0.95)],
            scale=3.0,
            pad=20,
            orig_w=90,
            orig_h=74,
        )
        self.assertEqual(len(unscaled), 1)
        self.assertAlmostEqual(unscaled[0].x, 10.0, places=3)
        self.assertAlmostEqual(unscaled[0].y, 10.0, places=3)
        self.assertAlmostEqual(unscaled[0].width, 40.0, places=3)
        self.assertAlmostEqual(unscaled[0].height, 20.0, places=3)

        with tempfile.TemporaryDirectory() as tmpdir:
            crop_path = Path(tmpdir) / "bubble.png"
            Image.new("RGB", (90, 74), (255, 255, 255)).save(crop_path)
            backend = ocr_translate.OcrBackend()
            seen_psms: List[Any] = []

            def fake_cli(tess_bin, in_path, tess_dir, effective_lang, tsv_cfg, psm=None):
                seen_psms.append(psm)
                if psm == 6:
                    return [ocr_translate.OcrDetection(x=50.0, y=50.0, width=120.0, height=60.0, text="FOR EXAMPLE,", confidence=0.92)]
                return []

            with mock.patch("shutil.which", return_value="/usr/bin/tesseract"), mock.patch.object(
                backend, "_find_tessdata_for_lang", return_value=(Path(tmpdir), "eng")
            ), mock.patch.object(ocr_translate, "_run_tesseract_cli", side_effect=fake_cli):
                dets = backend._run_tesseract(crop_path, "en")

            self.assertEqual(seen_psms, [None, 6])
            self.assertEqual([d.text for d in dets], ["FOR EXAMPLE,"])
            self.assertLessEqual(dets[0].x + dets[0].width, 90.0)
            self.assertLessEqual(dets[0].y + dets[0].height, 74.0)

    def test_translate_providers_google_and_ai_server(self) -> None:
        from unittest import mock

        class FakeHttpResponse:
            def __init__(self, body: str) -> None:
                self._raw = body.encode("utf-8")

            def read(self) -> bytes:
                return self._raw

            def __enter__(self) -> "FakeHttpResponse":
                return self

            def __exit__(self, *args: Any) -> None:
                return None

        # 1. Google Translate batching
        google_payload = json.dumps(
            [[["Xin chào\n<<<PHOTON_SEG_9F2A>>>\nThế giới", "Hello\n<<<PHOTON_SEG_9F2A>>>\nWorld", None, None, 10]]]
        )
        with mock.patch("urllib.request.urlopen", return_value=FakeHttpResponse(google_payload)) as m_open:
            out = ocr_translate.TranslateBackend.translate_texts(
                ["Hello", "World"],
                source_lang="en",
                target_lang="vi",
                provider="google",
            )
        self.assertEqual(out, ["Xin chào", "Thế giới"])
        called_req = m_open.call_args[0][0]
        self.assertIn("translate.googleapis.com", called_req.full_url)

        # 2. AI Server (OpenAI-compatible) batching + auth header
        ai_payload = json.dumps(
            {"choices": [{"message": {"content": '```json\n["Xin chào", "Thế giới"]\n```'}}]}
        )
        with mock.patch("urllib.request.urlopen", return_value=FakeHttpResponse(ai_payload)) as m_ai:
            out_ai = ocr_translate.TranslateBackend.translate_texts(
                ["Hello", "World"],
                source_lang="en",
                target_lang="vi",
                provider="ai_server",
                api_base="http://localhost:11434/v1/",
                model="qwen2.5:7b",
                api_key="sk-test-123",
            )
        self.assertEqual(out_ai, ["Xin chào", "Thế giới"])
        ai_req = m_ai.call_args[0][0]
        self.assertEqual(ai_req.full_url, "http://localhost:11434/v1/chat/completions")
        self.assertEqual(ai_req.get_header("Authorization"), "Bearer sk-test-123")

        # 3. Manifest declares translate_provider in sidebar and conditional AI server params in settings
        manifest = json.loads((PLUGIN_DIR / "plugin.json").read_text(encoding="utf-8"))
        self.assertIn(
            "translate_provider",
            manifest["contributions"]["sidebar_panels"][0]["param_keys"],
        )
        by_key = {p["key"]: p for p in manifest["params"]}
        self.assertEqual(
            by_key["translate_provider"]["options"],
            ["google", "local_ai", "ai_server", "argos"],
        )
        self.assertFalse(by_key["translate_provider"]["show_in_settings"])
        self.assertTrue(by_key["translate_api_base"].get("show_in_settings", True))
        self.assertTrue(by_key["translate_model"].get("show_in_settings", True))
        self.assertTrue(by_key["translate_api_key"].get("show_in_settings", True))


if __name__ == "__main__":
    unittest.main()
