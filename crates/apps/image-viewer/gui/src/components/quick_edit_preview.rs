//! Committed Quick Edit preview: renders the applied edit stack once per revision and keeps a
//! single GPU texture for the canvas.
//!
//! Quick Edit is non-destructive, so the canvas must show the *result* of the committed stack
//! without ever touching the source file. Rendering reuses `viewer_core::edit::render_edited`
//! (the exact function export and printing call) on a worker thread, and only the finished
//! RGBA8 buffer comes back here to be uploaded. The cache key is
//! `ViewerEditState::revision`; a render that finishes after another mutation is discarded
//! rather than shown, so fast `Undo`/`Redo` clicks can never paint a half-applied image.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use comp_image::{ColorAdjustLut, EditResample, resize_rgba8_buffer};
use egui::TextureHandle;
use viewer_core::edit::{EditSource, render_edited};
use viewer_protocol::{ViewerEditOp, ViewerEditRequest};

/// Downscale the committed preview so a `16K` crop never uploads hundreds of megabytes.
pub const PREVIEW_MAX_EDGE: u32 = 3072;

/// Everything the cache needs from the app for one frame.
pub struct QuickEditPreviewCtx<'a> {
    /// Monotonic revision of the committed stack (`0` = nothing applied).
    pub revision: u64,
    /// `ViewerState::content_generation`, to drop a preview rendered for the previous image.
    pub content_generation: u64,
    pub source_size: Option<[u32; 2]>,
    /// Full-resolution straight RGBA8 of the active frame.
    pub source: Option<&'a [u8]>,
    /// Committed edit stack (already applied to the canvas by this cache).
    pub ops: &'a [ViewerEditOp],
    pub rotation_deg: i16,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Normalized 3x256 channel LUT of the Color & Light session (`None` = identity).
    pub color_lut: Option<&'a ColorAdjustLut>,
}

/// A finished preview, ready to upload.
#[derive(Default)]
pub struct PreviewSlot {
    pub size: [u32; 2],
    pub rgba8: Vec<u8>,
}

/// Worker → UI channel payload: `(revision, content_generation, result)`.
type PreviewMessage = (u64, u64, Result<PreviewSlot, String>);

#[derive(Default)]
pub struct QuickEditPreviewCache {
    texture: Option<TextureHandle>,
    revision: u64,
    content_generation: u64,
    size: [u32; 2],
    /// Revision currently being rendered off-thread (`0` = idle).
    in_flight: u64,
    rx: Option<Receiver<PreviewMessage>>,
    render_count: u64,
    last_error: Option<String>,
}

impl QuickEditPreviewCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the texture and any in-flight render (new image, panel closed, export done).
    pub fn clear(&mut self) {
        self.texture = None;
        self.revision = 0;
        self.content_generation = 0;
        self.in_flight = 0;
        self.rx = None;
        self.size = [0, 0];
    }

    pub fn is_rendering(&self) -> bool {
        self.in_flight != 0
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn render_count(&self) -> u64 {
        self.render_count
    }

    /// Size of the preview currently on the GPU (`None` when nothing is applied).
    pub fn texture_size(&self) -> Option<[u32; 2]> {
        self.texture.as_ref().map(|_| self.size)
    }

    /// Upload an already-rendered preview (tests and the synchronous fallback).
    pub fn install_ready(
        &mut self,
        ctx: &egui::Context,
        revision: u64,
        content_generation: u64,
        slot: PreviewSlot,
    ) {
        if slot.size[0] == 0 || slot.size[1] == 0 {
            return;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [slot.size[0] as usize, slot.size[1] as usize],
            &slot.rgba8,
        );
        self.texture =
            Some(ctx.load_texture("quick-edit-preview", image, egui::TextureOptions::LINEAR));
        self.revision = revision;
        self.content_generation = content_generation;
        self.size = slot.size;
    }

    /// Texture + size to paint this frame, starting or collecting the render for `revision`.
    pub fn texture_for(
        &mut self,
        ctx: &egui::Context,
        spec: QuickEditPreviewCtx<'_>,
    ) -> Option<(&TextureHandle, [u32; 2])> {
        // Nothing applied: the canvas paints the decoded frame itself.
        if spec.revision == 0 || spec.ops.is_empty() {
            if self.texture.is_some() || self.in_flight != 0 {
                self.clear();
            }
            return None;
        }
        // A different image: everything on screen / in flight belongs to the old one.
        if self.content_generation != 0 && self.content_generation != spec.content_generation {
            self.clear();
        }
        if self.revision != spec.revision && self.in_flight != spec.revision {
            // A newer stack mutation superseded whatever is on screen / in flight.
            self.texture = None;
            self.size = [0, 0];
            self.in_flight = 0;
            self.rx = None;
        }

        self.collect(ctx, spec.revision, spec.content_generation);

        if self.texture.is_none()
            && self.in_flight == 0
            && let (Some(source), Some(source_size)) = (spec.source, spec.source_size)
        {
            self.in_flight = spec.revision;
            self.render_count += 1;
            let (tx, rx) = channel();
            let job = PreviewJob {
                width: source_size[0],
                height: source_size[1],
                rgba8: source.to_vec(),
                rotation_deg: spec.rotation_deg,
                flip_h: spec.flip_h,
                flip_v: spec.flip_v,
                ops: spec.ops.to_vec(),
                color_lut: spec.color_lut.cloned(),
            };
            let (revision, generation) = (spec.revision, spec.content_generation);
            // IMPORTANT: install the receiver *before* spawning, otherwise a fast worker can
            // finish and drop its end of the channel while `self.rx` is still `None`, and the
            // finished render would be lost forever (worker joined, worker dropped).
            self.rx = Some(rx);
            std::thread::spawn(move || {
                let out = render_preview(&job);
                let _ = tx.send((revision, generation, out));
            });
            ctx.request_repaint();
        }

        if self.revision == spec.revision {
            return self.texture.as_ref().map(|tex| (tex, self.size));
        }
        None
    }

    fn collect(&mut self, ctx: &egui::Context, revision: u64, generation: u64) {
        let Some(rx) = &self.rx else {
            return;
        };
        match rx.try_recv() {
            Ok((done_revision, done_generation, result)) => {
                self.rx = None;
                self.in_flight = 0;
                self.last_error = None;
                if done_revision == revision && done_generation == generation {
                    match result {
                        Ok(slot) => self.install_ready(ctx, revision, generation, slot),
                        Err(err) => self.last_error = Some(err),
                    }
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                self.in_flight = 0;
                self.last_error = Some("preview worker stopped".to_owned());
            }
        }
    }
}

/// Everything the worker needs (owned, `Send`).
pub struct PreviewJob {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    pub rotation_deg: i16,
    pub flip_h: bool,
    pub flip_v: bool,
    pub ops: Vec<ViewerEditOp>,
    pub color_lut: Option<ColorAdjustLut>,
}

/// Apply the view transform + edit stack and downscale both huge inputs and outputs to [`PREVIEW_MAX_EDGE`].
pub fn render_preview(job: &PreviewJob) -> Result<PreviewSlot, String> {
    if job.width == 0 || job.height == 0 {
        return Err("source size is empty".to_owned());
    }
    let ([sw, sh], src_rgba8) = clamp_preview(job.width, job.height, &job.rgba8)?;
    let source = EditSource::new(sw, sh, src_rgba8).with_view_transform(
        job.rotation_deg,
        job.flip_h,
        job.flip_v,
    );
    let preview_ops: Vec<ViewerEditOp> = job
        .ops
        .iter()
        .cloned()
        .map(|op| match op {
            ViewerEditOp::Resize {
                width,
                height,
                resample,
                pad_rgba,
            } if width.max(height) > PREVIEW_MAX_EDGE => {
                let scale = PREVIEW_MAX_EDGE as f32 / width.max(height) as f32;
                ViewerEditOp::Resize {
                    width: ((width as f32 * scale).round() as u32).max(1),
                    height: ((height as f32 * scale).round() as u32).max(1),
                    resample,
                    pad_rgba,
                }
            }
            other => other,
        })
        .collect();
    let request = ViewerEditRequest {
        ops: preview_ops,
        include_view_transform: true,
        include_color_adjust: true,
        color: None,
    };
    // `render_edited` takes the raw params; channel LUTs cannot round-trip back to them, so the
    // worker applies the same LUT the viewport uses instead.
    let (width, height, mut rgba8) = render_edited(&source, &request, None)?;
    if let Some(lut) = &job.color_lut {
        lut.apply_rgba8_in_place(&mut rgba8);
    }
    let (size, rgba8) = clamp_preview(width, height, &rgba8)?;
    Ok(PreviewSlot { size, rgba8 })
}

/// Shrink an RGBA8 buffer so neither edge exceeds [`PREVIEW_MAX_EDGE`].
pub fn clamp_preview(width: u32, height: u32, rgba8: &[u8]) -> Result<([u32; 2], Vec<u8>), String> {
    let max_edge = width.max(height);
    if max_edge <= PREVIEW_MAX_EDGE {
        return Ok(([width, height], rgba8.to_vec()));
    }
    let scale = PREVIEW_MAX_EDGE as f32 / max_edge as f32;
    let out_w = ((width as f32 * scale).round() as u32).max(1);
    let out_h = ((height as f32 * scale).round() as u32).max(1);
    let (out_w, out_h, pixels) =
        resize_rgba8_buffer(rgba8, width, height, out_w, out_h, EditResample::Triangle)?;
    Ok(([out_w, out_h], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_applies_rotation_and_clamps_edges() {
        // 8x4 opaque red, rotated by one quarter => 4x8.
        let pixels = vec![255u8; 8 * 4 * 4];
        let job = PreviewJob {
            width: 8,
            height: 4,
            rgba8: pixels,
            rotation_deg: 90,
            flip_h: false,
            flip_v: false,
            ops: Vec::new(),
            color_lut: None,
        };
        let slot = render_preview(&job).expect("preview renders");
        assert_eq!(slot.size, [4, 8]);
        assert_eq!(slot.rgba8.len(), 4 * 8 * 4);
    }

    #[test]
    fn clamp_preview_is_a_no_op_below_the_cap() {
        let buf = vec![0u8; 4 * 4 * 4];
        let (size, out) = clamp_preview(4, 4, &buf).expect("clamps");
        assert_eq!(size, [4, 4]);
        assert_eq!(out.len(), buf.len());
    }

    #[test]
    fn crop_reduces_the_preview_and_keeps_it_transparent_aware() {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for px in pixels.as_chunks_mut::<4>().0 {
            *px = [10, 20, 30, 255];
        }
        let job = PreviewJob {
            width: 16,
            height: 16,
            rgba8: pixels,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
            ops: vec![ViewerEditOp::Crop {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 0.5,
            }],
            color_lut: None,
        };
        let slot = render_preview(&job).expect("crop renders");
        assert_eq!(slot.size, [8, 8]);
        assert_eq!(&slot.rgba8[..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn cache_renders_asynchronously_then_serves_the_texture() {
        let ctx = egui::Context::default();
        let mut cache = QuickEditPreviewCache::new();
        let pixels = vec![255u8; 4 * 4 * 4];
        let ops = vec![ViewerEditOp::Rotate { quarters: 1 }];
        let spec = QuickEditPreviewCtx {
            revision: 1,
            content_generation: 7,
            source_size: Some([4, 4]),
            source: Some(&pixels),
            ops: &ops,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
            color_lut: None,
        };
        // First frame starts the worker and paints nothing yet.
        assert!(cache.texture_for(&ctx, spec).is_none());
        assert!(cache.is_rendering());
        assert_eq!(cache.render_count(), 1);
        // Later frames collect the finished buffer.
        let mut served = None;
        for _ in 0..200 {
            let spec = QuickEditPreviewCtx {
                revision: 1,
                content_generation: 7,
                source_size: Some([4, 4]),
                source: Some(&pixels),
                ops: &ops,
                rotation_deg: 0,
                flip_h: false,
                flip_v: false,
                color_lut: None,
            };
            if cache.texture_for(&ctx, spec).is_some() {
                served = cache.texture_size();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(served, Some([4, 4]));
        assert!(!cache.is_rendering());
    }

    #[test]
    fn clearing_the_stack_drops_the_preview() {
        let ctx = egui::Context::default();
        let mut cache = QuickEditPreviewCache::new();
        cache.install_ready(
            &ctx,
            3,
            1,
            PreviewSlot {
                size: [2, 2],
                rgba8: vec![0u8; 2 * 2 * 4],
            },
        );
        assert_eq!(cache.texture_size(), Some([2, 2]));
        let spec = QuickEditPreviewCtx {
            revision: 0,
            content_generation: 1,
            source_size: Some([2, 2]),
            source: None,
            ops: &[],
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
            color_lut: None,
        };
        assert!(cache.texture_for(&ctx, spec).is_none());
        assert!(cache.texture_size().is_none());
    }
}
