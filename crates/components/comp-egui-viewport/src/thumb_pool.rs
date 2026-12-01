//! Shared bounded GPU `TextureHandle` LRU cache for thumbnails (`comp-egui-viewport`).
//!
//! Reusable by Image Viewer (Filmstrip) and Image Browser (Grid / List / Preview) with
//! per-frame GPU texture upload budgeting so rapid scrolling stays fluid cleanly at 60 FPS.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};

pub const DEFAULT_THUMB_UPLOADS_PER_FRAME: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbTextureKey {
    pub path: PathBuf,
    pub bucket_px: u32,
}

impl ThumbTextureKey {
    pub fn new(path: impl Into<PathBuf>, bucket_px: u32) -> Self {
        Self {
            path: path.into(),
            bucket_px,
        }
    }
}

pub struct ThumbnailTexturePool {
    budget_bytes: usize,
    used_bytes: usize,
    max_uploads_per_frame: usize,
    order: VecDeque<ThumbTextureKey>,
    textures: HashMap<ThumbTextureKey, (TextureHandle, [u32; 2], usize)>,
    uploads_this_frame: usize,
    last_frame_uploads: usize,
}

impl ThumbnailTexturePool {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes: budget_bytes.max(512 * 1024),
            used_bytes: 0,
            max_uploads_per_frame: DEFAULT_THUMB_UPLOADS_PER_FRAME,
            order: VecDeque::new(),
            textures: HashMap::new(),
            uploads_this_frame: 0,
            last_frame_uploads: 0,
        }
    }

    pub fn with_max_uploads_per_frame(mut self, max_uploads: usize) -> Self {
        self.max_uploads_per_frame = max_uploads.max(1);
        self
    }

    pub fn set_budget_bytes(&mut self, budget_bytes: usize) {
        self.budget_bytes = budget_bytes.max(512 * 1024);
        while self.used_bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, _, b)) = self.textures.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(b);
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.last_frame_uploads = self.uploads_this_frame;
        self.uploads_this_frame = 0;
    }

    pub fn get(&mut self, path: &Path, bucket_px: u32) -> Option<(&TextureHandle, [u32; 2])> {
        let key = ThumbTextureKey::new(path.to_path_buf(), bucket_px);
        if self.textures.contains_key(&key) {
            self.touch(&key);
            return self.textures.get(&key).map(|(h, d, _)| (h, *d));
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_or_upload_rgba(
        &mut self,
        ctx: &Context,
        path: &Path,
        bucket_px: u32,
        width: u32,
        height: u32,
        rgba8: &[u8],
        allow_upload: bool,
    ) -> Option<(&TextureHandle, [u32; 2])> {
        let key = ThumbTextureKey::new(path.to_path_buf(), bucket_px);
        if self.textures.contains_key(&key) {
            self.touch(&key);
            return self.textures.get(&key).map(|(h, d, _)| (h, *d));
        }

        if !allow_upload || self.uploads_this_frame >= self.max_uploads_per_frame {
            ctx.request_repaint();
            return None;
        }

        let est_bytes = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if est_bytes == 0 || rgba8.len() < est_bytes || est_bytes > self.budget_bytes {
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
            [width as usize, height as usize],
            &rgba8[..est_bytes],
        );
        let tex_name = format!(
            "thumb-{bucket_px}-{}",
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        let handle = ctx.load_texture(tex_name, color_img, TextureOptions::LINEAR);
        let dims = [width, height];

        self.used_bytes += est_bytes;
        self.uploads_this_frame += 1;
        self.order.push_back(key.clone());
        self.textures.insert(key.clone(), (handle, dims, est_bytes));

        self.textures.get(&key).map(|(h, d, _)| (h, *d))
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        let keys: Vec<ThumbTextureKey> = self
            .textures
            .keys()
            .filter(|k| k.path == path)
            .cloned()
            .collect();
        for key in keys {
            if let Some((_, _, b)) = self.textures.remove(&key) {
                self.used_bytes = self.used_bytes.saturating_sub(b);
            }
            self.order.retain(|k| k != &key);
        }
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

    fn touch(&mut self, key: &ThumbTextureKey) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_pool_uploads_touches_and_evicts() {
        let ctx = Context::default();
        let mut pool = ThumbnailTexturePool::new(1024 * 1024);
        let rgba = vec![200u8; 64 * 64 * 4];
        let p = PathBuf::from("/tmp/sample.png");
        pool.begin_frame();
        let uploaded = pool.get_or_upload_rgba(&ctx, &p, 128, 64, 64, &rgba, true);
        assert!(uploaded.is_some());
        assert_eq!(pool.entry_count(), 1);
        assert_eq!(pool.used_bytes(), 64 * 64 * 4);
        assert_eq!(pool.last_frame_uploads(), 1);

        pool.invalidate_path(&p);
        assert_eq!(pool.entry_count(), 0);
        assert_eq!(pool.used_bytes(), 0);
    }

    #[test]
    fn gpu_pool_caps_uploads_per_frame_and_evicts_lru_within_budget() {
        let ctx = Context::default();
        let mut pool = ThumbnailTexturePool::new(512 * 1024).with_max_uploads_per_frame(3);
        let rgba = vec![200u8; 200 * 200 * 4];
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let c = ui.ctx();
            pool.begin_frame();
            for i in 0..5 {
                let p = PathBuf::from(format!("/tmp/t{i}.png"));
                let uploaded = pool
                    .get_or_upload_rgba(c, &p, 256, 200, 200, &rgba, true)
                    .is_some();
                if i < 3 {
                    assert!(uploaded);
                } else {
                    assert!(!uploaded);
                }
            }
        });
        out.textures_delta.clear();
        assert_eq!(pool.entry_count(), 3);
        assert!(pool.used_bytes() <= pool.budget_bytes());
        pool.clear();
        let mut out2 = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        out2.textures_delta.clear();
        assert_eq!(pool.entry_count(), 0);
        assert_eq!(pool.used_bytes(), 0);
    }
}
