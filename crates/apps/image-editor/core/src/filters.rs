//! Pure-Rust deterministic Adjustments, Auto-Corrections, and Spatial Filters
//! for `photon-image-editor` (`0%` GUI deps).
//!
//! Shared between destructive commands (`ApplyColorAdjustment`, `ApplyAutoAdjustment`,
//! `ApplyFilter`), non-destructive `LayerKind::Adjustment`, and viewport Live Preview.

use editor_protocol::{
    AdjustmentSpec, AutoAdjustmentKind, CurvePoint, FilterSpec, LevelsChannelSpec,
};
use rayon::prelude::*;

use crate::selection::{SelectionMask, SelectionReader};
use crate::tile::{
    CPU_TILE_PIXELS, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, MaskTileEntry, TileCoord, TileEntry,
    TiledMask, TiledSurface,
};

const TILE_SIZE: u32 = CPU_TILE_SIZE;
const TILE_PIXELS: usize = CPU_TILE_PIXELS;
const TILE_BYTES: usize = CPU_TILE_RGBA_BYTES;

#[inline]
fn floor_div_tile(v: i32) -> i32 {
    v.div_euclid(TILE_SIZE as i32)
}

/// 256-bin RGB + luminance histogram computed over a surface (optionally restricted by selection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageHistogram {
    pub r: [u64; 256],
    pub g: [u64; 256],
    pub b: [u64; 256],
    pub luma: [u64; 256],
    pub total_pixels: u64,
}

impl Default for ImageHistogram {
    fn default() -> Self {
        Self {
            r: [0; 256],
            g: [0; 256],
            b: [0; 256],
            luma: [0; 256],
            total_pixels: 0,
        }
    }
}

/// Computes an RGB + luminance histogram over `surface` (canvas-offset `(offset_x, offset_y)`),
/// skipping fully transparent pixels (`a == 0`) and pixels outside `selection`.
pub fn compute_surface_histogram(
    surface: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    selection: Option<&SelectionMask>,
) -> ImageHistogram {
    let mut hist = ImageHistogram::default();
    let mut sel_reader = selection.map(SelectionReader::new);
    let sel_bounds = selection.and_then(|s| s.bounds_px());

    for (&coord, tile) in surface.tiles() {
        let tile_cx0 = coord.tx * TILE_SIZE as i32 + offset_x;
        let tile_cy0 = coord.ty * TILE_SIZE as i32 + offset_y;
        let tile_cx1 = tile_cx0 + TILE_SIZE as i32;
        let tile_cy1 = tile_cy0 + TILE_SIZE as i32;
        if let Some(sb) = sel_bounds
            && (tile_cx1 <= sb[0] || tile_cx0 >= sb[2] || tile_cy1 <= sb[1] || tile_cy0 >= sb[3])
        {
            continue;
        }
        let bytes = tile.data.as_slice();
        for ly in 0..TILE_SIZE as i32 {
            let cy = tile_cy0 + ly;
            let row_off = (ly as usize) * (TILE_SIZE as usize) * 4;
            for lx in 0..TILE_SIZE as i32 {
                let idx = row_off + (lx as usize) * 4;
                let a = bytes[idx + 3];
                if a == 0 {
                    continue;
                }
                if let Some(ref mut sr) = sel_reader
                    && sr.get(tile_cx0 + lx, cy) == 0
                {
                    continue;
                }
                let r = bytes[idx];
                let g = bytes[idx + 1];
                let b = bytes[idx + 2];
                let luma = ((r as u32 * 54 + g as u32 * 183 + b as u32 * 19) >> 8) as u8;
                hist.r[r as usize] += 1;
                hist.g[g as usize] += 1;
                hist.b[b as usize] += 1;
                hist.luma[luma as usize] += 1;
                hist.total_pixels += 1;
            }
        }
    }
    hist
}

fn percentile_bounds(bins: &[u64; 256], total: u64, clip_ratio: f64) -> (u8, u8) {
    if total == 0 {
        return (0, 255);
    }
    let clip = ((total as f64) * clip_ratio).floor() as u64;
    let mut lo = 0u8;
    let mut acc = 0u64;
    for (i, &c) in bins.iter().enumerate() {
        acc += c;
        if acc > clip {
            lo = i as u8;
            break;
        }
    }
    let mut hi = 255u8;
    acc = 0;
    for (i, &c) in bins.iter().enumerate().rev() {
        acc += c;
        if acc > clip {
            hi = i as u8;
            break;
        }
    }
    if hi <= lo { (0, 255) } else { (lo, hi) }
}

/// Computes an [`AdjustmentSpec`] corresponding to `AutoTone`, `AutoContrast`, or `AutoColor`.
pub fn compute_auto_adjustment_spec(
    hist: &ImageHistogram,
    kind: AutoAdjustmentKind,
) -> AdjustmentSpec {
    if hist.total_pixels == 0 {
        return AdjustmentSpec::default_levels();
    }
    match kind {
        AutoAdjustmentKind::AutoTone => {
            let (r_lo, r_hi) = percentile_bounds(&hist.r, hist.total_pixels, 0.001);
            let (g_lo, g_hi) = percentile_bounds(&hist.g, hist.total_pixels, 0.001);
            let (b_lo, b_hi) = percentile_bounds(&hist.b, hist.total_pixels, 0.001);
            AdjustmentSpec::Levels {
                rgb: LevelsChannelSpec::default(),
                red: LevelsChannelSpec {
                    input_black: r_lo,
                    gamma: 1.0,
                    input_white: r_hi,
                    output_black: 0,
                    output_white: 255,
                },
                green: LevelsChannelSpec {
                    input_black: g_lo,
                    gamma: 1.0,
                    input_white: g_hi,
                    output_black: 0,
                    output_white: 255,
                },
                blue: LevelsChannelSpec {
                    input_black: b_lo,
                    gamma: 1.0,
                    input_white: b_hi,
                    output_black: 0,
                    output_white: 255,
                },
            }
        }
        AutoAdjustmentKind::AutoContrast => {
            let (lo, hi) = percentile_bounds(&hist.luma, hist.total_pixels, 0.001);
            AdjustmentSpec::Levels {
                rgb: LevelsChannelSpec {
                    input_black: lo,
                    gamma: 1.0,
                    input_white: hi,
                    output_black: 0,
                    output_white: 255,
                },
                red: LevelsChannelSpec::default(),
                green: LevelsChannelSpec::default(),
                blue: LevelsChannelSpec::default(),
            }
        }
        AutoAdjustmentKind::AutoColor => {
            let (r_lo, r_hi) = percentile_bounds(&hist.r, hist.total_pixels, 0.001);
            let (g_lo, g_hi) = percentile_bounds(&hist.g, hist.total_pixels, 0.001);
            let (b_lo, b_hi) = percentile_bounds(&hist.b, hist.total_pixels, 0.001);
            // Neutralize midtones via per-channel gamma based on channel mean after stretching.
            let channel_mean = |bins: &[u64; 256], lo: u8, hi: u8| -> f64 {
                let span = (hi as f64 - lo as f64).max(1.0);
                let mut sum = 0.0;
                for (i, &c) in bins.iter().enumerate() {
                    if c > 0 {
                        let norm = ((i as f64 - lo as f64) / span).clamp(0.0, 1.0);
                        sum += norm * (c as f64);
                    }
                }
                (sum / hist.total_pixels as f64).clamp(0.05, 0.95)
            };
            let mr = channel_mean(&hist.r, r_lo, r_hi);
            let mg = channel_mean(&hist.g, g_lo, g_hi);
            let mb = channel_mean(&hist.b, b_lo, b_hi);
            let target = ((mr + mg + mb) / 3.0).clamp(0.1, 0.9);
            let gamma_for = |m: f64| -> f32 {
                // m^(1/gamma) = target => 1/gamma = ln(target)/ln(m) => gamma = ln(m)/ln(target)
                (m.ln() / target.ln()).clamp(0.35, 3.0) as f32
            };
            AdjustmentSpec::Levels {
                rgb: LevelsChannelSpec::default(),
                red: LevelsChannelSpec {
                    input_black: r_lo,
                    gamma: gamma_for(mr),
                    input_white: r_hi,
                    output_black: 0,
                    output_white: 255,
                },
                green: LevelsChannelSpec {
                    input_black: g_lo,
                    gamma: gamma_for(mg),
                    input_white: g_hi,
                    output_black: 0,
                    output_white: 255,
                },
                blue: LevelsChannelSpec {
                    input_black: b_lo,
                    gamma: gamma_for(mb),
                    input_white: b_hi,
                    output_black: 0,
                    output_white: 255,
                },
            }
        }
    }
}

/// Builds a 256-entry LUT from [`LevelsChannelSpec`].
pub fn build_levels_lut(spec: &LevelsChannelSpec) -> [u8; 256] {
    let mut lut = [0u8; 256];
    let in_lo = spec.input_black as f32;
    let in_hi = (spec.input_white as f32).max(in_lo + 1.0);
    let inv_gamma = 1.0 / spec.gamma.clamp(0.1, 9.99);
    let out_lo = spec.output_black as f32;
    let out_span = spec.output_white as f32 - out_lo;
    for (i, entry) in lut.iter_mut().enumerate() {
        let t = ((i as f32 - in_lo) / (in_hi - in_lo)).clamp(0.0, 1.0);
        let curved = t.powf(inv_gamma);
        *entry = (out_lo + curved * out_span).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

/// Builds a 256-entry LUT using Fritsch-Carlson Monotonic Cubic Hermite Spline interpolation
/// (zero overshoot, matches Photoshop Curves feel).
pub fn build_curve_lut(points: &[CurvePoint]) -> [u8; 256] {
    let mut pts: Vec<(f32, f32)> = points
        .iter()
        .map(|p| (p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0)))
        .collect();
    if pts.is_empty() {
        pts.push((0.0, 0.0));
        pts.push((1.0, 1.0));
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Deduplicate very close X values.
    let mut clean: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
    for (x, y) in pts {
        if let Some(last) = clean.last_mut()
            && (x - last.0).abs() < 1e-4
        {
            last.1 = y;
            continue;
        }
        clean.push((x, y));
    }
    let n = clean.len();
    let mut lut = [0u8; 256];
    if n == 1 {
        let v = (clean[0].1 * 255.0).round().clamp(0.0, 255.0) as u8;
        lut.fill(v);
        return lut;
    }

    // Secant slopes d_k and tangents m_k (Fritsch-Carlson monotone cubic).
    let mut h = vec![0.0f32; n - 1];
    let mut d = vec![0.0f32; n - 1];
    for k in 0..(n - 1) {
        h[k] = (clean[k + 1].0 - clean[k].0).max(1e-5);
        d[k] = (clean[k + 1].1 - clean[k].1) / h[k];
    }
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..(n - 1) {
        if d[k - 1] * d[k] <= 0.0 {
            m[k] = 0.0;
        } else {
            m[k] = 0.5 * (d[k - 1] + d[k]);
        }
    }
    for k in 0..(n - 1) {
        if d[k].abs() < 1e-6 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
        } else {
            let alpha = m[k] / d[k];
            let beta = m[k + 1] / d[k];
            let r = alpha * alpha + beta * beta;
            if r > 9.0 {
                let tau = 3.0 / r.sqrt();
                m[k] = tau * alpha * d[k];
                m[k + 1] = tau * beta * d[k];
            }
        }
    }

    for (i, entry) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        let y = if x <= clean[0].0 {
            clean[0].1
        } else if x >= clean[n - 1].0 {
            clean[n - 1].1
        } else {
            // Find interval k such that clean[k].0 <= x <= clean[k+1].0.
            let mut k = 0;
            while k + 1 < n - 1 && x > clean[k + 1].0 {
                k += 1;
            }
            let t = ((x - clean[k].0) / h[k]).clamp(0.0, 1.0);
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            h00 * clean[k].1 + h10 * h[k] * m[k] + h01 * clean[k + 1].1 + h11 * h[k] * m[k + 1]
        };
        *entry = (y.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    lut
}

fn compose_lut(inner: &[u8; 256], outer: &[u8; 256]) -> [u8; 256] {
    let mut out = [0u8; 256];
    for i in 0..256 {
        out[i] = outer[inner[i] as usize];
    }
    out
}

/// Precompiled per-pixel adjustment evaluator (fast LUT path or analytic color path).
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CompiledAdjustment {
    PerChannelLut {
        r: [u8; 256],
        g: [u8; 256],
        b: [u8; 256],
    },
    HueSaturation {
        hue_deg: f32,
        sat_delta: f32,
        light_delta: f32,
        colorize: bool,
    },
    ColorBalance {
        shadows: [f32; 3],
        midtones: [f32; 3],
        highlights: [f32; 3],
        preserve_luminosity: bool,
    },
    Vibrance {
        vibrance: f32,
        saturation: f32,
    },
    BlackAndWhite {
        weights: [f32; 6],
        tint: Option<[f32; 3]>,
    },
    Desaturate,
}

impl CompiledAdjustment {
    pub fn compile(spec: &AdjustmentSpec) -> Self {
        match spec {
            AdjustmentSpec::BrightnessContrast {
                brightness,
                contrast,
                use_legacy,
            } => {
                let mut lut = [0u8; 256];
                let b = brightness.clamp(-100.0, 100.0) / 100.0;
                let c = contrast.clamp(-100.0, 100.0) / 100.0;
                if *use_legacy {
                    let factor = if c >= 0.0 {
                        1.0 / (1.0 - c * 0.99).max(0.01)
                    } else {
                        1.0 + c
                    };
                    for (i, out) in lut.iter_mut().enumerate() {
                        let x = i as f32 / 255.0 + b * 0.5;
                        let y = (x - 0.5) * factor + 0.5;
                        *out = (y.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                } else {
                    // Modern Photoshop-like non-linear brightness + S-curve contrast.
                    let slope = 1.0 + c * 1.25;
                    for (i, out) in lut.iter_mut().enumerate() {
                        let mut x = i as f32 / 255.0;
                        // Smooth brightness lift preserving black/white endpoints better than linear shift.
                        x = (x + b * 0.35 * (1.0 - (2.0 * x - 1.0).powi(2) * 0.5)).clamp(0.0, 1.0);
                        // S-curve contrast around midpoint 0.5.
                        let y = if c >= 0.0 {
                            let s = ((x - 0.5) * slope + 0.5).clamp(0.0, 1.0);
                            // Blend slight cubic S-curve
                            let smooth = s * s * (3.0 - 2.0 * s);
                            s * (1.0 - c * 0.35) + smooth * (c * 0.35)
                        } else {
                            (x - 0.5) * (1.0 + c * 0.85) + 0.5
                        };
                        *out = (y.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
                Self::PerChannelLut {
                    r: lut,
                    g: lut,
                    b: lut,
                }
            }
            AdjustmentSpec::Exposure {
                exposure,
                offset,
                gamma,
            } => {
                let mut lut = [0u8; 256];
                let gain = 2.0f32.powf(exposure.clamp(-5.0, 5.0));
                let off = offset.clamp(-0.5, 0.5);
                let inv_g = 1.0 / gamma.clamp(0.1, 9.99);
                for (i, out) in lut.iter_mut().enumerate() {
                    let x = ((i as f32 / 255.0) * gain + off).clamp(0.0, 1.0);
                    let y = x.powf(inv_g);
                    *out = (y.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
                Self::PerChannelLut {
                    r: lut,
                    g: lut,
                    b: lut,
                }
            }
            AdjustmentSpec::Levels {
                rgb,
                red,
                green,
                blue,
            } => {
                let master = build_levels_lut(rgb);
                let r = compose_lut(&build_levels_lut(red), &master);
                let g = compose_lut(&build_levels_lut(green), &master);
                let b = compose_lut(&build_levels_lut(blue), &master);
                Self::PerChannelLut { r, g, b }
            }
            AdjustmentSpec::Curves {
                rgb,
                red,
                green,
                blue,
            } => {
                let master = build_curve_lut(rgb);
                let r = compose_lut(&build_curve_lut(red), &master);
                let g = compose_lut(&build_curve_lut(green), &master);
                let b = compose_lut(&build_curve_lut(blue), &master);
                Self::PerChannelLut { r, g, b }
            }
            AdjustmentSpec::Invert => {
                let mut lut = [0u8; 256];
                for (i, out) in lut.iter_mut().enumerate() {
                    *out = 255 - i as u8;
                }
                Self::PerChannelLut {
                    r: lut,
                    g: lut,
                    b: lut,
                }
            }
            AdjustmentSpec::Threshold { level } => {
                let mut lut = [0u8; 256];
                let thr = *level;
                for (i, out) in lut.iter_mut().enumerate() {
                    *out = if (i as u8) >= thr { 255 } else { 0 };
                }
                Self::PerChannelLut {
                    r: lut,
                    g: lut,
                    b: lut,
                }
            }
            AdjustmentSpec::Posterize { levels } => {
                let mut lut = [0u8; 256];
                let lv = (*levels).max(2) as f32;
                let step = 255.0 / (lv - 1.0);
                for (i, out) in lut.iter_mut().enumerate() {
                    let q = ((i as f32 / 255.0) * (lv - 1.0)).round();
                    *out = (q * step).round().clamp(0.0, 255.0) as u8;
                }
                Self::PerChannelLut {
                    r: lut,
                    g: lut,
                    b: lut,
                }
            }
            AdjustmentSpec::HueSaturation {
                hue,
                saturation,
                lightness,
                colorize,
            } => Self::HueSaturation {
                hue_deg: hue.clamp(-180.0, 180.0),
                sat_delta: saturation.clamp(-100.0, 100.0) / 100.0,
                light_delta: lightness.clamp(-100.0, 100.0) / 100.0,
                colorize: *colorize,
            },
            AdjustmentSpec::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => Self::ColorBalance {
                shadows: [
                    shadows[0].clamp(-100.0, 100.0) / 100.0,
                    shadows[1].clamp(-100.0, 100.0) / 100.0,
                    shadows[2].clamp(-100.0, 100.0) / 100.0,
                ],
                midtones: [
                    midtones[0].clamp(-100.0, 100.0) / 100.0,
                    midtones[1].clamp(-100.0, 100.0) / 100.0,
                    midtones[2].clamp(-100.0, 100.0) / 100.0,
                ],
                highlights: [
                    highlights[0].clamp(-100.0, 100.0) / 100.0,
                    highlights[1].clamp(-100.0, 100.0) / 100.0,
                    highlights[2].clamp(-100.0, 100.0) / 100.0,
                ],
                preserve_luminosity: *preserve_luminosity,
            },
            AdjustmentSpec::Vibrance {
                vibrance,
                saturation,
            } => Self::Vibrance {
                vibrance: vibrance.clamp(-100.0, 100.0) / 100.0,
                saturation: saturation.clamp(-100.0, 100.0) / 100.0,
            },
            AdjustmentSpec::BlackAndWhite {
                reds,
                yellows,
                greens,
                cyans,
                blues,
                magentas,
                tint,
            } => Self::BlackAndWhite {
                weights: [
                    *reds / 100.0,
                    *yellows / 100.0,
                    *greens / 100.0,
                    *cyans / 100.0,
                    *blues / 100.0,
                    *magentas / 100.0,
                ],
                tint: tint.map(|t| {
                    [
                        t[0] as f32 / 255.0,
                        t[1] as f32 / 255.0,
                        t[2] as f32 / 255.0,
                    ]
                }),
            },
            AdjustmentSpec::Desaturate => Self::Desaturate,
        }
    }

    #[inline]
    pub fn apply_rgb(&self, r: u8, g: u8, b: u8) -> [u8; 3] {
        match self {
            Self::PerChannelLut {
                r: lr,
                g: lg,
                b: lb,
            } => [lr[r as usize], lg[g as usize], lb[b as usize]],
            Self::Desaturate => {
                let luma = ((r as u32 * 54 + g as u32 * 183 + b as u32 * 19) >> 8) as u8;
                [luma, luma, luma]
            }
            Self::HueSaturation {
                hue_deg,
                sat_delta,
                light_delta,
                colorize,
            } => {
                let (h, s, l) = rgb_to_hsl(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                let (nh, ns, mut nl) = if *colorize {
                    (
                        hue_deg.rem_euclid(360.0),
                        (sat_delta * 0.5 + 0.5).clamp(0.0, 1.0),
                        l,
                    )
                } else {
                    let nh = (h + hue_deg).rem_euclid(360.0);
                    let ns = if *sat_delta >= 0.0 {
                        (s + (1.0 - s) * sat_delta * s.sqrt().max(0.15)).clamp(0.0, 1.0)
                    } else {
                        (s * (1.0 + sat_delta)).clamp(0.0, 1.0)
                    };
                    (nh, ns, l)
                };
                if *light_delta >= 0.0 {
                    nl += (1.0 - nl) * light_delta;
                } else {
                    nl *= 1.0 + light_delta;
                }
                let (nr, ng, nb) = hsl_to_rgb(nh, ns, nl.clamp(0.0, 1.0));
                [
                    (nr * 255.0).round().clamp(0.0, 255.0) as u8,
                    (ng * 255.0).round().clamp(0.0, 255.0) as u8,
                    (nb * 255.0).round().clamp(0.0, 255.0) as u8,
                ]
            }
            Self::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => {
                let rf = r as f32 / 255.0;
                let gf = g as f32 / 255.0;
                let bf = b as f32 / 255.0;
                let luma = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
                let sw = (1.0 - luma * 2.0).clamp(0.0, 1.0);
                let hw = ((luma - 0.5) * 2.0).clamp(0.0, 1.0);
                let mw = (1.0 - sw - hw).clamp(0.0, 1.0);
                let dr = (shadows[0] * sw + midtones[0] * mw + highlights[0] * hw) * 0.35;
                let dg = (shadows[1] * sw + midtones[1] * mw + highlights[1] * hw) * 0.35;
                let db = (shadows[2] * sw + midtones[2] * mw + highlights[2] * hw) * 0.35;
                let mut nr = (rf + dr).clamp(0.0, 1.0);
                let mut ng = (gf + dg).clamp(0.0, 1.0);
                let mut nb = (bf + db).clamp(0.0, 1.0);
                if *preserve_luminosity {
                    let new_luma = 0.2126 * nr + 0.7152 * ng + 0.0722 * nb;
                    let diff = luma - new_luma;
                    nr = (nr + diff).clamp(0.0, 1.0);
                    ng = (ng + diff).clamp(0.0, 1.0);
                    nb = (nb + diff).clamp(0.0, 1.0);
                }
                [
                    (nr * 255.0).round() as u8,
                    (ng * 255.0).round() as u8,
                    (nb * 255.0).round() as u8,
                ]
            }
            Self::Vibrance {
                vibrance,
                saturation,
            } => {
                let rf = r as f32 / 255.0;
                let gf = g as f32 / 255.0;
                let bf = b as f32 / 255.0;
                let max_c = rf.max(gf).max(bf);
                let min_c = rf.min(gf).min(bf);
                let sat = max_c - min_c;
                let avg = (rf + gf + bf) / 3.0;
                // Vibrance boosts muted colors more than already-saturated colors.
                let vib_amt = vibrance * (1.0 - sat);
                let total = (1.0 + saturation + vib_amt).clamp(0.0, 2.5);
                let nr = (avg + (rf - avg) * total).clamp(0.0, 1.0);
                let ng = (avg + (gf - avg) * total).clamp(0.0, 1.0);
                let nb = (avg + (bf - avg) * total).clamp(0.0, 1.0);
                [
                    (nr * 255.0).round() as u8,
                    (ng * 255.0).round() as u8,
                    (nb * 255.0).round() as u8,
                ]
            }
            Self::BlackAndWhite { weights, tint } => {
                let rf = r as f32 / 255.0;
                let gf = g as f32 / 255.0;
                let bf = b as f32 / 255.0;
                let min_c = rf.min(gf).min(bf);
                let max_c = rf.max(gf).max(bf);
                let (h, _, _) = rgb_to_hsl(rf, gf, bf);
                // Interpolate 6 hue sector weights: R(0), Y(60), G(120), C(180), B(240), M(300).
                let sector = (h / 60.0).rem_euclid(6.0);
                let idx0 = sector.floor() as usize % 6;
                let idx1 = (idx0 + 1) % 6;
                let frac = sector.fract();
                let w = weights[idx0] * (1.0 - frac) + weights[idx1] * frac;
                let gray = (min_c + (max_c - min_c) * w).clamp(0.0, 1.0);
                if let Some([tr, tg, tb]) = tint {
                    let nr = (gray * (0.35 + 0.65 * tr)).clamp(0.0, 1.0);
                    let ng = (gray * (0.35 + 0.65 * tg)).clamp(0.0, 1.0);
                    let nb = (gray * (0.35 + 0.65 * tb)).clamp(0.0, 1.0);
                    [
                        (nr * 255.0).round() as u8,
                        (ng * 255.0).round() as u8,
                        (nb * 255.0).round() as u8,
                    ]
                } else {
                    let g8 = (gray * 255.0).round() as u8;
                    [g8, g8, g8]
                }
            }
        }
    }

    #[inline]
    pub fn apply_mask_u8(&self, v: u8) -> u8 {
        match self {
            Self::PerChannelLut { r, .. } => r[v as usize],
            _ => v,
        }
    }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-6 {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s < 1e-6 {
        return (l, l, l);
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h_prime = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h_prime.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = if h_prime < 1.0 {
        (c, x, 0.0)
    } else if h_prime < 2.0 {
        (x, c, 0.0)
    } else if h_prime < 3.0 {
        (0.0, c, x)
    } else if h_prime < 4.0 {
        (0.0, x, c)
    } else if h_prime < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = l - 0.5 * c;
    (
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

#[inline]
fn lerp_u8(a: u8, b: u8, t_u8: u8) -> u8 {
    if t_u8 == 0 {
        a
    } else if t_u8 == 255 {
        b
    } else {
        let t = t_u8 as u32;
        ((a as u32 * (255 - t) + b as u32 * t + 127) / 255) as u8
    }
}

/// Applies an [`AdjustmentSpec`] destructively to `surface`, returning modified `(TileCoord, TileBuffer)` pairs.
/// Respects `SelectionMask` (with smooth feather blending) and preserves alpha.
pub fn apply_adjustment_to_surface(
    surface: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    selection: Option<&SelectionMask>,
    spec: &AdjustmentSpec,
) -> Vec<(TileCoord, TileEntry)> {
    let compiled = CompiledAdjustment::compile(spec);
    let sel_bounds = selection.and_then(|s| s.bounds_px());
    let coords: Vec<TileCoord> = surface.tiles().keys().copied().collect();

    coords
        .into_par_iter()
        .filter_map(|coord| {
            let tile_cx0 = coord.tx * TILE_SIZE as i32 + offset_x;
            let tile_cy0 = coord.ty * TILE_SIZE as i32 + offset_y;
            let tile_cx1 = tile_cx0 + TILE_SIZE as i32;
            let tile_cy1 = tile_cy0 + TILE_SIZE as i32;
            if let Some(sb) = sel_bounds
                && (tile_cx1 <= sb[0]
                    || tile_cx0 >= sb[2]
                    || tile_cy1 <= sb[1]
                    || tile_cy0 >= sb[3])
            {
                return None;
            }
            let src_tile = surface.get_tile(coord)?;
            let src = src_tile.data.as_slice();
            let mut dst = vec![0u8; TILE_BYTES];
            dst.copy_from_slice(src);
            let mut sel_reader = selection.map(SelectionReader::new);
            let mut changed = false;

            for ly in 0..TILE_SIZE as i32 {
                let cy = tile_cy0 + ly;
                let row_off = (ly as usize) * (TILE_SIZE as usize) * 4;
                for lx in 0..TILE_SIZE as i32 {
                    let idx = row_off + (lx as usize) * 4;
                    let a = src[idx + 3];
                    if a == 0 {
                        continue;
                    }
                    let sel_a = match &mut sel_reader {
                        Some(sr) => sr.get(tile_cx0 + lx, cy),
                        None => 255,
                    };
                    if sel_a == 0 {
                        continue;
                    }
                    let [nr, ng, nb] = compiled.apply_rgb(src[idx], src[idx + 1], src[idx + 2]);
                    let fr = lerp_u8(src[idx], nr, sel_a);
                    let fg = lerp_u8(src[idx + 1], ng, sel_a);
                    let fb = lerp_u8(src[idx + 2], nb, sel_a);
                    if fr != src[idx] || fg != src[idx + 1] || fb != src[idx + 2] {
                        dst[idx] = fr;
                        dst[idx + 1] = fg;
                        dst[idx + 2] = fb;
                        changed = true;
                    }
                }
            }
            if changed {
                Some((coord, TileEntry::from_bytes(dst, 1)))
            } else {
                None
            }
        })
        .collect()
}

/// Applies a grayscale-compatible [`AdjustmentSpec`] to `mask`, returning modified `(TileCoord, MaskTileBuffer)` pairs.
pub fn apply_adjustment_to_mask(
    mask: &TiledMask,
    mask_offset_x: i32,
    mask_offset_y: i32,
    canvas_w: u32,
    canvas_h: u32,
    selection: Option<&SelectionMask>,
    spec: &AdjustmentSpec,
) -> Vec<(TileCoord, MaskTileEntry)> {
    let compiled = CompiledAdjustment::compile(spec);
    let bounds =
        selection
            .and_then(|s| s.bounds_px())
            .unwrap_or([0, 0, canvas_w as i32, canvas_h as i32]);
    if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
        return Vec::new();
    }
    let tx0 = floor_div_tile(bounds[0] - mask_offset_x);
    let ty0 = floor_div_tile(bounds[1] - mask_offset_y);
    let tx1 = floor_div_tile(bounds[2] - 1 - mask_offset_x);
    let ty1 = floor_div_tile(bounds[3] - 1 - mask_offset_y);
    let mut coords = Vec::new();
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            coords.push(TileCoord { tx, ty });
        }
    }
    let default_v = mask.default_value();

    coords
        .into_par_iter()
        .filter_map(|coord| {
            let tile_cx0 = coord.tx * TILE_SIZE as i32 + mask_offset_x;
            let tile_cy0 = coord.ty * TILE_SIZE as i32 + mask_offset_y;
            let mut dst = match mask.get_tile(coord) {
                Some(t) => t.data.as_slice().to_vec(),
                None => vec![default_v; TILE_PIXELS],
            };
            let mut sel_reader = selection.map(SelectionReader::new);
            let mut changed = false;

            for ly in 0..TILE_SIZE as i32 {
                let cy = tile_cy0 + ly;
                if cy < bounds[1] || cy >= bounds[3] {
                    continue;
                }
                let row_off = (ly as usize) * (TILE_SIZE as usize);
                for lx in 0..TILE_SIZE as i32 {
                    let cx = tile_cx0 + lx;
                    if cx < bounds[0] || cx >= bounds[2] {
                        continue;
                    }
                    let sel_a = match &mut sel_reader {
                        Some(sr) => sr.get(cx, cy),
                        None => 255,
                    };
                    if sel_a == 0 {
                        continue;
                    }
                    let idx = row_off + lx as usize;
                    let orig = dst[idx];
                    let nv = compiled.apply_mask_u8(orig);
                    let final_v = lerp_u8(orig, nv, sel_a);
                    if final_v != orig {
                        dst[idx] = final_v;
                        changed = true;
                    }
                }
            }
            if changed {
                Some((
                    coord,
                    MaskTileEntry {
                        data: std::sync::Arc::new(dst),
                        revision: 1,
                    },
                ))
            } else {
                None
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Spatial & Stylize Filters (Deterministic, Zero-Seam Tile Processing)
// ---------------------------------------------------------------------------

fn build_gaussian_kernel(radius: f32) -> Vec<f32> {
    let sigma = radius.clamp(0.1, 250.0);
    let half = (sigma * 3.0).ceil() as usize;
    let half = half.clamp(1, 256);
    let mut k = vec![0.0f32; half * 2 + 1];
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    let mut sum = 0.0f32;
    for (i, slot) in k.iter_mut().enumerate() {
        let d = i as f32 - half as f32;
        let w = (-d * d * inv_2s2).exp();
        *slot = w;
        sum += w;
    }
    let inv_sum = 1.0 / sum.max(1e-6);
    for slot in &mut k {
        *slot *= inv_sum;
    }
    k
}

/// Reads a rectangular region `[rx0, ry0, rw, rh]` in layer-local coordinates from `TiledSurface`
/// into a contiguous premultiplied-alpha f32 buffer `[r*a, g*a, b*a, a]` (values in `0..=255`).
fn read_surface_region_premul(
    surface: &TiledSurface,
    rx0: i32,
    ry0: i32,
    rw: usize,
    rh: usize,
) -> Vec<[f32; 4]> {
    let mut buf = vec![[0.0f32; 4]; rw * rh];
    let rx1 = rx0 + rw as i32;
    let ry1 = ry0 + rh as i32;
    let tx0 = floor_div_tile(rx0);
    let ty0 = floor_div_tile(ry0);
    let tx1 = floor_div_tile(rx1 - 1);
    let ty1 = floor_div_tile(ry1 - 1);

    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let Some(tile) = surface.get_tile(TileCoord { tx, ty }) else {
                continue;
            };
            let bytes = tile.data.as_slice();
            let tile_x0 = tx * TILE_SIZE as i32;
            let tile_y0 = ty * TILE_SIZE as i32;
            let x_start = rx0.max(tile_x0);
            let x_end = rx1.min(tile_x0 + TILE_SIZE as i32);
            let y_start = ry0.max(tile_y0);
            let y_end = ry1.min(tile_y0 + TILE_SIZE as i32);
            for y in y_start..y_end {
                let ly = (y - tile_y0) as usize;
                let dy = (y - ry0) as usize;
                for x in x_start..x_end {
                    let lx = (x - tile_x0) as usize;
                    let dx = (x - rx0) as usize;
                    let sidx = (ly * TILE_SIZE as usize + lx) * 4;
                    let a = bytes[sidx + 3] as f32;
                    if a > 0.0 {
                        let af = a / 255.0;
                        buf[dy * rw + dx] = [
                            bytes[sidx] as f32 * af,
                            bytes[sidx + 1] as f32 * af,
                            bytes[sidx + 2] as f32 * af,
                            a,
                        ];
                    }
                }
            }
        }
    }
    buf
}

fn read_surface_region_rgba(
    surface: &TiledSurface,
    rx0: i32,
    ry0: i32,
    rw: usize,
    rh: usize,
) -> Vec<[u8; 4]> {
    let mut buf = vec![[0u8; 4]; rw * rh];
    let rx1 = rx0 + rw as i32;
    let ry1 = ry0 + rh as i32;
    let tx0 = floor_div_tile(rx0);
    let ty0 = floor_div_tile(ry0);
    let tx1 = floor_div_tile(rx1 - 1);
    let ty1 = floor_div_tile(ry1 - 1);

    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let Some(tile) = surface.get_tile(TileCoord { tx, ty }) else {
                continue;
            };
            let bytes = tile.data.as_slice();
            let tile_x0 = tx * TILE_SIZE as i32;
            let tile_y0 = ty * TILE_SIZE as i32;
            let x_start = rx0.max(tile_x0);
            let x_end = rx1.min(tile_x0 + TILE_SIZE as i32);
            let y_start = ry0.max(tile_y0);
            let y_end = ry1.min(tile_y0 + TILE_SIZE as i32);
            for y in y_start..y_end {
                let ly = (y - tile_y0) as usize;
                let dy = (y - ry0) as usize;
                for x in x_start..x_end {
                    let lx = (x - tile_x0) as usize;
                    let dx = (x - rx0) as usize;
                    let sidx = (ly * TILE_SIZE as usize + lx) * 4;
                    buf[dy * rw + dx] = [
                        bytes[sidx],
                        bytes[sidx + 1],
                        bytes[sidx + 2],
                        bytes[sidx + 3],
                    ];
                }
            }
        }
    }
    buf
}

#[inline]
fn unpremul_to_rgba(p: [f32; 4]) -> [u8; 4] {
    let a = p[3].round().clamp(0.0, 255.0) as u8;
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let inv = 255.0 / p[3].max(1e-4);
    [
        (p[0] * inv).round().clamp(0.0, 255.0) as u8,
        (p[1] * inv).round().clamp(0.0, 255.0) as u8,
        (p[2] * inv).round().clamp(0.0, 255.0) as u8,
        a,
    ]
}

fn separable_convolve_premul(
    src: &[[f32; 4]],
    rw: usize,
    rh: usize,
    pad: usize,
    kernel: &[f32],
    out_w: usize,
    out_h: usize,
) -> Vec<[u8; 4]> {
    let half = kernel.len() / 2;
    // Horizontal pass: compute out_w columns for all rh rows.
    let mut temp = vec![[0.0f32; 4]; out_w * rh];
    for y in 0..rh {
        let src_row = y * rw;
        let tmp_row = y * out_w;
        for x in 0..out_w {
            let cx = x + pad;
            let mut acc = [0.0f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sx = cx + ki - half;
                let p = src[src_row + sx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            temp[tmp_row + x] = acc;
        }
    }
    // Vertical pass: compute out_h rows for out_w columns.
    let mut out = vec![[0u8; 4]; out_w * out_h];
    for y in 0..out_h {
        let cy = y + pad;
        let out_row = y * out_w;
        for x in 0..out_w {
            let mut acc = [0.0f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = cy + ki - half;
                let p = temp[sy * out_w + x];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            out[out_row + x] = unpremul_to_rgba(acc);
        }
    }
    out
}

/// Deterministic coordinate hash in `0.0..1.0` for bit-identical noise across tiles & headless replay.
#[inline]
fn coord_hash_f32(seed: u64, x: i32, y: i32, ch: u32) -> f32 {
    let mut h = seed
        ^ ((x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((y as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ ((ch as u64).wrapping_mul(0x94D0_49BB_1331_11EB));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    // Map upper 24 bits to [0, 1).
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

#[inline]
fn deterministic_noise_delta(
    seed: u64,
    x: i32,
    y: i32,
    ch: u32,
    gaussian: bool,
    amount_pct: f32,
) -> f32 {
    let scale = (amount_pct.clamp(0.0, 400.0) / 100.0) * 128.0;
    if gaussian {
        let u1 = coord_hash_f32(seed, x, y, ch * 2).max(1e-6);
        let u2 = coord_hash_f32(seed, x, y, ch * 2 + 1);
        let z = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
        z * scale * 0.5
    } else {
        let u = coord_hash_f32(seed, x, y, ch) * 2.0 - 1.0;
        u * scale
    }
}

fn filter_halo_px(spec: &FilterSpec) -> i32 {
    match spec {
        FilterSpec::GaussianBlur { radius }
        | FilterSpec::UnsharpMask { radius, .. }
        | FilterSpec::HighPass { radius } => (radius.clamp(0.1, 250.0) * 3.0).ceil() as i32,
        FilterSpec::BoxBlur { radius } => (*radius).clamp(1, 250) as i32,
        FilterSpec::MotionBlur { distance, .. } => (distance.clamp(1.0, 500.0) * 0.5).ceil() as i32,
        FilterSpec::Sharpen { .. } => 1,
        FilterSpec::Median { radius } => (*radius).clamp(1, 16) as i32,
        FilterSpec::Mosaic { cell_size } => (*cell_size).clamp(2, 200) as i32,
        FilterSpec::AddNoise { .. } | FilterSpec::Vignette { .. } => 0,
    }
}

fn filter_expands_alpha(spec: &FilterSpec) -> bool {
    matches!(
        spec,
        FilterSpec::GaussianBlur { .. }
            | FilterSpec::BoxBlur { .. }
            | FilterSpec::MotionBlur { .. }
            | FilterSpec::Mosaic { .. }
    )
}

/// Computes the filtered RGBA output for a single tile `coord` of `surface` (in layer-local coordinates).
#[allow(clippy::too_many_arguments)]
fn compute_filtered_tile_rgba(
    surface: &TiledSurface,
    coord: TileCoord,
    offset_x: i32,
    offset_y: i32,
    canvas_w: u32,
    canvas_h: u32,
    spec: &FilterSpec,
) -> Vec<[u8; 4]> {
    let ts = TILE_SIZE as usize;
    let tx0 = coord.tx * TILE_SIZE as i32;
    let ty0 = coord.ty * TILE_SIZE as i32;

    match spec {
        FilterSpec::GaussianBlur { radius } => {
            let kernel = build_gaussian_kernel(*radius);
            let pad = kernel.len() / 2;
            let rw = ts + pad * 2;
            let rh = ts + pad * 2;
            let src =
                read_surface_region_premul(surface, tx0 - pad as i32, ty0 - pad as i32, rw, rh);
            separable_convolve_premul(&src, rw, rh, pad, &kernel, ts, ts)
        }
        FilterSpec::BoxBlur { radius } => {
            let r = (*radius).clamp(1, 250) as usize;
            let len = r * 2 + 1;
            let kernel = vec![1.0 / len as f32; len];
            let rw = ts + r * 2;
            let rh = ts + r * 2;
            let src = read_surface_region_premul(surface, tx0 - r as i32, ty0 - r as i32, rw, rh);
            separable_convolve_premul(&src, rw, rh, r, &kernel, ts, ts)
        }
        FilterSpec::MotionBlur {
            angle_deg,
            distance,
        } => {
            let dist = distance.clamp(1.0, 500.0);
            let half_steps = (dist * 0.5).ceil() as i32;
            let pad = half_steps as usize + 1;
            let rw = ts + pad * 2;
            let rh = ts + pad * 2;
            let src =
                read_surface_region_premul(surface, tx0 - pad as i32, ty0 - pad as i32, rw, rh);
            let rad = angle_deg.to_radians();
            let dx = rad.cos();
            let dy = rad.sin();
            let sample_count = (half_steps * 2 + 1).max(1);
            let inv_n = 1.0 / sample_count as f32;
            let mut out = vec![[0u8; 4]; ts * ts];
            for y in 0..ts {
                for x in 0..ts {
                    let cx = (x + pad) as f32;
                    let cy = (y + pad) as f32;
                    let mut acc = [0.0f32; 4];
                    for s in -half_steps..=half_steps {
                        let sx = (cx + dx * s as f32).round().clamp(0.0, (rw - 1) as f32) as usize;
                        let sy = (cy + dy * s as f32).round().clamp(0.0, (rh - 1) as f32) as usize;
                        let p = src[sy * rw + sx];
                        acc[0] += p[0];
                        acc[1] += p[1];
                        acc[2] += p[2];
                        acc[3] += p[3];
                    }
                    acc[0] *= inv_n;
                    acc[1] *= inv_n;
                    acc[2] *= inv_n;
                    acc[3] *= inv_n;
                    out[y * ts + x] = unpremul_to_rgba(acc);
                }
            }
            out
        }
        FilterSpec::UnsharpMask {
            amount,
            radius,
            threshold,
        } => {
            let blurred = compute_filtered_tile_rgba(
                surface,
                coord,
                offset_x,
                offset_y,
                canvas_w,
                canvas_h,
                &FilterSpec::GaussianBlur { radius: *radius },
            );
            let orig = read_surface_region_rgba(surface, tx0, ty0, ts, ts);
            let amt = amount.clamp(0.0, 500.0) / 100.0;
            let thr = *threshold as i32;
            let mut out = vec![[0u8; 4]; ts * ts];
            for i in 0..(ts * ts) {
                let o = orig[i];
                if o[3] == 0 {
                    continue;
                }
                let b = blurred[i];
                let mut res = o;
                for c in 0..3 {
                    let diff = o[c] as i32 - b[c] as i32;
                    if diff.abs() >= thr {
                        res[c] = (o[c] as f32 + amt * diff as f32).round().clamp(0.0, 255.0) as u8;
                    }
                }
                out[i] = res;
            }
            out
        }
        FilterSpec::Sharpen { strength } => {
            let s = strength.clamp(0.0, 5.0);
            let pad = 1usize;
            let rw = ts + 2;
            let rh = ts + 2;
            let src = read_surface_region_rgba(surface, tx0 - 1, ty0 - 1, rw, rh);
            let mut out = vec![[0u8; 4]; ts * ts];
            for y in 0..ts {
                for x in 0..ts {
                    let cx = x + pad;
                    let cy = y + pad;
                    let center = src[cy * rw + cx];
                    if center[3] == 0 {
                        continue;
                    }
                    let n = src[(cy - 1) * rw + cx];
                    let s_px = src[(cy + 1) * rw + cx];
                    let w = src[cy * rw + (cx - 1)];
                    let e = src[cy * rw + (cx + 1)];
                    let mut res = center;
                    for c in 0..3 {
                        let avg = (n[c] as f32 + s_px[c] as f32 + w[c] as f32 + e[c] as f32) * 0.25;
                        let v = center[c] as f32 + s * (center[c] as f32 - avg);
                        res[c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    out[y * ts + x] = res;
                }
            }
            out
        }
        FilterSpec::HighPass { radius } => {
            let blurred = compute_filtered_tile_rgba(
                surface,
                coord,
                offset_x,
                offset_y,
                canvas_w,
                canvas_h,
                &FilterSpec::GaussianBlur { radius: *radius },
            );
            let orig = read_surface_region_rgba(surface, tx0, ty0, ts, ts);
            let mut out = vec![[0u8; 4]; ts * ts];
            for i in 0..(ts * ts) {
                let o = orig[i];
                if o[3] == 0 {
                    continue;
                }
                let b = blurred[i];
                out[i] = [
                    (128 + o[0] as i32 - b[0] as i32).clamp(0, 255) as u8,
                    (128 + o[1] as i32 - b[1] as i32).clamp(0, 255) as u8,
                    (128 + o[2] as i32 - b[2] as i32).clamp(0, 255) as u8,
                    o[3],
                ];
            }
            out
        }
        FilterSpec::AddNoise {
            amount,
            gaussian,
            monochromatic,
            seed,
        } => {
            let orig = read_surface_region_rgba(surface, tx0, ty0, ts, ts);
            let mut out = vec![[0u8; 4]; ts * ts];
            for y in 0..ts {
                let cy = ty0 + y as i32 + offset_y;
                for x in 0..ts {
                    let cx = tx0 + x as i32 + offset_x;
                    let idx = y * ts + x;
                    let o = orig[idx];
                    if o[3] == 0 {
                        continue;
                    }
                    if *monochromatic {
                        let d = deterministic_noise_delta(*seed, cx, cy, 0, *gaussian, *amount);
                        out[idx] = [
                            (o[0] as f32 + d).round().clamp(0.0, 255.0) as u8,
                            (o[1] as f32 + d).round().clamp(0.0, 255.0) as u8,
                            (o[2] as f32 + d).round().clamp(0.0, 255.0) as u8,
                            o[3],
                        ];
                    } else {
                        let dr = deterministic_noise_delta(*seed, cx, cy, 0, *gaussian, *amount);
                        let dg = deterministic_noise_delta(*seed, cx, cy, 1, *gaussian, *amount);
                        let db = deterministic_noise_delta(*seed, cx, cy, 2, *gaussian, *amount);
                        out[idx] = [
                            (o[0] as f32 + dr).round().clamp(0.0, 255.0) as u8,
                            (o[1] as f32 + dg).round().clamp(0.0, 255.0) as u8,
                            (o[2] as f32 + db).round().clamp(0.0, 255.0) as u8,
                            o[3],
                        ];
                    }
                }
            }
            out
        }
        FilterSpec::Median { radius } => {
            let r = (*radius).clamp(1, 16) as usize;
            let rw = ts + r * 2;
            let rh = ts + r * 2;
            let src = read_surface_region_rgba(surface, tx0 - r as i32, ty0 - r as i32, rw, rh);
            let mut out = vec![[0u8; 4]; ts * ts];
            let mut hr = [0u32; 256];
            let mut hg = [0u32; 256];
            let mut hb = [0u32; 256];
            let median_of = |hist: &[u32; 256], half_cnt: u32| -> u8 {
                let mut acc = 0u32;
                for (i, &c) in hist.iter().enumerate() {
                    acc += c;
                    if acc > half_cnt {
                        return i as u8;
                    }
                }
                255
            };
            for y in 0..ts {
                for x in 0..ts {
                    let center = src[(y + r) * rw + (x + r)];
                    if center[3] == 0 {
                        continue;
                    }
                    hr.fill(0);
                    hg.fill(0);
                    hb.fill(0);
                    let mut cnt = 0u32;
                    for dy in 0..=(r * 2) {
                        let row = (y + dy) * rw;
                        for dx in 0..=(r * 2) {
                            let p = src[row + x + dx];
                            if p[3] > 0 {
                                hr[p[0] as usize] += 1;
                                hg[p[1] as usize] += 1;
                                hb[p[2] as usize] += 1;
                                cnt += 1;
                            }
                        }
                    }
                    if cnt > 0 {
                        let half = cnt / 2;
                        out[y * ts + x] = [
                            median_of(&hr, half),
                            median_of(&hg, half),
                            median_of(&hb, half),
                            center[3],
                        ];
                    }
                }
            }
            out
        }
        FilterSpec::Mosaic { cell_size } => {
            let cs = (*cell_size).clamp(2, 200) as i32;
            // Align cells to canvas coordinates so adjacent tiles share exact cell averages.
            let tile_cx0 = tx0 + offset_x;
            let tile_cy0 = ty0 + offset_y;
            let cell_x0 = tile_cx0.div_euclid(cs) * cs;
            let cell_y0 = tile_cy0.div_euclid(cs) * cs;
            let cell_x1 = ((tile_cx0 + ts as i32 - 1).div_euclid(cs) + 1) * cs;
            let cell_y1 = ((tile_cy0 + ts as i32 - 1).div_euclid(cs) + 1) * cs;
            let rw = (cell_x1 - cell_x0) as usize;
            let rh = (cell_y1 - cell_y0) as usize;
            let src =
                read_surface_region_premul(surface, cell_x0 - offset_x, cell_y0 - offset_y, rw, rh);
            let mut out = vec![[0u8; 4]; ts * ts];
            let cells_x = rw / cs as usize;
            let cells_y = rh / cs as usize;
            let mut cell_colors = vec![[0u8; 4]; cells_x * cells_y];
            let inv_area = 1.0 / (cs * cs) as f32;
            for cy in 0..cells_y {
                for cx in 0..cells_x {
                    let mut acc = [0.0f32; 4];
                    for dy in 0..(cs as usize) {
                        let row = (cy * cs as usize + dy) * rw + cx * cs as usize;
                        for dx in 0..(cs as usize) {
                            let p = src[row + dx];
                            acc[0] += p[0];
                            acc[1] += p[1];
                            acc[2] += p[2];
                            acc[3] += p[3];
                        }
                    }
                    acc[0] *= inv_area;
                    acc[1] *= inv_area;
                    acc[2] *= inv_area;
                    acc[3] *= inv_area;
                    cell_colors[cy * cells_x + cx] = unpremul_to_rgba(acc);
                }
            }
            for y in 0..ts {
                let py = (tile_cy0 + y as i32 - cell_y0) as usize / cs as usize;
                for x in 0..ts {
                    let px = (tile_cx0 + x as i32 - cell_x0) as usize / cs as usize;
                    out[y * ts + x] = cell_colors[py * cells_x + px];
                }
            }
            out
        }
        FilterSpec::Vignette {
            amount,
            midpoint,
            feather,
        } => {
            let orig = read_surface_region_rgba(surface, tx0, ty0, ts, ts);
            let mut out = vec![[0u8; 4]; ts * ts];
            let cw = (canvas_w as f32).max(1.0);
            let ch = (canvas_h as f32).max(1.0);
            let cx_mid = cw * 0.5;
            let cy_mid = ch * 0.5;
            let amt = amount.clamp(-100.0, 100.0) / 100.0;
            let mid = (midpoint.clamp(0.0, 100.0) / 100.0) * 0.9 + 0.1;
            let fth = (feather.clamp(1.0, 100.0) / 100.0) * 0.8 + 0.05;
            for y in 0..ts {
                let ny = ((ty0 + y as i32 + offset_y) as f32 - cy_mid) / cy_mid;
                for x in 0..ts {
                    let idx = y * ts + x;
                    let o = orig[idx];
                    if o[3] == 0 {
                        continue;
                    }
                    let nx = ((tx0 + x as i32 + offset_x) as f32 - cx_mid) / cx_mid;
                    let dist = (nx * nx + ny * ny).sqrt();
                    let t = ((dist - mid) / fth).clamp(0.0, 1.0);
                    let smooth = t * t * (3.0 - 2.0 * t);
                    let delta = amt * smooth;
                    let mut res = o;
                    for c in 0..3 {
                        let v = if delta < 0.0 {
                            o[c] as f32 * (1.0 + delta)
                        } else {
                            o[c] as f32 + (255.0 - o[c] as f32) * delta
                        };
                        res[c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    out[idx] = res;
                }
            }
            out
        }
    }
}

/// Applies a [`FilterSpec`] destructively to `surface`, returning modified `(TileCoord, TileBuffer)` pairs.
/// Respects `SelectionMask` (smooth feather blend) and `alpha_lock`.
#[allow(clippy::too_many_arguments)]
pub fn apply_filter_to_surface(
    surface: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    canvas_w: u32,
    canvas_h: u32,
    selection: Option<&SelectionMask>,
    alpha_lock: bool,
    spec: &FilterSpec,
) -> Vec<(TileCoord, TileEntry)> {
    let Some(mut bounds) = surface.bounds_px() else {
        return Vec::new();
    };
    let halo = if filter_expands_alpha(spec) && !alpha_lock {
        filter_halo_px(spec)
    } else {
        0
    };
    // Expand bounds in layer-local space when blur/mosaic can spill into neighboring transparent tiles.
    bounds[0] -= halo;
    bounds[1] -= halo;
    bounds[2] += halo;
    bounds[3] += halo;

    // Intersect with selection bounds (in layer-local space) if active.
    if let Some(sb) = selection.and_then(|s| s.bounds_px()) {
        bounds[0] = bounds[0].max(sb[0] - offset_x);
        bounds[1] = bounds[1].max(sb[1] - offset_y);
        bounds[2] = bounds[2].min(sb[2] - offset_x);
        bounds[3] = bounds[3].min(sb[3] - offset_y);
    }
    if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
        return Vec::new();
    }

    let tx0 = floor_div_tile(bounds[0]);
    let ty0 = floor_div_tile(bounds[1]);
    let tx1 = floor_div_tile(bounds[2] - 1);
    let ty1 = floor_div_tile(bounds[3] - 1);
    let mut coords = Vec::new();
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            coords.push(TileCoord { tx, ty });
        }
    }

    coords
        .into_par_iter()
        .filter_map(|coord| {
            let filtered = compute_filtered_tile_rgba(
                surface, coord, offset_x, offset_y, canvas_w, canvas_h, spec,
            );
            let orig_tile = surface.get_tile(coord);
            let tile_cx0 = coord.tx * TILE_SIZE as i32 + offset_x;
            let tile_cy0 = coord.ty * TILE_SIZE as i32 + offset_y;
            let mut sel_reader = selection.map(SelectionReader::new);
            let mut dst = match orig_tile {
                Some(t) => t.data.as_slice().to_vec(),
                None => vec![0u8; TILE_BYTES],
            };
            let mut changed = false;

            for ly in 0..TILE_SIZE as i32 {
                let cy = tile_cy0 + ly;
                let row_px = (ly as usize) * (TILE_SIZE as usize);
                for lx in 0..TILE_SIZE as i32 {
                    let sel_a = match &mut sel_reader {
                        Some(sr) => sr.get(tile_cx0 + lx, cy),
                        None => 255,
                    };
                    if sel_a == 0 {
                        continue;
                    }
                    let px_idx = row_px + lx as usize;
                    let b_idx = px_idx * 4;
                    let o = [dst[b_idx], dst[b_idx + 1], dst[b_idx + 2], dst[b_idx + 3]];
                    let mut f = filtered[px_idx];
                    if alpha_lock {
                        if o[3] == 0 {
                            continue;
                        }
                        f[3] = o[3];
                    }
                    let nr = lerp_u8(o[0], f[0], sel_a);
                    let ng = lerp_u8(o[1], f[1], sel_a);
                    let nb = lerp_u8(o[2], f[2], sel_a);
                    let na = lerp_u8(o[3], f[3], sel_a);
                    if nr != o[0] || ng != o[1] || nb != o[2] || na != o[3] {
                        dst[b_idx] = nr;
                        dst[b_idx + 1] = ng;
                        dst[b_idx + 2] = nb;
                        dst[b_idx + 3] = na;
                        changed = true;
                    }
                }
            }
            if changed {
                Some((coord, TileEntry::from_bytes(dst, 1)))
            } else {
                None
            }
        })
        .collect()
}

/// Applies a [`FilterSpec`] to a grayscale `TiledMask` (e.g. Gaussian/Box blur, AddNoise, Median, Sharpen).
#[allow(clippy::too_many_arguments)]
pub fn apply_filter_to_mask(
    mask: &TiledMask,
    mask_offset_x: i32,
    mask_offset_y: i32,
    canvas_w: u32,
    canvas_h: u32,
    selection: Option<&SelectionMask>,
    spec: &FilterSpec,
) -> Vec<(TileCoord, MaskTileEntry)> {
    // Project mask into a temporary RGBA surface (R=G=B=mask_val, A=255) over the active region,
    // run the exact same deterministic filter engine, and extract the R channel back.
    let bounds =
        selection
            .and_then(|s| s.bounds_px())
            .unwrap_or([0, 0, canvas_w as i32, canvas_h as i32]);
    if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
        return Vec::new();
    }
    let halo = filter_halo_px(spec);
    let rx0 = bounds[0] - mask_offset_x - halo;
    let ry0 = bounds[1] - mask_offset_y - halo;
    let rx1 = bounds[2] - mask_offset_x + halo;
    let ry1 = bounds[3] - mask_offset_y + halo;
    let tx0 = floor_div_tile(rx0);
    let ty0 = floor_div_tile(ry0);
    let tx1 = floor_div_tile(rx1 - 1);
    let ty1 = floor_div_tile(ry1 - 1);
    let default_v = mask.default_value();

    let mut temp_surface = TiledSurface::new();
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let coord = TileCoord { tx, ty };
            let mut rgba = vec![0u8; TILE_BYTES];
            match mask.get_tile(coord) {
                Some(mt) => {
                    let s = mt.data.as_slice();
                    for (i, &v) in s.iter().enumerate().take(TILE_PIXELS) {
                        let b = i * 4;
                        rgba[b] = v;
                        rgba[b + 1] = v;
                        rgba[b + 2] = v;
                        rgba[b + 3] = 255;
                    }
                }
                None => {
                    for i in 0..TILE_PIXELS {
                        let b = i * 4;
                        rgba[b] = default_v;
                        rgba[b + 1] = default_v;
                        rgba[b + 2] = default_v;
                        rgba[b + 3] = 255;
                    }
                }
            }
            temp_surface.set_tile(coord, Some(TileEntry::from_bytes(rgba, 1)));
        }
    }

    let out_tiles = apply_filter_to_surface(
        &temp_surface,
        mask_offset_x,
        mask_offset_y,
        canvas_w,
        canvas_h,
        selection,
        true,
        spec,
    );
    out_tiles
        .into_iter()
        .filter_map(|(coord, tb)| {
            let src = tb.data.as_slice();
            let mut out = vec![0u8; TILE_PIXELS];
            let orig = mask.get_tile(coord);
            let mut changed = false;
            for i in 0..TILE_PIXELS {
                let v = src[i * 4];
                out[i] = v;
                let ov = orig.map(|t| t.data.as_slice()[i]).unwrap_or(default_v);
                if v != ov {
                    changed = true;
                }
            }
            if changed {
                Some((
                    coord,
                    MaskTileEntry {
                        data: std::sync::Arc::new(out),
                        revision: 1,
                    },
                ))
            } else {
                None
            }
        })
        .collect()
}

/// Applies an [`AdjustmentSpec`] in-place to a `256×256` RGBA tile buffer (used by non-destructive
/// `LayerKind::Adjustment` and viewport Live Preview).
pub fn apply_adjustment_to_tile_in_place(
    dst: &mut [u8],
    spec: &AdjustmentSpec,
    opacity: f32,
    mask_alpha: Option<&[u8]>,
    clip_alpha: Option<&[u8]>,
) {
    let compiled = CompiledAdjustment::compile(spec);
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    for i in 0..TILE_PIXELS {
        let idx = i * 4;
        let a = dst[idx + 3];
        if a == 0 {
            continue;
        }
        let mut eff = op;
        if let Some(m) = mask_alpha {
            eff *= m[i] as f32 / 255.0;
        }
        if let Some(c) = clip_alpha {
            eff *= c[i] as f32 / 255.0;
        }
        if eff <= 0.0 {
            continue;
        }
        let [nr, ng, nb] = compiled.apply_rgb(dst[idx], dst[idx + 1], dst[idx + 2]);
        let t = (eff * 255.0).round().clamp(0.0, 255.0) as u8;
        dst[idx] = lerp_u8(dst[idx], nr, t);
        dst[idx + 1] = lerp_u8(dst[idx + 1], ng, t);
        dst[idx + 2] = lerp_u8(dst[idx + 2], nb, t);
    }
}
