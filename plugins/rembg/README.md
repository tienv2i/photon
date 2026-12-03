# Photon Remove Background Plugin (`photon.rembg`)

Multi-app local AI background removal plugin with optional solid-color background fill for **Photon Image Viewer**, **Photon Image Manager**, and **Photon Image Editor**.

## Features & App Workflows

- **Background Fill (`background_fill`)**:
  - `transparent` *(default)*: RGBA cutout with alpha channel preserved.
  - `white`, `black`, or `custom` (`fill_color`, `#RRGGBB` with interactive color picker): composites the cutout cleanly over a solid color background.
- **Image Viewer** (`viewer.image_action`):
  - Right-click canvas (`Remove Background`) or Workspace menu opens the dedicated `Remove Background` right-sidebar panel.
  - **Overwrite** *(default)*: Backs up the original file as `<file>.bak` (only when `.bak` does not yet exist), atomically overwrites the active file, and returns `reload_active_file: true` so Viewer reloads immediately. *(For `.jpg`/`.jpeg` with `transparent` fill, saves `<stem>_nobg.png` and auto-opens it because JPEG has no alpha channel.)*
  - **Save Alongside**: Saves a non-overwriting `<stem>_nobg.png` next to the source and returns `auto_open_output: true` so Viewer opens the new image immediately.
- **Image Manager** (`manager.entry_action.v1`): Batch processes selected images (`context.file_paths`) into non-overwriting `<stem>_nobg.png` files and returns `open_paths`.
- **Image Editor** (`editor.document_action.v1`): Processes the active document snapshot (`context.snapshot.path`) into an RGBA PNG layer and returns `import_layer_paths`.

## Models & Runtime

- Uses `photon_ai.SingleActiveModelCache(max_models=1)` so switching between `u2net`, `isnet-general-use`, `birefnet-general`, and `u2net_human_seg` unloads the previous ONNX session before loading the next.
- Persistent keep-warm NDJSON loop (`lazy_init: true`, `keep_warm: true`, `idle_shutdown_ms: 300000`).

## Dependencies

```bash
pip install rembg onnxruntime pillow
```

## Testing

```bash
python3 -m unittest discover -s plugins/rembg -p "test_*.py" -v
```
