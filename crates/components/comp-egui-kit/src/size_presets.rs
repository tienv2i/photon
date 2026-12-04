//! Shared **size presets** for every operation that takes a box (Crop, Resize, Canvas, Export).
//!
//! Two families, both defined once here so Viewer and Editor agree on the numbers:
//!
//! 1. **Ratio families** — the nine aspect families every size tool offers (`1:1`, `4:3`, …).
//! 2. **LoRA pixel boxes** — two tiers (`768`, `1024`) whose edges are all multiples of `64`,
//!    which is what tile coders, diffusion samplers and OCR pre-processing actually want.
//!    The numbers are the standard SDXL / SD1.5 bucket tables:
//!
//!    ```text
//!    1024 tier         768 tier
//!    1:1   1024×1024   1:1    768×768
//!    4:3   1152×896    4:3    896×640
//!    3:4    896×1152   3:4    640×896
//!    3:2   1216×832    3:2    960×640
//!    2:3    832×1216   2:3    640×960
//!    16:9  1344×768    16:9  1024×576
//!    9:16   768×1344   9:16   576×1024
//!    2:1   1408×704    2:1   1088×512
//!    1:2    704×1408   1:2    512×1088
//!    ```

/// Step every preset edge is a multiple of (the LoRA bucket grid).
pub const PRESET_GRID: u32 = 64;

/// The two bucket tiers presets are grouped under.
pub const PRESET_ANCHORS: [u32; 2] = [768, 1024];

/// The nine aspect families, ordered square → portrait → landscape → panorama.
///
/// `Free` is not a family: tools that need it offer an explicit "Free" action instead, so this
/// list is always safe to render as a ratio strip.
pub const RATIO_PRESETS: [(&str, f32); 9] = [
    ("1:1", 1.0),
    ("4:3", 4.0 / 3.0),
    ("3:4", 3.0 / 4.0),
    ("3:2", 3.0 / 2.0),
    ("2:3", 2.0 / 3.0),
    ("16:9", 16.0 / 9.0),
    ("9:16", 9.0 / 16.0),
    ("2:1", 2.0),
    ("1:2", 0.5),
];

/// One clickable preset: a ratio label plus the exact pixel box it produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizePreset {
    /// Ratio family label (`"16:9"`), so a preset row can group by aspect.
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
}

impl SizePreset {
    pub const fn new(label: &'static str, width: u32, height: u32) -> Self {
        Self {
            label,
            width,
            height,
        }
    }

    /// `1024 × 1024`
    pub fn dimensions_text(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }

    /// `width / height`
    pub fn ratio(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }

    /// Anchor tier this preset belongs to (`768` or `1024`), by pixel area.
    ///
    /// Bucket tables keep a roughly constant area per tier (`1024²`, `1152×896`, `1344×768` …),
    /// so the geometric mean picks the tier far more reliably than the longest edge would.
    pub fn tier(&self) -> u32 {
        let area = (self.width as f64) * (self.height as f64);
        let edge = area.sqrt();
        PRESET_ANCHORS
            .into_iter()
            .min_by(|a, b| {
                let da = (edge - f64::from(*a)).abs();
                let db = (edge - f64::from(*b)).abs();
                da.total_cmp(&db)
            })
            .unwrap_or(1024)
    }
}

/// SDXL-family buckets (long edge `1024`).
pub const LORA_1024: [SizePreset; 9] = [
    SizePreset::new("1:1", 1024, 1024),
    SizePreset::new("4:3", 1152, 896),
    SizePreset::new("3:4", 896, 1152),
    SizePreset::new("3:2", 1216, 832),
    SizePreset::new("2:3", 832, 1216),
    SizePreset::new("16:9", 1344, 768),
    SizePreset::new("9:16", 768, 1344),
    SizePreset::new("2:1", 1408, 704),
    SizePreset::new("1:2", 704, 1408),
];

/// SD1.5-family buckets (long edge `768`).
pub const LORA_768: [SizePreset; 9] = [
    SizePreset::new("1:1", 768, 768),
    SizePreset::new("4:3", 896, 640),
    SizePreset::new("3:4", 640, 896),
    SizePreset::new("3:2", 960, 640),
    SizePreset::new("2:3", 640, 960),
    SizePreset::new("16:9", 1024, 576),
    SizePreset::new("9:16", 576, 1024),
    SizePreset::new("2:1", 1088, 512),
    SizePreset::new("1:2", 512, 1088),
];

/// Standard display / web / social pixel presets shared across Viewer, Manager, and Editor.
pub const STANDARD_SIZE_PRESETS: [SizePreset; 8] = [
    SizePreset::new("Square 512", 512, 512),
    SizePreset::new("Square 1080", 1080, 1080),
    SizePreset::new("Portrait 4:5", 1080, 1350),
    SizePreset::new("Story 9:16", 1080, 1920),
    SizePreset::new("HD 720p", 1280, 720),
    SizePreset::new("Full HD 1080p", 1920, 1080),
    SizePreset::new("2K QHD", 2560, 1440),
    SizePreset::new("4K UHD", 3840, 2160),
];

/// Common print paper & photo sizes at 300 DPI (ISO A/B, US Letter/Legal/Tabloid, Photo).
pub const PAPER_PRESETS: [SizePreset; 11] = [
    SizePreset::new("A4 (210×297 mm)", 2480, 3508),
    SizePreset::new("A4 Landscape", 3508, 2480),
    SizePreset::new("A3 (297×420 mm)", 3508, 4961),
    SizePreset::new("A5 (148×210 mm)", 1748, 2480),
    SizePreset::new("A6 (105×148 mm)", 1240, 1748),
    SizePreset::new("B5 (176×250 mm)", 2079, 2953),
    SizePreset::new("US Letter (8.5×11 in)", 2550, 3300),
    SizePreset::new("US Legal (8.5×14 in)", 2550, 4200),
    SizePreset::new("US Tabloid (11×17 in)", 3300, 5100),
    SizePreset::new("Photo 4×6 in", 1200, 1800),
    SizePreset::new("Photo 5×7 in", 1500, 2100),
];

/// Every bucket of both tiers, flat. Mostly useful for tests and "does anything fit" checks.
pub const PIXEL_PRESETS: [SizePreset; 18] = [
    LORA_768[0],
    LORA_768[1],
    LORA_768[2],
    LORA_768[3],
    LORA_768[4],
    LORA_768[5],
    LORA_768[6],
    LORA_768[7],
    LORA_768[8],
    LORA_1024[0],
    LORA_1024[1],
    LORA_1024[2],
    LORA_1024[3],
    LORA_1024[4],
    LORA_1024[5],
    LORA_1024[6],
    LORA_1024[7],
    LORA_1024[8],
];

/// The nine buckets of one tier (`768` or `1024`). Unknown tiers fall back to `1024`.
pub fn lora_tier(tier: u32) -> &'static [SizePreset; 9] {
    match tier {
        768 => &LORA_768,
        _ => &LORA_1024,
    }
}

/// Round `value` **up** to the next multiple of [`PRESET_GRID`] (never below one step).
pub fn snap_to_grid(value: u32) -> u32 {
    (value.max(1).div_ceil(PRESET_GRID)) * PRESET_GRID
}

/// Round `value` **down** to the previous multiple of [`PRESET_GRID`] (never below one step).
pub fn snap_down_to_grid(value: u32) -> u32 {
    (value / PRESET_GRID).max(1) * PRESET_GRID
}

/// The largest tier whose buckets fit inside `source` (`1024` first, `768` as the fallback).
pub fn lora_tier_for(source: [u32; 2]) -> u32 {
    let [sw, sh] = [source[0].max(1), source[1].max(1)];
    // A tier is usable when its widest *and* tallest buckets both fit.
    [1024u32, 768]
        .into_iter()
        .find(|tier| {
            lora_tier(*tier)
                .iter()
                .all(|p| p.width <= sw && p.height <= sh)
        })
        .unwrap_or(768)
}

/// Buckets of `tier` that fit inside `source`, in table order.
///
/// Falls back to the full tier when none fit (`None` source = no constraint), so the strip is
/// never empty — a preset that upscales is preferable to a blank row, and the user selected it.
pub fn lora_presets_for(tier: u32, source: Option<[u32; 2]>) -> Vec<SizePreset> {
    let all = lora_tier(tier);
    let Some([sw, sh]) = source else {
        return all.to_vec();
    };
    let [sw, sh] = [sw.max(1), sh.max(1)];
    let fits: Vec<SizePreset> = all
        .iter()
        .copied()
        .filter(|p| p.width <= sw && p.height <= sh)
        .collect();
    if fits.is_empty() { all.to_vec() } else { fits }
}

/// Pixel presets valid for an image of `source` size, across both tiers.
pub fn pixel_presets_for(source: Option<[u32; 2]>) -> Vec<SizePreset> {
    let Some([sw, sh]) = source else {
        return PIXEL_PRESETS.to_vec();
    };
    let [sw, sh] = [sw.max(1), sh.max(1)];
    let fits: Vec<SizePreset> = PIXEL_PRESETS
        .iter()
        .copied()
        .filter(|p| p.width <= sw && p.height <= sh)
        .collect();
    if fits.is_empty() {
        PIXEL_PRESETS.to_vec()
    } else {
        fits
    }
}

/// Fit a `ratio` box inside `source`, with both edges snapped down to [`PRESET_GRID`].
///
/// The limiting side is the one the ratio would push past the image: snap *that* edge down and
/// let the other follow, so the box always stays inside and block-aligned.
pub fn fit_ratio_to_grid(ratio: f32, source: [u32; 2]) -> [u32; 2] {
    let [sw, sh] = [source[0].max(1), source[1].max(1)];
    if !ratio.is_finite() || ratio <= 0.0 {
        return [sw, sh];
    }
    let source_ratio = sw as f32 / sh as f32;
    if ratio >= source_ratio {
        // Width-limited.
        let width = snap_down_to_grid(sw);
        let height = snap_down_to_grid((width as f32 / ratio) as u32);
        [width, height]
    } else {
        // Height-limited.
        let height = snap_down_to_grid(sh);
        let width = snap_down_to_grid((height as f32 * ratio) as u32);
        [width, height]
    }
}

/// Nearest anchor to the long edge of `source`, i.e. the LoRA tier it is closest to.
pub fn anchor_for(source: [u32; 2]) -> u32 {
    let long = source[0].max(source[1]);
    PRESET_ANCHORS
        .into_iter()
        .min_by_key(|a| long.abs_diff(*a))
        .unwrap_or(1024)
}

/// Map `source` onto the nearest anchor tier, keeping the aspect and the block grid.
pub fn anchor_factor(source: [u32; 2]) -> Option<(&'static str, u32, u32)> {
    let [sw, sh] = source;
    if sw == 0 || sh == 0 {
        return None;
    }
    let anchor = anchor_for(source);
    let long = sw.max(sh);
    let w = snap_down_to_grid((sw as u64 * anchor as u64 / long as u64) as u32).max(PRESET_GRID);
    let h = snap_down_to_grid((sh as u64 * anchor as u64 / long as u64) as u32).max(PRESET_GRID);
    Some(("Anchor", w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_edge_is_a_multiple_of_the_grid() {
        for p in PIXEL_PRESETS {
            assert_eq!(p.width % PRESET_GRID, 0, "{} width", p.dimensions_text());
            assert_eq!(p.height % PRESET_GRID, 0, "{} height", p.dimensions_text());
        }
    }

    #[test]
    fn both_tiers_carry_the_full_ratio_family() {
        for tier in PRESET_ANCHORS {
            let buckets = lora_tier(tier);
            assert_eq!(buckets.len(), RATIO_PRESETS.len());
            for (idx, (label, ratio)) in RATIO_PRESETS.iter().enumerate() {
                assert_eq!(buckets[idx].label, *label, "tier {tier} bucket {idx}");
                // Bucket tables approximate their family (`896×640` is the "4:3" 768 bucket at
                // 1.40, `1088×512` the "2:1" at 2.125), so only the order and a loose bound hold.
                let actual = buckets[idx].ratio();
                assert!(
                    (actual - ratio).abs() < 0.15,
                    "{label} tier {tier}: {} is {actual}, family is {ratio}",
                    buckets[idx].dimensions_text()
                );
            }
        }
    }

    #[test]
    fn lora_buckets_match_the_documented_tables() {
        // Spot-check both squares, both 16:9 buckets, both 1:2 buckets and one mid bucket.
        assert_eq!((LORA_1024[0].width, LORA_1024[0].height), (1024, 1024));
        assert_eq!((LORA_768[0].width, LORA_768[0].height), (768, 768));
        assert_eq!((LORA_1024[5].width, LORA_1024[5].height), (1344, 768));
        assert_eq!((LORA_768[5].width, LORA_768[5].height), (1024, 576));
        assert_eq!((LORA_1024[8].width, LORA_1024[8].height), (704, 1408));
        assert_eq!((LORA_768[8].width, LORA_768[8].height), (512, 1088));
        assert_eq!((LORA_1024[3].width, LORA_1024[3].height), (1216, 832));
        // Every bucket belongs to exactly one of the two tiers.
        for p in PIXEL_PRESETS {
            assert!(p.tier() == 768 || p.tier() == 1024, "{}", p.label);
        }
    }

    #[test]
    fn snap_rounds_to_the_neighbouring_block() {
        assert_eq!(snap_to_grid(1), 64);
        assert_eq!(snap_to_grid(64), 64);
        assert_eq!(snap_to_grid(65), 128);
        assert_eq!(snap_to_grid(1024), 1024);
        assert_eq!(snap_down_to_grid(65), 64);
        assert_eq!(snap_down_to_grid(63), 64);
        assert_eq!(snap_down_to_grid(1024), 1024);
    }

    #[test]
    fn a_small_image_only_gets_buckets_that_fit() {
        let fits = lora_presets_for(768, Some([900, 900]));
        assert!(!fits.is_empty());
        assert!(fits.iter().all(|p| p.width <= 900 && p.height <= 900));
        // Nothing fits at all: the full tier is still offered rather than an empty strip.
        assert_eq!(
            lora_presets_for(1024, Some([64, 64])).len(),
            LORA_1024.len()
        );
        // `None` means "no source yet" -> everything.
        assert_eq!(lora_presets_for(768, None).len(), LORA_768.len());
    }

    #[test]
    fn tier_choice_follows_the_source_size() {
        // Fits the whole 1024 table.
        assert_eq!(lora_tier_for([4000, 3000]), 1024);
        // Too small for 1024² but still fine for part of the 768 table.
        assert_eq!(lora_tier_for([900, 900]), 768);
        assert_eq!(anchor_for([1200, 900]), 1024);
        assert_eq!(anchor_for([760, 700]), 768);
    }

    #[test]
    fn ratio_fit_stays_inside_the_image_and_on_the_grid() {
        for (_, ratio) in RATIO_PRESETS {
            for source in [[4000, 3000], [3000, 4000], [1000, 1000], [1920, 1080]] {
                let [w, h] = fit_ratio_to_grid(ratio, source);
                assert!(
                    w <= source[0] && h <= source[1],
                    "{ratio} on {source:?} gave {w}x{h}"
                );
                assert_eq!(w % PRESET_GRID, 0, "{ratio} on {source:?}: {w}x{h}");
                assert_eq!(h % PRESET_GRID, 0, "{ratio} on {source:?}: {w}x{h}");
            }
        }
        assert_eq!(fit_ratio_to_grid(0.0, [100, 50]), [100, 50]);
    }

    #[test]
    fn anchor_factor_snaps_to_the_grid_around_the_nearest_anchor() {
        // 800 is nearer 768 than 1024 -> the 768 tier, aspect kept and snapped down.
        let (_, w, h) = anchor_factor([800, 600]).expect("factor");
        assert_eq!((w, h), (768, 576));
        assert_eq!(w % PRESET_GRID, 0);
        assert_eq!(h % PRESET_GRID, 0);
        assert!(anchor_factor([0, 0]).is_none());
    }
}
