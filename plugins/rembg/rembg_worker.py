#!/usr/bin/env python3
"""Out-of-process Remove Background worker for Photon Viewer, Manager, and Editor.

Supports:
- Local ONNX background removal via `rembg` (`u2net`, `isnet-general-use`,
  `birefnet-general`, `u2net_human_seg`).
- Optional post-removal background fill: `transparent`, `white`, `black`, or
  `custom` (`#RRGGBB`).
- Viewer default `overwrite` mode: backs up the original file as `<file>.bak`
  (preserving the first original across repeated runs), atomically overwrites
  the viewed file, and signals `reload_active_file: true` so Viewer reloads
  immediately.
"""

from __future__ import annotations

import os
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

PLUGIN_DIR = Path(__file__).resolve().parent
SHARED_DIR = PLUGIN_DIR.parent / "_shared"
if str(SHARED_DIR) not in sys.path:
    sys.path.insert(0, str(SHARED_DIR))

from photon_ai import (  # noqa: E402
    CancelTracker,
    PluginWorkerError,
    SingleActiveModelCache,
    backup_and_save_in_place,
    emit_action_result,
    emit_progress,
    ndjson_loop,
    resolve_model_path,
    select_onnx_providers,
)

DEFAULT_MODEL = "u2net"
MODEL_FILENAMES: Dict[str, str] = {
    "u2net": "u2net.onnx",
    "isnet-general-use": "isnet-general-use.onnx",
    "birefnet-general": "birefnet-general.onnx",
    "u2net_human_seg": "u2net_human_seg.onnx",
}


def parse_hex_rgb(raw: Any) -> Tuple[int, int, int]:
    """Parse `#RRGGBB`, `RRGGBB`, or `#RGB` into `(r, g, b)` (default white)."""
    text = str(raw or "").strip().lstrip("#")
    if len(text) == 3:
        text = "".join(ch * 2 for ch in text)
    if len(text) == 6:
        try:
            return (int(text[0:2], 16), int(text[2:4], 16), int(text[4:6], 16))
        except ValueError:
            pass
    return (255, 255, 255)


def apply_background_fill(
    rgba_img: Any,
    background_fill: str,
    fill_color: Any = "#FFFFFF",
) -> Tuple[Any, str]:
    """Composite `rgba_img` onto a solid color if `background_fill != 'transparent'`.

    Returns `(result_img, fill_label)`.
    """
    from PIL import Image

    mode = (background_fill or "transparent").strip().lower()
    if mode == "transparent":
        return rgba_img.convert("RGBA"), "Transparent"
    if mode == "white":
        rgb = (255, 255, 255)
        label = "White (#FFFFFF)"
    elif mode == "black":
        rgb = (0, 0, 0)
        label = "Black (#000000)"
    else:
        rgb = parse_hex_rgb(fill_color)
        label = f"#{rgb[0]:02X}{rgb[1]:02X}{rgb[2]:02X}"

    fg = rgba_img.convert("RGBA")
    bg = Image.new("RGBA", fg.size, (rgb[0], rgb[1], rgb[2], 255))
    composited = Image.alpha_composite(bg, fg).convert("RGB")
    return composited, label


def unique_alongside_path(src_path: Path, suffix: str = "_nobg") -> Path:
    """Return a non-overwriting `<stem><suffix>.png` path next to `src_path`."""
    candidate = src_path.with_name(f"{src_path.stem}{suffix}.png")
    if not candidate.exists():
        return candidate
    idx = 1
    while True:
        numbered = src_path.with_name(f"{src_path.stem}{suffix}_{idx}.png")
        if not numbered.exists():
            return numbered
        idx += 1


def write_temp_png(image: Any, prefix: str = "photon-rembg-") -> Path:
    """Persist a Pillow Image as a PNG in the OS temp directory."""
    fd, raw_path = tempfile.mkstemp(prefix=prefix, suffix=".png")
    os.close(fd)
    out_path = Path(raw_path)
    image.save(out_path, format="PNG")
    return out_path


def _unload_session(entry: Dict[str, Any]) -> None:
    session = entry.get("session")
    if session is not None:
        close_fn = getattr(session, "close", None)
        if callable(close_fn):
            try:
                close_fn()
            except Exception:
                pass
        if hasattr(session, "inner_session"):
            try:
                session.inner_session = None
            except Exception:
                pass
    entry.clear()


class RembgWorker:
    """Persistent keep-warm worker for `photon.rembg`."""

    def __init__(
        self,
        cache: Optional[SingleActiveModelCache] = None,
        cancel_tracker: Optional[CancelTracker] = None,
    ) -> None:
        self.cache = cache if cache is not None else SingleActiveModelCache(max_models=1)
        self.cancel_tracker = cancel_tracker if cancel_tracker is not None else CancelTracker()

    def _get_or_load_session(self, model: str, device: str) -> Tuple[Any, Any, List[str]]:
        try:
            import rembg  # type: ignore
        except ImportError as exc:
            raise PluginWorkerError(
                "missing_dependency",
                "Python package `rembg` is not installed. Install with: pip install rembg onnxruntime",
            ) from exc

        providers = select_onnx_providers(device)
        existing = self.cache.get(model)
        if existing is not None and existing.get("providers") != providers:
            self.cache.unload([model])

        def _loader() -> Dict[str, Any]:
            filename = MODEL_FILENAMES.get(model, f"{model}.onnx")
            local_model = resolve_model_path(PLUGIN_DIR, filename)
            prev_u2net_home = os.environ.get("U2NET_HOME")
            restore_env = False
            if local_model is not None and prev_u2net_home is None:
                os.environ["U2NET_HOME"] = str(local_model.parent)
                restore_env = True
            try:
                session = rembg.new_session(model, providers=providers)
            finally:
                if restore_env:
                    os.environ.pop("U2NET_HOME", None)
            return {
                "session": session,
                "providers": providers,
            }

        entry = self.cache.get_or_load(model, _loader, unload_fn=_unload_session)
        return rembg, entry["session"], providers

    def _remove_background(
        self,
        src_path: Path,
        model: str,
        device: str,
        alpha_matting: bool,
        background_fill: str = "transparent",
        fill_color: Any = "#FFFFFF",
    ) -> Tuple[Any, str]:
        try:
            from PIL import Image  # type: ignore
        except ImportError as exc:
            raise PluginWorkerError(
                "missing_dependency",
                "Python package `Pillow` is required for image processing.",
            ) from exc

        if not src_path.is_file():
            raise PluginWorkerError(
                "missing_image_input",
                f"Input image path does not exist: {src_path}",
            )

        rembg_mod, session, _ = self._get_or_load_session(model, device)
        with Image.open(src_path) as im:
            rgba_input = im.convert("RGBA")
        output = rembg_mod.remove(
            rgba_input,
            session=session,
            alpha_matting=bool(alpha_matting),
        )
        if isinstance(output, (bytes, bytearray)):
            import io

            with Image.open(io.BytesIO(output)) as decoded:
                cutout = decoded.convert("RGBA")
        elif hasattr(output, "convert"):
            cutout = output.convert("RGBA")
        else:
            cutout = Image.fromarray(output).convert("RGBA")

        return apply_background_fill(cutout, background_fill, fill_color)

    def handle_request(self, req: Dict[str, Any]) -> None:
        req_type = req.get("type")
        job_id = str(req.get("job_id") or "")
        params = req.get("params") if isinstance(req.get("params"), dict) else {}

        if req_type == "cancel":
            self.cancel_tracker.cancel(job_id)
            return

        if req_type == "warmup":
            model = str(params.get("model") or DEFAULT_MODEL).strip() or DEFAULT_MODEL
            device = str(params.get("device") or "auto").strip().lower() or "auto"
            emit_progress(job_id, 10.0, "warmup", f"Loading `{model}` session…")
            _, _, providers = self._get_or_load_session(model, device)
            emit_progress(job_id, 100.0, "done", "Model ready")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": f"Loaded `{model}` ({providers[0]}).",
                        "tone": "info",
                    },
                    "inspector_sections": [
                        {
                            "title": "Remove Background",
                            "rows": [
                                {"key": "Model", "value": model},
                                {"key": "Provider", "value": providers[0]},
                            ],
                        }
                    ],
                },
            )
            return

        if req_type == "unload":
            raw_ids = req.get("model_ids")
            model_ids = [str(m) for m in raw_ids] if isinstance(raw_ids, list) else None
            unloaded = self.cache.unload(model_ids)
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": (
                            f"Unloaded model(s): {', '.join(unloaded)}"
                            if unloaded
                            else "No active models to unload."
                        ),
                        "tone": "info",
                    }
                },
            )
            return

        if req_type not in ("invoke_action", "run"):
            raise PluginWorkerError("invalid_request", f"Unsupported request type `{req_type}`")

        self._handle_action(job_id, req, params)

    def _handle_action(
        self,
        job_id: str,
        req: Dict[str, Any],
        params: Dict[str, Any],
    ) -> None:
        app = str(req.get("app") or "viewer").strip().lower()
        context = req.get("context") if isinstance(req.get("context"), dict) else {}
        model = str(params.get("model") or DEFAULT_MODEL).strip() or DEFAULT_MODEL
        device = str(params.get("device") or "auto").strip().lower() or "auto"
        alpha_matting = bool(params.get("alpha_matting", False))
        background_fill = str(params.get("background_fill") or "transparent").strip().lower()
        if background_fill not in ("transparent", "white", "black", "custom"):
            background_fill = "transparent"
        fill_color = params.get("fill_color", "#FFFFFF")
        output_mode = str(params.get("output_mode") or "").strip().lower()

        self.cancel_tracker.check_cancelled(job_id)

        if app == "manager":
            raw_paths = context.get("file_paths") if isinstance(context.get("file_paths"), list) else []
            file_paths = [Path(p) for p in raw_paths if isinstance(p, str) and p.strip()]
            if not file_paths:
                raise PluginWorkerError(
                    "missing_image_input",
                    "Manager batch action requires non-empty `context.file_paths`.",
                )

            out_paths: List[str] = []
            fill_label = "Transparent"
            total = len(file_paths)
            for idx, src_path in enumerate(file_paths):
                self.cancel_tracker.check_cancelled(job_id)
                pct = 10.0 + (85.0 * idx / max(1, total))
                emit_progress(
                    job_id,
                    pct,
                    "segment",
                    f"Processing {src_path.name} ({idx + 1}/{total})…",
                )
                result_img, fill_label = self._remove_background(
                    src_path,
                    model,
                    device,
                    alpha_matting,
                    background_fill=background_fill,
                    fill_color=fill_color,
                )
                if output_mode == "overwrite" and not (
                    background_fill == "transparent" and src_path.suffix.lower() in (".jpg", ".jpeg")
                ):
                    backup_and_save_in_place(src_path, result_img)
                    out_paths.append(str(src_path))
                else:
                    dst_path = unique_alongside_path(src_path, suffix="_nobg")
                    result_img.save(dst_path, format="PNG")
                    out_paths.append(str(dst_path))

            emit_progress(job_id, 100.0, "done", "Completed")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": f"Removed background from {len(out_paths)} file(s) using `{model}` ({fill_label}).",
                        "tone": "success",
                    },
                    "open_paths": out_paths,
                    "inspector_sections": [
                        {
                            "title": "Batch Remove Background",
                            "rows": [
                                {"key": "Model", "value": model},
                                {"key": "Fill", "value": fill_label},
                                {"key": "Processed", "value": str(len(out_paths))},
                                {"key": "Alpha Matting", "value": "On" if alpha_matting else "Off"},
                            ],
                        }
                    ],
                },
            )
            return

        if app == "editor":
            snapshot = context.get("snapshot") if isinstance(context.get("snapshot"), dict) else None
            snap_path_str = snapshot.get("path") if snapshot else None
            if not isinstance(snap_path_str, str) or not snap_path_str.strip():
                raise PluginWorkerError(
                    "missing_image_input",
                    "Editor action requires `context.snapshot.path`.",
                )
            src_path = Path(snap_path_str)
            emit_progress(job_id, 20.0, "segment", f"Removing background with `{model}`…")
            result_img, fill_label = self._remove_background(
                src_path,
                model,
                device,
                alpha_matting,
                background_fill=background_fill,
                fill_color=fill_color,
            )
            self.cancel_tracker.check_cancelled(job_id)
            layer_path = write_temp_png(result_img.convert("RGBA"), prefix="photon-rembg-layer-")
            w, h = result_img.size
            emit_progress(job_id, 100.0, "done", "Layer ready")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": f"Generated cutout layer ({w}×{h}, {fill_label}) with `{model}`.",
                        "tone": "success",
                    },
                    "import_layer_paths": [str(layer_path)],
                    "inspector_sections": [
                        {
                            "title": "Cutout Layer",
                            "rows": [
                                {"key": "Model", "value": model},
                                {"key": "Fill", "value": fill_label},
                                {"key": "Dimensions", "value": f"{w}×{h}"},
                                {"key": "Alpha Matting", "value": "On" if alpha_matting else "Off"},
                            ],
                        }
                    ],
                },
            )
            return

        # Default: Viewer (or generic image action)
        file_paths = context.get("file_paths") if isinstance(context.get("file_paths"), list) else []
        snapshot = (
            context.get("snapshot")
            if isinstance(context.get("snapshot"), dict)
            else req.get("snapshot")
        )
        src_path: Optional[Path] = None
        has_regular_file = False
        if file_paths and isinstance(file_paths[0], str) and file_paths[0].strip():
            src_path = Path(file_paths[0])
            has_regular_file = True
        elif isinstance(snapshot, dict) and isinstance(snapshot.get("path"), str) and snapshot["path"].strip():
            src_path = Path(snapshot["path"])

        if src_path is None:
            raise PluginWorkerError(
                "missing_image_input",
                "Viewer action requires `context.file_paths[0]` or `context.snapshot.path`.",
            )

        if not output_mode:
            output_mode = "overwrite"

        emit_progress(job_id, 20.0, "segment", f"Removing background with `{model}`…")
        result_img, fill_label = self._remove_background(
            src_path,
            model,
            device,
            alpha_matting,
            background_fill=background_fill,
            fill_color=fill_color,
        )
        self.cancel_tracker.check_cancelled(job_id)
        w, h = result_img.size

        rows = [
            {"key": "Model", "value": model},
            {"key": "Fill", "value": fill_label},
            {"key": "Dimensions", "value": f"{w}×{h}"},
            {"key": "Alpha Matting", "value": "On" if alpha_matting else "Off"},
        ]

        if output_mode == "overwrite" and has_regular_file:
            # JPEG does not support an alpha channel; if Transparent was selected,
            # save a lossless PNG alongside instead of silently flattening to black.
            if background_fill == "transparent" and src_path.suffix.lower() in (".jpg", ".jpeg"):
                saved_path = unique_alongside_path(src_path, suffix="_nobg")
                result_img.save(saved_path, format="PNG")
                rows.append({"key": "Saved", "value": saved_path.name})
                emit_progress(job_id, 100.0, "done", "Saved PNG")
                emit_action_result(
                    job_id,
                    {
                        "auto_open_output": True,
                        "notice": {
                            "message": f"JPEG has no alpha channel; saved & opened {saved_path.name}.",
                            "tone": "success",
                        },
                        "open_paths": [str(saved_path)],
                        "inspector_sections": [{"title": "Remove Background", "rows": rows}],
                    },
                )
                return

            backup_path, created_backup = backup_and_save_in_place(src_path, result_img)
            rows.append({"key": "Backup", "value": backup_path.name})
            emit_progress(job_id, 100.0, "done", "Saved & reloaded")
            emit_action_result(
                job_id,
                {
                    "reload_active_file": True,
                    "notice": {
                        "message": (
                            f"Background removed ({fill_label}) · saved in place (backup: {backup_path.name})."
                            if created_backup
                            else f"Background removed ({fill_label}) · saved in place (.bak kept)."
                        ),
                        "tone": "success",
                    },
                    "inspector_sections": [{"title": "Remove Background", "rows": rows}],
                },
            )
            return

        if output_mode == "save_alongside" and has_regular_file:
            saved_path = unique_alongside_path(src_path, suffix="_nobg")
            result_img.save(saved_path, format="PNG")
            emit_progress(job_id, 100.0, "done", "Opened new file")
            emit_action_result(
                job_id,
                {
                    "auto_open_output": True,
                    "notice": {
                        "message": f"Saved & opened {saved_path.name} ({fill_label}).",
                        "tone": "success",
                    },
                    "open_paths": [str(saved_path)],
                    "inspector_sections": [{"title": "Remove Background", "rows": rows}],
                },
            )
            return

        preview_path = write_temp_png(result_img, prefix="photon-rembg-preview-")
        emit_progress(job_id, 100.0, "done", "Completed")
        emit_action_result(
            job_id,
            {
                "notice": {
                    "message": f"Background removed ({w}×{h}, {fill_label}) using `{model}`.",
                    "tone": "success",
                },
                "preview_image": {
                    "path": str(preview_path),
                    "width": w,
                    "height": h,
                    "label": f"Background Removed ({fill_label})",
                },
                "inspector_sections": [{"title": "Remove Background", "rows": rows}],
            },
        )


def main() -> int:
    worker = RembgWorker()
    return ndjson_loop(worker, cancel_tracker=worker.cancel_tracker)


if __name__ == "__main__":
    raise SystemExit(main())
