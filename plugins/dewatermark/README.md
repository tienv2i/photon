# Photon Dewatermark Plugin (`photon.dewatermark`)

Multi-app local watermark and Gemini logo removal plugin for **Photon Image Viewer**, **Photon Image Manager**, and **Photon Image Editor**.

## Modes

- **Gemini (`gemini`)**: Lossless **Reverse Alpha Blending** (`original = (watermarked - alpha * 255) / (1 - alpha)`) using bundled real Gemini `48×48` (`assets/bg_48.png`, 32px margin) and `96×96` (`assets/bg_96.png`, 64px margin for images `> 1024×1024`) sparkle alpha maps, with multi-method watermark detection and optional `Force Remove`.
- **General (`normal`)**: Local watermark/logo removal using `lama_fp16.onnx` via `onnxruntime` (placed in `models/` or `PHOTON_SHARED_MODELS_DIR`) when available, falling back to OpenCV Telea (`cv2.inpaint`) or Pillow + NumPy harmonic diffusion.

## App Workflows

- **Image Viewer** (`viewer.image_action`):
  - Right-click canvas (`Remove Watermark`) or Workspace menu opens the `Dewatermark` right-sidebar panel.
  - **Overwrite** *(default)*: Backs up the original file as `<file>.bak` (only when `.bak` does not yet exist), atomically overwrites the active file, and returns `reload_active_file: true` so Viewer reloads immediately.
  - **Save Alongside**: Saves a non-overwriting `<stem>_clean.png` next to the source and returns `auto_open_output: true` so Viewer opens the new image immediately.
- **Image Manager** (`manager.entry_action.v1`): Batch processes selected images (`context.file_paths`) into non-overwriting `<stem>_clean.png` files (or in-place with `.bak` when `output_mode=overwrite`).
- **Image Editor** (`editor.document_action.v1`): Processes `context.snapshot.path` into a temporary RGBA PNG and returns `import_layer_paths`.

## Dependencies

Built-in Reverse Alpha Blending requires `pillow` and `numpy`; `opencv-python` improves detection accuracy and Telea inpainting fallback; `onnxruntime` enables optional `lama_fp16.onnx`:

```bash
pip install pillow numpy opencv-python onnxruntime
```

## Testing

```bash
python3 -m unittest discover -s plugins/dewatermark -p "test_*.py" -v
```
