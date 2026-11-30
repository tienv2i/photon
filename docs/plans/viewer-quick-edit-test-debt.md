# Test Debt — Quick Edit / Export / Print & Dialog Scaling

> Running ledger of checks that are **known to be outstanding** for the current working tree.
> Nothing in this file is a claim that verification passed; it is the opposite — each entry is
> work that still needs doing before the feature can be called verified.
>
> Session policy (user directive, 2026-11-30): the agent does **not** self-test the GUI. All
> interactive verification is the user's. Everything here is either automation the user must run
> or a manual checklist item.

## 1. What *has* been verified

| Check | Command | Result |
|---|---|---|
| L3 dependency gates | `python3 scripts/check_deps.py` | PASS (18 crates) |
| L3 fmt / clippy / tests | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | PASS |
| L2 unit tests | `cargo test -p comp-egui-kit -p comp-image` (in `photon-framework`) | PASS (60 + 17) |
| L2 fmt / clippy | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| Dev install | `just install-dev viewer --with-headless` | PASS (`target/debug` linked to `~/.local/bin/photon-image-viewer-dev`) |
| Headless export PNG | `photon-image-viewer-headless-dev <img> --export out.png` | PASS — `1280×960` |
| Headless export PDF | `--rotate 90 --crop 0.1,0.1,0.5,0.5 --export out.pdf` | PASS — valid 1-page PDF, `MediaBox` present |

## 2. Automation still to run

- [ ] `python3 scripts/verify_viewer_quick_edit_export.py` — headless export png/rotate/crop/
      resize/pdf/printers + GUI IPC edit stack, undo/redo/reset, export, print, sidebar + dialog
      semantic nodes. Re-run after the binding/preset rework: the panel changed
      `ViewerQuickActionId::QuickEdit`, `ViewerUiState::show_quick_edit_panel`, the crop/resize
      sections, and the `export_dialog` staging path — all of which that script touches.
- [ ] `python3 scripts/verify_viewer_ocr_translate.py` — regression guard; the sidebar panel list
      and `ViewerUiState` gained a field.
- [ ] `python3 scripts/verify_phase5_glow_tiled_lod.py` — canvas paint branch was touched by the
      edited-preview path.

## 3. Manual GUI checks the user owns

### 3.1 Quick Edit panel layout (the originally reported bug)

- [ ] Crop section: the `Crop` heading, its `Enable crop` checkbox, `X`/`Y` offsets, the three
      binding rows, the nine ratio presets and the `Apply Crop` / `Cancel` row must never overlap
      at the default 276 pt sidebar width.
- [ ] Resize section: `LoRA [1024 | 768]` segmented control, the nine bucket buttons, the
      `Filter` row, `Apply Resize` / `Cancel` — no overlap, no horizontal clipping.
- [ ] Transform row: seven icon buttons (rotate CCW/CW/180, flip H/V, undo, redo) must fit on one
      row and each icon must be legible at all four `Toolbar Icon Size` settings.
- [ ] Verify that clicking a transform icon applies immediately (no `Apply` needed) and that
      `Undo` / `Redo` in that row reverse it.

### 3.2 Width / Height / Ratio binding

- [ ] Exactly two of the three locks are ever engaged; clicking a third lock swaps which field is
      free rather than leaving one or three engaged.
- [ ] Locking `Ratio` freezes the aspect the box has at that moment.
- [ ] Typing in the free field moves the other locked field and the ratio text.
- [ ] Unit switching `px → cm → mm → in → pt` keeps the same physical box.
- [ ] Ratio text accepts `16:9`, `1/2`, `0.2`, `4 ÷ 3`, `1.5`; a malformed value (`16:`) turns the
      field into the danger colour and leaves the previous ratio alone.

### 3.3 LoRA presets

- [ ] `1024` tier shows exactly: 1024², 1152×896, 896×1152, 1216×832, 832×1216, 1344×768,
      768×1344, 1408×704, 704×1408.
- [ ] `768` tier shows exactly: 768², 896×640, 640×896, 960×640, 640×960, 1024×576, 576×1024,
      1088×512, 512×1088.
- [ ] A source smaller than a bucket hides that bucket (no upscale offered), and the strip is never
      empty.
- [ ] Applying a bucket produces exactly that pixel size in the exported file.

### 3.4 Dialog vs title bar on a shrinking window

- [ ] Open `Settings`, then shrink the window slowly to its minimum. The title-bar frame and the
      dialog frame must stay concentric — the dialog must shrink with the window instead of
      keeping its old width and sliding out of the title bar.
- [ ] Same for `Export / Print` and the Quick Edit `Export` modal.
- [ ] Switch Settings tabs while the window is small: the dialog's top-left corner must not jump.
- [ ] Restore the window to a large size: the dialog must grow back inside the margins without a
      one-frame flicker.
- [ ] Bottom-right resize grip still clamps at the viewport margin.

### 3.5 Debug-only title bar size readout

- [ ] The `-dev` build's title bar ends with `[W × H]` (physical window pixels) and updates while
      dragging the window edge.
- [ ] A `--release` build shows **no** size suffix.

### 3.6 Quick Edit quick action

- [ ] `Quick Edit` appears in `Settings → Quick Actions` on both sides, with the crop icon.
- [ ] Dragging it into the toolbar shows an icon button whose tooltip is `Quick Edit Panel (Q)`
      and whose active state tracks the panel.
- [ ] Clicking it toggles the panel and closes `Color & Light` (they are mutually exclusive).
- [ ] The `Q` shortcut, the `View` menu entry and the toolbar button stay in sync.
- [ ] `Edit Image (E)` (companion editor) and `Quick Edit (Q)` are distinct entries and do not
      shadow each other.

### 3.7 Behavioural invariants

- [ ] Quick Edit is disabled (with the explanatory sentence) in Dual / Manhwa modes and for
      container entries (`.cbz`, `.zip`, `.pdf`).
- [ ] An external stack change (`viewerctl edit undo`) clears the staged draft.
- [ ] `Apply Crop` commits only the crop; `Apply Resize` commits only the resize; one tool's
      staged values never leak into the other.
- [ ] The canvas preview updates off-thread and the panel shows `Rendering preview…` meanwhile.
- [ ] `Reset All` clears the committed stack and the staged draft.
- [ ] Exporting after applying steps writes the *edited* size, not the source size.
- [ ] Print → `Save as PDF` works with no CUPS installed; with CUPS absent the printer list is
      hidden entirely.
- [ ] The source file is never modified by any Quick Edit / Export / Print path.

## 4. Known gaps in this working tree

- Color & Light is plumbed to export/print through `ViewerEditRequest::color`, but the GUI still
  sends `color: None` from every call site; only an explicit `color` DTO bakes adjustments in. The
  session `ColorAdjustParams` live in the GUI app, not in `ViewerCore`, so an export currently
  omits colour unless the caller fills the field. Decide: move the params into core, or keep
  colour preview-only and say so in the Export dialog.
- `EditTool::Transform` and its helpers are retained but unused (marks `#[allow(dead_code)]`);
  remove them if no caller ever classifies committed ops.
