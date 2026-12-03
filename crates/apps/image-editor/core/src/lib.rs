//! Pure non-GUI `AppCore` domain actor for `photon-image-editor`.
//!
//! Single authoritative owner of open documents, sparse CoW `TiledSurface` / `TiledMask` layer
//! storage, deterministic W3C Straight RGBA8 compositing, metadata + tile-delta Undo/Redo with
//! RAM/step budgets and gesture coalescing, and image decoding via `comp-image`.

pub mod blend;
pub mod brush;
pub mod compositor;
pub mod document;
pub mod history;
pub mod io;
pub mod pyramid;
pub mod selection;
#[cfg(test)]
mod tests;
pub mod tile;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use comp_image::{
    DecodeBudget, DecodeLimits, EditResample, ImageCodecError, decode_image_with_budget,
    resize_rgba8_buffer,
};
use comp_open::{
    SUPPORTED_IMAGE_SPECS, all_supported_extensions, is_openraster_extension, is_openraster_magic,
    sniff_format_from_magic,
};
use editor_protocol::{
    DocumentId, EditorCommand, EditorConfig, EditorDiagnostics, EditorEvent, EditorQuery,
    EditorResample, EditorState, Guide, LayerEditTarget, LayerId, LayerMaskMode, protocol_schemas,
};
use fw_protocol::{CommandResponse, CommandStatus, Envelope, ProtocolError};
use fw_runtime::{AppCore, RuntimeContext};
use serde_json::json;

pub use blend::{
    blend_channel, composite_layers_range_onto, composite_pixel_straight, composite_rect_layers,
    composite_single_layer_onto,
};
pub use brush::{
    ActiveStrokeSession, StrokeTarget, append_live_brush_points, begin_live_brush_stroke,
    build_falloff_lut, cancel_live_brush_stroke, commit_live_brush_stroke, sample_document_color,
};
pub use compositor::{
    CancelToken, CompositeTileKey, CpuCompositeCache, CpuCompositeStats, GPU_TILE_CONTENT_PX,
    GPU_TILE_GUARD_PX, GPU_TILE_SIZE_PX, OVERVIEW_MAX_SIDE_PX, OverviewSubrectData,
    PaddedGpuTileData, build_level_dims, build_padded_gpu_tile_rgba,
    build_padded_gpu_tile_rgba_snapshot, build_padded_gpu_tiles_batch_snapshot,
    composite_overview_rgba, composite_overview_rgba_snapshot, composite_overview_subrect_rgba,
    composite_overview_subrect_rgba_snapshot, compute_overview_size, dirty_tiles_canvas_rect,
    render_document_preview_rgba,
};
pub use document::{
    CachedLayerThumb, DirtyTileTracker, DocumentRenderSnapshot, EditorDocument,
    EditorDocumentStore, LAYER_THUMB_SIZE_PX, Layer, LayerContent, LayerMetadata,
    SharedDocumentStore, StoreRamMetrics, fetch_layer_mask_preview, fetch_layer_mask_thumbnail,
    fetch_layer_thumbnail, new_shared_document_store,
};
pub use history::{DocumentHistory, HistoryOp, HistoryRecord};
pub use pyramid::{TileMipCache, composite_layers_range_lod_onto, composite_rect_layers_lod};
pub use selection::{
    ContourCache, ContourSegments, MaskedPixelWriter, MaskedWriteError, SelectionMask,
    SelectionReader, apply_masked_write, apply_selection_alpha, select_magic_wand_mask,
    snap_magnetic_segment,
};
pub use tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_PIXELS, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, MaskTileEntry,
    TileCoord, TileEntry, TiledMask, TiledSurface, pixel_to_tile,
};

pub type RepaintHook = Arc<dyn Fn() + Send + Sync>;
pub type WindowFocusHook = Arc<dyn Fn(Option<String>) + Send + Sync>;
pub type DiagnosticsSlot = Arc<Mutex<EditorDiagnostics>>;

#[derive(Debug, Clone)]
pub struct ClipboardRasterPayload {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

pub type SharedClipboardSlot = Arc<RwLock<Option<ClipboardRasterPayload>>>;

pub fn new_shared_clipboard_slot() -> SharedClipboardSlot {
    Arc::new(RwLock::new(None))
}

pub fn set_shared_clipboard_rgba8(
    slot: &SharedClipboardSlot,
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
) -> bool {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba8.len() < expected {
        return false;
    }
    if let Ok(mut guard) = slot.write() {
        *guard = Some(ClipboardRasterPayload {
            width,
            height,
            rgba8,
        });
        true
    } else {
        false
    }
}

pub fn copy_active_layer_to_clipboard(
    doc_store: &SharedDocumentStore,
    clipboard_slot: &SharedClipboardSlot,
    doc_id: DocumentId,
) -> Result<(ClipboardRasterPayload, String), String> {
    let guard = doc_store
        .read()
        .map_err(|_| "document store lock poisoned".to_owned())?;
    let doc = guard
        .get(doc_id)
        .ok_or_else(|| "no active document".to_owned())?;
    let layer_id = doc
        .active_layer_id
        .ok_or_else(|| "no active layer selected".to_owned())?;
    let layer = doc
        .layers
        .iter()
        .find(|l| l.meta.id == layer_id)
        .ok_or_else(|| "active layer not found".to_owned())?;
    let surface = layer
        .raster_surface()
        .ok_or_else(|| "active layer is not a raster layer".to_owned())?;
    let (width, height, rgba8) = if let Some(sel) = doc.selection() {
        let region = sel
            .bounds_px()
            .and_then(|b| {
                let r = [
                    b[0].max(0),
                    b[1].max(0),
                    b[2].min(doc.canvas_width as i32),
                    b[3].min(doc.canvas_height as i32),
                ];
                (r[0] < r[2] && r[1] < r[3]).then_some(r)
            })
            .ok_or_else(|| "selection is empty".to_owned())?;
        let (w, h) = (
            (region[2] - region[0]) as u32,
            (region[3] - region[1]) as u32,
        );
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        let (ox, oy) = (
            i64::from(layer.meta.offset_x),
            i64::from(layer.meta.offset_y),
        );
        for y in region[1]..region[3] {
            for x in region[0]..region[2] {
                let px = surface.get_pixel(i64::from(x) - ox, i64::from(y) - oy);
                let off =
                    (((y - region[1]) as usize) * (w as usize) + (x - region[0]) as usize) * 4;
                out[off..off + 4].copy_from_slice(&px);
            }
        }
        apply_selection_alpha(sel, region, &mut out);
        if out.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            return Err("selection contains no non-transparent pixels to copy".to_owned());
        }
        (w, h, out)
    } else {
        let Some((_, _, width, height, rgba8)) = surface.to_bounded_rgba8() else {
            return Err("active layer has no non-transparent pixels to copy".to_owned());
        };
        (width, height, rgba8)
    };
    let payload = ClipboardRasterPayload {
        width,
        height,
        rgba8,
    };
    if let Ok(mut cb) = clipboard_slot.write() {
        *cb = Some(payload.clone());
    }
    Ok((payload, layer.meta.name.clone()))
}

pub fn copy_merged_document_to_clipboard(
    doc_store: &SharedDocumentStore,
    clipboard_slot: &SharedClipboardSlot,
    doc_id: DocumentId,
) -> Result<ClipboardRasterPayload, String> {
    let guard = doc_store
        .read()
        .map_err(|_| "document store lock poisoned".to_owned())?;
    let doc = guard
        .get(doc_id)
        .ok_or_else(|| "no active document".to_owned())?;
    let mut region = [
        0,
        0,
        doc.canvas_width.max(1) as i32,
        doc.canvas_height.max(1) as i32,
    ];
    if let Some(sel) = doc.selection() {
        let b = sel
            .bounds_px()
            .ok_or_else(|| "selection is empty".to_owned())?;
        region = [
            b[0].max(0),
            b[1].max(0),
            b[2].min(region[2]),
            b[3].min(region[3]),
        ];
        if region[0] >= region[2] || region[1] >= region[3] {
            return Err("selection is empty".to_owned());
        }
    }
    let w = (region[2] - region[0]) as u32;
    let h = (region[3] - region[1]) as u32;
    let byte_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "document too large to copy merged".to_owned())?;
    let mut out = vec![0u8; byte_len];
    doc.composite_rect(region[0], region[1], w, h, &mut out);
    if let Some(sel) = doc.selection() {
        apply_selection_alpha(sel, region, &mut out);
    }
    let payload = ClipboardRasterPayload {
        width: w,
        height: h,
        rgba8: out,
    };
    if let Ok(mut cb) = clipboard_slot.write() {
        *cb = Some(payload.clone());
    }
    Ok(payload)
}

#[derive(Debug, Clone)]
pub enum EditorCoreCustom {
    UiActionComplete,
    SyncStoreState,
}

#[derive(Clone)]
pub struct EditorCoreOptions {
    pub config: EditorConfig,
    pub doc_store: SharedDocumentStore,
    pub clipboard_slot: SharedClipboardSlot,
    pub diagnostics: DiagnosticsSlot,
    pub repaint_hook: Option<RepaintHook>,
    pub focus_hook: Option<WindowFocusHook>,
}

impl Default for EditorCoreOptions {
    fn default() -> Self {
        Self {
            config: EditorConfig::default(),
            doc_store: new_shared_document_store(),
            clipboard_slot: new_shared_clipboard_slot(),
            diagnostics: Arc::new(Mutex::new(EditorDiagnostics::default())),
            repaint_hook: None,
            focus_hook: None,
        }
    }
}

pub struct EditorCore {
    config: EditorConfig,
    state: EditorState,
    doc_store: SharedDocumentStore,
    clipboard_slot: SharedClipboardSlot,
    diagnostics: DiagnosticsSlot,
    repaint_hook: Option<RepaintHook>,
    focus_hook: Option<WindowFocusHook>,
    layer_ram_budget_override: Option<u64>,
    next_doc_id: u64,
    next_layer_id: u64,
    next_guide_id: u64,
    next_untitled_idx: u64,
}

struct LoadedLayerStack {
    path: PathBuf,
    width: u32,
    height: u32,
    background: Option<[u8; 3]>,
    background_visible: bool,
    layers: Vec<Layer>,
    saved_selections: Vec<selection::SavedSelection>,
}

fn parse_hex_rgb_or(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    let h = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if h.len() != 6 {
        return fallback;
    }
    let Ok(r) = u8::from_str_radix(&h[0..2], 16) else {
        return fallback;
    };
    let Ok(g) = u8::from_str_radix(&h[2..4], 16) else {
        return fallback;
    };
    let Ok(b) = u8::from_str_radix(&h[4..6], 16) else {
        return fallback;
    };
    [r, g, b]
}

impl EditorCore {
    pub fn with_options(opts: EditorCoreOptions) -> Self {
        let cfg = opts.config.sanitized();
        let state = EditorState {
            show_rulers: cfg.workspace.show_rulers,
            show_guides: cfg.workspace.show_guides,
            guides_locked: cfg.workspace.guides_locked,
            show_grid: cfg.workspace.show_grid,
            grid_spacing_px: cfg.workspace.grid_spacing_px,
            grid_subdivisions: cfg.workspace.grid_subdivisions,
            grid_style: cfg.workspace.grid_style,
            grid_color: parse_hex_rgb_or(&cfg.workspace.grid_color, [120, 160, 220]),
            grid_opacity_pct: cfg.workspace.grid_opacity_pct,
            snap_enabled: cfg.workspace.snap_enabled,
            snap_to_grid: cfg.workspace.snap_to_grid,
            snap_to_guides: cfg.workspace.snap_to_guides,
            snap_to_canvas: cfg.workspace.snap_to_canvas,
            snap_to_layers: cfg.workspace.snap_to_layers,
            snap_tolerance_pt: cfg.workspace.snap_tolerance_pt,
            ..Default::default()
        };
        Self {
            config: cfg,
            state,
            doc_store: opts.doc_store,
            clipboard_slot: opts.clipboard_slot,
            diagnostics: opts.diagnostics,
            repaint_hook: opts.repaint_hook,
            focus_hook: opts.focus_hook,
            layer_ram_budget_override: None,
            next_doc_id: 1,
            next_layer_id: 1,
            next_guide_id: 1,
            next_untitled_idx: 1,
        }
    }

    pub fn set_layer_ram_budget_override(&mut self, bytes: Option<u64>) {
        self.layer_ram_budget_override = bytes;
    }

    pub fn new(config: EditorConfig) -> Self {
        Self::with_options(EditorCoreOptions {
            config,
            ..Default::default()
        })
    }

    pub fn state(&self) -> &EditorState {
        &self.state
    }

    pub fn doc_store(&self) -> &SharedDocumentStore {
        &self.doc_store
    }

    pub fn apply_sync_for_replay(&mut self, env: Envelope<EditorCommand>) -> CommandResponse {
        self.dispatch_inner(env)
    }

    fn alloc_doc_id(&mut self) -> DocumentId {
        let id = DocumentId(self.next_doc_id);
        self.next_doc_id += 1;
        id
    }

    fn alloc_layer_id(&mut self) -> LayerId {
        let id = LayerId(self.next_layer_id);
        self.next_layer_id += 1;
        id
    }

    fn alloc_guide_id(&mut self) -> u64 {
        let id = self.next_guide_id;
        self.next_guide_id += 1;
        id
    }

    fn undo_budgets(&self) -> (usize, u64) {
        let steps = self.config.performance.undo_max_steps.max(1) as usize;
        let bytes = u64::from(self.config.performance.undo_budget_mib.max(16)) * 1024 * 1024;
        (steps, bytes)
    }

    fn layer_ram_budget_bytes(&self) -> u64 {
        if let Some(override_bytes) = self.layer_ram_budget_override {
            return override_bytes;
        }
        let mib = (u64::from(self.config.performance.cpu_tile_cache_mib) * 4).max(1024);
        mib * 1024 * 1024
    }

    fn notify_repaint(&self) {
        if let Some(hook) = &self.repaint_hook {
            hook();
        }
    }

    /// Refreshes `EditorState` document summaries and diagnostics after an out-of-band
    /// in-process store mutation (such as `commit_live_brush_stroke`), bumping `revision`
    /// and triggering the repaint hook without re-rasterizing pixels.
    pub fn sync_state_after_store_mutation(&mut self) {
        self.sync_summaries_and_diagnostics();
        self.state.revision += 1;
        self.notify_repaint();
    }

    fn sync_summaries_and_diagnostics(&mut self) {
        if let Ok(store) = self.doc_store.read() {
            self.state.documents = store
                .documents
                .iter()
                .map(EditorDocument::summary)
                .collect();
            let metrics = store.compute_ram_metrics();
            if let Ok(mut diag) = self.diagnostics.lock() {
                diag.allocated_layer_tiles = metrics.allocated_layer_tiles;
                diag.unique_layer_tiles = metrics.unique_layer_tiles;
                diag.layer_tile_bytes = metrics.layer_tile_bytes;
                diag.undo_entries = metrics.undo_entries;
                diag.undo_bytes = metrics.undo_bytes;
                diag.dirty_tile_count = metrics.dirty_tile_count;
            }
        }
    }

    fn ok_response(&mut self, env: &Envelope<EditorCommand>) -> CommandResponse {
        self.sync_summaries_and_diagnostics();
        self.state.revision += 1;
        self.state.last_error = None;
        self.notify_repaint();
        CommandResponse {
            id: env.id.clone(),
            ok: true,
            status: CommandStatus::Completed,
            revision: self.state.revision,
            deduplicated: false,
            task_id: None,
            message: None,
            ui: None,
            data: None,
            error: None,
        }
    }

    fn err_response(
        &mut self,
        env: &Envelope<EditorCommand>,
        code: &str,
        message: impl Into<String>,
    ) -> CommandResponse {
        let err = ProtocolError::new(code, message.into());
        self.state.last_error = Some(err.clone());
        self.state.revision += 1;
        self.notify_repaint();
        CommandResponse {
            id: env.id.clone(),
            ok: false,
            status: CommandStatus::Failed,
            revision: self.state.revision,
            deduplicated: false,
            task_id: None,
            message: None,
            ui: None,
            data: None,
            error: Some(err),
        }
    }

    fn load_layers_from_path(
        &mut self,
        raw_path: &str,
    ) -> Result<LoadedLayerStack, (&'static str, String)> {
        let resolved = io::normalize_fs_path(raw_path)?;
        if !resolved.is_file() {
            return Err((
                "file_not_found",
                format!("file not found: {}", resolved.display()),
            ));
        }

        let ram_budget = self.layer_ram_budget_bytes();
        let current_bytes = self
            .doc_store
            .read()
            .map(|s| s.compute_ram_metrics().layer_tile_bytes)
            .unwrap_or(0);
        let remaining_budget = ram_budget.saturating_sub(current_bytes);
        if remaining_budget < (CPU_TILE_RGBA_BYTES as u64) {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "layer RAM budget ({} MiB) is exhausted (used {} MiB)",
                    ram_budget / (1024 * 1024),
                    current_bytes / (1024 * 1024)
                ),
            ));
        }

        let mut hdr = [0u8; 512];
        let hdr_len = std::fs::File::open(&resolved)
            .and_then(|mut f| f.read(&mut hdr))
            .unwrap_or(0);
        let ext = resolved.extension().and_then(|e| e.to_str()).unwrap_or("");

        if is_openraster_extension(ext) || is_openraster_magic(&hdr[..hdr_len]) {
            let mut next_id = self.next_layer_id;
            let mut alloc = || {
                let id = LayerId(next_id);
                next_id += 1;
                id
            };
            let res = io::read_ora_document_full(&resolved, remaining_budget, &mut alloc)?;
            self.next_layer_id = next_id;
            return Ok(LoadedLayerStack {
                path: resolved,
                width: res.width,
                height: res.height,
                background: res.background,
                background_visible: res.background_visible,
                layers: res.layers,
                saved_selections: res.saved_selections,
            });
        }

        if ext.eq_ignore_ascii_case("psd")
            || sniff_format_from_magic(&hdr[..hdr_len]) == Some("psd")
        {
            let mut next_id = self.next_layer_id;
            let mut alloc = || {
                let id = LayerId(next_id);
                next_id += 1;
                id
            };
            let res = io::load_psd_layers(&resolved, remaining_budget, &mut alloc)?;
            self.next_layer_id = next_id;
            return Ok(LoadedLayerStack {
                path: resolved,
                width: res.0,
                height: res.1,
                background: None,
                background_visible: true,
                layers: res.2,
                saved_selections: Vec::new(),
            });
        }

        let budget = DecodeBudget {
            limits: DecodeLimits {
                max_file_bytes: 512 * 1024 * 1024,
                max_dimension: 16_384,
                max_pixels: 16_384 * 16_384,
            },
            ram_budget_bytes: remaining_budget,
            single_tex_max_edge: 16_384,
            single_tex_max_bytes: remaining_budget,
            overview_max_edge: 2048,
        };

        let decoded = decode_image_with_budget(&resolved, &budget, true).map_err(|e| match e {
            ImageCodecError::NotFound(m) => ("file_not_found", m),
            ImageCodecError::RamBudgetExceeded {
                width,
                height,
                required_mib,
                budget_mib,
            } => (
                "ram_budget_exceeded",
                format!(
                    "image {width}x{height} requires {required_mib} MiB RGBA8 which exceeds remaining layer RAM budget ({budget_mib} MiB)"
                ),
            ),
            ImageCodecError::DimensionsExceeded {
                width,
                height,
                max_dimension,
                ..
            } => (
                "invalid_dimensions",
                format!("image {width}x{height} exceeds max editor dimension ({max_dimension} px)"),
            ),
            ImageCodecError::UnsupportedFormat(f) => {
                ("unsupported_format", format!("unsupported image format: {f}"))
            }
            other => ("decode_failed", other.to_string()),
        })?;

        if decoded.is_streamed_overview {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "image {}x{} exceeds layer RAM budget ({} MiB); refusing silent downscale for editing",
                    decoded.width,
                    decoded.height,
                    ram_budget / (1024 * 1024)
                ),
            ));
        }

        let surface = TiledSurface::from_rgba8(decoded.width, decoded.height, &decoded.rgba8);
        let new_bytes = (surface.tile_count() as u64) * (CPU_TILE_RGBA_BYTES as u64);
        if current_bytes.saturating_add(new_bytes) > ram_budget {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "layer tiles ({} MiB) would exceed configured layer RAM budget ({} MiB)",
                    new_bytes.div_ceil(1024 * 1024),
                    ram_budget / (1024 * 1024)
                ),
            ));
        }

        let layer_name = resolved
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Background")
            .to_owned();
        let layer = Layer::new_raster_with_surface(self.alloc_layer_id(), layer_name, surface);
        Ok(LoadedLayerStack {
            path: resolved,
            width: decoded.width,
            height: decoded.height,
            background: None,
            background_visible: true,
            layers: vec![layer],
            saved_selections: Vec::new(),
        })
    }

    fn with_active_doc_mut<T>(
        &mut self,
        f: impl FnOnce(&mut EditorDocument) -> Result<T, (&'static str, String)>,
    ) -> Result<T, (&'static str, String)> {
        let Some(active_id) = self.state.active_doc_id else {
            return Err(("no_active_document", "no active document".to_owned()));
        };
        let mut store = self
            .doc_store
            .write()
            .map_err(|_| ("internal_lock_error", "document store poisoned".to_owned()))?;
        let Some(doc) = store.get_mut(active_id) else {
            return Err(("no_active_document", "active document not found".to_owned()));
        };
        f(doc)
    }

    fn dispatch_inner(&mut self, env: Envelope<EditorCommand>) -> CommandResponse {
        match env.command.clone() {
            EditorCommand::NewDocument {
                title,
                width,
                height,
            } => {
                if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
                    return self.err_response(
                        &env,
                        "invalid_dimensions",
                        format!(
                            "document dimensions must be within 1..=16384, got {width}x{height}"
                        ),
                    );
                }
                let doc_id = self.alloc_doc_id();
                let title = title
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| {
                        let idx = self.next_untitled_idx;
                        self.next_untitled_idx += 1;
                        format!("Untitled-{idx}")
                    });
                let base_layer =
                    Layer::new_empty_raster(self.alloc_layer_id(), "Layer 1".to_owned());
                let (max_steps, max_bytes) = self.undo_budgets();
                let doc = EditorDocument::new(
                    doc_id,
                    title,
                    None,
                    width,
                    height,
                    vec![base_layer],
                    "New Document",
                    max_steps,
                    max_bytes,
                );
                if let Ok(mut store) = self.doc_store.write() {
                    store.documents.push(doc);
                }
                self.state.active_doc_id = Some(doc_id);
                self.ok_response(&env)
            }
            EditorCommand::DuplicateDocument { doc_id, title } => {
                let target_id = doc_id.or(self.state.active_doc_id);
                let Some(src_id) = target_id else {
                    return self.err_response(&env, "no_active_document", "no active document");
                };
                let cloned_info = self.doc_store.read().ok().and_then(|store| {
                    let src = store.get(src_id)?;
                    let active_idx = src
                        .active_layer_id
                        .and_then(|aid| src.layers.iter().position(|l| l.meta.id == aid));
                    Some((
                        src.title.clone(),
                        src.canvas_width,
                        src.canvas_height,
                        src.background,
                        src.background_visible,
                        src.guides.clone(),
                        src.layers.clone(),
                        active_idx,
                    ))
                });
                let Some((
                    src_title,
                    width,
                    height,
                    background,
                    background_visible,
                    src_guides,
                    mut layers,
                    active_idx,
                )) = cloned_info
                else {
                    return self.err_response(&env, "document_not_found", "document not found");
                };
                for layer in &mut layers {
                    layer.meta.id = self.alloc_layer_id();
                }
                let guides: Vec<Guide> = src_guides
                    .into_iter()
                    .map(|g| Guide {
                        id: self.alloc_guide_id(),
                        orientation: g.orientation,
                        position_px: g.position_px,
                    })
                    .collect();
                let new_title = title
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| format!("{src_title} copy"));
                let new_doc_id = self.alloc_doc_id();
                let (max_steps, max_bytes) = self.undo_budgets();
                let mut doc = EditorDocument::new(
                    new_doc_id,
                    new_title,
                    None,
                    width,
                    height,
                    layers,
                    "Duplicate Document",
                    max_steps,
                    max_bytes,
                );
                doc.background = background;
                doc.background_visible = background_visible;
                doc.guides = guides;
                doc.saved_revision = None;
                if let Some(idx) = active_idx
                    && let Some(l) = doc.layers.get(idx)
                {
                    doc.active_layer_id = Some(l.meta.id);
                    doc.selected_layer_ids = vec![l.meta.id];
                }
                if let Ok(mut store) = self.doc_store.write() {
                    store.documents.push(doc);
                }
                self.state.active_doc_id = Some(new_doc_id);
                self.ok_response(&env)
            }
            EditorCommand::CloseDocument { doc_id } => {
                let close_res = self.doc_store.write().ok().and_then(|mut store| {
                    let pos = store.documents.iter().position(|d| d.id == doc_id)?;
                    store.documents.remove(pos);
                    let next_active = if self.state.active_doc_id == Some(doc_id) {
                        store
                            .documents
                            .get(pos.saturating_sub(1))
                            .or_else(|| store.documents.first())
                            .map(|d| d.id)
                    } else {
                        self.state.active_doc_id
                    };
                    Some(next_active)
                });
                let Some(next_active) = close_res else {
                    return self.err_response(
                        &env,
                        "document_not_found",
                        format!("document {} not found", doc_id.0),
                    );
                };
                self.state.active_doc_id = next_active;
                self.ok_response(&env)
            }
            EditorCommand::SelectDocument { doc_id } => {
                let exists = self
                    .doc_store
                    .read()
                    .map(|s| s.get(doc_id).is_some())
                    .unwrap_or(false);
                if !exists {
                    return self.err_response(
                        &env,
                        "document_not_found",
                        format!("document {} not found", doc_id.0),
                    );
                }
                self.state.active_doc_id = Some(doc_id);
                self.ok_response(&env)
            }
            EditorCommand::RenameDocument { doc_id, title } => {
                let Some(target_id) = doc_id.or(self.state.active_doc_id) else {
                    return self.err_response(&env, "no_document", "no active document");
                };
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    return self.err_response(
                        &env,
                        "invalid_name",
                        "document title cannot be empty",
                    );
                }
                let res = self.doc_store.write().map_or_else(
                    |_| Err(("store_lock_failed", "document store poisoned".to_owned())),
                    |mut store| {
                        let Some(doc) = store.get_mut(target_id) else {
                            return Err((
                                "document_not_found",
                                format!("document {} not found", target_id.0),
                            ));
                        };
                        if doc.title != trimmed {
                            doc.title = trimmed.to_owned();
                            doc.doc_revision += 1;
                        }
                        Ok(())
                    },
                );
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::RenameDocumentFile {
                doc_id,
                new_file_name,
            } => {
                let Some(target_id) = doc_id.or(self.state.active_doc_id) else {
                    return self.err_response(&env, "no_document", "no active document");
                };
                let trimmed = new_file_name.trim();
                if trimmed.is_empty()
                    || trimmed == "."
                    || trimmed == ".."
                    || trimmed.contains('/')
                    || trimmed.contains('\\')
                {
                    return self.err_response(
                        &env,
                        "invalid_file_name",
                        "file name must be a valid single filename without path separators",
                    );
                }
                let res = self.doc_store.write().map_or_else(
                    |_| Err(("store_lock_failed", "document store poisoned".to_owned())),
                    |mut store| {
                        let Some(doc) = store.get_mut(target_id) else {
                            return Err((
                                "document_not_found",
                                format!("document {} not found", target_id.0),
                            ));
                        };
                        let old_path = doc
                            .save_path
                            .clone()
                            .or_else(|| doc.source_path.clone())
                            .ok_or_else(|| {
                                (
                                    "no_file_path",
                                    "document has not been saved to disk yet".to_owned(),
                                )
                            })?;
                        if !old_path.exists() {
                            return Err((
                                "file_not_found",
                                format!("source file '{}' does not exist", old_path.display()),
                            ));
                        }
                        let parent = old_path.parent().ok_or_else(|| {
                            (
                                "invalid_path",
                                "cannot determine parent directory".to_owned(),
                            )
                        })?;
                        let new_path = parent.join(trimmed);
                        if new_path == old_path {
                            return Ok(());
                        }
                        if new_path.exists() {
                            return Err((
                                "file_exists",
                                format!("a file named '{trimmed}' already exists"),
                            ));
                        }
                        std::fs::rename(&old_path, &new_path).map_err(|e| {
                            ("rename_failed", format!("failed to rename file: {e}"))
                        })?;
                        if doc.save_path.as_ref() == Some(&old_path) {
                            doc.save_path = Some(new_path.clone());
                        }
                        if doc.source_path.as_ref() == Some(&old_path) {
                            doc.source_path = Some(new_path.clone());
                        }
                        doc.title = trimmed.to_owned();
                        doc.doc_revision += 1;
                        Ok(())
                    },
                );
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::OpenFile { path } => {
                let loaded = match self.load_layers_from_path(&path) {
                    Ok(v) => v,
                    Err((code, msg)) => return self.err_response(&env, code, msg),
                };
                let doc_id = self.alloc_doc_id();
                let title = file_name_or_untitled(&loaded.path);
                let (max_steps, max_bytes) = self.undo_budgets();
                let mut doc = EditorDocument::new(
                    doc_id,
                    title.clone(),
                    Some(loaded.path),
                    loaded.width,
                    loaded.height,
                    loaded.layers,
                    format!("Open {title}"),
                    max_steps,
                    max_bytes,
                );
                doc.background = loaded.background;
                doc.background_visible = loaded.background_visible;
                doc.next_saved_selection_id = loaded
                    .saved_selections
                    .iter()
                    .map(|s| s.id)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                doc.saved_selections = loaded.saved_selections;
                if doc.effective_background().is_some() {
                    doc.dirty_tiles
                        .mark_all_dirty(doc.canvas_width, doc.canvas_height);
                }
                if let Ok(mut store) = self.doc_store.write() {
                    store.documents.push(doc);
                }
                self.state.active_doc_id = Some(doc_id);
                self.ok_response(&env)
            }
            EditorCommand::ImportLayer { path } => {
                if self.state.active_doc_id.is_none() {
                    return self.err_response(&env, "no_active_document", "no active document");
                }
                let mut loaded = match self.load_layers_from_path(&path) {
                    Ok(v) => v,
                    Err((code, msg)) => return self.err_response(&env, code, msg),
                };
                if loaded.layers.is_empty() {
                    return self.err_response(
                        &env,
                        "decode_failed",
                        format!("file '{}' contains no layers", loaded.path.display()),
                    );
                }
                let file_label = file_name_or_untitled(&loaded.path);

                let res = self.with_active_doc_mut(|doc| {
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let insert_idx = prev_active
                        .and_then(|aid| doc.layers.iter().position(|l| l.meta.id == aid))
                        .map(|i| i + 1)
                        .unwrap_or(doc.layers.len());
                    if loaded.layers.len() == 1 {
                        let layer = loaded.layers.remove(0);
                        let label = format!("Import Layer '{}'", layer.meta.name);
                        let op = HistoryOp::AddLayer {
                            index: insert_idx,
                            layer,
                            prev_active,
                            prev_selected,
                        };
                        doc.apply_history_op(&op, true);
                        doc.push_history(HistoryRecord::new(label, op, None));
                    } else {
                        let label =
                            format!("Import {} Layers from '{file_label}'", loaded.layers.len());
                        let op = HistoryOp::AddLayers {
                            index: insert_idx,
                            layers: loaded.layers,
                            prev_active,
                            prev_selected,
                        };
                        doc.apply_history_op(&op, true);
                        doc.push_history(HistoryRecord::new(label, op, None));
                    }
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::PasteClipboardLayer {
                name,
                offset_x,
                offset_y,
                center_in_canvas,
            } => {
                if self.state.active_doc_id.is_none() {
                    return self.err_response(&env, "no_active_document", "no active document");
                }
                let payload = match self.clipboard_slot.read() {
                    Ok(g) => g.clone(),
                    Err(_) => None,
                };
                let Some(clip) = payload else {
                    return self.err_response(
                        &env,
                        "clipboard_empty",
                        "clipboard does not contain an image",
                    );
                };
                if clip.width == 0 || clip.height == 0 {
                    return self.err_response(&env, "clipboard_empty", "clipboard image is empty");
                }
                let current_bytes = self
                    .doc_store
                    .read()
                    .map(|s| s.compute_ram_metrics().layer_tile_bytes)
                    .unwrap_or(0);
                let surface = TiledSurface::from_rgba8(clip.width, clip.height, &clip.rgba8);
                let new_bytes = (surface.tile_count() as u64) * (CPU_TILE_RGBA_BYTES as u64);
                let ram_budget = self.layer_ram_budget_bytes();
                if current_bytes.saturating_add(new_bytes) > ram_budget {
                    return self.err_response(
                        &env,
                        "ram_budget_exceeded",
                        format!(
                            "pasted layer ({} MiB) would exceed layer RAM budget ({} MiB)",
                            new_bytes.div_ceil(1024 * 1024),
                            ram_budget / (1024 * 1024)
                        ),
                    );
                }
                let layer_name = name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Pasted Layer")
                    .to_owned();
                let layer_id = self.alloc_layer_id();
                let mut layer = Layer::new_raster_with_surface(layer_id, layer_name, surface);
                let res = self.with_active_doc_mut(|doc| {
                    if center_in_canvas {
                        layer.meta.offset_x = (doc.canvas_width as i32 - clip.width as i32) / 2;
                        layer.meta.offset_y = (doc.canvas_height as i32 - clip.height as i32) / 2;
                    } else {
                        layer.meta.offset_x = offset_x;
                        layer.meta.offset_y = offset_y;
                    }
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let insert_idx = prev_active
                        .and_then(|aid| doc.layers.iter().position(|l| l.meta.id == aid))
                        .map(|i| i + 1)
                        .unwrap_or(doc.layers.len());
                    let label = format!("Paste '{}'", layer.meta.name);
                    let op = HistoryOp::AddLayer {
                        index: insert_idx,
                        layer,
                        prev_active,
                        prev_selected,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::PasteIntoSelection { name } => {
                if self.state.active_doc_id.is_none() {
                    return self.err_response(&env, "no_active_document", "no active document");
                }
                let has_selection = self
                    .doc_store
                    .read()
                    .ok()
                    .and_then(|s| {
                        self.state
                            .active_doc_id
                            .and_then(|id| s.get(id))
                            .map(|d| d.selection().is_some())
                    })
                    .unwrap_or(false);
                if !has_selection {
                    return self.err_response(
                        &env,
                        "no_selection",
                        "Paste Into requires an active selection",
                    );
                }
                let payload = match self.clipboard_slot.read() {
                    Ok(g) => g.clone(),
                    Err(_) => None,
                };
                let Some(clip) = payload else {
                    return self.err_response(
                        &env,
                        "clipboard_empty",
                        "clipboard does not contain an image",
                    );
                };
                if clip.width == 0 || clip.height == 0 {
                    return self.err_response(&env, "clipboard_empty", "clipboard image is empty");
                }
                let current_bytes = self
                    .doc_store
                    .read()
                    .map(|s| s.compute_ram_metrics().layer_tile_bytes)
                    .unwrap_or(0);
                let surface = TiledSurface::from_rgba8(clip.width, clip.height, &clip.rgba8);
                let new_bytes = (surface.tile_count() as u64) * (CPU_TILE_RGBA_BYTES as u64);
                let ram_budget = self.layer_ram_budget_bytes();
                if current_bytes.saturating_add(new_bytes) > ram_budget {
                    return self.err_response(
                        &env,
                        "ram_budget_exceeded",
                        format!(
                            "pasted layer ({} MiB) would exceed layer RAM budget ({} MiB)",
                            new_bytes.div_ceil(1024 * 1024),
                            ram_budget / (1024 * 1024)
                        ),
                    );
                }
                let layer_name = name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Pasted Layer")
                    .to_owned();
                let layer_id = self.alloc_layer_id();
                let mut layer = Layer::new_raster_with_surface(layer_id, layer_name, surface);
                let res = self.with_active_doc_mut(|doc| {
                    let Some(sel) = doc.selection().cloned() else {
                        return Err((
                            "no_selection",
                            "Paste Into requires an active selection".to_owned(),
                        ));
                    };
                    let Some([sx0, sy0, sx1, sy1]) = sel.bounds_px() else {
                        return Err(("no_selection", "selection is empty".to_owned()));
                    };
                    let cx = (sx0 + sx1) / 2;
                    let cy = (sy0 + sy1) / 2;
                    layer.meta.offset_x = cx - (clip.width as i32) / 2;
                    layer.meta.offset_y = cy - (clip.height as i32) / 2;
                    layer.meta.mask_offset_x = 0;
                    layer.meta.mask_offset_y = 0;
                    layer.meta.mask_enabled = true;
                    layer.mask = Some(sel.to_layer_mask(0, 0));

                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let insert_idx = prev_active
                        .and_then(|aid| doc.layers.iter().position(|l| l.meta.id == aid))
                        .map(|i| i + 1)
                        .unwrap_or(doc.layers.len());
                    let label = format!("Paste Into '{}'", layer.meta.name);
                    let add_op = HistoryOp::AddLayer {
                        index: insert_idx,
                        layer,
                        prev_active,
                        prev_selected,
                    };
                    let clear_sel_op = HistoryOp::SetSelection {
                        old: Some(sel),
                        new: None,
                    };
                    let op = HistoryOp::Batch(vec![add_op, clear_sel_op]);
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SaveDocument { path } => {
                let backup = self.config.workspace.backup_on_save;
                let budget = self.layer_ram_budget_bytes();
                let res = self.with_active_doc_mut(|doc| {
                    io::save_document(doc, path.as_deref(), backup, budget).map(|_| ())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ExportDocument {
                path,
                confirm_flatten,
                quality,
            } => {
                let Some(active_id) = self.state.active_doc_id else {
                    return self.err_response(&env, "no_active_document", "no active document");
                };
                let backup = self.config.workspace.backup_on_save;
                let budget = self.layer_ram_budget_bytes();
                let res = match self.doc_store.read() {
                    Ok(store) => match store.get(active_id) {
                        Some(doc) => io::export_document(
                            doc,
                            &path,
                            confirm_flatten,
                            quality,
                            backup,
                            budget,
                        )
                        .map(|_| ()),
                        None => Err(("no_active_document", "active document not found".to_owned())),
                    },
                    Err(_) => Err(("internal_lock_error", "document store poisoned".to_owned())),
                };
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetActiveTool { tool } => {
                if !tool.is_implemented_phase9() {
                    return self.err_response(
                        &env,
                        "tool_not_implemented",
                        format!("tool '{}' is deferred to post-Phase 9", tool.short_name()),
                    );
                }
                self.state.active_tool = tool;
                self.ok_response(&env)
            }
            EditorCommand::SetForegroundColor { rgba } => {
                self.state.fg_color = rgba;
                self.ok_response(&env)
            }
            EditorCommand::SetBackgroundColor { rgba } => {
                self.state.bg_color = rgba;
                self.ok_response(&env)
            }
            EditorCommand::SwapColors => {
                std::mem::swap(&mut self.state.fg_color, &mut self.state.bg_color);
                self.ok_response(&env)
            }
            EditorCommand::ResetColors => {
                self.state.fg_color = [255, 255, 255, 255];
                self.state.bg_color = [0, 0, 0, 255];
                self.ok_response(&env)
            }
            EditorCommand::ToggleRulers => {
                self.state.show_rulers = !self.state.show_rulers;
                self.ok_response(&env)
            }
            EditorCommand::ToggleGuides => {
                self.state.show_guides = !self.state.show_guides;
                self.ok_response(&env)
            }
            EditorCommand::ToggleLockGuides => {
                self.state.guides_locked = !self.state.guides_locked;
                self.ok_response(&env)
            }
            EditorCommand::ToggleGrid => {
                self.state.show_grid = !self.state.show_grid;
                self.ok_response(&env)
            }
            EditorCommand::SetGridSpacing { spacing_px } => {
                self.state.grid_spacing_px = spacing_px.clamp(4, 512);
                self.ok_response(&env)
            }
            EditorCommand::SetGridOptions {
                spacing_px,
                subdivisions,
                style,
                color,
                opacity_pct,
            } => {
                self.state.grid_spacing_px = spacing_px.clamp(4, 512);
                self.state.grid_subdivisions = subdivisions.clamp(1, 16);
                self.state.grid_style = style;
                self.state.grid_color = color;
                self.state.grid_opacity_pct = opacity_pct.clamp(5, 100);
                self.ok_response(&env)
            }
            EditorCommand::ToggleSnap => {
                self.state.snap_enabled = !self.state.snap_enabled;
                self.ok_response(&env)
            }
            EditorCommand::SetSnapOptions {
                enabled,
                to_grid,
                to_guides,
                to_canvas,
                to_layers,
                tolerance_pt,
            } => {
                self.state.snap_enabled = enabled;
                self.state.snap_to_grid = to_grid;
                self.state.snap_to_guides = to_guides;
                self.state.snap_to_canvas = to_canvas;
                self.state.snap_to_layers = to_layers;
                self.state.snap_tolerance_pt = tolerance_pt.clamp(2, 24);
                self.ok_response(&env)
            }
            EditorCommand::AddGuide {
                orientation,
                position_px,
            } => {
                let id = self.alloc_guide_id();
                let res = self.with_active_doc_mut(|doc| {
                    doc.guides.push(Guide {
                        id,
                        orientation,
                        position_px,
                    });
                    doc.doc_revision += 1;
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::MoveGuide {
                guide_id,
                position_px,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    if let Some(g) = doc.guides.iter_mut().find(|g| g.id == guide_id) {
                        g.position_px = position_px;
                        doc.doc_revision += 1;
                        Ok(())
                    } else {
                        Err(("guide_not_found", "guide not found".to_owned()))
                    }
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::RemoveGuide { guide_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.guides.retain(|g| g.id != guide_id);
                    doc.doc_revision += 1;
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ClearGuides => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.guides.clear();
                    doc.doc_revision += 1;
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::AddEmptyLayer { name } => {
                let new_id = self.alloc_layer_id();
                let res = self.with_active_doc_mut(|doc| {
                    let next_idx = doc.layers.len() + 1;
                    let layer_name = name
                        .map(|n| n.trim().to_owned())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("Layer {next_idx}"));
                    let layer = Layer::new_empty_raster(new_id, layer_name.clone());
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let insert_idx = doc.layers.len();
                    let op = HistoryOp::AddLayer {
                        index: insert_idx,
                        layer,
                        prev_active,
                        prev_selected,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(
                        format!("Add Layer '{layer_name}'"),
                        op,
                        None,
                    ));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::AddLayerWithOptions {
                name,
                blend_mode,
                opacity,
                clipped_to_below,
            } => {
                let new_id = self.alloc_layer_id();
                let res = self.with_active_doc_mut(|doc| {
                    let next_idx = doc.layers.len() + 1;
                    let layer_name = name
                        .map(|n| n.trim().to_owned())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("Layer {next_idx}"));
                    let insert_idx = doc
                        .active_layer_id
                        .and_then(|aid| doc.layers.iter().position(|l| l.meta.id == aid))
                        .map(|pos| pos + 1)
                        .unwrap_or(doc.layers.len());
                    let mut layer = Layer::new_empty_raster(new_id, layer_name.clone());
                    layer.meta.blend_mode = blend_mode;
                    layer.meta.opacity = opacity.clamp(0.0, 1.0);
                    layer.meta.clipped_to_below = if insert_idx == 0 {
                        false
                    } else {
                        clipped_to_below
                    };
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let op = HistoryOp::AddLayer {
                        index: insert_idx,
                        layer,
                        prev_active,
                        prev_selected,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(
                        format!("Add Layer '{layer_name}'"),
                        op,
                        None,
                    ));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::DeleteLayer { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    if doc.layers.len() <= 1 {
                        return Err((
                            "cannot_delete_last_layer",
                            "document must keep at least one layer".to_owned(),
                        ));
                    }
                    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    let layer = doc.layers[pos].clone();
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();

                    let mut next_selected = prev_selected.clone();
                    next_selected.retain(|id| *id != layer_id);
                    let next_active = if prev_active == Some(layer_id) {
                        let fallback_idx = pos.saturating_sub(1);
                        doc.layers
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| *i != pos)
                            .nth(fallback_idx)
                            .or_else(|| doc.layers.iter().enumerate().find(|(i, _)| *i != pos))
                            .map(|(_, l)| l.meta.id)
                    } else {
                        prev_active
                    };
                    if next_selected.is_empty()
                        && let Some(aid) = next_active
                    {
                        next_selected.push(aid);
                    }

                    let label = format!("Delete Layer '{}'", layer.meta.name);
                    let op = HistoryOp::DeleteLayer {
                        index: pos,
                        layer,
                        prev_active,
                        prev_selected,
                        next_active,
                        next_selected,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::DuplicateLayer { layer_id } => {
                let new_id = self.alloc_layer_id();
                let res = self.with_active_doc_mut(|doc| {
                    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    // CoW clone: clones Arc tile pointers (0 new pixel bytes allocated!)
                    let mut cloned = doc.layers[pos].clone();
                    cloned.meta.id = new_id;
                    cloned.meta.name = format!("{} copy", cloned.meta.name);
                    let label = format!("Duplicate Layer '{}'", doc.layers[pos].meta.name);
                    let prev_active = doc.active_layer_id;
                    let prev_selected = doc.selected_layer_ids.clone();
                    let op = HistoryOp::AddLayer {
                        index: pos + 1,
                        layer: cloned,
                        prev_active,
                        prev_selected,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::RenameLayer { layer_id, name } => {
                let clean = name.trim().to_owned();
                if clean.is_empty() {
                    return self.err_response(&env, "invalid_name", "layer name cannot be empty");
                }
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.name == clean {
                        return Ok(());
                    }
                    let op = HistoryOp::RenameLayer {
                        layer_id,
                        old_name: layer.meta.name.clone(),
                        new_name: clean.clone(),
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(
                        format!("Rename Layer '{clean}'"),
                        op,
                        None,
                    ));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ReorderLayer {
                layer_id,
                new_index,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    let target = new_index.min(doc.layers.len().saturating_sub(1));
                    if pos == target {
                        return Ok(());
                    }
                    let label = format!("Reorder Layer '{}'", doc.layers[pos].meta.name);
                    let op = HistoryOp::ReorderLayer {
                        layer_id,
                        old_index: pos,
                        new_index: target,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SelectLayers {
                layer_ids,
                active_layer_id,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let valid: Vec<LayerId> = layer_ids
                        .into_iter()
                        .filter(|id| doc.layers.iter().any(|l| l.meta.id == *id))
                        .collect();
                    let prev_active = doc.active_layer_id;
                    doc.selected_layer_ids = valid;
                    doc.active_layer_id = active_layer_id
                        .filter(|id| doc.layers.iter().any(|l| l.meta.id == *id))
                        .or_else(|| doc.selected_layer_ids.last().copied());
                    if doc.active_layer_id != prev_active {
                        doc.floating_move = None;
                        doc.active_edit_target = LayerEditTarget::Pixels;
                    } else {
                        let active_has_mask = doc
                            .active_layer_id
                            .and_then(|aid| doc.layers.iter().find(|l| l.meta.id == aid))
                            .is_some_and(|l| l.mask.is_some());
                        if !active_has_mask {
                            doc.active_edit_target = LayerEditTarget::Pixels;
                        }
                    }
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerVisibility { layer_id, visible } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.visible == visible {
                        return Ok(());
                    }
                    let label = format!(
                        "{} Layer '{}'",
                        if visible { "Show" } else { "Hide" },
                        layer.meta.name
                    );
                    let op = HistoryOp::SetVisibility {
                        layer_id,
                        old: layer.meta.visible,
                        new: visible,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerLocked { layer_id, locked } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.locked == locked {
                        return Ok(());
                    }
                    let label = format!(
                        "{} Layer '{}'",
                        if locked { "Lock" } else { "Unlock" },
                        layer.meta.name
                    );
                    let op = HistoryOp::SetLocked {
                        layer_id,
                        old: layer.meta.locked,
                        new: locked,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerAlphaLock {
                layer_id,
                alpha_lock,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.alpha_lock == alpha_lock {
                        return Ok(());
                    }
                    let label = format!("Alpha Lock '{}'", layer.meta.name);
                    let op = HistoryOp::SetAlphaLock {
                        layer_id,
                        old: layer.meta.alpha_lock,
                        new: alpha_lock,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerOpacity {
                layer_id,
                opacity,
                gesture_id,
            } => {
                let clamped = opacity.clamp(0.0, 1.0);
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if (layer.meta.opacity - clamped).abs() < 1e-4 {
                        return Ok(());
                    }
                    let label = format!(
                        "Opacity {}% '{}'",
                        (clamped * 100.0).round() as i32,
                        layer.meta.name
                    );
                    let op = HistoryOp::SetOpacity {
                        layer_id,
                        old: layer.meta.opacity,
                        new: clamped,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, gesture_id));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerBlendMode {
                layer_id,
                blend_mode,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.blend_mode == blend_mode {
                        return Ok(());
                    }
                    let label = format!("Blend {} '{}'", blend_mode.label(), layer.meta.name);
                    let op = HistoryOp::SetBlendMode {
                        layer_id,
                        old: layer.meta.blend_mode,
                        new: blend_mode,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::MoveLayer {
                layer_id,
                offset_x,
                offset_y,
                gesture_id,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.locked {
                        return Err(("layer_locked", "cannot move a locked layer".to_owned()));
                    }
                    if layer.meta.offset_x == offset_x && layer.meta.offset_y == offset_y {
                        return Ok(());
                    }
                    let label = format!("Move '{}' ({offset_x}, {offset_y})", layer.meta.name);
                    let op = HistoryOp::MoveLayer {
                        layer_id,
                        old_x: layer.meta.offset_x,
                        old_y: layer.meta.offset_y,
                        new_x: offset_x,
                        new_y: offset_y,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, gesture_id));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::AddLayerMask { layer_id, mode } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.mask.is_some() {
                        return Ok(());
                    }
                    let new_mask = match mode {
                        LayerMaskMode::RevealAll => TiledMask::reveal_all(),
                        LayerMaskMode::HideAll => TiledMask::hide_all(),
                        LayerMaskMode::RevealSelection => {
                            let Some(sel) = doc.selection.as_ref() else {
                                return Err((
                                    "no_selection",
                                    "there is no active selection".to_owned(),
                                ));
                            };
                            sel.to_layer_mask(layer.meta.mask_offset_x, layer.meta.mask_offset_y)
                        }
                        LayerMaskMode::HideSelection => {
                            let Some(sel) = doc.selection.as_ref() else {
                                return Err((
                                    "no_selection",
                                    "there is no active selection".to_owned(),
                                ));
                            };
                            sel.to_inverted_layer_mask(
                                layer.meta.mask_offset_x,
                                layer.meta.mask_offset_y,
                                doc.canvas_width,
                                doc.canvas_height,
                            )
                        }
                    };
                    let label = format!("Add Mask '{}'", layer.meta.name);
                    let op = HistoryOp::SetLayerMask {
                        layer_id,
                        old_mask: None,
                        new_mask: Some(new_mask),
                        old_enabled: layer.meta.mask_enabled,
                        new_enabled: true,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::RemoveLayerMask { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.mask.is_none() {
                        return Ok(());
                    }
                    let label = format!("Remove Mask '{}'", layer.meta.name);
                    let op = HistoryOp::SetLayerMask {
                        layer_id,
                        old_mask: layer.mask.clone(),
                        new_mask: None,
                        old_enabled: layer.meta.mask_enabled,
                        new_enabled: true,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ApplyLayerMask { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.locked {
                        return Err((
                            "layer_locked",
                            "cannot apply mask on a locked layer".to_owned(),
                        ));
                    }
                    let Some(surf) = layer.raster_surface() else {
                        return Err(("unsupported_layer_kind", "not a raster layer".to_owned()));
                    };
                    let Some(mask) = layer.mask.as_ref() else {
                        return Err((
                            "no_layer_mask",
                            format!("layer '{}' has no mask", layer.meta.name),
                        ));
                    };
                    let ox = i64::from(layer.meta.offset_x);
                    let oy = i64::from(layer.meta.offset_y);
                    let mox = i64::from(layer.meta.mask_offset_x);
                    let moy = i64::from(layer.meta.mask_offset_y);
                    let tile_side = CPU_TILE_SIZE as usize;
                    let mut tiles_delta: Vec<(TileCoord, Option<TileEntry>, Option<TileEntry>)> =
                        Vec::new();
                    for (&coord, entry) in surf.tiles() {
                        let tx0 = i64::from(coord.tx) * i64::from(CPU_TILE_SIZE);
                        let ty0 = i64::from(coord.ty) * i64::from(CPU_TILE_SIZE);
                        let mut new_buf: Option<Vec<u8>> = None;
                        for ly in 0..tile_side {
                            let canvas_y = ty0 + (ly as i64) + oy;
                            let my = canvas_y - moy;
                            let row_off = ly * tile_side * 4;
                            for lx in 0..tile_side {
                                let off = row_off + lx * 4;
                                let old_a = entry.data[off + 3];
                                if old_a == 0 {
                                    continue;
                                }
                                let canvas_x = tx0 + (lx as i64) + ox;
                                let m = mask.get_alpha(canvas_x - mox, my);
                                let new_a = ((u16::from(old_a) * u16::from(m) + 127) / 255) as u8;
                                if new_a != old_a {
                                    let buf = new_buf.get_or_insert_with(|| (*entry.data).clone());
                                    if new_a == 0 {
                                        buf[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
                                    } else {
                                        buf[off + 3] = new_a;
                                    }
                                }
                            }
                        }
                        if let Some(buf) = new_buf {
                            let new_entry =
                                TileEntry::from_bytes(buf, entry.revision.saturating_add(1));
                            let after = if new_entry.is_all_transparent() {
                                None
                            } else {
                                Some(new_entry)
                            };
                            tiles_delta.push((coord, Some(entry.clone()), after));
                        }
                    }
                    tiles_delta.sort_by_key(|(c, _, _)| (c.ty, c.tx));
                    let remove_mask_op = HistoryOp::SetLayerMask {
                        layer_id,
                        old_mask: layer.mask.clone(),
                        new_mask: None,
                        old_enabled: layer.meta.mask_enabled,
                        new_enabled: true,
                    };
                    let mut ops = Vec::with_capacity(2);
                    if !tiles_delta.is_empty() {
                        ops.push(HistoryOp::TilePixelDelta {
                            layer_id,
                            tiles: tiles_delta,
                        });
                    }
                    ops.push(remove_mask_op);
                    let label = format!("Apply Mask '{}'", layer.meta.name);
                    let op = HistoryOp::Batch(ops);
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::InvertLayerMask { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    let Some(mask) = layer.mask.as_ref() else {
                        return Err((
                            "no_layer_mask",
                            format!("layer '{}' has no mask", layer.meta.name),
                        ));
                    };
                    let inverted = mask.inverted();
                    let label = format!("Invert Mask '{}'", layer.meta.name);
                    let op = HistoryOp::SetLayerMask {
                        layer_id,
                        old_mask: Some(mask.clone()),
                        new_mask: Some(inverted),
                        old_enabled: layer.meta.mask_enabled,
                        new_enabled: layer.meta.mask_enabled,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerMaskEnabled { layer_id, enabled } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.mask_enabled == enabled {
                        return Ok(());
                    }
                    let label = format!(
                        "{} Mask '{}'",
                        if enabled { "Enable" } else { "Disable" },
                        layer.meta.name
                    );
                    let op = HistoryOp::SetMaskEnabled {
                        layer_id,
                        old: layer.meta.mask_enabled,
                        new: enabled,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerMaskLinked { layer_id, linked } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.mask_linked == linked {
                        return Ok(());
                    }
                    let label = format!(
                        "{} Mask '{}'",
                        if linked { "Link" } else { "Unlink" },
                        layer.meta.name
                    );
                    let op = HistoryOp::SetMaskLinked {
                        layer_id,
                        old: layer.meta.mask_linked,
                        new: linked,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::MoveLayerMask {
                layer_id,
                offset_x,
                offset_y,
                gesture_id,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.locked {
                        return Err((
                            "layer_locked",
                            "cannot move mask on a locked layer".to_owned(),
                        ));
                    }
                    if layer.mask.is_none() {
                        return Err((
                            "no_layer_mask",
                            format!("layer '{}' has no mask", layer.meta.name),
                        ));
                    }
                    if layer.meta.mask_offset_x == offset_x && layer.meta.mask_offset_y == offset_y
                    {
                        return Ok(());
                    }
                    let label = format!("Move Mask '{}' ({offset_x}, {offset_y})", layer.meta.name);
                    let op = HistoryOp::MoveLayerMask {
                        layer_id,
                        old_x: layer.meta.mask_offset_x,
                        old_y: layer.meta.mask_offset_y,
                        new_x: offset_x,
                        new_y: offset_y,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, gesture_id));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerEditTarget { layer_id, target } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if target == LayerEditTarget::Mask && layer.mask.is_none() {
                        return Err((
                            "no_layer_mask",
                            format!("layer '{}' has no mask", layer.meta.name),
                        ));
                    }
                    let prev_active = doc.active_layer_id;
                    doc.active_layer_id = Some(layer_id);
                    if !doc.selected_layer_ids.contains(&layer_id) {
                        doc.selected_layer_ids = vec![layer_id];
                    }
                    if doc.active_layer_id != prev_active {
                        doc.floating_move = None;
                    }
                    doc.active_edit_target = target;
                    doc.doc_revision += 1;
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::TransferLayerMask {
                from_layer_id,
                to_layer_id,
                copy,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    if from_layer_id == to_layer_id {
                        return Err((
                            "invalid_argument",
                            "source and destination layers must be different".to_owned(),
                        ));
                    }
                    let Some(from) = doc.layers.iter().find(|l| l.meta.id == from_layer_id) else {
                        return Err(("layer_not_found", "source layer not found".to_owned()));
                    };
                    let Some(to) = doc.layers.iter().find(|l| l.meta.id == to_layer_id) else {
                        return Err(("layer_not_found", "destination layer not found".to_owned()));
                    };
                    let Some(from_mask) = from.mask.clone() else {
                        return Err((
                            "no_layer_mask",
                            format!("layer '{}' has no mask", from.meta.name),
                        ));
                    };
                    if to.meta.locked {
                        return Err((
                            "layer_locked",
                            format!("destination layer '{}' is locked", to.meta.name),
                        ));
                    }
                    if !copy && from.meta.locked {
                        return Err((
                            "layer_locked",
                            format!("source layer '{}' is locked", from.meta.name),
                        ));
                    }
                    let mut ops = Vec::with_capacity(3);
                    ops.push(HistoryOp::SetLayerMask {
                        layer_id: to_layer_id,
                        old_mask: to.mask.clone(),
                        new_mask: Some(from_mask),
                        old_enabled: to.meta.mask_enabled,
                        new_enabled: from.meta.mask_enabled,
                    });
                    if to.meta.mask_offset_x != from.meta.mask_offset_x
                        || to.meta.mask_offset_y != from.meta.mask_offset_y
                    {
                        ops.push(HistoryOp::MoveLayerMask {
                            layer_id: to_layer_id,
                            old_x: to.meta.mask_offset_x,
                            old_y: to.meta.mask_offset_y,
                            new_x: from.meta.mask_offset_x,
                            new_y: from.meta.mask_offset_y,
                        });
                    }
                    if !copy {
                        ops.push(HistoryOp::SetLayerMask {
                            layer_id: from_layer_id,
                            old_mask: from.mask.clone(),
                            new_mask: None,
                            old_enabled: from.meta.mask_enabled,
                            new_enabled: true,
                        });
                    }
                    let label = format!(
                        "{} Mask '{}' -> '{}'",
                        if copy { "Copy" } else { "Move" },
                        from.meta.name,
                        to.meta.name
                    );
                    let op = HistoryOp::Batch(ops);
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SoloLayerVisibility { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(target) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    let is_already_solo = target.meta.visible
                        && doc
                            .layers
                            .iter()
                            .all(|l| l.meta.id == layer_id || !l.meta.visible);
                    let mut changes = Vec::new();
                    if is_already_solo {
                        for l in &doc.layers {
                            if !l.meta.visible {
                                changes.push((l.meta.id, false, true));
                            }
                        }
                    } else {
                        for l in &doc.layers {
                            let desired = l.meta.id == layer_id;
                            if l.meta.visible != desired {
                                changes.push((l.meta.id, l.meta.visible, desired));
                            }
                        }
                    }
                    if changes.is_empty() {
                        return Ok(());
                    }
                    let label = if is_already_solo {
                        "Show All Layers".to_owned()
                    } else {
                        format!("Solo Layer '{}'", target.meta.name)
                    };
                    let op = HistoryOp::SetLayersVisibility { changes };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetLayerClipped { layer_id, clipped } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if clipped && pos == 0 {
                        return Err((
                            "cannot_clip_bottom_layer",
                            "cannot clip the bottom layer".to_owned(),
                        ));
                    }
                    let layer = &doc.layers[pos];
                    if layer.meta.clipped_to_below == clipped {
                        return Ok(());
                    }
                    let label = format!(
                        "{} Clipping '{}'",
                        if clipped { "Enable" } else { "Disable" },
                        layer.meta.name
                    );
                    let op = HistoryOp::SetClipped {
                        layer_id,
                        old: layer.meta.clipped_to_below,
                        new: clipped,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::SetCanvasBackground { color, visible } => {
                let res = self.with_active_doc_mut(|doc| {
                    if doc.background == color && doc.background_visible == visible {
                        return Ok(());
                    }
                    let label = match (color, visible) {
                        (_, false) | (None, true) => "Set Background Transparent".to_owned(),
                        (Some([r, g, b]), true) => {
                            format!("Set Background #{r:02X}{g:02X}{b:02X}")
                        }
                    };
                    let op = HistoryOp::SetCanvasBackground {
                        old_color: doc.background,
                        old_visible: doc.background_visible,
                        new_color: color,
                        new_visible: visible,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ResizeCanvas {
                width,
                height,
                anchor_x,
                anchor_y,
                background,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    resize_canvas_doc(doc, width, height, anchor_x, anchor_y, background)
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ResizeImage {
                width,
                height,
                resample,
                pad_rgba,
            } => {
                let res = self.with_active_doc_mut(|doc| {
                    resize_image_doc(doc, width, height, resample, pad_rgba)
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::FitLayerToCanvas { layer_id } => {
                let res = self.with_active_doc_mut(|doc| {
                    let Some(layer) = doc.layers.iter().find(|l| l.meta.id == layer_id) else {
                        return Err(("layer_not_found", "layer not found".to_owned()));
                    };
                    if layer.meta.locked {
                        return Err(("layer_locked", "layer is locked".to_owned()));
                    }
                    let Some(surf) = layer.raster_surface() else {
                        return Err(("unsupported_layer_kind", "not a raster layer".to_owned()));
                    };
                    let Some((_bx0, _by0, src_w, src_h, src_rgba)) = surf.to_bounded_rgba8() else {
                        return Ok(());
                    };
                    let cw = doc.canvas_width.max(1);
                    let ch = doc.canvas_height.max(1);
                    let scale =
                        (f64::from(cw) / f64::from(src_w)).min(f64::from(ch) / f64::from(src_h));
                    let dst_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, cw);
                    let dst_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, ch);
                    let resized = resize_rgba8_bilinear(&src_rgba, src_w, src_h, dst_w, dst_h);
                    let new_surface = TiledSurface::from_rgba8(dst_w, dst_h, &resized);
                    let new_offset_x = (cw as i32 - dst_w as i32) / 2;
                    let new_offset_y = (ch as i32 - dst_h as i32) / 2;
                    let old_surface = surf.clone();
                    let old_offset_x = layer.meta.offset_x;
                    let old_offset_y = layer.meta.offset_y;
                    let label = format!("Fit '{}' to Canvas", layer.meta.name);
                    let op = HistoryOp::ReplaceLayerSurface {
                        layer_id,
                        old_surface,
                        old_offset_x,
                        old_offset_y,
                        new_surface,
                        new_offset_x,
                        new_offset_y,
                    };
                    doc.apply_history_op(&op, true);
                    doc.push_history(HistoryRecord::new(label, op, None));
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ToggleSelectionEdges => {
                self.state.show_selection_edges = !self.state.show_selection_edges;
                self.ok_response(&env)
            }
            EditorCommand::ToggleQuickMask => {
                self.state.quick_mask_mode = !self.state.quick_mask_mode;
                self.ok_response(&env)
            }
            cmd @ (EditorCommand::SelectAll
            | EditorCommand::Deselect
            | EditorCommand::Reselect
            | EditorCommand::InvertSelection
            | EditorCommand::SelectRect { .. }
            | EditorCommand::SelectEllipse { .. }
            | EditorCommand::SelectPolygon { .. }
            | EditorCommand::SelectMagicWand { .. }
            | EditorCommand::ExpandSelection { .. }
            | EditorCommand::ContractSelection { .. }
            | EditorCommand::OffsetSelection { .. }
            | EditorCommand::MoveSelectedPixels { .. }
            | EditorCommand::LoadSelectionFromLayer { .. }
            | EditorCommand::LoadSelectionFromMask { .. }
            | EditorCommand::SaveSelection { .. }
            | EditorCommand::LoadSavedSelection { .. }
            | EditorCommand::DeleteSavedSelection { .. }
            | EditorCommand::FeatherSelection { .. }
            | EditorCommand::ClearSelectionPixels
            | EditorCommand::FillSelection { .. }
            | EditorCommand::LayerViaCopy
            | EditorCommand::LayerViaCut
            | EditorCommand::CropToSelection
            | EditorCommand::AddMaskFromSelection { .. }) => {
                let new_layer_id = if matches!(
                    cmd,
                    EditorCommand::LayerViaCopy | EditorCommand::LayerViaCut
                ) {
                    self.alloc_layer_id()
                } else {
                    LayerId(0)
                };
                let res =
                    self.with_active_doc_mut(|doc| doc.apply_selection_command(&cmd, new_layer_id));
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::CropCanvas { rect } => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.cancel_live_stroke();
                    doc.crop_to_rect(rect)
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::ApplyBrushStroke { params, points } => {
                let quick_mask_mode = self.state.quick_mask_mode;
                let res = self.with_active_doc_mut(|doc| {
                    doc.apply_brush_stroke_atomic(params, &points, quick_mask_mode)
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::Undo => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.floating_move = None;
                    doc.cancel_live_stroke();
                    let Some(rec) = doc.history.step_undo() else {
                        return Err((
                            "nothing_to_undo",
                            "history is already at initial state".to_owned(),
                        ));
                    };
                    doc.apply_history_op(&rec.op, false);
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::Redo => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.floating_move = None;
                    doc.cancel_live_stroke();
                    let Some(rec) = doc.history.step_redo() else {
                        return Err((
                            "nothing_to_redo",
                            "history is already at latest state".to_owned(),
                        ));
                    };
                    doc.apply_history_op(&rec.op, true);
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::JumpHistory { index } => {
                let res = self.with_active_doc_mut(|doc| {
                    doc.floating_move = None;
                    doc.cancel_live_stroke();
                    let max_idx = doc.history.entry_count().saturating_sub(1);
                    if index > max_idx {
                        return Err((
                            "invalid_history_index",
                            format!("history index {index} out of range 0..={max_idx}"),
                        ));
                    }
                    while doc.history.cursor() > index {
                        if let Some(rec) = doc.history.step_undo() {
                            doc.apply_history_op(&rec.op, false);
                        } else {
                            break;
                        }
                    }
                    while doc.history.cursor() < index {
                        if let Some(rec) = doc.history.step_redo() {
                            doc.apply_history_op(&rec.op, true);
                        } else {
                            break;
                        }
                    }
                    Ok(())
                });
                match res {
                    Ok(()) => self.ok_response(&env),
                    Err((c, m)) => self.err_response(&env, c, m),
                }
            }
            EditorCommand::FocusWindow => {
                self.state.focus_request_seq += 1;
                if let Some(hook) = &self.focus_hook {
                    hook(None);
                }
                self.ok_response(&env)
            }
            EditorCommand::ActivateWindow { activation_token } => {
                self.state.focus_request_seq += 1;
                if let Some(hook) = &self.focus_hook {
                    hook(activation_token);
                }
                self.ok_response(&env)
            }
            EditorCommand::DebugUiAction { .. } => self.ok_response(&env),
        }
    }
}

fn file_name_or_untitled(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_owned()
}

impl AppCore for EditorCore {
    type Command = EditorCommand;
    type Query = EditorQuery;
    type Event = EditorEvent;
    type State = EditorState;
    type Custom = EditorCoreCustom;

    fn snapshot(&self) -> Self::State {
        self.state.clone()
    }

    fn revision(&self) -> u64 {
        self.state.revision
    }

    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
        self.dispatch_inner(envelope)
    }

    fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
        match query {
            EditorQuery::State => serde_json::to_value(&self.state)
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            EditorQuery::NormalizedState => serde_json::to_value(self.state.normalized())
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            EditorQuery::Schema => Ok(protocol_schemas()),
            EditorQuery::Config => serde_json::to_value(&self.config)
                .map_err(|e| ProtocolError::new("serialize_error", e.to_string())),
            EditorQuery::Diagnostics => {
                let diag = self
                    .diagnostics
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                serde_json::to_value(diag)
                    .map_err(|e| ProtocolError::new("serialize_error", e.to_string()))
            }
            EditorQuery::SupportedFormats => Ok(json!({
                "extensions": all_supported_extensions(),
                "count": SUPPORTED_IMAGE_SPECS.len(),
                "native_project": ["ora"],
                "layered_import": ["ora", "psd"],
            })),
        }
    }

    fn on_dispatch_done(
        &mut self,
        envelope: &Envelope<Self::Command>,
        response: &CommandResponse,
        ctx: &RuntimeContext<Self>,
    ) {
        if let EditorCommand::DebugUiAction { target_id, action } = &envelope.command {
            ctx.emit_event(EditorEvent::UiActionRequested {
                request_id: envelope.id.clone(),
                target_id: target_id.clone(),
                action: action.clone(),
            });
        }
        if response.ok {
            ctx.emit_event(EditorEvent::StateChanged {
                revision: self.state.revision,
            });
        } else if let Some(err) = &response.error {
            ctx.emit_event(EditorEvent::ErrorRaised {
                revision: self.state.revision,
                error: err.clone(),
            });
        }
    }

    fn handle_custom(&mut self, msg: Self::Custom, ctx: &RuntimeContext<Self>) {
        match msg {
            EditorCoreCustom::UiActionComplete => {}
            EditorCoreCustom::SyncStoreState => {
                self.sync_state_after_store_mutation();
                ctx.emit_event(EditorEvent::StateChanged {
                    revision: self.state.revision,
                });
            }
        }
    }
}

/// Premultiplied-alpha-safe bilinear resize for straight RGBA8 buffers (used by `FitLayerToCanvas`).
fn resize_rgba8_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut out = vec![0u8; dw * dh * 4];

    let scale_x = (sw as f64) / (dw as f64);
    let scale_y = (sh as f64) / (dh as f64);
    let max_sx = (sw - 1) as f64;
    let max_sy = (sh - 1) as f64;

    for y in 0..dh {
        let fy = (((y as f64) + 0.5) * scale_y - 0.5).clamp(0.0, max_sy);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = (fy - (y0 as f64)) as f32;
        let iwy = 1.0 - wy;

        for x in 0..dw {
            let fx = (((x as f64) + 0.5) * scale_x - 0.5).clamp(0.0, max_sx);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = (fx - (x0 as f64)) as f32;
            let iwx = 1.0 - wx;

            let w00 = iwx * iwy;
            let w10 = wx * iwy;
            let w01 = iwx * wy;
            let w11 = wx * wy;

            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;

            let a00 = f32::from(src[i00 + 3]) * w00;
            let a10 = f32::from(src[i10 + 3]) * w10;
            let a01 = f32::from(src[i01 + 3]) * w01;
            let a11 = f32::from(src[i11 + 3]) * w11;
            let a_sum = a00 + a10 + a01 + a11;

            let dst = (y * dw + x) * 4;
            if a_sum <= 1e-4 {
                continue;
            }
            let inv_a = 1.0 / a_sum;
            for c in 0..3 {
                let v = (f32::from(src[i00 + c]) * a00
                    + f32::from(src[i10 + c]) * a10
                    + f32::from(src[i01 + c]) * a01
                    + f32::from(src[i11 + c]) * a11)
                    * inv_a;
                out[dst + c] = v.round().clamp(0.0, 255.0) as u8;
            }
            out[dst + 3] = a_sum.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn to_edit_resample(r: EditorResample) -> EditResample {
    match r {
        EditorResample::Nearest => EditResample::Nearest,
        EditorResample::Bilinear => EditResample::Triangle,
        EditorResample::Bicubic => EditResample::CatmullRom,
        EditorResample::Gaussian => EditResample::Gaussian,
        EditorResample::Lanczos => EditResample::Lanczos3,
    }
}

fn resize_canvas_doc(
    doc: &mut EditorDocument,
    width: u32,
    height: u32,
    anchor_x: f32,
    anchor_y: f32,
    background: Option<Option<[u8; 3]>>,
) -> Result<(), (&'static str, String)> {
    let new_w = width.clamp(16, 16_384);
    let new_h = height.clamp(16, 16_384);
    let old_w = doc.canvas_width;
    let old_h = doc.canvas_height;
    if old_w == new_w
        && old_h == new_h
        && background.is_none_or(|b| b == doc.background && doc.background_visible)
    {
        return Ok(());
    }
    doc.cancel_live_stroke();
    doc.floating_move = None;

    let ax = if anchor_x.is_finite() {
        anchor_x.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let ay = if anchor_y.is_finite() {
        anchor_y.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let shift_x = ((new_w as i32 - old_w as i32) as f32 * ax).round() as i32;
    let shift_y = ((new_h as i32 - old_h as i32) as f32 * ay).round() as i32;

    let mut ops = Vec::new();
    if shift_x != 0 || shift_y != 0 {
        for layer in &doc.layers {
            ops.push(HistoryOp::MoveLayer {
                layer_id: layer.meta.id,
                old_x: layer.meta.offset_x,
                old_y: layer.meta.offset_y,
                new_x: layer.meta.offset_x.saturating_add(shift_x),
                new_y: layer.meta.offset_y.saturating_add(shift_y),
            });
            // `MoveLayer` already shifts `mask_offset` when `mask_linked == true`.
            if !layer.meta.mask_linked && layer.mask.is_some() {
                ops.push(HistoryOp::MoveLayerMask {
                    layer_id: layer.meta.id,
                    old_x: layer.meta.mask_offset_x,
                    old_y: layer.meta.mask_offset_y,
                    new_x: layer.meta.mask_offset_x.saturating_add(shift_x),
                    new_y: layer.meta.mask_offset_y.saturating_add(shift_y),
                });
            }
        }
        if !doc.guides.is_empty() {
            let new_guides = doc
                .guides
                .iter()
                .map(|g| {
                    let mut g = g.clone();
                    g.position_px += match g.orientation {
                        editor_protocol::GuideOrientation::Vertical => shift_x as f32,
                        editor_protocol::GuideOrientation::Horizontal => shift_y as f32,
                    };
                    g
                })
                .collect();
            ops.push(HistoryOp::SetGuides {
                old_guides: doc.guides.clone(),
                new_guides,
            });
        }
    }
    if old_w != new_w || old_h != new_h {
        ops.push(HistoryOp::ResizeCanvas {
            old_width: old_w,
            old_height: old_h,
            new_width: new_w,
            new_height: new_h,
        });
    }
    if let Some(sel) = &doc.selection
        && (shift_x != 0 || shift_y != 0 || new_w < old_w || new_h < old_h)
    {
        let new_sel = sel.offset(shift_x, shift_y, new_w, new_h);
        ops.push(HistoryOp::SetSelection {
            old: Some(sel.clone()),
            new: new_sel,
        });
    }
    if let Some(next_bg) = background
        && (doc.background != next_bg || !doc.background_visible)
    {
        ops.push(HistoryOp::SetCanvasBackground {
            old_color: doc.background,
            old_visible: doc.background_visible,
            new_color: next_bg,
            new_visible: true,
        });
    }
    if ops.is_empty() {
        return Ok(());
    }
    let op = if ops.len() == 1 {
        ops.pop().unwrap()
    } else {
        HistoryOp::Batch(ops)
    };
    doc.apply_history_op(&op, true);
    doc.push_history(HistoryRecord::new(
        format!("Resize Canvas {new_w}×{new_h}"),
        op,
        None,
    ));
    Ok(())
}

fn resize_image_doc(
    doc: &mut EditorDocument,
    width: u32,
    height: u32,
    resample: EditorResample,
    pad_rgba: Option<[u8; 4]>,
) -> Result<(), (&'static str, String)> {
    let new_w = width.clamp(16, 16_384);
    let new_h = height.clamp(16, 16_384);
    let old_w = doc.canvas_width.max(1);
    let old_h = doc.canvas_height.max(1);

    doc.cancel_live_stroke();
    doc.floating_move = None;

    if old_w == new_w && old_h == new_h && pad_rgba.is_none() {
        return Ok(());
    }

    let l2_resample = to_edit_resample(resample);
    let (sx, sy, pad_x, pad_y) = if pad_rgba.is_some() {
        let s = (new_w as f32 / old_w as f32).min(new_h as f32 / old_h as f32);
        let fit_w = (old_w as f32 * s).round().clamp(1.0, new_w as f32);
        let fit_h = (old_h as f32 * s).round().clamp(1.0, new_h as f32);
        (
            fit_w / old_w as f32,
            fit_h / old_h as f32,
            (new_w as f32 - fit_w) * 0.5,
            (new_h as f32 - fit_h) * 0.5,
        )
    } else {
        (
            new_w as f32 / old_w as f32,
            new_h as f32 / old_h as f32,
            0.0f32,
            0.0f32,
        )
    };

    let mut ops = Vec::new();
    for layer in &doc.layers {
        let lid = layer.meta.id;
        if let Some(surf) = layer.raster_surface() {
            if let Some((bx0, by0, lw, lh, rgba)) = surf.to_bounded_rgba8() {
                let nlw = ((lw as f32 * sx).round() as u32).max(1);
                let nlh = ((lh as f32 * sy).round() as u32).max(1);
                let (out_w, out_h, out_rgba) = if nlw == lw && nlh == lh {
                    (lw, lh, rgba)
                } else {
                    resize_rgba8_buffer(&rgba, lw, lh, nlw, nlh, l2_resample)
                        .map_err(|e| ("resize_failed", e))?
                };
                let new_surf = TiledSurface::from_rgba8(out_w, out_h, &out_rgba);
                let new_ox = (pad_x + (layer.meta.offset_x + bx0) as f32 * sx).round() as i32;
                let new_oy = (pad_y + (layer.meta.offset_y + by0) as f32 * sy).round() as i32;
                ops.push(HistoryOp::ReplaceLayerSurface {
                    layer_id: lid,
                    old_surface: surf.clone(),
                    old_offset_x: layer.meta.offset_x,
                    old_offset_y: layer.meta.offset_y,
                    new_surface: new_surf,
                    new_offset_x: new_ox,
                    new_offset_y: new_oy,
                });
            } else {
                let new_ox = (pad_x + layer.meta.offset_x as f32 * sx).round() as i32;
                let new_oy = (pad_y + layer.meta.offset_y as f32 * sy).round() as i32;
                if new_ox != layer.meta.offset_x || new_oy != layer.meta.offset_y {
                    if layer.mask.is_some() {
                        ops.push(HistoryOp::ReplaceLayerSurface {
                            layer_id: lid,
                            old_surface: surf.clone(),
                            old_offset_x: layer.meta.offset_x,
                            old_offset_y: layer.meta.offset_y,
                            new_surface: TiledSurface::new(),
                            new_offset_x: new_ox,
                            new_offset_y: new_oy,
                        });
                    } else {
                        ops.push(HistoryOp::MoveLayer {
                            layer_id: lid,
                            old_x: layer.meta.offset_x,
                            old_y: layer.meta.offset_y,
                            new_x: new_ox,
                            new_y: new_oy,
                        });
                    }
                }
            }
        }

        if let Some(mask) = &layer.mask {
            if mask.tile_count() == 0 {
                let new_mox = (pad_x + layer.meta.mask_offset_x as f32 * sx).round() as i32;
                let new_moy = (pad_y + layer.meta.mask_offset_y as f32 * sy).round() as i32;
                if new_mox != layer.meta.mask_offset_x || new_moy != layer.meta.mask_offset_y {
                    ops.push(HistoryOp::MoveLayerMask {
                        layer_id: lid,
                        old_x: layer.meta.mask_offset_x,
                        old_y: layer.meta.mask_offset_y,
                        new_x: new_mox,
                        new_y: new_moy,
                    });
                }
            } else if let Some([mx0, my0, mx1, my1]) = mask.bounds_px() {
                let mw = u32::try_from(mx1.saturating_sub(mx0)).unwrap_or(0);
                let mh = u32::try_from(my1.saturating_sub(my0)).unwrap_or(0);
                if mw > 0 && mh > 0 {
                    let mut mask_rgba = vec![0u8; (mw as usize) * (mh as usize) * 4];
                    for y in 0..mh {
                        let ly = i64::from(my0) + i64::from(y);
                        let row_off = (y as usize) * (mw as usize) * 4;
                        for x in 0..mw {
                            let lx = i64::from(mx0) + i64::from(x);
                            let v = mask.get_alpha(lx, ly);
                            let off = row_off + (x as usize) * 4;
                            mask_rgba[off] = v;
                            mask_rgba[off + 1] = v;
                            mask_rgba[off + 2] = v;
                            mask_rgba[off + 3] = 255;
                        }
                    }
                    let nmw = ((mw as f32 * sx).round() as u32).max(1);
                    let nmh = ((mh as f32 * sy).round() as u32).max(1);
                    let (out_mw, out_mh, out_mask_rgba) = if nmw == mw && nmh == mh {
                        (mw, mh, mask_rgba)
                    } else {
                        resize_rgba8_buffer(&mask_rgba, mw, mh, nmw, nmh, l2_resample)
                            .map_err(|e| ("resize_failed", e))?
                    };
                    let new_mask = TiledMask::from_rgba8_r_with_default(
                        out_mw,
                        out_mh,
                        mask.default_value(),
                        &out_mask_rgba,
                    );
                    let new_mox =
                        (pad_x + (layer.meta.mask_offset_x + mx0) as f32 * sx).round() as i32;
                    let new_moy =
                        (pad_y + (layer.meta.mask_offset_y + my0) as f32 * sy).round() as i32;
                    ops.push(HistoryOp::ReplaceLayerMask {
                        layer_id: lid,
                        old_mask: Some(mask.clone()),
                        new_mask: Some(new_mask),
                        old_offset_x: layer.meta.mask_offset_x,
                        old_offset_y: layer.meta.mask_offset_y,
                        new_offset_x: new_mox,
                        new_offset_y: new_moy,
                    });
                }
            }
        }
    }

    if !doc.guides.is_empty() {
        let new_guides = doc
            .guides
            .iter()
            .map(|g| {
                let mut g = g.clone();
                g.position_px = match g.orientation {
                    editor_protocol::GuideOrientation::Horizontal => pad_y + g.position_px * sy,
                    editor_protocol::GuideOrientation::Vertical => pad_x + g.position_px * sx,
                };
                g
            })
            .collect();
        ops.push(HistoryOp::SetGuides {
            old_guides: doc.guides.clone(),
            new_guides,
        });
    }

    if let Some(sel) = &doc.selection {
        let new_sel = if let Some([rx0, ry0, rx1, ry1]) = sel.rect_hint() {
            let nx0 = (pad_x + rx0 as f32 * sx).round() as i32;
            let ny0 = (pad_y + ry0 as f32 * sy).round() as i32;
            let nx1 = (pad_x + rx1 as f32 * sx).round() as i32;
            let ny1 = (pad_y + ry1 as f32 * sy).round() as i32;
            if nx0 <= 0 && ny0 <= 0 && nx1 >= new_w as i32 && ny1 >= new_h as i32 {
                SelectionMask::select_all(new_w, new_h)
            } else {
                SelectionMask::from_rect([nx0, ny0, nx1, ny1], new_w, new_h, 0.0)
            }
        } else if let Some([bx0, by0, bx1, by1]) = sel.bounds_px() {
            let sw = u32::try_from(bx1.saturating_sub(bx0)).unwrap_or(0);
            let sh = u32::try_from(by1.saturating_sub(by0)).unwrap_or(0);
            if sw > 0 && sh > 0 {
                let mut sel_rgba = vec![0u8; (sw as usize) * (sh as usize) * 4];
                let mut rd = SelectionReader::new(sel);
                for y in 0..sh {
                    let sy_px = by0 + y as i32;
                    let row_off = (y as usize) * (sw as usize) * 4;
                    for x in 0..sw {
                        let sx_px = bx0 + x as i32;
                        let v = rd.get(sx_px, sy_px);
                        let off = row_off + (x as usize) * 4;
                        sel_rgba[off] = v;
                        sel_rgba[off + 1] = v;
                        sel_rgba[off + 2] = v;
                        sel_rgba[off + 3] = 255;
                    }
                }
                let nsw = ((sw as f32 * sx).round() as u32).max(1);
                let nsh = ((sh as f32 * sy).round() as u32).max(1);
                let (out_sw, out_sh, out_sel_rgba) = if nsw == sw && nsh == sh {
                    (sw, sh, sel_rgba)
                } else {
                    resize_rgba8_buffer(&sel_rgba, sw, sh, nsw, nsh, l2_resample)
                        .map_err(|e| ("resize_failed", e))?
                };
                let nox = (pad_x + bx0 as f32 * sx).round() as i32;
                let noy = (pad_y + by0 as f32 * sy).round() as i32;
                SelectionMask::from_rgba8_r_at_offset(
                    nox,
                    noy,
                    out_sw,
                    out_sh,
                    &out_sel_rgba,
                    new_w,
                    new_h,
                )
            } else {
                None
            }
        } else {
            None
        };
        ops.push(HistoryOp::SetSelection {
            old: Some(sel.clone()),
            new: new_sel,
        });
    }

    if let Some(pad) = pad_rgba {
        let next_bg = if pad[3] > 0 {
            Some([pad[0], pad[1], pad[2]])
        } else {
            None
        };
        if doc.background != next_bg || !doc.background_visible {
            ops.push(HistoryOp::SetCanvasBackground {
                old_color: doc.background,
                old_visible: doc.background_visible,
                new_color: next_bg,
                new_visible: true,
            });
        }
    }

    if old_w != new_w || old_h != new_h {
        ops.push(HistoryOp::ResizeCanvas {
            old_width: old_w,
            old_height: old_h,
            new_width: new_w,
            new_height: new_h,
        });
    }

    if ops.is_empty() {
        return Ok(());
    }
    let op = if ops.len() == 1 {
        ops.pop().unwrap()
    } else {
        HistoryOp::Batch(ops)
    };
    doc.apply_history_op(&op, true);
    doc.push_history(HistoryRecord::new(
        format!("Resize Image {new_w}×{new_h}"),
        op,
        None,
    ));
    Ok(())
}
