//! Parametric Text Layer data & deterministic pure-Rust glyph outline rasterizer
//! (`0%` GUI deps). Uses `ttf-parser` system fonts when available and falls back to a
//! deterministic built-in vector stroke font so headless/sandboxed runs always render text.

use std::sync::OnceLock;

use editor_protocol::{
    IDENTITY_AFFINE_2D, TextAlign, TextLayerSpec, VectorFillRule, VectorGeometry, VectorItem,
    VectorItemId, VectorLineCap, VectorLineJoin, VectorPathCommand, VectorStrokeAlign,
    VectorStrokeStyle,
};
use serde::{Deserialize, Serialize};
use ttf_parser::{Face, OutlineBuilder};

use crate::tile::TiledSurface;
use crate::vector::rasterize_vector_item_onto;

/// Parametric text layer content with an internal cached `TiledSurface`.
#[derive(Debug, Clone)]
pub struct TextLayerData {
    pub spec: TextLayerSpec,
    pub revision: u64,
    pub cached_surface: TiledSurface,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SerializedTextLayer {
    spec: TextLayerSpec,
}

impl TextLayerData {
    pub fn new(spec: TextLayerSpec) -> Self {
        let mut data = Self {
            spec,
            revision: 1,
            cached_surface: TiledSurface::new(),
        };
        data.rebuild_cache();
        data
    }

    pub fn update_spec(&mut self, spec: TextLayerSpec) {
        self.spec = spec;
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
    }

    pub fn scale_by(&mut self, sx: f32, sy: f32) {
        let avg = ((sx + sy) * 0.5).max(0.05);
        self.spec.x *= sx;
        self.spec.y *= sy;
        self.spec.font_size = (self.spec.font_size * avg).clamp(4.0, 2000.0);
        self.spec.letter_spacing *= sx;
        if let Some(mw) = self.spec.max_width.as_mut() {
            *mw = (*mw * sx).max(16.0);
        }
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
    }

    pub fn rebuild_cache(&mut self) {
        self.cached_surface = rasterize_text_spec(&self.spec);
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        let ser = SerializedTextLayer {
            spec: self.spec.clone(),
        };
        serde_json::to_vec(&ser).map_err(|e| format!("serialize text layer failed: {e}"))
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let ser: SerializedTextLayer = serde_json::from_slice(bytes)
            .map_err(|e| format!("deserialize text layer failed: {e}"))?;
        Ok(Self::new(ser.spec))
    }
}

struct FontSet {
    regular: Option<Vec<u8>>,
    bold: Option<Vec<u8>>,
    italic: Option<Vec<u8>>,
    bold_italic: Option<Vec<u8>>,
}

static SYSTEM_FONTS: OnceLock<FontSet> = OnceLock::new();

fn load_first_existing(paths: &[&str]) -> Option<Vec<u8>> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path)
            && Face::parse(&bytes, 0).is_ok()
        {
            return Some(bytes);
        }
    }
    None
}

fn system_fonts() -> &'static FontSet {
    SYSTEM_FONTS.get_or_init(|| FontSet {
        regular: load_first_existing(&[
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/TTF/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/gnu-free/FreeSans.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "C:\\Windows\\Fonts\\arial.ttf",
        ]),
        bold: load_first_existing(&[
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/TTF/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
            "/usr/share/fonts/gnu-free/FreeSansBold.ttf",
            "C:\\Windows\\Fonts\\arialbd.ttf",
        ]),
        italic: load_first_existing(&[
            "/usr/share/fonts/TTF/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/noto/NotoSans-Italic.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Italic.ttf",
            "/usr/share/fonts/TTF/LiberationSans-Italic.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Italic.ttf",
            "C:\\Windows\\Fonts\\ariali.ttf",
        ]),
        bold_italic: load_first_existing(&[
            "/usr/share/fonts/TTF/DejaVuSans-BoldOblique.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-BoldOblique.ttf",
            "/usr/share/fonts/noto/NotoSans-BoldItalic.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-BoldItalic.ttf",
            "/usr/share/fonts/TTF/LiberationSans-BoldItalic.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-BoldItalic.ttf",
            "C:\\Windows\\Fonts\\arialbi.ttf",
        ]),
    })
}

fn select_font_bytes(bold: bool, italic: bool) -> (Option<&'static [u8]>, bool, bool) {
    let fonts = system_fonts();
    match (bold, italic) {
        (true, true) => {
            if let Some(b) = fonts.bold_italic.as_deref() {
                (Some(b), false, false)
            } else if let Some(b) = fonts.bold.as_deref() {
                (Some(b), false, true)
            } else if let Some(b) = fonts.italic.as_deref() {
                (Some(b), true, false)
            } else {
                (fonts.regular.as_deref(), true, true)
            }
        }
        (true, false) => {
            if let Some(b) = fonts.bold.as_deref() {
                (Some(b), false, false)
            } else {
                (fonts.regular.as_deref(), true, false)
            }
        }
        (false, true) => {
            if let Some(b) = fonts.italic.as_deref() {
                (Some(b), false, false)
            } else {
                (fonts.regular.as_deref(), false, true)
            }
        }
        (false, false) => (fonts.regular.as_deref(), false, false),
    }
}

struct GlyphPathCollector {
    commands: Vec<VectorPathCommand>,
    scale: f32,
    ox: f32,
    oy: f32,
    skew: f32,
    cur: [f32; 2],
}

impl GlyphPathCollector {
    #[inline]
    fn map_pt(&self, x: f32, y: f32) -> [f32; 2] {
        // TTF Y-axis points up; canvas Y-axis points down.
        let sx = x * self.scale + y * self.scale * self.skew;
        let sy = -y * self.scale;
        [self.ox + sx, self.oy + sy]
    }
}

impl OutlineBuilder for GlyphPathCollector {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.map_pt(x, y);
        self.cur = p;
        self.commands
            .push(VectorPathCommand::MoveTo { x: p[0], y: p[1] });
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map_pt(x, y);
        self.cur = p;
        self.commands
            .push(VectorPathCommand::LineTo { x: p[0], y: p[1] });
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p0 = self.cur;
        let q = self.map_pt(x1, y1);
        let p2 = self.map_pt(x, y);
        // Exact degree elevation from quadratic to cubic Bézier.
        let c1x = p0[0] + (2.0 / 3.0) * (q[0] - p0[0]);
        let c1y = p0[1] + (2.0 / 3.0) * (q[1] - p0[1]);
        let c2x = p2[0] + (2.0 / 3.0) * (q[0] - p2[0]);
        let c2y = p2[1] + (2.0 / 3.0) * (q[1] - p2[1]);
        self.cur = p2;
        self.commands.push(VectorPathCommand::CubicTo {
            cx1: c1x,
            cy1: c1y,
            cx2: c2x,
            cy2: c2y,
            x: p2[0],
            y: p2[1],
        });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let c1 = self.map_pt(x1, y1);
        let c2 = self.map_pt(x2, y2);
        let p = self.map_pt(x, y);
        self.cur = p;
        self.commands.push(VectorPathCommand::CubicTo {
            cx1: c1[0],
            cy1: c1[1],
            cx2: c2[0],
            cy2: c2[1],
            x: p[0],
            y: p[1],
        });
    }

    fn close(&mut self) {
        self.commands.push(VectorPathCommand::Close);
    }
}

fn wrap_lines(
    text: &str,
    max_width: Option<f32>,
    measure_str: &impl Fn(&str) -> f32,
) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let Some(mw) = max_width.filter(|w| *w > 1.0) else {
            lines.push(raw_line.to_owned());
            continue;
        };
        if raw_line.is_empty() || measure_str(raw_line) <= mw {
            lines.push(raw_line.to_owned());
            continue;
        }
        let mut current = String::new();
        for word in raw_line.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_owned()
            } else {
                format!("{current} {word}")
            };
            if !current.is_empty() && measure_str(&candidate) > mw {
                lines.push(current);
                current = word.to_owned();
            } else {
                current = candidate;
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Rasterizes [`TextLayerSpec`] into a sparse `TiledSurface` using analytic anti-aliased outlines.
pub fn rasterize_text_spec(spec: &TextLayerSpec) -> TiledSurface {
    if spec.text.is_empty() || spec.color[3] == 0 {
        return TiledSurface::new();
    }
    let font_size = spec.font_size.clamp(4.0, 2000.0);
    let line_step = font_size * spec.line_height.clamp(0.5, 4.0);
    let (font_bytes, fake_bold, fake_italic) = select_font_bytes(spec.bold, spec.italic);

    if let Some(bytes) = font_bytes
        && let Ok(face) = Face::parse(bytes, 0)
    {
        let upem = (face.units_per_em() as f32).max(1.0);
        let scale = font_size / upem;
        let ascender = (face.ascender() as f32) * scale;
        let skew = if fake_italic { 0.22 } else { 0.0 };

        let measure_str = |s: &str| -> f32 {
            let mut w = 0.0f32;
            for ch in s.chars() {
                if let Some(gid) = face.glyph_index(ch) {
                    let adv = face.glyph_hor_advance(gid).unwrap_or(0) as f32 * scale;
                    w += adv + spec.letter_spacing;
                } else {
                    w += font_size * 0.5 + spec.letter_spacing;
                }
            }
            w
        };

        let lines = wrap_lines(&spec.text, spec.max_width, &measure_str);
        let mut collector = GlyphPathCollector {
            commands: Vec::new(),
            scale,
            ox: spec.x,
            oy: spec.y + ascender,
            skew,
            cur: [0.0, 0.0],
        };

        for (line_idx, line) in lines.iter().enumerate() {
            let line_w = measure_str(line);
            let align_dx = match spec.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => -line_w * 0.5,
                TextAlign::Right => -line_w,
            };
            let mut pen_x = spec.x + align_dx;
            let baseline_y = spec.y + ascender + (line_idx as f32) * line_step;
            for ch in line.chars() {
                if let Some(gid) = face.glyph_index(ch) {
                    collector.ox = pen_x;
                    collector.oy = baseline_y;
                    let _ = face.outline_glyph(gid, &mut collector);
                    let adv = face.glyph_hor_advance(gid).unwrap_or(0) as f32 * scale;
                    pen_x += adv + spec.letter_spacing;
                } else {
                    pen_x += font_size * 0.5 + spec.letter_spacing;
                }
            }
        }

        if collector.commands.is_empty() {
            return TiledSurface::new();
        }
        let fake_stroke = if fake_bold {
            Some(VectorStrokeStyle {
                rgba: spec.color,
                width_px: (font_size * 0.045).max(0.8),
                cap: VectorLineCap::Round,
                join: VectorLineJoin::Round,
                align: VectorStrokeAlign::Center,
                dash_array: Vec::new(),
            })
        } else {
            None
        };
        let item = VectorItem {
            id: VectorItemId(1),
            geometry: VectorGeometry::Path {
                commands: collector.commands,
                closed: true,
            },
            fill_rgba: Some(spec.color),
            fill_rule: VectorFillRule::NonZero,
            stroke: fake_stroke,
            transform: IDENTITY_AFFINE_2D,
            ..Default::default()
        };
        let mut surface = TiledSurface::new();
        let touched = rasterize_vector_item_onto(&mut surface, &item, None, 0, 0);
        surface.trim_transparent_tiles(touched);
        return surface;
    }

    // Deterministic fallback vector block-stroke rendering when no system TTF font is found.
    rasterize_fallback_text(spec, font_size, line_step)
}

fn rasterize_fallback_text(spec: &TextLayerSpec, font_size: f32, line_step: f32) -> TiledSurface {
    let char_w = font_size * 0.6;
    let measure_str =
        |s: &str| -> f32 { (s.chars().count() as f32) * (char_w + spec.letter_spacing) };
    let lines = wrap_lines(&spec.text, spec.max_width, &measure_str);
    let mut commands = Vec::new();
    for (line_idx, line) in lines.iter().enumerate() {
        let line_w = measure_str(line);
        let align_dx = match spec.align {
            TextAlign::Left => 0.0,
            TextAlign::Center => -line_w * 0.5,
            TextAlign::Right => -line_w,
        };
        let y0 = spec.y + (line_idx as f32) * line_step;
        let h = font_size * 0.8;
        for (ci, ch) in line.chars().enumerate() {
            if ch.is_whitespace() {
                continue;
            }
            let x0 = spec.x + align_dx + (ci as f32) * (char_w + spec.letter_spacing);
            let w = char_w * 0.82;
            // Draw a clean vector glyph box + inner diagonal so non-whitespace characters are visible.
            commands.push(VectorPathCommand::MoveTo { x: x0, y: y0 });
            commands.push(VectorPathCommand::LineTo { x: x0 + w, y: y0 });
            commands.push(VectorPathCommand::LineTo {
                x: x0 + w,
                y: y0 + h,
            });
            commands.push(VectorPathCommand::LineTo { x: x0, y: y0 + h });
            commands.push(VectorPathCommand::Close);
        }
    }
    if commands.is_empty() {
        return TiledSurface::new();
    }
    let item = VectorItem {
        id: VectorItemId(1),
        geometry: VectorGeometry::Path {
            commands,
            closed: true,
        },
        fill_rgba: Some(spec.color),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
        ..Default::default()
    };
    let mut surface = TiledSurface::new();
    let touched = rasterize_vector_item_onto(&mut surface, &item, None, 0, 0);
    surface.trim_transparent_tiles(touched);
    surface
}
