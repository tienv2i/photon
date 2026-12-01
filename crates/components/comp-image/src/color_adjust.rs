//! Fast LUT-accelerated non-destructive RGBA8 color & lighting adjustments for session viewing.

/// Ephemeral session-only color & lighting adjustments (`0.0` across all fields = exact identity).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorAdjustParams {
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub saturation: f32,
    pub warmth: f32,
    pub tint: f32,
}

impl Default for ColorAdjustParams {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            saturation: 0.0,
            warmth: 0.0,
            tint: 0.0,
        }
    }
}

impl ColorAdjustParams {
    pub fn is_identity(&self) -> bool {
        self.exposure.abs() < 1e-4
            && self.brightness.abs() < 1e-3
            && self.contrast.abs() < 1e-3
            && self.highlights.abs() < 1e-3
            && self.shadows.abs() < 1e-3
            && self.saturation.abs() < 1e-3
            && self.warmth.abs() < 1e-3
            && self.tint.abs() < 1e-3
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Precomputed 256-entry RGB tone/balance LUT + fixed-point saturation multiplier (`O(1)` per pixel).
#[derive(Debug, Clone)]
pub struct ColorAdjustLut {
    pub r: [u8; 256],
    pub g: [u8; 256],
    pub b: [u8; 256],
    pub sat_q8: i32,
}

impl ColorAdjustLut {
    pub fn from_params(p: &ColorAdjustParams) -> Self {
        let exp_gain = 2.0_f32.powf(p.exposure.clamp(-2.0, 2.0) * 0.85);
        let bright_add = (p.brightness.clamp(-100.0, 100.0) / 100.0) * 0.35;
        let c_norm = p.contrast.clamp(-100.0, 100.0) / 100.0;
        let c_gain = if c_norm >= 0.0 {
            1.0 + c_norm * 1.6
        } else {
            (1.0 + c_norm * 0.8).max(0.15)
        };
        let sh = (p.shadows.clamp(-100.0, 100.0) / 100.0) * 0.45;
        let hi = (p.highlights.clamp(-100.0, 100.0) / 100.0) * 0.45;

        let warmth = (p.warmth.clamp(-100.0, 100.0) / 100.0) * 0.16;
        let tint = (p.tint.clamp(-100.0, 100.0) / 100.0) * 0.14;
        let ch_gain = [
            (1.0 + warmth + tint * 0.4).max(0.2),
            (1.0 - tint * 0.8).max(0.2),
            (1.0 - warmth + tint * 0.4).max(0.2),
        ];

        let mut lut_r = [0u8; 256];
        let mut lut_g = [0u8; 256];
        let mut lut_b = [0u8; 256];

        for i in 0..256usize {
            let base = (i as f32) / 255.0;
            let mut tone = base * exp_gain + bright_add;
            tone = (tone + sh * (1.0 - base).powi(2) * (1.0 - tone.clamp(0.0, 1.0))).max(0.0);
            let tc = tone.clamp(0.0, 1.5);
            tone += hi * base.powi(2) * tc.min(1.0);
            tone = 0.5 + (tone - 0.5) * c_gain;

            lut_r[i] = ((tone * ch_gain[0]).clamp(0.0, 1.0) * 255.0).round() as u8;
            lut_g[i] = ((tone * ch_gain[1]).clamp(0.0, 1.0) * 255.0).round() as u8;
            lut_b[i] = ((tone * ch_gain[2]).clamp(0.0, 1.0) * 255.0).round() as u8;
        }

        let sat = (1.0 + p.saturation.clamp(-100.0, 100.0) / 100.0).clamp(0.0, 2.0);
        let sat_q8 = (sat * 256.0).round() as i32;

        Self {
            r: lut_r,
            g: lut_g,
            b: lut_b,
            sat_q8,
        }
    }

    /// Transform an RGBA8 buffer in place using only LUT indexing and fixed-point saturation.
    pub fn apply_rgba8_in_place(&self, rgba8: &mut [u8]) {
        let (chunks, _) = rgba8.as_chunks_mut::<4>();
        if self.sat_q8 == 256 {
            for px in chunks {
                px[0] = self.r[usize::from(px[0])];
                px[1] = self.g[usize::from(px[1])];
                px[2] = self.b[usize::from(px[2])];
            }
            return;
        }
        let sat = self.sat_q8;
        for px in chunks {
            let r = i32::from(self.r[usize::from(px[0])]);
            let g = i32::from(self.g[usize::from(px[1])]);
            let b = i32::from(self.b[usize::from(px[2])]);
            let luma = (54 * r + 183 * g + 19 * b) >> 8;
            px[0] = (luma + (((r - luma) * sat) >> 8)).clamp(0, 255) as u8;
            px[1] = (luma + (((g - luma) * sat) >> 8)).clamp(0, 255) as u8;
            px[2] = (luma + (((b - luma) * sat) >> 8)).clamp(0, 255) as u8;
        }
    }

    pub fn apply_rgba8_to_vec(&self, src: &[u8]) -> Vec<u8> {
        let mut out = src.to_vec();
        self.apply_rgba8_in_place(&mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_params_and_tone_lut_work_cleanly() {
        let mut p = ColorAdjustParams::default();
        assert!(p.is_identity());
        let src = vec![64, 128, 192, 255];
        let lut_id = ColorAdjustLut::from_params(&p);
        assert_eq!(lut_id.apply_rgba8_to_vec(&src), src);

        p.exposure = 1.0;
        p.saturation = -100.0;
        assert!(!p.is_identity());
        let lut_bw = ColorAdjustLut::from_params(&p);
        let bw = lut_bw.apply_rgba8_to_vec(&src);
        assert_eq!(bw[0], bw[1]);
        assert_eq!(bw[1], bw[2]);
        assert_eq!(bw[3], 255);
    }
}
