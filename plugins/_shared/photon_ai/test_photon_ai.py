#!/usr/bin/env python3
"""Unit tests for the shared Photon AI Python SDK (`photon_ai`)."""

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

# Ensure `plugins/_shared` is on sys.path when discovered directly.
SHARED_ROOT = Path(__file__).resolve().parent.parent
if str(SHARED_ROOT) not in sys.path:
    sys.path.insert(0, str(SHARED_ROOT))

import photon_ai  # noqa: E402


class SingleActiveModelCacheTests(unittest.TestCase):
    def test_evicts_previous_model_on_switch_and_calls_unload_fn_and_gc(self) -> None:
        cache = photon_ai.SingleActiveModelCache(max_models=1)
        unloaded: list[str] = []

        with mock.patch.object(photon_ai.gc, "collect", wraps=photon_ai.gc.collect) as gc_spy:
            m1 = cache.get_or_load(
                "u2net",
                lambda: {"name": "u2net"},
                unload_fn=lambda obj: unloaded.append(obj["name"]),
            )
            self.assertEqual(m1["name"], "u2net")
            self.assertEqual(cache.active_model_ids(), ["u2net"])
            self.assertEqual(unloaded, [])

            # Cache hit returns the same object without reloading.
            m1_again = cache.get_or_load("u2net", lambda: {"name": "unexpected"})
            self.assertIs(m1_again, m1)

            # Loading a different model evicts the previous one first.
            m2 = cache.get_or_load(
                "birefnet",
                lambda: {"name": "birefnet"},
                unload_fn=lambda obj: unloaded.append(obj["name"]),
            )
            self.assertEqual(m2["name"], "birefnet")
            self.assertEqual(cache.active_model_ids(), ["birefnet"])
            self.assertEqual(unloaded, ["u2net"])
            self.assertGreaterEqual(gc_spy.call_count, 1)

    def test_explicit_unload_specific_and_all(self) -> None:
        cache = photon_ai.SingleActiveModelCache(max_models=2)
        unloaded: list[str] = []
        cache.put("a", "model-a", unload_fn=lambda m: unloaded.append(m))
        cache.put("b", "model-b", unload_fn=lambda m: unloaded.append(m))

        with mock.patch.object(photon_ai.gc, "collect") as gc_mock:
            removed = cache.unload(["a"])
            self.assertEqual(removed, ["a"])
            self.assertEqual(unloaded, ["model-a"])
            self.assertEqual(cache.active_model_ids(), ["b"])
            gc_mock.assert_called_once()

            removed_all = cache.unload()
            self.assertEqual(removed_all, ["b"])
            self.assertEqual(unloaded, ["model-a", "model-b"])
            self.assertEqual(cache.active_model_ids(), [])
            self.assertEqual(gc_mock.call_count, 2)


class ResolveModelPathTests(unittest.TestCase):
    def test_prefers_plugin_models_dir_then_shared_env_dir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plugin_dir = root / "rembg"
            shared_dir = root / "shared_models"
            (plugin_dir / "models").mkdir(parents=True)
            shared_dir.mkdir(parents=True)

            shared_model = shared_dir / "u2net.onnx"
            shared_model.write_bytes(b"shared")

            with mock.patch.dict(os.environ, {"PHOTON_SHARED_MODELS_DIR": str(shared_dir)}):
                self.assertEqual(
                    photon_ai.resolve_model_path(plugin_dir, "u2net.onnx"),
                    shared_model,
                )
                self.assertIsNone(
                    photon_ai.resolve_model_path(plugin_dir, "missing.onnx")
                )

                local_model = plugin_dir / "models" / "u2net.onnx"
                local_model.write_bytes(b"local")
                self.assertEqual(
                    photon_ai.resolve_model_path(plugin_dir, "u2net.onnx"),
                    local_model,
                )

            with mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop("PHOTON_SHARED_MODELS_DIR", None)
                self.assertEqual(
                    photon_ai.resolve_model_path(plugin_dir, "u2net.onnx"),
                    plugin_dir / "models" / "u2net.onnx",
                )
                self.assertIsNone(
                    photon_ai.resolve_model_path(plugin_dir, "only_shared.onnx")
                )


class SelectOnnxProvidersTests(unittest.TestCase):
    def test_selects_providers_based_on_device_and_available(self) -> None:
        self.assertEqual(photon_ai.select_onnx_providers("cpu"), ["CPUExecutionProvider"])

        fake_ort = types.SimpleNamespace(
            get_available_providers=lambda: [
                "TensorrtExecutionProvider",
                "CoreMLExecutionProvider",
                "CUDAExecutionProvider",
                "CPUExecutionProvider",
            ]
        )
        with mock.patch.dict(sys.modules, {"onnxruntime": fake_ort}):
            self.assertEqual(
                photon_ai.select_onnx_providers("auto"),
                [
                    "CUDAExecutionProvider",
                    "CoreMLExecutionProvider",
                    "CPUExecutionProvider",
                ],
            )
            self.assertEqual(
                photon_ai.select_onnx_providers("gpu"),
                [
                    "CUDAExecutionProvider",
                    "CoreMLExecutionProvider",
                    "CPUExecutionProvider",
                ],
            )


class NdjsonLoopTests(unittest.TestCase):
    def test_keep_warm_multi_request_stream_and_error_handling(self) -> None:
        cache = photon_ai.SingleActiveModelCache(max_models=1)
        events_seen: list[str] = []

        def handler(req: dict) -> None:
            req_type = req["type"]
            job_id = req["job_id"]
            events_seen.append(f"{req_type}:{job_id}")
            if req_type == "warmup":
                model = req.get("params", {}).get("model", "u2net")
                cache.get_or_load(model, lambda: f"loaded:{model}")
                photon_ai.emit_action_result(
                    job_id,
                    {"notice": {"message": f"warmed {model}", "tone": "info"}},
                )
            elif req_type == "invoke_action":
                action_id = req.get("action_id")
                if action_id == "boom":
                    raise RuntimeError("simulated inference crash")
                photon_ai.emit_progress(job_id, 50.0, "infer", "Running")
                session = cache.get("u2net")
                photon_ai.emit_action_result(
                    job_id,
                    {
                        "notice": {"message": f"used {session}", "tone": "success"},
                    },
                )
            elif req_type == "unload":
                unloaded = cache.unload(req.get("model_ids"))
                photon_ai.emit_action_result(
                    job_id,
                    {"notice": {"message": f"unloaded {unloaded}", "tone": "info"}},
                )

        stdin_lines = [
            json.dumps({"type": "warmup", "schema_version": 1, "job_id": "w1", "params": {"model": "u2net"}}) + "\n",
            json.dumps({"type": "invoke_action", "schema_version": 1, "job_id": "a1", "hook": "viewer.image_action", "app": "viewer", "action_id": "run"}) + "\n",
            json.dumps({"type": "invoke_action", "schema_version": 1, "job_id": "a2", "hook": "viewer.image_action", "app": "viewer", "action_id": "boom"}) + "\n",
            "{not valid json\n",
            json.dumps({"type": "unload", "schema_version": 1, "job_id": "u1", "model_ids": ["u2net"]}) + "\n",
        ]

        stdout_buf = io.StringIO()
        rc = photon_ai.ndjson_loop(handler, stdin=stdin_lines, stdout=stdout_buf)
        self.assertEqual(rc, 0)
        self.assertEqual(
            events_seen,
            ["warmup:w1", "invoke_action:a1", "invoke_action:a2", "unload:u1"],
        )
        self.assertEqual(cache.active_model_ids(), [])

        parsed = [json.loads(line) for line in stdout_buf.getvalue().splitlines() if line.strip()]
        self.assertEqual(
            [(e["type"], e["job_id"]) for e in parsed],
            [
                ("action_result", "w1"),
                ("progress", "a1"),
                ("action_result", "a1"),
                ("error", "a2"),
                ("error", ""),
                ("action_result", "u1"),
            ],
        )
        self.assertEqual(parsed[2]["result"]["notice"]["message"], "used loaded:u2net")
        self.assertEqual(parsed[3]["schema_version"], photon_ai.SCHEMA_VERSION)
        self.assertEqual(parsed[3]["code"], "internal_error")
        self.assertIn("simulated inference crash", parsed[3]["message"])
        self.assertEqual(parsed[4]["code"], "invalid_json")


if __name__ == "__main__":
    unittest.main()
