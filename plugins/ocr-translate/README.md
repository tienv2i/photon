# Photon OCR & Translate Plugin (`photon.ocr-translate`)

Independent, Viewer-exclusive (`"apps": ["viewer"]`) declarative plugin providing local offline OCR and text translation for **Photon Image Viewer**.

## Features

- **Viewer-only isolation**: Ignored by Image Manager and Image Editor (`"apps": ["viewer"]`).
- **Declarative UI contributions**:
  - Right sidebar panel (`ocr_translate`) with `region_select` tool (`Scan Selection`) and full-page action (`Scan Full Page`).
  - Toolbar quick action (`T`), canvas right-click menu entry, and panel options popover (`Show OCR Overlay`, `Show Translation Overlay`, `Fit Text Inside Boxes`, `Plugin & Model Settings…`).
- **Local OCR backends** (lazy-loaded on first job):
  - `rapidocr` (`rapidocr_onnxruntime` or `rapidocr`)
  - `paddleocr`
  - `tesseract` (system `tesseract` CLI or `pytesseract`)
- **Local translation backend**:
  - `argostranslate` (with installed offline language packages such as `en->vi`, `ja->en`, etc.)
  - When `Mode` is set to `OCR Only`, no translation backend is required.

## Installation

Install into Photon's default user plugin directory or point `PHOTON_PLUGIN_DIRS` at this directory's parent:

```bash
mkdir -p "${XDG_DATA_HOME:-$HOME/.local/share}/photon/plugins"
ln -s "$(pwd)/plugins/ocr-translate" "${XDG_DATA_HOME:-$HOME/.local/share}/photon/plugins/ocr-translate"
```

Or run directly with:

```bash
PHOTON_PLUGIN_DIRS="$(pwd)/plugins" photon-image-viewer
```

## Optional Local Python / System Backends

Install whichever local OCR/translation engine you prefer:

```bash
# Fast ONNX OCR + offline translation:
pip install rapidocr_onnxruntime argostranslate

# Or install system Tesseract OCR:
# Ubuntu/Debian: sudo apt install tesseract-ocr
# Arch Linux:    sudo pacman -S tesseract
```

## Testing

```bash
python3 -m unittest discover -s plugins/ocr-translate -p "test_*.py"
```
