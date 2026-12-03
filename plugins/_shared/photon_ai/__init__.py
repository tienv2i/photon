"""Shared out-of-process Python AI SDK for Photon plugins.

Provides:
- `SCHEMA_VERSION`: NDJSON schema version (`1`).
- `SingleActiveModelCache`: keeps at most `max_models=1` heavy model/session in RAM.
- `select_onnx_providers(device)`: chooses ONNX Runtime execution providers.
- `resolve_model_path(plugin_dir, filename)`: resolves local or shared model paths.
- `ndjson_loop(handler, stdin=None)`: persistent keep-warm NDJSON loop.
- `emit_progress(...)`, `emit_action_result(...)`, `emit_result(...)`, `emit_error(...)`.
"""

from __future__ import annotations

import gc
import json
import os
import queue
import shutil
import sys
import tempfile
import threading
from collections import OrderedDict
from pathlib import Path
from typing import (
    Any,
    Callable,
    Dict,
    Iterable,
    List,
    Optional,
    Sequence,
    TextIO,
    Tuple,
)

SCHEMA_VERSION = 1

SUPPORTED_REQUEST_TYPES = frozenset(
    {"warmup", "invoke_action", "run", "unload", "cancel"}
)

ONNX_GPU_PROVIDER_PREFERENCE: Tuple[str, ...] = (
    "CUDAExecutionProvider",
    "DmlExecutionProvider",
    "CoreMLExecutionProvider",
)
ONNX_DEFAULT_PROVIDER_PREFERENCE: Tuple[str, ...] = (
    "CUDAExecutionProvider",
    "DmlExecutionProvider",
    "CoreMLExecutionProvider",
    "CPUExecutionProvider",
)

_STDOUT_LOCK = threading.Lock()
_LOOP_STATE = threading.local()


class PluginWorkerError(Exception):
    """Structured error mapped directly to a Photon NDJSON `error` event."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


class JobCancelledError(PluginWorkerError):
    """Raised when the host cancels an active or queued job."""

    def __init__(self, job_id: str) -> None:
        super().__init__("cancelled", f"Plugin job {job_id} was cancelled")


class CancelTracker:
    """Thread-safe registry of cancelled job IDs."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._cancelled: set[str] = set()

    def cancel(self, job_id: str) -> None:
        if job_id:
            with self._lock:
                self._cancelled.add(job_id)

    def is_cancelled(self, job_id: str) -> bool:
        with self._lock:
            return job_id in self._cancelled

    def check_cancelled(self, job_id: str) -> None:
        if self.is_cancelled(job_id):
            raise JobCancelledError(job_id)

    def clear(self, job_id: str) -> None:
        with self._lock:
            self._cancelled.discard(job_id)


class SingleActiveModelCache:
    """Bounded in-RAM cache that keeps at most `max_models` active heavy models.

    Defaults to `max_models=1`. When loading or inserting a new model beyond capacity,
    the oldest active model is evicted first (invoking its optional `unload_fn` and
    `gc.collect()`) before retaining the replacement.
    """

    def __init__(self, max_models: int = 1) -> None:
        if max_models < 1:
            raise ValueError("max_models must be >= 1")
        self.max_models = max_models
        self._lock = threading.RLock()
        self._entries: "OrderedDict[str, Tuple[Any, Optional[Callable[[Any], None]]]]" = OrderedDict()

    def __len__(self) -> int:
        with self._lock:
            return len(self._entries)

    def __contains__(self, model_id: object) -> bool:
        with self._lock:
            return model_id in self._entries

    def active_model_ids(self) -> List[str]:
        with self._lock:
            return list(self._entries.keys())

    def get(self, model_id: str) -> Optional[Any]:
        with self._lock:
            entry = self._entries.get(model_id)
            if entry is None:
                return None
            self._entries.move_to_end(model_id)
            return entry[0]

    def _evict_entry_locked(self, model_id: str) -> bool:
        entry = self._entries.pop(model_id, None)
        if entry is None:
            return False
        model, unload_fn = entry
        if unload_fn is not None:
            unload_fn(model)
        del model
        return True

    def put(
        self,
        model_id: str,
        model: Any,
        unload_fn: Optional[Callable[[Any], None]] = None,
    ) -> Any:
        evicted = False
        with self._lock:
            if model_id in self._entries:
                evicted = self._evict_entry_locked(model_id) or evicted
            while len(self._entries) >= self.max_models:
                oldest_id = next(iter(self._entries))
                evicted = self._evict_entry_locked(oldest_id) or evicted
            self._entries[model_id] = (model, unload_fn)
        if evicted:
            gc.collect()
        return model

    def get_or_load(
        self,
        model_id: str,
        loader: Callable[[], Any],
        unload_fn: Optional[Callable[[Any], None]] = None,
    ) -> Any:
        evicted = False
        with self._lock:
            entry = self._entries.get(model_id)
            if entry is not None:
                self._entries.move_to_end(model_id)
                return entry[0]
            while len(self._entries) >= self.max_models:
                oldest_id = next(iter(self._entries))
                evicted = self._evict_entry_locked(oldest_id) or evicted
            if evicted:
                gc.collect()
            model = loader()
            self._entries[model_id] = (model, unload_fn)
            return model

    def unload(self, model_ids: Optional[Sequence[str]] = None) -> List[str]:
        """Unload matching `model_ids`, or all cached models if `model_ids` is empty/None."""
        unloaded: List[str] = []
        with self._lock:
            if not model_ids:
                targets = list(self._entries.keys())
            else:
                requested = set(model_ids)
                targets = [mid for mid in self._entries.keys() if mid in requested]
            for mid in targets:
                if self._evict_entry_locked(mid):
                    unloaded.append(mid)
        if unloaded:
            gc.collect()
        return unloaded


def select_onnx_providers(device: str = "auto") -> List[str]:
    """Select ONNX Runtime execution providers in preference order."""
    normalized = (device or "auto").strip().lower()
    if normalized == "cpu":
        return ["CPUExecutionProvider"]

    try:
        import onnxruntime as ort  # type: ignore

        available = set(ort.get_available_providers())
    except Exception:
        return ["CPUExecutionProvider"]

    if normalized == "gpu":
        selected = [p for p in ONNX_GPU_PROVIDER_PREFERENCE if p in available]
        if "CPUExecutionProvider" in available or not selected:
            selected.append("CPUExecutionProvider")
        return selected

    selected = [p for p in ONNX_DEFAULT_PROVIDER_PREFERENCE if p in available]
    return selected or ["CPUExecutionProvider"]


def resolve_model_path(plugin_dir: Path | str, filename: str) -> Optional[Path]:
    """Resolve a model file from `plugin_dir/models/<filename>` or `PHOTON_SHARED_MODELS_DIR`."""
    clean_name = (filename or "").strip()
    if not clean_name:
        return None

    local_candidate = Path(plugin_dir) / "models" / clean_name
    if local_candidate.is_file():
        return local_candidate

    shared_env = os.environ.get("PHOTON_SHARED_MODELS_DIR", "").strip()
    if shared_env:
        for raw_root in shared_env.split(os.pathsep):
            root_str = raw_root.strip()
            if not root_str:
                continue
            shared_candidate = Path(root_str) / clean_name
            if shared_candidate.is_file():
                return shared_candidate

    return None


def emit_event(payload: Dict[str, Any], stdout: Optional[TextIO] = None) -> None:
    """Serialize one NDJSON line and flush stdout atomically."""
    line = json.dumps(payload, ensure_ascii=False)
    with _STDOUT_LOCK:
        target = stdout
        if target is None:
            target = getattr(_LOOP_STATE, "stdout", None)
        if target is None:
            target = sys.stdout
        target.write(line + "\n")
        target.flush()


def emit_progress(
    job_id: str,
    percent: float,
    stage: str,
    message: str,
    stdout: Optional[TextIO] = None,
) -> None:
    """Emit a Photon `progress` NDJSON event."""
    emit_event(
        {
            "type": "progress",
            "schema_version": SCHEMA_VERSION,
            "job_id": job_id,
            "progress": {
                "percent": max(0.0, min(100.0, float(percent))),
                "stage": str(stage),
                "message": str(message),
            },
        },
        stdout=stdout,
    )


def emit_action_result(
    job_id: str,
    result_dict: Dict[str, Any],
    stdout: Optional[TextIO] = None,
) -> None:
    """Emit a Photon `action_result` NDJSON event."""
    emit_event(
        {
            "type": "action_result",
            "schema_version": SCHEMA_VERSION,
            "job_id": job_id,
            "result": result_dict,
        },
        stdout=stdout,
    )


def emit_result(
    job_id: str,
    result_dict: Dict[str, Any],
    stdout: Optional[TextIO] = None,
) -> None:
    """Emit a Photon region `result` NDJSON event."""
    emit_event(
        {
            "type": "result",
            "schema_version": SCHEMA_VERSION,
            "job_id": job_id,
            "result": result_dict,
        },
        stdout=stdout,
    )


def emit_error(
    job_id: Optional[str],
    code: str,
    message: str,
    stdout: Optional[TextIO] = None,
) -> None:
    """Emit a structured Photon `error` NDJSON event."""
    emit_event(
        {
            "type": "error",
            "schema_version": SCHEMA_VERSION,
            "job_id": "" if job_id is None else str(job_id),
            "code": str(code),
            "message": str(message),
        },
        stdout=stdout,
    )


def _dispatch_to_handler(handler: Any, req: Dict[str, Any]) -> Any:
    if callable(handler):
        return handler(req)
    if hasattr(handler, "handle_request") and callable(handler.handle_request):
        return handler.handle_request(req)
    req_type = req.get("type")
    if isinstance(req_type, str) and hasattr(handler, req_type):
        method = getattr(handler, req_type)
        if callable(method):
            return method(req)
    raise PluginWorkerError("internal_error", "Handler does not support NDJSON request dispatch")


def _process_request(
    handler: Any,
    req: Dict[str, Any],
    cancel_tracker: CancelTracker,
    stdout: Optional[TextIO],
) -> None:
    req_type = req.get("type")
    job_id = str(req.get("job_id") or "")
    try:
        if req_type in ("invoke_action", "run"):
            cancel_tracker.check_cancelled(job_id)
        outcome = _dispatch_to_handler(handler, req)
        if isinstance(outcome, dict):
            if "type" in outcome:
                emit_event(outcome, stdout=stdout)
            elif req_type == "run":
                emit_result(job_id, outcome, stdout=stdout)
            elif req_type != "cancel":
                emit_action_result(job_id, outcome, stdout=stdout)
    except PluginWorkerError as exc:
        emit_error(job_id, exc.code, exc.message, stdout=stdout)
    except Exception as exc:
        emit_error(job_id, "internal_error", str(exc), stdout=stdout)
    finally:
        if job_id and req_type != "cancel":
            cancel_tracker.clear(job_id)


def ndjson_loop(
    handler: Any,
    stdin: Optional[Iterable[str]] = None,
    stdout: Optional[TextIO] = None,
    cancel_tracker: Optional[CancelTracker] = None,
) -> int:
    """Run a persistent keep-warm NDJSON loop reading line-by-line until EOF.

    Handles `warmup`, `invoke_action`, `run`, `unload`, and `cancel`.
    `cancel` updates the shared `CancelTracker` immediately on the reader thread
    while queued jobs execute sequentially on a dedicated FIFO worker thread so
    state transitions (`warmup` -> `invoke_action` -> `unload`) remain deterministic.
    """
    stream = sys.stdin if stdin is None else stdin
    out_stream = sys.stdout if stdout is None else stdout
    tracker = cancel_tracker if cancel_tracker is not None else CancelTracker()

    work_queue: "queue.Queue[Optional[Dict[str, Any]]]" = queue.Queue()

    def _worker() -> None:
        _LOOP_STATE.stdout = out_stream
        try:
            while True:
                item = work_queue.get()
                try:
                    if item is None:
                        return
                    if "_loop_error" in item:
                        err = item["_loop_error"]
                        emit_error(
                            err["job_id"],
                            err["code"],
                            err["message"],
                            stdout=out_stream,
                        )
                    else:
                        _process_request(handler, item, tracker, out_stream)
                finally:
                    work_queue.task_done()
        finally:
            _LOOP_STATE.stdout = None

    worker_thread = threading.Thread(
        target=_worker,
        name="photon-ai-ndjson-worker",
        daemon=True,
    )
    worker_thread.start()

    try:
        for raw_line in stream:
            line = raw_line.strip()
            if not line:
                continue
            try:
                req = json.loads(line)
            except json.JSONDecodeError as exc:
                work_queue.put(
                    {
                        "_loop_error": {
                            "job_id": "",
                            "code": "invalid_json",
                            "message": f"Invalid NDJSON request: {exc}",
                        }
                    }
                )
                continue

            if not isinstance(req, dict):
                work_queue.put(
                    {
                        "_loop_error": {
                            "job_id": "",
                            "code": "invalid_request",
                            "message": "Request line must be a JSON object",
                        }
                    }
                )
                continue

            req_type = req.get("type")
            raw_job_id = req.get("job_id")
            job_id_str = raw_job_id if isinstance(raw_job_id, str) else ""

            if req_type not in SUPPORTED_REQUEST_TYPES:
                work_queue.put(
                    {
                        "_loop_error": {
                            "job_id": job_id_str,
                            "code": "invalid_request",
                            "message": f"Unsupported request type `{req_type}`",
                        }
                    }
                )
                continue

            if not isinstance(raw_job_id, str) or not raw_job_id:
                work_queue.put(
                    {
                        "_loop_error": {
                            "job_id": "",
                            "code": "invalid_request",
                            "message": "Missing required `job_id`",
                        }
                    }
                )
                continue

            if req_type == "cancel":
                tracker.cancel(raw_job_id)

            work_queue.put(req)
    finally:
        work_queue.put(None)
        worker_thread.join()

    return 0


def save_image_preserving_format(image: Any, dest_path: Path) -> None:
    """Save a Pillow Image to `dest_path` using high-quality settings matching its extension."""
    ext = dest_path.suffix.lower()
    if ext in (".jpg", ".jpeg"):
        rgb = image.convert("RGB") if image.mode != "RGB" else image
        rgb.save(dest_path, format="JPEG", quality=98, subsampling=0)
    elif ext == ".webp":
        if image.mode == "RGBA":
            image.save(dest_path, format="WEBP", lossless=True, quality=100)
        else:
            image.save(dest_path, format="WEBP", quality=96)
    elif ext == ".bmp":
        rgb = image.convert("RGB") if image.mode not in ("RGB", "L") else image
        rgb.save(dest_path, format="BMP")
    elif ext in (".tif", ".tiff"):
        image.save(dest_path, format="TIFF")
    else:
        image.save(dest_path, format="PNG", compress_level=6)


def backup_and_save_in_place(src_path: Path, image: Any) -> Tuple[Path, bool]:
    """Backup `src_path` to `<src_path>.bak` (if absent) and overwrite `src_path` atomically.

    Returns `(backup_path, created_new_backup)`.
    """
    backup_path = Path(f"{src_path}.bak")
    created_backup = False
    if src_path.exists() and not backup_path.exists():
        shutil.copy2(src_path, backup_path)
        created_backup = True

    fd, tmp_raw = tempfile.mkstemp(
        prefix=f".{src_path.stem}.photon-tmp-",
        suffix=src_path.suffix or ".png",
        dir=str(src_path.parent),
    )
    os.close(fd)
    tmp_path = Path(tmp_raw)
    try:
        save_image_preserving_format(image, tmp_path)
        os.replace(tmp_path, src_path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise
    return backup_path, created_backup


__all__ = [
    "SCHEMA_VERSION",
    "SUPPORTED_REQUEST_TYPES",
    "PluginWorkerError",
    "JobCancelledError",
    "CancelTracker",
    "SingleActiveModelCache",
    "select_onnx_providers",
    "resolve_model_path",
    "emit_event",
    "emit_progress",
    "emit_action_result",
    "emit_result",
    "emit_error",
    "ndjson_loop",
    "save_image_preserving_format",
    "backup_and_save_in_place",
]
