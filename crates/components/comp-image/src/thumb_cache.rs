//! Bounded persistent disk thumbnail cache & shared RAM LRU + negative cache for Photon apps (`L2`).
//!
//! Stores quantized RGBA thumbnails encoded in fast lossless `QOI` along with
//! original dimensions and file fingerprint `(file_bytes, modified_ms, bucket_px)`
//! using atomic write-then-replace and size-capped LRU eviction, plus reusable
//! [`ThumbKey`], [`ThumbnailRamCache`], and [`NegativeThumbCache`].

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{ImageFormat, RgbaImage};

use crate::{DecodedThumbnail, ImageFormatKind};

const MAGIC: [u8; 4] = *b"PHT1";
const HEADER_LEN: usize = 32;
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct ThumbnailDiskCache {
    dir: PathBuf,
    budget_bytes: u64,
}

impl ThumbnailDiskCache {
    pub fn new(dir: PathBuf, budget_bytes: u64) -> Self {
        Self {
            dir,
            budget_bytes: budget_bytes.max(4 * 1024 * 1024),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn budget_bytes(&self) -> u64 {
        self.budget_bytes
    }

    pub fn entry_path(
        &self,
        source_path: &Path,
        file_bytes: u64,
        modified_ms: u64,
        bucket_px: u32,
    ) -> PathBuf {
        let key = cache_key_hex(source_path, file_bytes, modified_ms, bucket_px);
        let shard = &key[..2];
        self.dir.join(shard).join(format!("{key}.phth"))
    }

    pub fn load(
        &self,
        source_path: &Path,
        file_bytes: u64,
        modified_ms: u64,
        bucket_px: u32,
    ) -> Option<DecodedThumbnail> {
        let entry = self.entry_path(source_path, file_bytes, modified_ms, bucket_px);
        let mut f = File::open(&entry).ok()?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).ok()?;
        if buf.len() <= HEADER_LEN || buf[..4] != MAGIC {
            return None;
        }
        let stored_file_bytes = u64::from_le_bytes(buf[4..12].try_into().ok()?);
        let stored_mtime = u64::from_le_bytes(buf[12..20].try_into().ok()?);
        let orig_width = u32::from_le_bytes(buf[20..24].try_into().ok()?);
        let orig_height = u32::from_le_bytes(buf[24..28].try_into().ok()?);
        let stored_bucket = u16::from_le_bytes(buf[28..30].try_into().ok()?);
        let orientation = buf[30];
        let format_tag = buf[31];

        if stored_file_bytes != file_bytes
            || stored_mtime != modified_ms
            || u32::from(stored_bucket) != bucket_px
        {
            return None;
        }

        let decoded = image::load_from_memory_with_format(&buf[HEADER_LEN..], ImageFormat::Qoi)
            .ok()?
            .into_rgba8();
        let (width, height) = decoded.dimensions();
        if width == 0 || height == 0 {
            return None;
        }

        Some(DecodedThumbnail {
            width,
            height,
            orig_width,
            orig_height,
            bucket_px,
            orientation,
            format: tag_to_format(format_tag),
            file_bytes,
            rgba8: Arc::new(decoded.into_raw()),
        })
    }

    pub fn store(
        &self,
        source_path: &Path,
        modified_ms: u64,
        thumb: &DecodedThumbnail,
    ) -> std::io::Result<()> {
        let target = self.entry_path(source_path, thumb.file_bytes, modified_ms, thumb.bucket_px);
        let Some(parent) = target.parent() else {
            return Ok(());
        };
        fs::create_dir_all(parent)?;

        let Some(rgba) = RgbaImage::from_raw(thumb.width, thumb.height, (*thumb.rgba8).clone())
        else {
            return Ok(());
        };

        let mut payload = Vec::with_capacity(HEADER_LEN + (thumb.width * thumb.height) as usize);
        payload.extend_from_slice(&MAGIC);
        payload.extend_from_slice(&thumb.file_bytes.to_le_bytes());
        payload.extend_from_slice(&modified_ms.to_le_bytes());
        payload.extend_from_slice(&thumb.orig_width.to_le_bytes());
        payload.extend_from_slice(&thumb.orig_height.to_le_bytes());
        payload.extend_from_slice(&(thumb.bucket_px.min(u32::from(u16::MAX)) as u16).to_le_bytes());
        payload.push(thumb.orientation);
        payload.push(format_to_tag(thumb.format));

        let mut qoi_cur = Cursor::new(&mut payload);
        qoi_cur.set_position(HEADER_LEN as u64);
        rgba.write_to(&mut qoi_cur, ImageFormat::Qoi)
            .map_err(|e| std::io::Error::other(format!("qoi encode failed: {e}")))?;

        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".tmp-{}-{seq}", std::process::id()));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&payload)?;
            f.flush()?;
        }
        fs::rename(&tmp, &target)?;
        if seq.is_multiple_of(32) {
            let _ = self.prune_if_needed();
        }
        Ok(())
    }

    /// Reclaim oldest cached thumbnails when directory size exceeds `budget_bytes`.
    pub fn prune_if_needed(&self) -> std::io::Result<u64> {
        if !self.dir.is_dir() {
            return Ok(0);
        }
        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total = 0_u64;
        for shard in fs::read_dir(&self.dir)?.flatten() {
            let sp = shard.path();
            if !sp.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&sp).into_iter().flatten().flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("phth") {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    let len = meta.len();
                    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                    total = total.saturating_add(len);
                    files.push((p, len, mtime));
                }
            }
        }
        if total <= self.budget_bytes {
            return Ok(total);
        }
        files.sort_by_key(|(_, _, m)| *m);
        for (path, len, _) in files {
            if total <= self.budget_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
        Ok(total)
    }

    pub fn clear(&self) -> std::io::Result<()> {
        if self.dir.is_dir() {
            fs::remove_dir_all(&self.dir)?;
        }
        Ok(())
    }
}

fn cache_key_hex(path: &Path, file_bytes: u64, modified_ms: u64, bucket_px: u32) -> String {
    let mut h1 = 0xcbf2_9ce4_8422_2325_u64;
    let mut h2 = 0x8422_2325_cbf2_9ce4_u64;
    let bytes = path.as_os_str().to_string_lossy();
    for b in bytes.as_bytes() {
        h1 ^= u64::from(*b);
        h1 = h1.wrapping_mul(0x100_0000_01b3);
        h2 = h2.rotate_left(7) ^ u64::from(*b);
        h2 = h2.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    for v in [file_bytes, modified_ms, u64::from(bucket_px)] {
        for b in v.to_le_bytes() {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x100_0000_01b3);
            h2 ^= u64::from(b);
            h2 = h2.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
    format!("{h1:016x}{h2:016x}")
}

const fn format_to_tag(fmt: ImageFormatKind) -> u8 {
    match fmt {
        ImageFormatKind::Png => 1,
        ImageFormatKind::Jpeg => 2,
        ImageFormatKind::Webp => 3,
        ImageFormatKind::Gif => 4,
        ImageFormatKind::Bmp => 5,
        ImageFormatKind::Tiff => 6,
        ImageFormatKind::Heic => 7,
        ImageFormatKind::Heif => 8,
        ImageFormatKind::Avif => 9,
        ImageFormatKind::Jxl => 10,
        ImageFormatKind::Jp2 => 11,
        ImageFormatKind::Svg => 12,
        ImageFormatKind::Psd => 13,
        ImageFormatKind::Qoi => 14,
        ImageFormatKind::Tga => 15,
        ImageFormatKind::Ico => 16,
        ImageFormatKind::Cur => 17,
        ImageFormatKind::Icns => 18,
        ImageFormatKind::Pnm => 19,
        ImageFormatKind::Exr => 20,
        ImageFormatKind::Hdr => 21,
        ImageFormatKind::Farbfeld => 22,
        ImageFormatKind::Dds => 23,
        ImageFormatKind::Raw => 24,
        ImageFormatKind::Pdf => 25,
    }
}

const fn tag_to_format(tag: u8) -> ImageFormatKind {
    match tag {
        1 => ImageFormatKind::Png,
        2 => ImageFormatKind::Jpeg,
        3 => ImageFormatKind::Webp,
        4 => ImageFormatKind::Gif,
        5 => ImageFormatKind::Bmp,
        6 => ImageFormatKind::Tiff,
        7 => ImageFormatKind::Heic,
        8 => ImageFormatKind::Heif,
        9 => ImageFormatKind::Avif,
        10 => ImageFormatKind::Jxl,
        11 => ImageFormatKind::Jp2,
        12 => ImageFormatKind::Svg,
        13 => ImageFormatKind::Psd,
        14 => ImageFormatKind::Qoi,
        15 => ImageFormatKind::Tga,
        16 => ImageFormatKind::Ico,
        17 => ImageFormatKind::Cur,
        18 => ImageFormatKind::Icns,
        19 => ImageFormatKind::Pnm,
        20 => ImageFormatKind::Exr,
        21 => ImageFormatKind::Hdr,
        22 => ImageFormatKind::Farbfeld,
        23 => ImageFormatKind::Dds,
        24 => ImageFormatKind::Raw,
        25 => ImageFormatKind::Pdf,
        _ => ImageFormatKind::Png,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodeLimits, decode_thumbnail, encode_png_rgba8};

    #[test]
    fn disk_cache_roundtrip_and_invalidation() {
        let root = std::env::temp_dir().join(format!("comp-thumb-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let src = root.join("pic.png");
        let rgba = [40u8, 120, 220, 255].repeat(200 * 100);
        fs::write(&src, encode_png_rgba8(200, 100, &rgba).unwrap()).unwrap();
        let meta = fs::metadata(&src).unwrap();
        let file_bytes = meta.len();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;

        let cache = ThumbnailDiskCache::new(root.join("cache"), 16 * 1024 * 1024);
        assert!(cache.load(&src, file_bytes, mtime, 128).is_none());

        let thumb = decode_thumbnail(&src, 128, &DecodeLimits::default(), true).unwrap();
        cache.store(&src, mtime, &thumb).unwrap();

        let hit = cache.load(&src, file_bytes, mtime, 128).unwrap();
        assert_eq!((hit.width, hit.height), (thumb.width, thumb.height));
        assert_eq!((hit.orig_width, hit.orig_height), (200, 100));
        assert_eq!(hit.rgba8.as_slice(), thumb.rgba8.as_slice());

        // Mtime or size change invalidates cleanly
        assert!(cache.load(&src, file_bytes + 1, mtime, 128).is_none());
        assert!(cache.load(&src, file_bytes, mtime + 5, 128).is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ram_lru_and_negative_cache_enforce_budget_and_ttl() {
        let mut lru = ThumbnailRamCache::new(600 * 1024, 256 * 1024);
        let mk = || DecodedThumbnail {
            width: 200,
            height: 200,
            orig_width: 400,
            orig_height: 400,
            bucket_px: 256,
            orientation: 1,
            format: ImageFormatKind::Png,
            file_bytes: 1024,
            rgba8: Arc::new(vec![1; 200 * 200 * 4]),
        };
        let k1 = ThumbKey::new(format!("/tmp/{}.png", "a"), 256);
        let k2 = ThumbKey::new("/tmp/b.png", 256);
        let k3 = ThumbKey::new("/tmp/c.png", 256);
        let k4 = ThumbKey::new("/tmp/d.png", 256);
        for k in [&k1, &k2, &k3, &k4] {
            lru.insert(k.clone(), mk(), false);
        }
        assert!(lru.used_bytes() <= lru.budget_bytes());
        assert!(lru.entry_count() <= 3);

        let mut neg = NegativeThumbCache::new(Duration::from_secs(15), 16);
        neg.insert(k1.clone(), "corrupt");
        assert_eq!(neg.get_fresh(&k1), Some(&"corrupt"));
        neg.invalidate_path(Path::new("/tmp/a.png"));
        assert!(neg.get_fresh(&k1).is_none());
    }
}

/// Shared thumbnail cache key `(path, bucket_px)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub path: PathBuf,
    pub bucket_px: u32,
}

impl ThumbKey {
    pub fn new(path: impl Into<PathBuf>, bucket_px: u32) -> Self {
        Self {
            path: path.into(),
            bucket_px,
        }
    }
}

/// Byte-weighted in-memory LRU cache for [`DecodedThumbnail`] entries shared by Viewer & Manager.
pub struct ThumbnailRamCache {
    min_budget_bytes: usize,
    budget_bytes: usize,
    used_bytes: usize,
    order: VecDeque<ThumbKey>,
    entries: HashMap<ThumbKey, DecodedThumbnail>,
    pub hits: u64,
    pub disk_hits: u64,
    pub misses: u64,
}

impl ThumbnailRamCache {
    pub fn new(budget_bytes: usize, min_budget_bytes: usize) -> Self {
        Self {
            min_budget_bytes,
            budget_bytes: budget_bytes.max(min_budget_bytes),
            used_bytes: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
            hits: 0,
            disk_hits: 0,
            misses: 0,
        }
    }

    pub fn set_budget(&mut self, budget_bytes: usize) {
        self.budget_bytes = budget_bytes.max(self.min_budget_bytes);
        while self.used_bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(ev) = self.entries.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(ev.byte_len());
            }
        }
    }

    pub fn peek(&self, key: &ThumbKey) -> Option<&DecodedThumbnail> {
        self.entries.get(key)
    }

    pub fn contains(&self, key: &ThumbKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get(&mut self, key: &ThumbKey) -> Option<&DecodedThumbnail> {
        if self.entries.contains_key(key) {
            self.hits += 1;
            self.touch(key);
            self.entries.get(key)
        } else {
            self.misses += 1;
            None
        }
    }

    pub fn insert(&mut self, key: ThumbKey, thumb: DecodedThumbnail, from_disk: bool) {
        let bytes = thumb.byte_len();
        if bytes == 0 || bytes > self.budget_bytes {
            return;
        }
        if from_disk {
            self.disk_hits += 1;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.byte_len());
            self.order.retain(|k| k != &key);
        }
        while self.used_bytes + bytes > self.budget_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(ev) = self.entries.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(ev.byte_len());
            }
        }
        self.used_bytes += bytes;
        self.order.push_back(key.clone());
        self.entries.insert(key, thumb);
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        let keys: Vec<ThumbKey> = self
            .entries
            .keys()
            .filter(|k| k.path == path)
            .cloned()
            .collect();
        for key in keys {
            if let Some(ev) = self.entries.remove(&key) {
                self.used_bytes = self.used_bytes.saturating_sub(ev.byte_len());
            }
            self.order.retain(|k| k != &key);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used_bytes = 0;
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn disk_hits(&self) -> u64 {
        self.disk_hits
    }

    pub fn misses(&self) -> u64 {
        self.misses
    }

    fn touch(&mut self, key: &ThumbKey) {
        if self.order.back() == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}

/// Bounded TTL negative error cache preventing repeated decode thrashing on corrupt files.
pub struct NegativeThumbCache<V> {
    ttl: Duration,
    max_entries: usize,
    entries: HashMap<ThumbKey, (V, Instant)>,
}

impl<V> NegativeThumbCache<V> {
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(16),
            entries: HashMap::new(),
        }
    }

    pub fn peek_fresh(&self, key: &ThumbKey) -> Option<&V> {
        let (val, at) = self.entries.get(key)?;
        (at.elapsed() <= self.ttl).then_some(val)
    }

    pub fn is_fresh(&self, key: &ThumbKey) -> bool {
        self.peek_fresh(key).is_some()
    }

    pub fn remove(&mut self, key: &ThumbKey) -> Option<V> {
        self.entries.remove(key).map(|(v, _)| v)
    }

    pub fn purge_expired(&mut self) {
        let ttl = self.ttl;
        self.entries.retain(|_, (_, at)| at.elapsed() <= ttl);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_fresh(&mut self, key: &ThumbKey) -> Option<&V> {
        let expired = self
            .entries
            .get(key)
            .is_some_and(|(_, at)| at.elapsed() > self.ttl);
        if expired {
            self.entries.remove(key);
            return None;
        }
        self.entries.get(key).map(|(v, _)| v)
    }

    pub fn insert(&mut self, key: ThumbKey, value: V) {
        if self.entries.len() >= self.max_entries {
            let ttl = self.ttl;
            self.entries.retain(|_, (_, at)| at.elapsed() <= ttl);
            if self.entries.len() >= self.max_entries {
                self.entries.clear();
            }
        }
        self.entries.insert(key, (value, Instant::now()));
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        self.entries.retain(|k, _| k.path != path);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
