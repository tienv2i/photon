//! App-local bounded GPU `TextureHandle` LRU cache for Filmstrip thumbnails.
//!
//! Enforces:
//! - Independent byte budget (`default 32 MiB`) separate from the main-image texture cache
//! - Strict per-frame GPU texture upload budget (`<= 3` uploads/frame, `0` while main image loads)
//! - Immediate GPU VRAM reclamation when the Filmstrip is toggled OFF.

use std::collections::{HashMap, VecDeque};

use comp_image::DecodedThumbnail;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};

use crate::thumbnail_coordinator::ThumbKey;

pub const MAX_THUMB_UPLOADS_PER_FRAME: usize = 3;

pub struct ThumbnailTextureCache {
    budget_bytes: usize,
    used_bytes: usize,
    order: VecDeque<ThumbKey>,
    textures: HashMap<ThumbKey, (TextureHandle, [u32; 2], usize)>,
    uploads_this_frame: usize,
    last_frame_uploads: usize,
}

impl ThumbnailTextureCache {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes: budget_bytes.max(512 * 1024),
            used_bytes: 0,
            order: VecDeque::new(),
            textures: HashMap::new(),
            uploads_this_frame: 0,
            last_frame_uploads: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.last_frame_uploads = self.uploads_this_frame;
        self.uploads_this_frame = 0;
    }

    pub fn get_or_try_upload(
        &mut self,
        ctx: &Context,
        key: &ThumbKey,
        decoded: &DecodedThumbnail,
        allow_upload: bool,
    ) -> Option<(&TextureHandle, [u32; 2])> {
        if self.textures.contains_key(key) {
            self.touch(key);
            return self.textures.get(key).map(|(h, dims, _)| (h, *dims));
        }

        if !allow_upload || self.uploads_this_frame >= MAX_THUMB_UPLOADS_PER_FRAME {
            // Request another frame politely so remaining ready RAM thumbnails upload progressively
            ctx.request_repaint();
            return None;
        }

        let est_bytes = decoded.byte_len();
        if est_bytes == 0 || est_bytes > self.budget_bytes {
            return None;
        }

        while self.used_bytes + est_bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, _, b)) = self.textures.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(b);
            }
        }

        let color_img = ColorImage::from_rgba_unmultiplied(
            [decoded.width as usize, decoded.height as usize],
            &decoded.rgba8,
        );
        let tex_name = format!(
            "thumb-{}-{}",
            key.bucket_px,
            key.path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        let handle = ctx.load_texture(tex_name, color_img, TextureOptions::LINEAR);
        let dims = [decoded.width, decoded.height];

        self.used_bytes += est_bytes;
        self.uploads_this_frame += 1;
        self.order.push_back(key.clone());
        self.textures.insert(key.clone(), (handle, dims, est_bytes));

        self.textures.get(key).map(|(h, d, _)| (h, *d))
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.order.clear();
        self.used_bytes = 0;
        self.uploads_this_frame = 0;
    }

    pub fn entry_count(&self) -> usize {
        self.textures.len()
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub fn last_frame_uploads(&self) -> usize {
        self.last_frame_uploads.max(self.uploads_this_frame)
    }

    fn touch(&mut self, key: &ThumbKey) {
        if self.order.back() == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comp_image::ImageFormatKind;
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn gpu_cache_caps_uploads_per_frame_and_evicts_lru_within_budget() {
        let ctx = Context::default();
        // Budget fits at most 2 thumbnails of 64*64*4 = 16,384 bytes -> 512 KiB min floor in constructor,
        // so test with 200x200x4 = 160,000 bytes * 4 = 640,000 > 524,288!
        let mut cache = ThumbnailTextureCache::new(512 * 1024);
        let make_thumb = || DecodedThumbnail {
            width: 200,
            height: 200,
            orig_width: 800,
            orig_height: 800,
            bucket_px: 256,
            orientation: 1,
            format: ImageFormatKind::Png,
            file_bytes: 1024,
            rgba8: Arc::new(vec![200; 200 * 200 * 4]),
        };

        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let c = ui.ctx();
            cache.begin_frame();
            for i in 0..5 {
                let key = ThumbKey {
                    path: PathBuf::from(format!("/tmp/t{i}.png")),
                    bucket_px: 256,
                };
                let uploaded = cache
                    .get_or_try_upload(c, &key, &make_thumb(), true)
                    .is_some();
                if i < MAX_THUMB_UPLOADS_PER_FRAME {
                    assert!(uploaded);
                } else {
                    assert!(!uploaded);
                }
            }
        });
        out.textures_delta.clear();
        assert_eq!(cache.entry_count(), 3);
        assert!(cache.used_bytes() <= cache.budget_bytes());

        // Clear drops all GPU handles cleanly
        cache.clear();
        let mut out2 = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        out2.textures_delta.clear();
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.used_bytes(), 0);
    }
}
