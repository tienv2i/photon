#!/usr/bin/env python3
"""Out-of-process Dewatermark worker for Photon Viewer, Manager, and Editor.

Supports:
- `gemini` mode: lossless Reverse Alpha Blending using the real Gemini 48x48 and
  96x96 sparkle alpha maps (`assets/bg_48.png`, `assets/bg_96.png`), ported from
  `gemini-dewatermark` / `gemini_watermark_remover`.
- `normal` mode: general watermark / logo removal using local LaMa ONNX inpainting
  (`lama_fp16.onnx`) when available, or OpenCV Telea / Pillow+NumPy harmonic
  diffusion fallback.
- Viewer default `overwrite` mode: backs up the original file as `<file>.bak`
  (preserving the first original across repeated runs), atomically overwrites the
  active file, and signals `reload_active_file: true` so Viewer reloads immediately.
"""

from __future__ import annotations

import os
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

PLUGIN_DIR = Path(__file__).resolve().parent
ASSETS_DIR = PLUGIN_DIR / "assets"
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

LAMA_MODEL_ID = "lama_fp16"
LAMA_MODEL_FILENAME = "lama_fp16.onnx"
GEMINI_MODEL_ID = "gemini_alpha"

# Gemini watermark geometry: (width, height, margin_from_bottom_right)
GEMINI_SMALL = (48, 48, 32)
GEMINI_LARGE = (96, 96, 64)


def unique_alongside_path(src_path: Path, suffix: str = "_clean") -> Path:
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


def write_temp_png(image: Any, prefix: str = "photon-dewatermark-") -> Path:
    """Persist a Pillow Image as a PNG in the OS temp directory."""
    fd, raw_path = tempfile.mkstemp(prefix=prefix, suffix=".png")
    os.close(fd)
    out_path = Path(raw_path)
    image.save(out_path, format="PNG")
    return out_path


def _clamp_strength(raw: Any) -> float:
    try:
        val = float(raw)
    except (TypeError, ValueError):
        return 0.85
    return max(0.1, min(1.0, val))


def _unload_onnx_entry(entry: Dict[str, Any]) -> None:
    session = entry.get("session")
    if session is not None:
        close_fn = getattr(session, "close", None)
        if callable(close_fn):
            try:
                close_fn()
            except Exception:
                pass
    entry.clear()


class GeminiReverseAlphaEngine:
    """Exact Reverse Alpha Blending engine for Google Gemini / Imagen watermarks.

    Formula:
        original = (watermarked - alpha * logo_value) / (1.0 - alpha)
    """

    def __init__(
        self,
        assets_dir: Path = ASSETS_DIR,
        logo_value: float = 255.0,
    ) -> None:
        self.assets_dir = assets_dir
        self.logo_value = float(logo_value)
        self.alpha_threshold = 0.002
        self.max_alpha = 0.99
        self._alpha_small: Optional[Any] = None
        self._alpha_large: Optional[Any] = None
        self._loaded = False

    def _ensure_loaded(self) -> None:
        if self._loaded:
            return
        self._loaded = True
        import numpy as np
        from PIL import Image

        for attr, filename in (
            ("_alpha_small", "bg_48.png"),
            ("_alpha_large", "bg_96.png"),
        ):
            path = self.assets_dir / filename
            if path.is_file():
                with Image.open(path) as bg_im:
                    arr = np.asarray(bg_im.convert("RGB"), dtype=np.uint8)
                alpha_map = np.max(arr, axis=2).astype(np.float32) / 255.0
                setattr(self, attr, alpha_map)

    @staticmethod
    def resolve_size_spec(
        width: int,
        height: int,
        size_choice: str = "auto",
    ) -> Tuple[str, Tuple[int, int, int]]:
        choice = (size_choice or "auto").strip().lower()
        if choice == "small":
            return "small", GEMINI_SMALL
        if choice == "large":
            return "large", GEMINI_LARGE
        if width > 1024 and height > 1024:
            return "large", GEMINI_LARGE
        return "small", GEMINI_SMALL

    def get_alpha_map(self, size_name: str, w: int, h: int) -> Any:
        import numpy as np

        self._ensure_loaded()
        if size_name == "large" and self._alpha_large is not None:
            return self._alpha_large
        if size_name == "small" and self._alpha_small is not None:
            return self._alpha_small

        # Fallback radial gradient if bundled assets are missing.
        y, x = np.ogrid[:h, :w]
        cy, cx = h // 2, w // 2
        dist = np.sqrt((x - cx) ** 2 + (y - cy) ** 2)
        max_dist = max(1, min(w, h) // 2)
        alpha = np.clip(1.0 - (dist / max_dist), 0.0, 1.0) ** 1.5
        return alpha.astype(np.float32)

    def remove_from_roi(self, roi_rgb: Any, alpha_map: Any) -> Tuple[Any, int]:
        """Apply reverse alpha blending to an RGB uint8 ROI."""
        import numpy as np

        image_f = roi_rgb.astype(np.float32)
        alpha_3ch = alpha_map[..., None]
        valid_mask = alpha_map >= self.alpha_threshold
        alpha_clamped = np.minimum(alpha_3ch, self.max_alpha)
        one_minus_alpha = 1.0 - alpha_clamped

        original = (image_f - alpha_clamped * self.logo_value) / one_minus_alpha
        result = np.where(valid_mask[..., None], original, image_f)
        restored = np.clip(result, 0.0, 255.0).astype(np.uint8)
        return restored, int(np.sum(valid_mask))

    def detect_watermark(
        self,
        rgb_arr: Any,
        size_choice: str = "auto",
    ) -> Tuple[bool, float, str]:
        """Multi-method Gemini watermark detector ported from `gemini_watermark_remover`.

        Returns `(detected, score, size_name)`.
        """
        import numpy as np

        h, w = rgb_arr.shape[:2]
        size_name, (wm_w, wm_h, margin) = self.resolve_size_spec(w, h, size_choice)
        x = w - wm_w - margin
        y = h - wm_h - margin
        if x < 0 or y < 0 or x + wm_w > w or y + wm_h > h:
            return False, 0.0, size_name

        roi_rgb = rgb_arr[y : y + wm_h, x : x + wm_w]
        alpha_map = self.get_alpha_map(size_name, wm_w, wm_h)

        # Luminance matching OpenCV BGR2GRAY (0.299 R + 0.587 G + 0.114 B)
        gray = (
            0.299 * roi_rgb[:, :, 0].astype(np.float32)
            + 0.587 * roi_rgb[:, :, 1].astype(np.float32)
            + 0.114 * roi_rgb[:, :, 2].astype(np.float32)
        )

        score = 0.0
        roi_std = float(np.std(gray))
        is_uniform_region = roi_std < 15.0

        alpha_norm = (alpha_map * 255.0).astype(np.float32)
        try:
            corr = float(np.corrcoef(gray.flatten(), alpha_norm.flatten())[0, 1])
            template_corr = 0.0 if np.isnan(corr) else corr
        except Exception:
            template_corr = 0.0

        # Method 1: Differential analysis (simulated reverse-alpha removal)
        recovered, _ = self.remove_from_roi(roi_rgb, alpha_map)
        diff_gray = np.mean(np.abs(roi_rgb.astype(np.float32) - recovered.astype(np.float32)), axis=2)
        diff_flat = diff_gray.flatten()
        alpha_flat = alpha_map.flatten()

        if (
            float(np.std(diff_flat)) > 1.0
            and float(np.std(alpha_flat)) > 0.01
            and not is_uniform_region
            and template_corr > 0.1
        ):
            diff_corr = float(np.corrcoef(diff_flat, alpha_flat)[0, 1])
            if not np.isnan(diff_corr):
                if diff_corr > 0.7:
                    score += 35.0
                elif diff_corr > 0.5:
                    score += 25.0
                elif diff_corr > 0.3:
                    score += 15.0

        max_diff = float(np.max(diff_gray))
        high_alpha_mask = alpha_map > 0.3
        mean_diff_high = float(np.mean(diff_gray[high_alpha_mask])) if np.any(high_alpha_mask) else 0.0
        if 5.0 < mean_diff_high < 150.0 and not is_uniform_region and template_corr > 0.1:
            score += 15.0
        if 10.0 < max_diff < 200.0 and not is_uniform_region and template_corr > 0.1:
            score += 10.0

        # Method 2: Template correlation
        if template_corr > 0.5:
            score += 20.0
        elif template_corr > 0.3:
            score += 12.0
        elif template_corr > 0.15:
            score += 5.0

        # Method 3: Brightness contrast between high-alpha and low-alpha regions
        low_alpha_mask = alpha_map < 0.1
        if np.any(high_alpha_mask) and np.any(low_alpha_mask):
            brightness_diff = float(np.mean(gray[high_alpha_mask]) - np.mean(gray[low_alpha_mask]))
            if brightness_diff > 30.0:
                score += 15.0
            elif brightness_diff > 15.0:
                score += 10.0
            elif brightness_diff > 5.0:
                score += 5.0

            std_high = float(np.std(gray[high_alpha_mask]))
            if std_high < 30.0:
                score += 10.0
            elif std_high < 50.0:
                score += 5.0

        # Methods 4 & 5: OpenCV edge density, HSV saturation, Laplacian, radial Sobel
        try:
            import cv2  # type: ignore

            roi_bgr = cv2.cvtColor(roi_rgb, cv2.COLOR_RGB2BGR)
            edges = cv2.Canny(roi_bgr, 50, 150)
            edge_density = float(np.sum(edges > 0)) / float(edges.size)
            if edge_density < 0.05:
                score += 10.0
            elif edge_density < 0.10:
                score += 5.0
            elif edge_density > 0.15:
                score -= 15.0
            elif edge_density > 0.10:
                score -= 5.0

            roi_hsv = cv2.cvtColor(roi_bgr, cv2.COLOR_BGR2HSV)
            sat = roi_hsv[:, :, 1].astype(np.float32)
            if float(np.std(sat)) > 30.0 or float(np.mean(sat)) > 50.0:
                score -= 15.0

            laplacian = cv2.Laplacian(gray, cv2.CV_32F)
            lap_std = float(np.std(np.abs(laplacian)))
            if lap_std > 20.0:
                score -= 15.0
            elif lap_std > 10.0:
                score -= 5.0

            grad_x = cv2.Sobel(gray, cv2.CV_32F, 1, 0, ksize=3)
            grad_y = cv2.Sobel(gray, cv2.CV_32F, 0, 1, ksize=3)
            cy, cx = wm_h // 2, wm_w // 2
            yy, xx = np.ogrid[:wm_h, :wm_w]
            dx = xx - cx
            dy = yy - cy
            dist = np.sqrt(dx**2 + dy**2) + 1e-6
            grad_mag = np.sqrt(grad_x**2 + grad_y**2)
            radial = np.abs(grad_x * (dx / dist) + grad_y * (dy / dist))
            if float(np.mean(grad_mag)) > 1.0:
                radial_ratio = float(np.mean(radial)) / (float(np.mean(grad_mag)) + 1e-6)
                if radial_ratio > 0.6:
                    score += 10.0
                elif radial_ratio > 0.4:
                    score += 5.0
        except ImportError:
            pass

        return score >= 50.0, score, size_name

    def process_image(
        self,
        pil_img: Any,
        size_choice: str = "auto",
        force_remove: bool = False,
    ) -> Tuple[Any, bool, int, str, float]:
        """Remove Gemini watermark from a Pillow image, preserving alpha if present.

        Returns `(result_img, modified, restored_pixels, size_label, score)`.
        """
        import numpy as np
        from PIL import Image

        has_alpha = pil_img.mode in ("RGBA", "LA") or (
            pil_img.mode == "P" and "transparency" in pil_img.info
        )
        rgba = pil_img.convert("RGBA") if has_alpha else None
        rgb = rgba.convert("RGB") if rgba is not None else pil_img.convert("RGB")
        rgb_arr = np.asarray(rgb, dtype=np.uint8).copy()
        h, w = rgb_arr.shape[:2]

        size_name, (wm_w, wm_h, margin) = self.resolve_size_spec(w, h, size_choice)
        size_label = f"{wm_w}×{wm_h}"
        x = w - wm_w - margin
        y = h - wm_h - margin
        if x < 0 or y < 0 or x + wm_w > w or y + wm_h > h:
            return pil_img, False, 0, size_label, 0.0

        detected, score, _ = self.detect_watermark(rgb_arr, size_choice=size_choice)
        if not detected and not force_remove:
            return pil_img, False, 0, size_label, score

        alpha_map = self.get_alpha_map(size_name, wm_w, wm_h)
        roi = rgb_arr[y : y + wm_h, x : x + wm_w]
        cleaned_roi, restored_px = self.remove_from_roi(roi, alpha_map)
        rgb_arr[y : y + wm_h, x : x + wm_w] = cleaned_roi

        if rgba is not None:
            alpha_ch = np.asarray(rgba.split()[3], dtype=np.uint8)
            merged = np.dstack([rgb_arr, alpha_ch])
            return Image.fromarray(merged, mode="RGBA"), True, restored_px, size_label, score
        return Image.fromarray(rgb_arr, mode="RGB"), True, restored_px, size_label, score


def _resolve_roi_box(
    width: int,
    height: int,
    region_preset: str,
    geometry: Optional[Dict[str, Any]],
) -> Tuple[int, int, int, int]:
    """Resolve pixel ROI `(x0, y0, x1, y1)` from `geometry.source` or `region_preset`."""
    if isinstance(geometry, dict) and isinstance(geometry.get("source"), dict):
        src = geometry["source"]
        try:
            sx = max(0.0, min(1.0, float(src.get("x", 0.0))))
            sy = max(0.0, min(1.0, float(src.get("y", 0.0))))
            sw = max(0.0, min(1.0 - sx, float(src.get("width", 0.0))))
            sh = max(0.0, min(1.0 - sy, float(src.get("height", 0.0))))
            if sw > 0.0 and sh > 0.0:
                x0 = max(0, min(width - 1, int(round(sx * width))))
                y0 = max(0, min(height - 1, int(round(sy * height))))
                x1 = max(x0 + 1, min(width, int(round((sx + sw) * width))))
                y1 = max(y0 + 1, min(height, int(round((sy + sh) * height))))
                return (x0, y0, x1, y1)
        except (TypeError, ValueError):
            pass

    preset = (region_preset or "bottom_right").strip().lower()
    if preset == "full_image":
        return (0, 0, width, height)

    corner_w = min(width, max(20, min(256, int(round(width * 0.25)))))
    corner_h = min(height, max(20, min(256, int(round(height * 0.25)))))

    if preset == "bottom_left":
        return (0, height - corner_h, corner_w, height)
    if preset == "top_right":
        return (width - corner_w, 0, width, corner_h)
    if preset == "top_left":
        return (0, 0, corner_w, corner_h)
    return (width - corner_w, height - corner_h, width, height)


def _detect_watermark_mask(roi_rgb: Any, strength: float) -> Any:
    """Detect watermark/logo pixels inside `roi_rgb` using local background subtraction."""
    import numpy as np
    from PIL import Image, ImageFilter

    gray = roi_rgb.convert("L")
    rw, rh = gray.size
    if min(rw, rh) >= 32:
        small = gray.resize((max(8, rw // 4), max(8, rh // 4)), Image.Resampling.BILINEAR)
        small_bg = small.filter(ImageFilter.MedianFilter(size=9))
        bg_img = small_bg.resize((rw, rh), Image.Resampling.BILINEAR)
    else:
        filter_size = 9 if min(rw, rh) >= 16 else 3
        bg_img = gray.filter(ImageFilter.MedianFilter(size=filter_size))

    gray_arr = np.asarray(gray, dtype=np.float32)
    bg_arr = np.asarray(bg_img, dtype=np.float32)

    threshold = max(12.0, 32.0 * (1.15 - strength))
    diff = np.abs(gray_arr - bg_arr)
    mask_bool = diff > threshold

    mask_u8 = (mask_bool.astype(np.uint8)) * 255
    mask_img = Image.fromarray(mask_u8, mode="L").filter(ImageFilter.MaxFilter(3))
    return np.asarray(mask_img, dtype=np.uint8) > 0


def _inpaint_pillow_numpy(roi_rgb_arr: Any, mask_bool: Any, strength: float) -> Any:
    """Pure Pillow + NumPy harmonic diffusion inpainting fallback."""
    import numpy as np
    from PIL import Image, ImageFilter

    if not np.any(mask_bool):
        return roi_rgb_arr

    pil_roi = Image.fromarray(roi_rgb_arr.astype(np.uint8), mode="RGB")
    blur_seed = np.asarray(
        pil_roi.filter(ImageFilter.MedianFilter(size=9 if min(pil_roi.size) >= 12 else 3)),
        dtype=np.float32,
    )
    work = roi_rgb_arr.astype(np.float32).copy()
    work[mask_bool] = blur_seed[mask_bool]

    iterations = max(12, min(48, int(round(16 + 24 * strength))))
    for _ in range(iterations):
        padded = np.pad(work, ((1, 1), (1, 1), (0, 0)), mode="edge")
        avg = (
            padded[:-2, :-2]
            + padded[:-2, 1:-1]
            + padded[:-2, 2:]
            + padded[1:-1, :-2]
            + padded[1:-1, 2:]
            + padded[2:, :-2]
            + padded[2:, 1:-1]
            + padded[2:, 2:]
        ) / 8.0
        work[mask_bool] = avg[mask_bool]

    out = roi_rgb_arr.astype(np.float32).copy()
    out[mask_bool] = work[mask_bool]
    return np.clip(out, 0.0, 255.0).astype(np.uint8)


def _inpaint_opencv(roi_rgb_arr: Any, mask_bool: Any, strength: float) -> Optional[Any]:
    """Use OpenCV `cv2.inpaint` (Telea) if `cv2` is installed; else return None."""
    try:
        import cv2  # type: ignore
        import numpy as np
    except ImportError:
        return None

    if not np.any(mask_bool):
        return roi_rgb_arr

    mask_u8 = (mask_bool.astype(np.uint8)) * 255
    bgr = cv2.cvtColor(roi_rgb_arr, cv2.COLOR_RGB2BGR)
    radius = max(2, min(7, int(round(2 + 4 * strength))))
    restored_bgr = cv2.inpaint(bgr, mask_u8, radius, cv2.INPAINT_TELEA)
    restored_rgb = cv2.cvtColor(restored_bgr, cv2.COLOR_BGR2RGB).astype(np.float32)

    out = roi_rgb_arr.astype(np.float32).copy()
    out[mask_bool] = restored_rgb[mask_bool]
    return np.clip(out, 0.0, 255.0).astype(np.uint8)


class DewatermarkWorker:
    """Persistent keep-warm worker for `photon.dewatermark`."""

    def __init__(
        self,
        cache: Optional[SingleActiveModelCache] = None,
        cancel_tracker: Optional[CancelTracker] = None,
    ) -> None:
        self.cache = cache if cache is not None else SingleActiveModelCache(max_models=1)
        self.cancel_tracker = cancel_tracker if cancel_tracker is not None else CancelTracker()
        self.gemini_engine = GeminiReverseAlphaEngine(assets_dir=ASSETS_DIR)

    def _try_get_lama_session(self, device: str) -> Optional[Tuple[Any, List[str]]]:
        model_path = resolve_model_path(PLUGIN_DIR, LAMA_MODEL_FILENAME)
        if model_path is None:
            return None
        try:
            import onnxruntime as ort  # type: ignore
        except ImportError:
            return None

        providers = select_onnx_providers(device)
        existing = self.cache.get(LAMA_MODEL_ID)
        if existing is not None and (
            existing.get("providers") != providers or existing.get("path") != str(model_path)
        ):
            self.cache.unload([LAMA_MODEL_ID])

        def _loader() -> Dict[str, Any]:
            session = ort.InferenceSession(str(model_path), providers=providers)
            return {
                "session": session,
                "providers": providers,
                "path": str(model_path),
            }

        entry = self.cache.get_or_load(LAMA_MODEL_ID, _loader, unload_fn=_unload_onnx_entry)
        return entry["session"], providers

    def _inpaint_lama_onnx(
        self,
        session: Any,
        roi_rgb_arr: Any,
        mask_bool: Any,
        strength: float,
    ) -> Any:
        import numpy as np
        from PIL import Image

        if not np.any(mask_bool):
            return roi_rgb_arr

        orig_h, orig_w, _ = roi_rgb_arr.shape
        inputs = session.get_inputs()
        in_shape = getattr(inputs[0], "shape", None) if inputs else None
        target_h, target_w = 512, 512
        if isinstance(in_shape, (list, tuple)) and len(in_shape) == 4:
            if isinstance(in_shape[2], int) and in_shape[2] > 0:
                target_h = int(in_shape[2])
            if isinstance(in_shape[3], int) and in_shape[3] > 0:
                target_w = int(in_shape[3])

        pil_rgb = Image.fromarray(roi_rgb_arr.astype(np.uint8), mode="RGB").resize(
            (target_w, target_h), Image.Resampling.BILINEAR
        )
        pil_mask = Image.fromarray((mask_bool.astype(np.uint8)) * 255, mode="L").resize(
            (target_w, target_h), Image.Resampling.NEAREST
        )

        img_nchw = (np.asarray(pil_rgb, dtype=np.float32) / 255.0).transpose(2, 0, 1)[None, ...]
        mask_nchw = (np.asarray(pil_mask, dtype=np.float32) > 127.5).astype(np.float32)[None, None, ...]

        feed: Dict[str, Any] = {}
        if len(inputs) >= 2:
            feed[inputs[0].name] = img_nchw
            feed[inputs[1].name] = mask_nchw
        elif len(inputs) == 1:
            feed[inputs[0].name] = img_nchw

        outputs = session.run(None, feed)
        out_tensor = np.asarray(outputs[0], dtype=np.float32)
        if out_tensor.ndim == 4:
            out_tensor = out_tensor[0]
        if out_tensor.shape[0] == 3:
            out_hwc = out_tensor.transpose(1, 2, 0)
        else:
            out_hwc = out_tensor
        if float(np.max(out_hwc)) <= 1.5:
            out_hwc = out_hwc * 255.0
        restored_resized = Image.fromarray(
            np.clip(out_hwc, 0.0, 255.0).astype(np.uint8),
            mode="RGB",
        ).resize((orig_w, orig_h), Image.Resampling.BILINEAR)
        restored_arr = np.asarray(restored_resized, dtype=np.float32)

        alpha = (mask_bool.astype(np.float32)[..., None]) * strength
        blended = roi_rgb_arr.astype(np.float32) * (1.0 - alpha) + restored_arr * alpha
        return np.clip(blended, 0.0, 255.0).astype(np.uint8)

    def _process_image(
        self,
        src_path: Path,
        watermark_mode: str,
        region_preset: str,
        strength: float,
        device: str,
        geometry: Optional[Dict[str, Any]],
        gemini_size: str = "auto",
        force_remove: bool = False,
    ) -> Tuple[Any, str, int, bool, str]:
        """Process `src_path` and return `(image, backend_used, restored_px, modified, detail)`."""
        try:
            import numpy as np
            from PIL import Image
        except ImportError as exc:
            raise PluginWorkerError(
                "missing_dependency",
                "Pillow and NumPy are required for dewatermark processing.",
            ) from exc

        if not src_path.is_file():
            raise PluginWorkerError(
                "missing_image_input",
                f"Input image path does not exist: {src_path}",
            )

        with Image.open(src_path) as im:
            im.load()
            loaded_img = im.copy()

        mode = (watermark_mode or "gemini").strip().lower()
        if mode == "gemini":
            out_img, modified, restored_px, size_label, score = self.gemini_engine.process_image(
                loaded_img,
                size_choice=gemini_size,
                force_remove=force_remove,
            )
            detail = (
                f"Gemini {size_label} (score {score:.0f})"
                if modified
                else f"No Gemini watermark detected (score {score:.0f})"
            )
            return out_img, "gemini-reverse-alpha", restored_px, modified, detail

        # General Watermark / Logo removal mode
        has_alpha = loaded_img.mode in ("RGBA", "LA") or (
            loaded_img.mode == "P" and "transparency" in loaded_img.info
        )
        rgba = loaded_img.convert("RGBA")
        w, h = rgba.size
        preset = (region_preset or "bottom_right").strip().lower()
        x0, y0, x1, y1 = _resolve_roi_box(w, h, preset, geometry)

        roi_rgba = rgba.crop((x0, y0, x1, y1))
        roi_rgb = roi_rgba.convert("RGB")
        roi_rgb_arr = np.asarray(roi_rgb, dtype=np.uint8)

        has_explicit_geometry = (
            isinstance(geometry, dict)
            and isinstance(geometry.get("source"), dict)
            and float(geometry["source"].get("width", 0.0) or 0.0) > 0.0
            and float(geometry["source"].get("height", 0.0) or 0.0) > 0.0
        )

        if has_explicit_geometry:
            mask_bool = np.ones((roi_rgb_arr.shape[0], roi_rgb_arr.shape[1]), dtype=bool)
        else:
            mask_bool = _detect_watermark_mask(roi_rgb, strength)

        masked_pixels = int(np.sum(mask_bool))
        if masked_pixels == 0:
            return loaded_img, "telea-inpaint", 0, False, "No watermark pixels detected in target region"

        lama = self._try_get_lama_session(device)
        if lama is not None:
            session, _ = lama
            restored_rgb = self._inpaint_lama_onnx(session, roi_rgb_arr, mask_bool, strength)
            backend_used = "lama-fp16-onnx"
        else:
            cv_out = _inpaint_opencv(roi_rgb_arr, mask_bool, strength)
            if cv_out is not None:
                restored_rgb = cv_out
                backend_used = "opencv-telea"
            else:
                restored_rgb = _inpaint_pillow_numpy(roi_rgb_arr, mask_bool, strength)
                backend_used = "pillow-numpy-inpaint"

        out_rgba = rgba.copy()
        roi_alpha = np.asarray(roi_rgba.split()[3], dtype=np.uint8)
        merged_roi = np.dstack([restored_rgb, roi_alpha])
        out_rgba.paste(Image.fromarray(merged_roi, mode="RGBA"), (x0, y0))
        final_img = out_rgba if has_alpha else out_rgba.convert("RGB")
        return final_img, backend_used, masked_pixels, True, f"{masked_pixels} px restored"

    def handle_request(self, req: Dict[str, Any]) -> None:
        req_type = req.get("type")
        job_id = str(req.get("job_id") or "")
        params = req.get("params") if isinstance(req.get("params"), dict) else {}

        if req_type == "cancel":
            self.cancel_tracker.cancel(job_id)
            return

        if req_type == "warmup":
            mode = str(params.get("watermark_mode") or "gemini").strip().lower()
            device = str(params.get("device") or "auto").strip().lower()
            emit_progress(job_id, 15.0, "warmup", "Preparing dewatermark backend…")
            lama = self._try_get_lama_session(device) if mode == "normal" else None
            if lama is not None:
                msg = f"Loaded `{LAMA_MODEL_ID}` ({lama[1][0]})."
                backend = "lama-fp16-onnx"
            elif mode == "normal":
                msg = "LaMa ONNX model not found; ready with OpenCV/NumPy inpaint fallback."
                backend = "inpaint-fallback"
            else:
                self.gemini_engine._ensure_loaded()
                self.cache.put(GEMINI_MODEL_ID, {"mode": "gemini"})
                msg = "Gemini reverse alpha blending backend ready."
                backend = "gemini-reverse-alpha"
            emit_progress(job_id, 100.0, "done", "Ready")
            emit_action_result(
                job_id,
                {
                    "notice": {"message": msg, "tone": "info"},
                    "inspector_sections": [
                        {
                            "title": "Dewatermark",
                            "rows": [
                                {"key": "Mode", "value": mode},
                                {"key": "Backend", "value": backend},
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
        watermark_mode = str(params.get("watermark_mode") or "gemini").strip().lower()
        if watermark_mode not in ("normal", "gemini"):
            watermark_mode = "gemini"
        gemini_size = str(params.get("gemini_size") or "auto").strip().lower()
        if gemini_size not in ("auto", "small", "large"):
            gemini_size = "auto"
        force_remove = bool(params.get("force_remove", False))
        region_preset = str(params.get("region_preset") or "bottom_right").strip().lower()
        strength = _clamp_strength(params.get("strength", 0.85))
        device = str(params.get("device") or "auto").strip().lower() or "auto"
        output_mode = str(params.get("output_mode") or "").strip().lower()
        geometry = (
            context.get("geometry")
            if isinstance(context.get("geometry"), dict)
            else req.get("geometry")
        )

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
            backend_used = ""
            total_masked = 0
            skipped = 0
            total = len(file_paths)
            for idx, src_path in enumerate(file_paths):
                self.cancel_tracker.check_cancelled(job_id)
                pct = 10.0 + (85.0 * idx / max(1, total))
                emit_progress(
                    job_id,
                    pct,
                    "dewatermark",
                    f"Cleaning {src_path.name} ({idx + 1}/{total})…",
                )
                result_img, backend_used, masked_px, modified, _ = self._process_image(
                    src_path,
                    watermark_mode=watermark_mode,
                    region_preset=region_preset,
                    strength=strength,
                    device=device,
                    geometry=geometry,
                    gemini_size=gemini_size,
                    force_remove=force_remove,
                )
                if not modified:
                    skipped += 1
                    continue
                total_masked += masked_px
                if output_mode == "overwrite":
                    backup_and_save_in_place(src_path, result_img)
                    out_paths.append(str(src_path))
                else:
                    dst_path = unique_alongside_path(src_path, suffix="_clean")
                    result_img.save(dst_path, format="PNG")
                    out_paths.append(str(dst_path))

            emit_progress(job_id, 100.0, "done", "Completed")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": (
                            f"Cleaned {len(out_paths)} file(s), skipped {skipped} ({watermark_mode})."
                            if skipped
                            else f"Removed watermarks from {len(out_paths)} file(s) ({watermark_mode})."
                        ),
                        "tone": "success" if out_paths else "info",
                    },
                    "open_paths": out_paths,
                    "inspector_sections": [
                        {
                            "title": "Batch Dewatermark",
                            "rows": [
                                {"key": "Mode", "value": watermark_mode},
                                {"key": "Backend", "value": backend_used},
                                {"key": "Processed", "value": str(len(out_paths))},
                                {"key": "Skipped", "value": str(skipped)},
                                {"key": "Pixels Restored", "value": str(total_masked)},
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
            emit_progress(job_id, 20.0, "dewatermark", f"Removing watermark ({watermark_mode})…")
            result_img, backend_used, masked_px, modified, detail = self._process_image(
                src_path,
                watermark_mode=watermark_mode,
                region_preset=region_preset,
                strength=strength,
                device=device,
                geometry=geometry,
                gemini_size=gemini_size,
                force_remove=force_remove,
            )
            self.cancel_tracker.check_cancelled(job_id)
            layer_path = write_temp_png(result_img.convert("RGBA"), prefix="photon-dewatermark-layer-")
            w, h = result_img.size
            emit_progress(job_id, 100.0, "done", "Layer ready")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": (
                            f"Generated dewatermarked layer ({w}×{h}) via {backend_used}."
                            if modified
                            else detail
                        ),
                        "tone": "success" if modified else "info",
                    },
                    "import_layer_paths": [str(layer_path)],
                    "inspector_sections": [
                        {
                            "title": "Dewatermark Layer",
                            "rows": [
                                {"key": "Mode", "value": watermark_mode},
                                {"key": "Backend", "value": backend_used},
                                {"key": "Pixels Restored", "value": str(masked_px)},
                            ],
                        }
                    ],
                },
            )
            return

        # Default: Viewer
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

        emit_progress(job_id, 20.0, "dewatermark", f"Removing watermark ({watermark_mode})…")
        result_img, backend_used, masked_px, modified, detail = self._process_image(
            src_path,
            watermark_mode=watermark_mode,
            region_preset=region_preset,
            strength=strength,
            device=device,
            geometry=geometry,
            gemini_size=gemini_size,
            force_remove=force_remove,
        )
        self.cancel_tracker.check_cancelled(job_id)
        w, h = result_img.size

        if not modified:
            emit_progress(job_id, 100.0, "done", "No watermark detected")
            emit_action_result(
                job_id,
                {
                    "notice": {
                        "message": (
                            "No Gemini watermark detected. Enable Force Remove to force."
                            if watermark_mode == "gemini"
                            else "No watermark pixels detected in target region."
                        ),
                        "tone": "info",
                    },
                    "inspector_sections": [
                        {
                            "title": "Dewatermark",
                            "rows": [
                                {"key": "Mode", "value": watermark_mode},
                                {"key": "Backend", "value": backend_used},
                                {"key": "Status", "value": detail},
                            ],
                        }
                    ],
                },
            )
            return

        rows = [
            {"key": "Mode", "value": watermark_mode},
            {"key": "Backend", "value": backend_used},
            {"key": "Detail", "value": detail},
            {"key": "Pixels Restored", "value": str(masked_px)},
        ]

        if output_mode == "overwrite" and has_regular_file:
            backup_path, created_backup = backup_and_save_in_place(src_path, result_img)
            rows.append({"key": "Backup", "value": backup_path.name})
            emit_progress(job_id, 100.0, "done", "Saved & reloaded")
            emit_action_result(
                job_id,
                {
                    "reload_active_file": True,
                    "notice": {
                        "message": (
                            f"Removed watermark ({detail}) · saved in place (backup: {backup_path.name})."
                            if created_backup
                            else f"Removed watermark ({detail}) · saved in place (.bak kept)."
                        ),
                        "tone": "success",
                    },
                    "inspector_sections": [{"title": "Dewatermark", "rows": rows}],
                },
            )
            return

        if output_mode == "save_alongside" and has_regular_file:
            saved_path = unique_alongside_path(src_path, suffix="_clean")
            result_img.save(saved_path, format="PNG")
            emit_progress(job_id, 100.0, "done", "Opened new file")
            emit_action_result(
                job_id,
                {
                    "auto_open_output": True,
                    "notice": {
                        "message": f"Saved & opened {saved_path.name} ({detail}).",
                        "tone": "success",
                    },
                    "open_paths": [str(saved_path)],
                    "inspector_sections": [{"title": "Dewatermark", "rows": rows}],
                },
            )
            return

        # Fallback (e.g. virtual archive/PDF entry or preview mode)
        preview_path = write_temp_png(result_img, prefix="photon-dewatermark-preview-")
        emit_progress(job_id, 100.0, "done", "Completed")
        emit_action_result(
            job_id,
            {
                "notice": {
                    "message": f"Removed watermark ({detail}).",
                    "tone": "success",
                },
                "preview_image": {
                    "path": str(preview_path),
                    "width": w,
                    "height": h,
                    "label": f"Dewatermarked ({watermark_mode})",
                },
                "inspector_sections": [{"title": "Dewatermark", "rows": rows}],
            },
        )


def main() -> int:
    worker = DewatermarkWorker()
    return ndjson_loop(worker, cancel_tracker=worker.cancel_tracker)


if __name__ == "__main__":
    raise SystemExit(main())
