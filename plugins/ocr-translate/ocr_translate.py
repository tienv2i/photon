#!/usr/bin/env python3
"""Local offline OCR & Translate worker plugin for Photon Image Viewer.

Speaks Photon's NDJSON stdio protocol (`schema_version = 1`):
- Receives `invoke_action` / `run` / `cancel` requests on stdin.
- Emits `progress`, `action_result` / `result`, and `error` events on stdout.
"""

from __future__ import annotations

import csv
import gc
import io
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple


SCHEMA_VERSION = 1

TESSERACT_LANG_MAP: Dict[str, str] = {
    "auto": "eng",
    "en": "eng",
    "vi": "vie",
    "ja": "jpn",
    "zh": "chi_sim",
    "ko": "kor",
    "fr": "fra",
    "de": "deu",
    "es": "spa",
    "ru": "rus",
}

PADDLE_LANG_MAP: Dict[str, str] = {
    "auto": "en",
    "en": "en",
    "zh": "ch",
    "ja": "japan",
    "ko": "korean",
    "fr": "fr",
    "de": "german",
    "es": "es",
    "vi": "latin",
}

VIETNAMESE_SPECIFIC_CHARS = set(
    "ăâđêôơưĂÂĐÊÔƠƯ"
    "áàảãạắằẳẵặấầẩẫậéèẻẽẹếềểễệ"
    "íìỉĩịóòỏõọốồổỗộớờởỡợúùủũụứừửữựýỳỷỹỵ"
    "ÁÀẢÃẠẮẰẲẴẶẤẦẨẪẬÉÈẺẼẸẾỀỂỄỆ"
    "ÍÌỈĨỊÓÒỎÕỌỐỒỔỖỘỚỜỞỠỢÚÙỦŨỤỨỪỬỮỰÝỲỶỸỴ"
)


class PluginWorkerError(Exception):
    """Structured error mapped directly to a Photon NDJSON `error` event."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


class JobCancelledError(PluginWorkerError):
    """Raised when the host requests cancellation of an active job."""

    def __init__(self, job_id: str) -> None:
        super().__init__("cancelled", f"Plugin job {job_id} was cancelled")


@dataclass
class OcrDetection:
    """Single detected text region in image pixel coordinates."""

    x: float
    y: float
    width: float
    height: float
    text: str
    confidence: Optional[float] = None
    language: Optional[str] = None


def clamp01(value: float) -> float:
    return max(0.0, min(1.0, float(value)))


def detect_script_language(text: str) -> str:
    """Best-effort Unicode script heuristic when `source_language` is `auto`."""
    if not text:
        return "en"
    has_hira_kata = False
    has_hangul = False
    has_cjk = False
    has_vi = False
    has_cyrillic = False

    for ch in text:
        code = ord(ch)
        if 0x3040 <= code <= 0x30FF or 0x31F0 <= code <= 0x31FF:
            has_hira_kata = True
        elif 0xAC00 <= code <= 0xD7AF or 0x1100 <= code <= 0x11FF:
            has_hangul = True
        elif 0x4E00 <= code <= 0x9FFF or 0x3400 <= code <= 0x4DBF:
            has_cjk = True
        elif 0x0400 <= code <= 0x04FF:
            has_cyrillic = True
        elif ch in VIETNAMESE_SPECIFIC_CHARS:
            has_vi = True

    if has_hira_kata:
        return "ja"
    if has_hangul:
        return "ko"
    if has_cjk:
        return "zh"
    if has_vi:
        return "vi"
    if has_cyrillic:
        return "ru"
    return "en"


def read_image_dimensions(image_path: Path) -> Tuple[int, int]:
    """Read `(width, height)` using Pillow or lightweight header inspection."""
    try:
        from PIL import Image  # type: ignore

        with Image.open(image_path) as img:
            w, h = img.size
            if w > 0 and h > 0:
                return int(w), int(h)
    except ImportError:
        pass
    except Exception as exc:
        raise PluginWorkerError(
            "invalid_image",
            f"Failed to read image dimensions for {image_path}: {exc}",
        ) from exc

    try:
        data = image_path.read_bytes()
    except OSError as exc:
        raise PluginWorkerError(
            "missing_image_input",
            f"Unable to read image file {image_path}: {exc}",
        ) from exc

    if len(data) >= 24 and data[:8] == b"\x89PNG\r\n\x1a\n" and data[12:16] == b"IHDR":
        w, h = struct.unpack(">II", data[16:24])
        if w > 0 and h > 0:
            return int(w), int(h)

    raise PluginWorkerError(
        "invalid_image",
        f"Cannot determine dimensions for {image_path} (install Pillow or pass PNG)",
    )


def map_pixel_box_to_source_rect(
    det: OcrDetection,
    image_w: int,
    image_h: int,
    geometry_source: Optional[Dict[str, Any]],
) -> Dict[str, float]:
    """Map crop-local pixel coordinates into normalized page `geometry.source`."""
    iw = max(1.0, float(image_w))
    ih = max(1.0, float(image_h))

    local_x0 = clamp01(det.x / iw)
    local_y0 = clamp01(det.y / ih)
    local_x1 = clamp01((det.x + max(1.0, det.width)) / iw)
    local_y1 = clamp01((det.y + max(1.0, det.height)) / ih)

    local_w = max(0.0, local_x1 - local_x0)
    local_h = max(0.0, local_y1 - local_y0)

    if not geometry_source:
        return {
            "x": round(local_x0, 6),
            "y": round(local_y0, 6),
            "width": round(local_w, 6),
            "height": round(local_h, 6),
        }

    src_x = clamp01(float(geometry_source.get("x", 0.0)))
    src_y = clamp01(float(geometry_source.get("y", 0.0)))
    src_w = clamp01(float(geometry_source.get("width", 1.0)))
    src_h = clamp01(float(geometry_source.get("height", 1.0)))

    return {
        "x": round(clamp01(src_x + local_x0 * src_w), 6),
        "y": round(clamp01(src_y + local_y0 * src_h), 6),
        "width": round(clamp01(local_w * src_w), 6),
        "height": round(clamp01(local_h * src_h), 6),
    }


def _polygon_to_xywh(points: Sequence[Sequence[float]]) -> Tuple[float, float, float, float]:
    xs = [float(p[0]) for p in points if len(p) >= 2]
    ys = [float(p[1]) for p in points if len(p) >= 2]
    if not xs or not ys:
        return (0.0, 0.0, 0.0, 0.0)
    x0, x1 = min(xs), max(xs)
    y0, y1 = min(ys), max(ys)
    return (x0, y0, max(1.0, x1 - x0), max(1.0, y1 - y0))


class OcrBackend:
    """Lazy-loading local OCR dispatcher keeping at most one heavy engine active in RAM."""

    def __init__(self) -> None:
        self._active_key: Optional[str] = None
        self._active_engine: Any = None
        self._rapidocr_engine: Any = None
        self._paddle_engines: Dict[str, Any] = {}
        self._manga_ocr_engine: Any = None

    def _activate_engine(self, key: str, loader: Callable[[], Any]) -> Any:
        if self._active_key == key and self._active_engine is not None:
            return self._active_engine
        self.unload([])
        engine = loader()
        self._active_key = key
        self._active_engine = engine
        if key == "rapidocr":
            self._rapidocr_engine = engine
        elif key.startswith("paddleocr:"):
            self._paddle_engines[key.split(":", 1)[1]] = engine
        elif key == "manga_ocr":
            self._manga_ocr_engine = engine
        return engine

    def unload(self, model_ids: Sequence[str] = ()) -> None:
        if model_ids:
            targets = {str(m).strip().lower() for m in model_ids if str(m).strip()}
            if self._active_key and self._active_key.split(":", 1)[0] not in targets:
                return
        self._active_key = None
        self._active_engine = None
        self._rapidocr_engine = None
        self._paddle_engines.clear()
        self._manga_ocr_engine = None
        gc.collect()

    def available_engines(self) -> List[str]:
        found: List[str] = []
        if self._has_rapidocr():
            found.append("rapidocr")
        if self._has_manga_ocr():
            found.append("manga_ocr")
        if self._has_paddleocr():
            found.append("paddleocr")
        if self._has_tesseract():
            found.append("tesseract")
        return found

    def warmup(self, preferred_engine: str, source_language: str) -> str:
        engine = (preferred_engine or "").strip().lower()
        if engine in ("", "auto"):
            candidates = self.available_engines()
            if not candidates:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "No local OCR backend found. Install `rapidocr_onnxruntime`, `manga-ocr`, `paddleocr`, or `tesseract`.",
                )
            engine = candidates[0]
        if engine == "rapidocr":
            self._ensure_rapidocr()
        elif engine == "manga_ocr":
            self._ensure_manga_ocr()
        elif engine == "paddleocr":
            self._ensure_paddleocr(source_language)
        elif engine == "tesseract":
            if not self._has_tesseract():
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "Tesseract selected, but neither `tesseract` CLI nor `pytesseract` is installed.",
                )
        else:
            raise PluginWorkerError(
                "invalid_request",
                f"Unknown OCR engine `{preferred_engine}`. Supported: auto, rapidocr, manga_ocr, paddleocr, tesseract.",
            )
        return engine

    @staticmethod
    def _has_rapidocr() -> bool:
        for mod in ("rapidocr_onnxruntime", "rapidocr"):
            try:
                __import__(mod)
                return True
            except ImportError:
                continue
        return False

    @staticmethod
    def _has_manga_ocr() -> bool:
        try:
            __import__("manga_ocr")
            return True
        except ImportError:
            return False

    @staticmethod
    def _has_paddleocr() -> bool:
        try:
            __import__("paddleocr")
            return True
        except ImportError:
            return False

    @staticmethod
    def _tessdata_dirs() -> List[Path]:
        dirs: List[Path] = []
        plugin_tess = Path(__file__).resolve().parent / "models" / "tessdata"
        if plugin_tess.is_dir():
            dirs.append(plugin_tess)
        shared_models = os.environ.get("PHOTON_SHARED_MODELS_DIR", "").strip()
        if shared_models:
            shared_tess = Path(shared_models) / "tessdata"
            if shared_tess.is_dir():
                dirs.append(shared_tess)
        xdg_data = Path(os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local" / "share"))
        for suffix in ("photon-dev", "photon"):
            cand = xdg_data / suffix / "models" / "tessdata"
            if cand.is_dir() and cand not in dirs:
                dirs.append(cand)
        env_prefix = os.environ.get("TESSDATA_PREFIX", "").strip()
        if env_prefix:
            p = Path(env_prefix)
            if p.is_dir() and p not in dirs:
                dirs.append(p)
        sys_tess = Path("/usr/share/tessdata")
        if sys_tess.is_dir() and sys_tess not in dirs:
            dirs.append(sys_tess)
        return dirs

    @classmethod
    def _find_tessdata_for_lang(cls, lang: str) -> Optional[Tuple[Path, str]]:
        for d in cls._tessdata_dirs():
            if (d / f"{lang}.traineddata").is_file():
                return d, lang
        if lang != "eng":
            for d in cls._tessdata_dirs():
                if (d / "eng.traineddata").is_file():
                    return d, "eng"
        for d in cls._tessdata_dirs():
            for td in sorted(d.glob("*.traineddata")):
                if td.stem != "osd":
                    return d, td.stem
        return None

    @staticmethod
    def _has_tesseract() -> bool:
        if shutil.which("tesseract"):
            return OcrBackend._find_tessdata_for_lang("eng") is not None
        try:
            __import__("pytesseract")
            return True
        except ImportError:
            return False

    def run_ocr(
        self,
        image_path: Path,
        source_language: str,
        preferred_engine: str,
    ) -> Tuple[str, List[OcrDetection]]:
        engine = (preferred_engine or "").strip().lower()
        if engine in ("", "auto"):
            candidates = self.available_engines()
            if not candidates:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "No local OCR backend found. Install `rapidocr_onnxruntime`, "
                    "`paddleocr`, or system `tesseract`.",
                )
            last_error: Optional[PluginWorkerError] = None
            for candidate in candidates:
                try:
                    return candidate, self._dispatch_engine(candidate, image_path, source_language)
                except PluginWorkerError as exc:
                    last_error = exc
            assert last_error is not None
            raise last_error

        if engine not in ("rapidocr", "manga_ocr", "paddleocr", "tesseract"):
            raise PluginWorkerError(
                "invalid_request",
                f"Unknown OCR engine `{preferred_engine}`. Supported: auto, rapidocr, manga_ocr, paddleocr, tesseract.",
            )
        return engine, self._dispatch_engine(engine, image_path, source_language)

    def _dispatch_engine(
        self,
        engine: str,
        image_path: Path,
        source_language: str,
    ) -> List[OcrDetection]:
        if engine == "rapidocr":
            return self._run_rapidocr(image_path)
        if engine == "manga_ocr":
            return self._run_manga_ocr(image_path)
        if engine == "paddleocr":
            return self._run_paddleocr(image_path, source_language)
        if engine == "tesseract":
            return self._run_tesseract(image_path, source_language)
        raise PluginWorkerError("invalid_request", f"Unsupported engine {engine}")

    def _ensure_rapidocr(self) -> Any:
        if self._rapidocr_engine is not None:
            return self._rapidocr_engine

        def _load() -> Any:
            rapid_cls = None
            for mod_name in ("rapidocr_onnxruntime", "rapidocr"):
                try:
                    mod = __import__(mod_name, fromlist=["RapidOCR"])
                    rapid_cls = getattr(mod, "RapidOCR", None)
                    if rapid_cls is not None:
                        break
                except ImportError:
                    continue
            if rapid_cls is None:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "RapidOCR selected, but neither `rapidocr_onnxruntime` nor `rapidocr` is installed.",
                )
            return rapid_cls()

        return self._activate_engine("rapidocr", _load)

    def _ensure_manga_ocr(self) -> Any:
        if self._manga_ocr_engine is not None:
            return self._manga_ocr_engine

        def _load() -> Any:
            try:
                from manga_ocr import MangaOcr  # type: ignore
            except ImportError as exc:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "Manga-OCR selected, but `manga-ocr` is not installed (`pip install manga-ocr`).",
                ) from exc
            return MangaOcr()

        return self._activate_engine("manga_ocr", _load)

    def _ensure_paddleocr(self, source_language: str) -> Any:
        paddle_lang = PADDLE_LANG_MAP.get(source_language.lower(), "en")
        if paddle_lang in self._paddle_engines:
            return self._paddle_engines[paddle_lang]

        def _load() -> Any:
            try:
                from paddleocr import PaddleOCR  # type: ignore
            except ImportError as exc:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    "PaddleOCR selected, but `paddleocr` is not installed.",
                ) from exc
            return PaddleOCR(use_angle_cls=True, lang=paddle_lang, show_log=False)

        return self._activate_engine(f"paddleocr:{paddle_lang}", _load)

    def _run_rapidocr(self, image_path: Path) -> List[OcrDetection]:
        engine = self._ensure_rapidocr()
        try:
            raw_output = engine(str(image_path))
        except Exception as exc:
            raise PluginWorkerError("ocr_failed", f"RapidOCR failed: {exc}") from exc

        items = raw_output[0] if isinstance(raw_output, tuple) else getattr(raw_output, "boxes", raw_output)
        if isinstance(raw_output, object) and hasattr(raw_output, "txts") and hasattr(raw_output, "boxes"):
            boxes = getattr(raw_output, "boxes") or []
            txts = getattr(raw_output, "txts") or []
            scores = getattr(raw_output, "scores") or []
            detections: List[OcrDetection] = []
            for idx, (box, text) in enumerate(zip(boxes, txts)):
                clean_text = str(text or "").strip()
                if not clean_text:
                    continue
                x, y, w, h = _polygon_to_xywh(box)
                score = float(scores[idx]) if idx < len(scores) and scores[idx] is not None else None
                detections.append(OcrDetection(x=x, y=y, width=w, height=h, text=clean_text, confidence=score))
            return detections

        detections = []
        if not items:
            return detections
        for entry in items:
            if not isinstance(entry, (list, tuple)) or len(entry) < 2:
                continue
            box = entry[0]
            text = str(entry[1] or "").strip()
            if not text:
                continue
            score = float(entry[2]) if len(entry) >= 3 and entry[2] is not None else None
            x, y, w, h = _polygon_to_xywh(box)
            detections.append(OcrDetection(x=x, y=y, width=w, height=h, text=text, confidence=score))
        return detections

    def _run_manga_ocr(self, image_path: Path) -> List[OcrDetection]:
        mocr = self._ensure_manga_ocr()
        img_w, img_h = read_image_dimensions(image_path)
        try:
            from PIL import Image  # type: ignore

            with Image.open(image_path) as img:
                text = str(mocr(img.convert("RGB")) or "").strip()
        except Exception as exc:
            raise PluginWorkerError("ocr_failed", f"Manga-OCR failed: {exc}") from exc
        if not text:
            return []
        return [OcrDetection(x=0.0, y=0.0, width=float(img_w), height=float(img_h), text=text, confidence=0.95, language="ja")]

    def _run_paddleocr(self, image_path: Path, source_language: str) -> List[OcrDetection]:
        engine = self._ensure_paddleocr(source_language)

        try:
            raw = engine.ocr(str(image_path), cls=True)
        except Exception as exc:
            raise PluginWorkerError("ocr_failed", f"PaddleOCR failed: {exc}") from exc

        detections: List[OcrDetection] = []
        pages = raw or []
        for page in pages:
            if not page:
                continue
            for line in page:
                if not isinstance(line, (list, tuple)) or len(line) < 2:
                    continue
                box = line[0]
                text_info = line[1]
                if not isinstance(text_info, (list, tuple)) or not text_info:
                    continue
                text = str(text_info[0] or "").strip()
                if not text:
                    continue
                score = float(text_info[1]) if len(text_info) >= 2 and text_info[1] is not None else None
                x, y, w, h = _polygon_to_xywh(box)
                detections.append(OcrDetection(x=x, y=y, width=w, height=h, text=text, confidence=score))
        return detections

    def _run_tesseract(self, image_path: Path, source_language: str) -> List[OcrDetection]:
        tess_lang = TESSERACT_LANG_MAP.get(source_language.lower(), "eng")
        tess_bin = shutil.which("tesseract")
        if tess_bin:
            found = self._find_tessdata_for_lang(tess_lang)
            if found is None:
                raise PluginWorkerError(
                    "missing_ocr_backend",
                    f"Tesseract has no traineddata for `{tess_lang}` (or `eng`). Install `tesseract-ocr-eng` or place `eng.traineddata` in models/tessdata.",
                )
            tess_dir, effective_lang = found
            tsv_cfg = "tsv"
            if not (tess_dir / "configs" / "tsv").is_file():
                sys_tsv = Path("/usr/share/tessdata/configs/tsv")
                if sys_tsv.is_file():
                    tsv_cfg = str(sys_tsv)

            detections = _run_tesseract_cli(tess_bin, image_path, tess_dir, effective_lang, tsv_cfg, psm=None)
            if detections:
                return detections

            # Small region crops (e.g. manga speech bubbles) often fail Tesseract's default
            # automatic page segmentation (PSM 3); retry with block/sparse PSM on an upscaled crop.
            prep = _prepare_small_crop_for_tesseract(image_path)
            if prep is not None:
                prep_path, scale, pad, orig_w, orig_h = prep
                try:
                    for psm in (6, 11):
                        raw = _run_tesseract_cli(tess_bin, prep_path, tess_dir, effective_lang, tsv_cfg, psm=psm)
                        if raw:
                            return _unscale_detections(raw, scale, pad, orig_w, orig_h)
                finally:
                    try:
                        prep_path.unlink(missing_ok=True)
                    except OSError:
                        pass
            else:
                for psm in (6, 11):
                    detections = _run_tesseract_cli(tess_bin, image_path, tess_dir, effective_lang, tsv_cfg, psm=psm)
                    if detections:
                        return detections
            return []

        try:
            import pytesseract  # type: ignore
            from PIL import Image  # type: ignore

            with Image.open(image_path) as img:
                for config in ("", "--psm 6", "--psm 11"):
                    tsv_data = pytesseract.image_to_data(img, lang=tess_lang, config=config)
                    detections = parse_tesseract_tsv(tsv_data)
                    if detections:
                        return detections
            return []
        except ImportError as exc:
            raise PluginWorkerError(
                "missing_ocr_backend",
                "Tesseract selected, but neither system `tesseract` CLI nor `pytesseract` is installed.",
            ) from exc
        except Exception as exc:
            raise PluginWorkerError("ocr_failed", f"pytesseract failed: {exc}") from exc


def _run_tesseract_cli(
    tess_bin: str,
    image_path: Path,
    tess_dir: Path,
    effective_lang: str,
    tsv_cfg: str,
    psm: Optional[int],
) -> List[OcrDetection]:
    """Run Tesseract CLI with TSV output and parse detections."""
    cmd = [
        tess_bin,
        str(image_path),
        "stdout",
        "--tessdata-dir",
        str(tess_dir),
        "-l",
        effective_lang,
    ]
    if psm is not None:
        cmd.extend(["--psm", str(psm)])
    cmd.append(tsv_cfg)
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        stderr = (proc.stderr or "").strip() or f"exit code {proc.returncode}"
        raise PluginWorkerError("ocr_failed", f"Tesseract CLI failed: {stderr}")
    detections = parse_tesseract_tsv(proc.stdout)
    if not detections:
        plain = (proc.stdout or "").strip()
        if plain and not plain.startswith("level\t"):
            img_w, img_h = read_image_dimensions(image_path)
            detections = [
                OcrDetection(
                    x=0.0,
                    y=0.0,
                    width=float(img_w),
                    height=float(img_h),
                    text=plain,
                    confidence=None,
                )
            ]
    return detections


def _prepare_small_crop_for_tesseract(
    image_path: Path,
    min_side: int = 240,
    max_scale: float = 3.0,
    pad: int = 20,
) -> Optional[Tuple[Path, float, int, int, int]]:
    """Upscale and pad small crops into a temp PNG so Tesseract can segment short text blocks."""
    try:
        from PIL import Image, ImageOps  # type: ignore
    except ImportError:
        return None
    try:
        with Image.open(image_path) as raw_img:
            orig_w, orig_h = raw_img.size
            if orig_w <= 0 or orig_h <= 0:
                return None
            if min(orig_w, orig_h) >= min_side and max(orig_w, orig_h) >= 320:
                return None
            scale = min(max_scale, max(1.0, float(min_side) / float(min(orig_w, orig_h))))
            new_w = max(1, int(round(orig_w * scale)))
            new_h = max(1, int(round(orig_h * scale)))
            img = raw_img.convert("RGB")
            if new_w != orig_w or new_h != orig_h:
                img = img.resize((new_w, new_h), Image.Resampling.BICUBIC)
            padded = ImageOps.expand(img, border=pad, fill=(255, 255, 255))
            fd, tmp_name = tempfile.mkstemp(prefix="photon-tess-", suffix=".png")
            os.close(fd)
            tmp_path = Path(tmp_name)
            padded.save(tmp_path)
            return tmp_path, scale, pad, orig_w, orig_h
    except Exception:
        return None


def _unscale_detections(
    detections: List[OcrDetection],
    scale: float,
    pad: int,
    orig_w: int,
    orig_h: int,
) -> List[OcrDetection]:
    """Map detections from an upscaled/padded image back into original image pixel bounds."""
    out: List[OcrDetection] = []
    safe_scale = scale if scale > 0.0 else 1.0
    for det in detections:
        x = max(0.0, (det.x - pad) / safe_scale)
        y = max(0.0, (det.y - pad) / safe_scale)
        w = max(1.0, min(float(orig_w) - x, det.width / safe_scale))
        h = max(1.0, min(float(orig_h) - y, det.height / safe_scale))
        out.append(OcrDetection(x=x, y=y, width=w, height=h, text=det.text, confidence=det.confidence))
    return out


def parse_tesseract_tsv(tsv_text: str) -> List[OcrDetection]:
    """Group Tesseract TSV word rows into line-level OCR detections."""
    lines: Dict[Tuple[str, str, str, str], Dict[str, Any]] = {}
    reader = csv.DictReader(io.StringIO(tsv_text), delimiter="\t")
    for row in reader:
        text = (row.get("text") or "").strip()
        if not text:
            continue
        try:
            left = float(row.get("left") or 0.0)
            top = float(row.get("top") or 0.0)
            width = float(row.get("width") or 0.0)
            height = float(row.get("height") or 0.0)
            conf_raw = float(row.get("conf") or -1.0)
        except ValueError:
            continue

        key = (
            row.get("page_num") or "0",
            row.get("block_num") or "0",
            row.get("par_num") or "0",
            row.get("line_num") or "0",
        )
        group = lines.get(key)
        if group is None:
            group = {
                "x0": left,
                "y0": top,
                "x1": left + width,
                "y1": top + height,
                "words": [],
                "confs": [],
            }
            lines[key] = group
        else:
            group["x0"] = min(group["x0"], left)
            group["y0"] = min(group["y0"], top)
            group["x1"] = max(group["x1"], left + width)
            group["y1"] = max(group["y1"], top + height)

        group["words"].append(text)
        if conf_raw >= 0.0:
            group["confs"].append(conf_raw / 100.0)

    detections: List[OcrDetection] = []
    for group in lines.values():
        joined = " ".join(group["words"]).strip()
        if not joined:
            continue
        confs = group["confs"]
        avg_conf = round(sum(confs) / len(confs), 4) if confs else None
        detections.append(
            OcrDetection(
                x=group["x0"],
                y=group["y0"],
                width=max(1.0, group["x1"] - group["x0"]),
                height=max(1.0, group["y1"] - group["y0"]),
                text=joined,
                confidence=avg_conf,
            )
        )
    return detections


class TranslateBackend:
    """Multi-provider translation dispatcher (Google Translate, AI Server, local Argos)."""

    GOOGLE_TRANSLATE_URL = "https://translate.googleapis.com/translate_a/single"
    DEFAULT_AI_BASE = "http://localhost:11434/v1"
    DEFAULT_AI_MODEL = "qwen2.5:7b"

    @staticmethod
    def _lang_name(code: str) -> str:
        names = {
            "auto": "the detected source language",
            "en": "English",
            "vi": "Vietnamese",
            "ja": "Japanese",
            "zh": "Chinese",
            "ko": "Korean",
            "fr": "French",
            "de": "German",
            "es": "Spanish",
            "ru": "Russian",
        }
        return names.get(code, code)

    @classmethod
    def translate_texts(
        cls,
        texts: Sequence[str],
        source_lang: str,
        target_lang: str,
        provider: str = "google",
        api_base: str = "",
        model: str = "",
        api_key: str = "",
        timeout_s: float = 20.0,
    ) -> List[str]:
        if not texts:
            return []
        src = (source_lang or "auto").strip().lower() or "auto"
        dst = (target_lang or "vi").strip().lower()
        if src != "auto" and src == dst:
            return list(texts)

        prov = (provider or "google").strip().lower()
        if prov in ("google", "google_translate"):
            return cls._translate_google(texts, src, dst, timeout_s=timeout_s)
        if prov in ("local_ai", "ai_server", "remote_ai", "openai", "ollama"):
            effective_key = "" if prov == "local_ai" else api_key
            return cls._translate_ai_server(
                texts,
                src,
                dst,
                api_base=api_base,
                model=model,
                api_key=effective_key,
                timeout_s=timeout_s,
            )
        if prov in ("argos", "local", "offline"):
            return cls._translate_argos(texts, src if src != "auto" else "en", dst)
        raise PluginWorkerError(
            "invalid_translate_provider",
            f"Unsupported translation provider `{provider}`.",
        )

    @classmethod
    def _translate_google_single(
        cls,
        text: str,
        src: str,
        dst: str,
        timeout_s: float,
    ) -> str:
        if not text.strip():
            return text
        params = urllib.parse.urlencode(
            {
                "client": "gtx",
                "sl": src or "auto",
                "tl": dst,
                "dt": "t",
                "q": text,
            }
        )
        req = urllib.request.Request(
            f"{cls.GOOGLE_TRANSLATE_URL}?{params}",
            headers={"User-Agent": "Mozilla/5.0"},
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout_s) as resp:
                raw = resp.read().decode("utf-8")
            payload = json.loads(raw)
        except urllib.error.HTTPError as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Google Translate HTTP {exc.code}: {exc.reason}",
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Google Translate request failed: {exc}",
            ) from exc
        except (ValueError, UnicodeDecodeError) as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Invalid Google Translate response: {exc}",
            ) from exc

        if not isinstance(payload, list) or not payload or not isinstance(payload[0], list):
            raise PluginWorkerError(
                "translate_failed",
                "Unexpected Google Translate response structure.",
            )
        parts: List[str] = []
        for seg in payload[0]:
            if isinstance(seg, list) and seg and isinstance(seg[0], str):
                parts.append(seg[0])
        return "".join(parts) if parts else text

    @classmethod
    def _translate_google(
        cls,
        texts: Sequence[str],
        src: str,
        dst: str,
        timeout_s: float = 20.0,
    ) -> List[str]:
        items = list(texts)
        if len(items) == 1:
            return [cls._translate_google_single(items[0], src, dst, timeout_s)]

        sep = "\n<<<PHOTON_SEG_9F2A>>>\n"
        joined = sep.join(items)
        if len(joined) <= 3500:
            translated = cls._translate_google_single(joined, src, dst, timeout_s)
            split_parts = re.split(r"\s*<<<PHOTON_SEG_9F2A>>>\s*", translated)
            if len(split_parts) == len(items):
                return [part.strip() if orig.strip() else orig for orig, part in zip(items, split_parts)]

        return [cls._translate_google_single(item, src, dst, timeout_s) for item in items]

    @staticmethod
    def _strip_code_fence(text: str) -> str:
        stripped = text.strip()
        if stripped.startswith("```"):
            lines = stripped.splitlines()
            if lines and lines[0].startswith("```"):
                lines = lines[1:]
            if lines and lines[-1].strip() == "```":
                lines = lines[:-1]
            return "\n".join(lines).strip()
        return stripped

    @classmethod
    def _call_ai_chat_completions(
        cls,
        url: str,
        model: str,
        api_key: str,
        messages: List[Dict[str, str]],
        timeout_s: float,
    ) -> str:
        body = json.dumps(
            {
                "model": model,
                "temperature": 0.1,
                "messages": messages,
            },
            ensure_ascii=False,
        ).encode("utf-8")
        headers: Dict[str, str] = {"Content-Type": "application/json"}
        if api_key.strip():
            headers["Authorization"] = f"Bearer {api_key.strip()}"
        req = urllib.request.Request(url, data=body, headers=headers, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=timeout_s) as resp:
                raw = resp.read().decode("utf-8")
            payload = json.loads(raw)
        except urllib.error.HTTPError as exc:
            detail = ""
            try:
                detail = exc.read().decode("utf-8", errors="ignore").strip()
            except Exception:
                pass
            suffix = f" ({detail[:200]})" if detail else ""
            raise PluginWorkerError(
                "translate_failed",
                f"AI server HTTP {exc.code}: {exc.reason}{suffix}",
            ) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Cannot reach AI server at `{url}`: {exc}",
            ) from exc
        except (ValueError, UnicodeDecodeError) as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Invalid JSON response from AI server: {exc}",
            ) from exc

        choices = payload.get("choices") if isinstance(payload, dict) else None
        if not isinstance(choices, list) or not choices:
            raise PluginWorkerError(
                "translate_failed",
                "AI server returned no `choices` in response.",
            )
        msg = choices[0].get("message") if isinstance(choices[0], dict) else None
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, str):
            raise PluginWorkerError(
                "translate_failed",
                "AI server response missing `choices[0].message.content`.",
            )
        return content.strip()

    @classmethod
    def _translate_ai_server(
        cls,
        texts: Sequence[str],
        src: str,
        dst: str,
        api_base: str = "",
        model: str = "",
        api_key: str = "",
        timeout_s: float = 30.0,
    ) -> List[str]:
        base = (api_base or cls.DEFAULT_AI_BASE).strip().rstrip("/")
        if not base:
            base = cls.DEFAULT_AI_BASE
        url = base if base.endswith("/chat/completions") else f"{base}/chat/completions"
        mdl = (model or cls.DEFAULT_AI_MODEL).strip() or cls.DEFAULT_AI_MODEL
        src_name = cls._lang_name(src)
        dst_name = cls._lang_name(dst)
        items = list(texts)

        if len(items) == 1:
            content = cls._call_ai_chat_completions(
                url,
                mdl,
                api_key,
                [
                    {
                        "role": "system",
                        "content": (
                            f"Translate the user's text from {src_name} to {dst_name}. "
                            "Preserve meaning and tone. Output ONLY the translated text."
                        ),
                    },
                    {"role": "user", "content": items[0]},
                ],
                timeout_s,
            )
            return [cls._strip_code_fence(content)]

        sys_prompt = (
            f"You are a precise translator. Translate each string in the input JSON array "
            f"from {src_name} to {dst_name}. Return ONLY a valid JSON array of strings "
            f"with the exact same length ({len(items)}) and order."
        )
        content = cls._call_ai_chat_completions(
            url,
            mdl,
            api_key,
            [
                {"role": "system", "content": sys_prompt},
                {"role": "user", "content": json.dumps(items, ensure_ascii=False)},
            ],
            timeout_s,
        )
        cleaned = cls._strip_code_fence(content)
        try:
            parsed = json.loads(cleaned)
            if isinstance(parsed, list) and len(parsed) == len(items):
                return [str(x) for x in parsed]
        except ValueError:
            pass

        # Fallback: translate items individually if batch JSON parsing did not match length.
        return [
            cls._translate_ai_server(
                [item],
                src,
                dst,
                api_base=api_base,
                model=model,
                api_key=api_key,
                timeout_s=timeout_s,
            )[0]
            for item in items
        ]

    @staticmethod
    def _translate_argos(
        texts: Sequence[str],
        source_lang: str,
        target_lang: str,
    ) -> List[str]:
        if not texts:
            return []
        src = (source_lang or "en").strip().lower()
        dst = (target_lang or "vi").strip().lower()
        if src == dst:
            return list(texts)

        try:
            import argostranslate.translate as argos_translate  # type: ignore
        except ImportError as exc:
            raise PluginWorkerError(
                "missing_translate_backend",
                "Local translation requires Python package `argostranslate` with an installed "
                f"`{src}->{dst}` language package (or switch Translator to `Google Translate` / `AI Model`).",
            ) from exc

        try:
            installed = argos_translate.get_installed_languages()
            src_lang_obj = next((lang for lang in installed if lang.code == src), None)
            dst_lang_obj = next((lang for lang in installed if lang.code == dst), None)
            if src_lang_obj is None or dst_lang_obj is None:
                raise PluginWorkerError(
                    "missing_translate_backend",
                    f"Argos Translate does not have `{src} -> {dst}` installed locally. "
                    "Install the language pack via `argospm install translate-"
                    f"{src}_{dst}` or switch Translator to `Google Translate`.",
                )
            translation = src_lang_obj.get_translation(dst_lang_obj)
            if translation is None:
                raise PluginWorkerError(
                    "missing_translate_backend",
                    f"No offline Argos translation route installed for `{src} -> {dst}`.",
                )
            return [str(translation.translate(text)) for text in texts]
        except PluginWorkerError:
            raise
        except Exception as exc:
            raise PluginWorkerError(
                "translate_failed",
                f"Translation failed for `{src} -> {dst}`: {exc}",
            ) from exc


class OcrTranslateWorker:
    """Stateful NDJSON worker coordinating OCR, translation, and cancellation."""

    def __init__(
        self,
        emit_fn: Optional[Callable[[Dict[str, Any]], None]] = None,
        ocr_backend: Optional[OcrBackend] = None,
        translate_backend: Optional[TranslateBackend] = None,
    ) -> None:
        self._emit_lock = threading.Lock()
        self._cancel_lock = threading.Lock()
        self._cancelled_jobs: set[str] = set()
        self._threads: List[threading.Thread] = []
        self._emit_fn = emit_fn or self._default_emit
        self.ocr_backend = ocr_backend or OcrBackend()
        self.translate_backend = translate_backend or TranslateBackend()

    @staticmethod
    def _default_emit(payload: Dict[str, Any]) -> None:
        sys.stdout.write(json.dumps(payload, ensure_ascii=False) + "\n")
        sys.stdout.flush()

    def emit(self, payload: Dict[str, Any]) -> None:
        with self._emit_lock:
            self._emit_fn(payload)

    def mark_cancelled(self, job_id: str) -> None:
        with self._cancel_lock:
            self._cancelled_jobs.add(job_id)

    def is_cancelled(self, job_id: str) -> bool:
        with self._cancel_lock:
            return job_id in self._cancelled_jobs

    def check_cancelled(self, job_id: str) -> None:
        if self.is_cancelled(job_id):
            raise JobCancelledError(job_id)

    def emit_progress(self, job_id: str, percent: float, stage: str, message: str) -> None:
        self.emit(
            {
                "type": "progress",
                "schema_version": SCHEMA_VERSION,
                "job_id": job_id,
                "progress": {
                    "percent": float(percent),
                    "stage": stage,
                    "message": message,
                },
            }
        )

    def emit_error(self, job_id: Optional[str], code: str, message: str) -> None:
        self.emit(
            {
                "type": "error",
                "schema_version": SCHEMA_VERSION,
                "job_id": job_id,
                "code": code,
                "message": message,
            }
        )

    def handle_request(self, req: Dict[str, Any], async_exec: bool = True) -> None:
        req_type = req.get("type")
        if req_type == "cancel":
            job_id = req.get("job_id")
            if isinstance(job_id, str) and job_id:
                self.mark_cancelled(job_id)
            return

        if req_type not in ("invoke_action", "run", "warmup", "unload"):
            self.emit_error(
                req.get("job_id"),
                "invalid_request",
                f"Unsupported request type `{req_type}`",
            )
            return

        job_id = req.get("job_id")
        if not isinstance(job_id, str) or not job_id:
            self.emit_error(None, "invalid_request", "Missing required `job_id`")
            return

        if async_exec:
            thread = threading.Thread(
                target=self._execute_job_safe,
                args=(req,),
                name=f"ocr-translate-{job_id}",
                daemon=True,
            )
            self._threads = [t for t in self._threads if t.is_alive()]
            self._threads.append(thread)
            thread.start()
        else:
            self._execute_job_safe(req)

    def wait_all(self, timeout: Optional[float] = None) -> None:
        for thread in list(self._threads):
            thread.join(timeout=timeout)

    def _execute_job_safe(self, req: Dict[str, Any]) -> None:
        job_id = str(req["job_id"])
        try:
            self._execute_job(req)
        except PluginWorkerError as exc:
            self.emit_error(job_id, exc.code, exc.message)
        except Exception as exc:
            self.emit_error(job_id, "internal_error", f"Unexpected worker failure: {exc}")

    def _execute_job(self, req: Dict[str, Any]) -> None:
        req_type = req["type"]
        job_id = str(req["job_id"])
        params = req.get("params") if isinstance(req.get("params"), dict) else {}

        if req_type == "warmup":
            preferred_engine = str(params.get("ocr_model") or "")
            source_lang_param = str(params.get("source_language") or "auto")
            self.emit_progress(job_id, 15.0, "warmup", "Loading OCR engine...")
            engine_used = self.ocr_backend.warmup(preferred_engine, source_lang_param)
            self.emit_progress(job_id, 100.0, "ready", f"Ready ({engine_used})")
            self.emit(
                {
                    "type": "action_result",
                    "schema_version": SCHEMA_VERSION,
                    "job_id": job_id,
                    "result": {
                        "notice": {"message": f"OCR engine ready ({engine_used}).", "tone": "info"},
                    },
                }
            )
            return

        if req_type == "unload":
            model_ids = req.get("model_ids") if isinstance(req.get("model_ids"), list) else []
            self.ocr_backend.unload(model_ids)
            self.emit(
                {
                    "type": "action_result",
                    "schema_version": SCHEMA_VERSION,
                    "job_id": job_id,
                    "result": {
                        "notice": {"message": "OCR models unloaded.", "tone": "info"},
                    },
                }
            )
            return

        if req_type == "invoke_action":
            context = req.get("context") if isinstance(req.get("context"), dict) else {}
            snapshot = context.get("snapshot") if isinstance(context.get("snapshot"), dict) else None
            geometry = context.get("geometry") if isinstance(context.get("geometry"), dict) else None
            file_paths = context.get("file_paths") if isinstance(context.get("file_paths"), list) else []
            image_path_str = None
            if snapshot and isinstance(snapshot.get("path"), str) and snapshot.get("path"):
                image_path_str = snapshot["path"]
            elif file_paths and isinstance(file_paths[0], str) and file_paths[0]:
                image_path_str = file_paths[0]
            mode_raw = str(params.get("mode", "translate")).strip().lower()
            operation = "ocr" if mode_raw == "ocr" else "translate"
        else:
            snapshot = req.get("snapshot") if isinstance(req.get("snapshot"), dict) else None
            geometry = req.get("geometry") if isinstance(req.get("geometry"), dict) else None
            image_path_str = snapshot.get("path") if snapshot else None
            op_raw = str(req.get("operation", params.get("mode", "ocr_translate"))).strip().lower()
            operation = "ocr" if op_raw == "ocr" else "translate"

        if not image_path_str:
            raise PluginWorkerError(
                "missing_image_input",
                "Action context provided neither `context.snapshot.path` nor `context.file_paths[0]`.",
            )

        image_path = Path(image_path_str)
        if not image_path.is_file():
            raise PluginWorkerError(
                "missing_image_input",
                f"Input image path does not exist: {image_path}",
            )

        source_lang_param = str(params.get("source_language", "auto")).strip().lower() or "auto"
        target_lang_param = str(params.get("target_language", "none")).strip().lower()
        if target_lang_param in ("", "none", "off", "disabled"):
            operation = "ocr"
        preferred_engine = str(params.get("ocr_model", "")).strip().lower()

        self.check_cancelled(job_id)
        self.emit_progress(job_id, 15.0, "ocr", "Running local OCR…")

        image_w, image_h = read_image_dimensions(image_path)
        engine_used, detections = self.ocr_backend.run_ocr(
            image_path=image_path,
            source_language=source_lang_param,
            preferred_engine=preferred_engine,
        )

        self.check_cancelled(job_id)

        geometry_source = (
            geometry.get("source")
            if isinstance(geometry, dict) and isinstance(geometry.get("source"), dict)
            else None
        )

        ocr_blocks: List[Dict[str, Any]] = []
        detected_langs: List[str] = []
        for det in detections:
            lang = (
                detect_script_language(det.text)
                if source_lang_param == "auto"
                else source_lang_param
            )
            detected_langs.append(lang)
            block_obj: Dict[str, Any] = {
                "rect": map_pixel_box_to_source_rect(det, image_w, image_h, geometry_source),
                "text": det.text,
                "language": lang,
            }
            if det.confidence is not None:
                block_obj["confidence"] = det.confidence
            ocr_blocks.append(block_obj)

        resolved_source_lang = (
            source_lang_param
            if source_lang_param != "auto"
            else (detected_langs[0] if detected_langs else "auto")
        )

        translations: List[Dict[str, Any]] = []
        if operation != "ocr" and ocr_blocks:
            self.emit_progress(job_id, 65.0, "translate", "Translating recognized regions…")
            self.check_cancelled(job_id)

            # Group translation requests per detected source language when source_language == "auto".
            translated_texts: List[str] = [""] * len(ocr_blocks)
            indices_by_lang: Dict[str, List[int]] = {}
            for idx, blk in enumerate(ocr_blocks):
                blk_lang = str(blk.get("language") or resolved_source_lang or "en")
                indices_by_lang.setdefault(blk_lang, []).append(idx)

            translate_provider = str(params.get("translate_provider", "google")).strip().lower() or "google"
            translate_api_base = str(params.get("translate_api_base", "")).strip()
            translate_model = str(params.get("translate_model", "")).strip()
            translate_api_key = str(params.get("translate_api_key", "")).strip()

            for blk_lang, indices in indices_by_lang.items():
                batch_inputs = [ocr_blocks[i]["text"] for i in indices]
                batch_outputs = self.translate_backend.translate_texts(
                    batch_inputs,
                    source_lang=blk_lang,
                    target_lang=target_lang_param,
                    provider=translate_provider,
                    api_base=translate_api_base,
                    model=translate_model,
                    api_key=translate_api_key,
                )
                for pos, out_text in zip(indices, batch_outputs):
                    translated_texts[pos] = out_text

            self.check_cancelled(job_id)

            for idx, blk in enumerate(ocr_blocks):
                translations.append(
                    {
                        "block_index": idx,
                        "source_text": blk["text"],
                        "translated_text": translated_texts[idx],
                        "source_language": blk.get("language"),
                        "target_language": target_lang_param,
                    }
                )

        self.emit_progress(job_id, 100.0, "done", "Completed")

        region_result = {
            "operation": "ocr" if operation == "ocr" else "ocr_translate",
            "ocr_blocks": ocr_blocks,
            "translations": translations,
            "source_language": resolved_source_lang,
            "target_language": None if operation == "ocr" else target_lang_param,
        }

        if req_type == "invoke_action":
            count = len(ocr_blocks)
            if count == 0:
                notice_msg = f"No text detected ({engine_used})."
                notice_tone = "warning"
            elif operation == "ocr":
                notice_msg = f"Detected {count} text block(s) via {engine_used}."
                notice_tone = "success"
            else:
                notice_msg = (
                    f"Detected and translated {count} text block(s) "
                    f"({resolved_source_lang} -> {target_lang_param}, {engine_used})."
                )
                notice_tone = "success"

            self.emit(
                {
                    "type": "action_result",
                    "schema_version": SCHEMA_VERSION,
                    "job_id": job_id,
                    "result": {
                        "notice": {"message": notice_msg, "tone": notice_tone},
                        "inspector_sections": [],
                        "text_blocks": [],
                        "param_patches": {},
                        "region_result": region_result,
                    },
                }
            )
        else:
            self.emit(
                {
                    "type": "result",
                    "schema_version": SCHEMA_VERSION,
                    "job_id": job_id,
                    "result": region_result,
                }
            )


def main(stdin: Optional[Iterable[str]] = None) -> int:
    worker = OcrTranslateWorker()
    stream = sys.stdin if stdin is None else stdin
    for raw_line in stream:
        line = raw_line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError as exc:
            worker.emit_error(None, "invalid_json", f"Invalid NDJSON request: {exc}")
            continue
        if not isinstance(req, dict):
            worker.emit_error(None, "invalid_request", "Request line must be a JSON object")
            continue
        worker.handle_request(req, async_exec=True)

    worker.wait_all()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
