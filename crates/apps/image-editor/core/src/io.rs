//! Persistence & serialization for `editor-core`:
//! - OpenRaster (`.ora`) multi-layer archive read/write (`mimetype` Stored first, `stack.xml`
//!   with nested `<stack>` support and lossless `photon:*` mask/clipping metadata, sparse cropped
//!   `data/layer_*.png` + `1x1` empty-layer PNG, streamed `mergedimage.png`, `Thumbnails/thumbnail.png`).
//! - Multi-layer `.psd` stack loading via `comp_image::decode_psd_stack`.
//! - Safe atomic `SaveDocument` / `ExportDocument` via `fw_storage` (`.tmp` + optional `.bak`),
//!   with non-silent flatten gating and source-overwrite protection.

use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use comp_image::{
    DecodeLimits, ImageCodecError, decode_png_bytes, decode_psd_stack, encode_image_rgba8,
    encode_png_rgba8, encode_png_rgba8_by_strips, probe_png_bytes_dimensions,
};
use comp_open::{VirtualEntryRef, decode_uri_or_path, is_openraster_extension};
use editor_protocol::{AdjustmentSpec, BlendMode, LayerId};
use fw_storage::{backup_existing_file, write_bytes_atomically};
use xmlwriter::{Options as XmlOptions, XmlWriter};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::document::{EditorDocument, Layer, LayerContent, LayerMetadata};
use crate::selection::{SavedSelection, SelectionMask, SelectionReader};
use crate::text::TextLayerData;
use crate::tile::{CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, TiledMask, TiledSurface};
use crate::vector::VectorLayerData;

pub const ORA_MIMETYPE: &[u8] = b"image/openraster";
pub const PHOTON_ORA_NS: &str = "https://github.com/tienv2i/photon/ns/ora";
const MAX_ORA_XML_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ORA_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const PNG_STRIP_ROWS: u32 = 256;

/// Lexically normalize `.` and `..` path components without touching the filesystem.
fn lexical_clean(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut stack: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => stack.push(comp),
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                _ => stack.push(comp),
            },
            Component::Normal(_) => stack.push(comp),
        }
    }
    if stack.is_empty() {
        PathBuf::from(".")
    } else {
        stack.iter().collect()
    }
}

/// Resolve a path for comparison by canonicalizing it (following symlinks), or if it does not yet
/// exist on disk, lexically cleaning it and canonicalizing its nearest existing ancestor.
fn resolve_for_comparison(p: &Path) -> PathBuf {
    let abs = if p.is_relative() {
        std::env::current_dir()
            .map(|cwd| cwd.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    } else {
        p.to_path_buf()
    };
    if let Ok(canon) = fs::canonicalize(&abs) {
        return canon;
    }
    let cleaned = lexical_clean(&abs);
    if let Ok(canon) = fs::canonicalize(&cleaned) {
        return canon;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur: Option<&Path> = Some(cleaned.as_path());
    while let Some(ancestor) = cur {
        if let Ok(canon_ancestor) = fs::canonicalize(ancestor) {
            let mut out = canon_ancestor;
            for part in suffix.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        if let Some(name) = ancestor.file_name() {
            suffix.push(name.to_os_string());
            cur = ancestor.parent();
        } else {
            break;
        }
    }
    cleaned
}

/// Normalize a user/URI path into an absolute filesystem `PathBuf`, rejecting virtual paths
/// and avoiding bare relative filenames (which lack a non-empty `parent()` for `fw_storage`).
pub fn normalize_fs_path(raw: &str) -> Result<PathBuf, (&'static str, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(("invalid_path", "path cannot be empty".to_owned()));
    }
    if VirtualEntryRef::parse(Path::new(trimmed)).is_some() {
        return Err((
            "unsupported_virtual_path",
            format!("virtual container path cannot be used as a filesystem target: {raw}"),
        ));
    }
    let resolved = decode_uri_or_path(trimmed)
        .ok_or_else(|| ("invalid_path", format!("cannot resolve path: {raw}")))?;
    if VirtualEntryRef::parse(&resolved).is_some() {
        return Err((
            "unsupported_virtual_path",
            format!("virtual container path cannot be used as a filesystem target: {raw}"),
        ));
    }
    let abs = if resolved.is_relative() {
        let cwd = std::env::current_dir()
            .map_err(|e| ("io_error", format!("cannot resolve working directory: {e}")))?;
        cwd.join(resolved)
    } else {
        resolved
    };
    Ok(lexical_clean(&abs))
}

/// Compare two filesystem paths reliably even when one does not yet exist on disk.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    resolve_for_comparison(a) == resolve_for_comparison(b)
}

pub fn blend_mode_to_ora(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "svg:src-over",
        BlendMode::Multiply => "svg:multiply",
        BlendMode::Screen => "svg:screen",
        BlendMode::Overlay => "svg:overlay",
        BlendMode::Darken => "svg:darken",
        BlendMode::Lighten => "svg:lighten",
        BlendMode::Difference => "svg:difference",
    }
}

pub fn ora_to_blend_mode(op: &str) -> BlendMode {
    match op.trim() {
        "svg:multiply" | "multiply" => BlendMode::Multiply,
        "svg:screen" | "screen" => BlendMode::Screen,
        "svg:overlay" | "overlay" => BlendMode::Overlay,
        "svg:darken" | "darken" => BlendMode::Darken,
        "svg:lighten" | "lighten" => BlendMode::Lighten,
        "svg:difference" | "difference" => BlendMode::Difference,
        _ => BlendMode::Normal,
    }
}

fn parse_blend_mode_name(name: &str) -> BlendMode {
    match name.trim().to_ascii_lowercase().as_str() {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "difference" => BlendMode::Difference,
        _ => BlendMode::Normal,
    }
}

/// Returns a detailed explanation if flattening to `ext` would discard layers, masks, or clipping.
pub fn flatten_warning_details(doc: &EditorDocument, ext: &str) -> Option<String> {
    let layer_count = doc.layers.len();
    let has_mask = doc.has_any_mask();
    let has_clipped = doc.has_any_clipped();
    if layer_count <= 1 && !has_mask && !has_clipped {
        return None;
    }
    let mut lost = Vec::new();
    if layer_count > 1 {
        lost.push(format!("{layer_count} layers will be flattened into one"));
    }
    if has_mask {
        lost.push("layer masks will be baked/discarded".to_owned());
    }
    if has_clipped {
        lost.push("clipping masks will be baked/discarded".to_owned());
    }
    let fmt_label = if ext.is_empty() { "flat format" } else { ext };
    Some(format!(
        "Cannot silently flatten to '{fmt_label}': {}. Save as '.ora' to preserve non-destructive layers, or confirm flatten via Export.",
        lost.join("; ")
    ))
}

/// Encode `doc` into OpenRaster (`.ora`) ZIP bytes.
pub fn encode_ora_bytes(doc: &EditorDocument) -> Result<Vec<u8>, (&'static str, String)> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated_opts =
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. Entry 0 MUST be `mimetype` stored uncompressed per ORA 0.0.5 specification.
    zip.start_file("mimetype", stored_opts)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.write_all(ORA_MIMETYPE)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;

    let mut xml = XmlWriter::new(XmlOptions::default());
    xml.start_element("image");
    xml.write_attribute("version", "0.0.5");
    xml.write_attribute("w", &doc.canvas_width);
    xml.write_attribute("h", &doc.canvas_height);
    xml.write_attribute("xmlns:photon", PHOTON_ORA_NS);
    if let Some([r, g, b]) = doc.background {
        xml.write_attribute("photon:canvas-bg", &format!("#{r:02X}{g:02X}{b:02X}"));
        xml.write_attribute(
            "photon:canvas-bg-visible",
            if doc.background_visible {
                "true"
            } else {
                "false"
            },
        );
    }
    xml.start_element("stack");

    let mut png_entries: Vec<(String, Vec<u8>)> = Vec::new();

    // ORA stack order is top-to-bottom.
    for (idx, layer) in doc.layers.iter().rev().enumerate() {
        let src_name = format!("data/layer_{idx}.png");
        let vector_src_name: Option<String> = if let LayerContent::Vector(vdata) = &layer.content {
            let vname = format!("data/vector_{idx}.json");
            let vbytes = vdata.to_json_bytes().map_err(|e| {
                (
                    "ora_encode_failed",
                    format!("vector json encode failed: {e}"),
                )
            })?;
            png_entries.push((vname.clone(), vbytes));
            Some(vname)
        } else {
            None
        };
        let text_src_name: Option<String> = if let LayerContent::Text(tdata) = &layer.content {
            let tname = format!("data/text_{idx}.json");
            let tbytes = tdata
                .to_json_bytes()
                .map_err(|e| ("ora_encode_failed", format!("text json encode failed: {e}")))?;
            png_entries.push((tname.clone(), tbytes));
            Some(tname)
        } else {
            None
        };
        let adjustment_src_name: Option<String> =
            if let LayerContent::Adjustment(spec) = &layer.content {
                let aname = format!("data/adjustment_{idx}.json");
                let abytes = serde_json::to_vec(spec).map_err(|e| {
                    (
                        "ora_encode_failed",
                        format!("adjustment json encode failed: {e}"),
                    )
                })?;
                png_entries.push((aname.clone(), abytes));
                Some(aname)
            } else {
                None
            };
        let (layer_x, layer_y) = match layer.render_surface() {
            Some(surf) => match surf.bounds_px() {
                None => {
                    let empty_png = encode_png_rgba8(1, 1, &[0, 0, 0, 0])
                        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
                    png_entries.push((src_name.clone(), empty_png));
                    (layer.meta.offset_x, layer.meta.offset_y)
                }
                Some([bx0, by0, bx1, by1]) => {
                    let crop_w = (bx1 - bx0).max(1) as u32;
                    let crop_h = (by1 - by0).max(1) as u32;
                    let lx_base = bx0;
                    let ly_base = by0;
                    let off_x = layer.meta.offset_x;
                    let off_y = layer.meta.offset_y;

                    if let Some(mask) = &layer.mask
                        && layer.meta.mask_enabled
                    {
                        let moff_x = layer.meta.mask_offset_x;
                        let moff_y = layer.meta.mask_offset_y;
                        let baked_png = encode_png_rgba8_by_strips(
                            crop_w,
                            crop_h,
                            PNG_STRIP_ROWS,
                            |y0, rows, buf| {
                                for r in 0..rows {
                                    let ly = i64::from(ly_base) + i64::from(y0 + r);
                                    let cy = i64::from(off_y) + ly;
                                    let my = cy - i64::from(moff_y);
                                    let row_off = (r as usize) * (crop_w as usize) * 4;
                                    for x in 0..crop_w {
                                        let lx = i64::from(lx_base) + i64::from(x);
                                        let mut px = surf.get_pixel(lx, ly);
                                        if px[3] > 0 {
                                            let cx = i64::from(off_x) + lx;
                                            let mx = cx - i64::from(moff_x);
                                            let ma = mask.get_alpha(mx, my);
                                            px[3] = ((u16::from(px[3]) * u16::from(ma) + 127) / 255)
                                                as u8;
                                        }
                                        let dst = row_off + (x as usize) * 4;
                                        buf[dst..dst + 4].copy_from_slice(&px);
                                    }
                                }
                            },
                        )
                        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
                        png_entries.push((src_name.clone(), baked_png));

                        let raw_name = format!("data/raw_layer_{idx}.png");
                        let raw_png = encode_png_rgba8_by_strips(
                            crop_w,
                            crop_h,
                            PNG_STRIP_ROWS,
                            |y0, rows, buf| {
                                for r in 0..rows {
                                    let ly = i64::from(ly_base) + i64::from(y0 + r);
                                    let row_off = (r as usize) * (crop_w as usize) * 4;
                                    for x in 0..crop_w {
                                        let lx = i64::from(lx_base) + i64::from(x);
                                        let px = surf.get_pixel(lx, ly);
                                        let dst = row_off + (x as usize) * 4;
                                        buf[dst..dst + 4].copy_from_slice(&px);
                                    }
                                }
                            },
                        )
                        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
                        png_entries.push((raw_name, raw_png));
                    } else {
                        let png = encode_png_rgba8_by_strips(
                            crop_w,
                            crop_h,
                            PNG_STRIP_ROWS,
                            |y0, rows, buf| {
                                for r in 0..rows {
                                    let ly = i64::from(ly_base) + i64::from(y0 + r);
                                    let row_off = (r as usize) * (crop_w as usize) * 4;
                                    for x in 0..crop_w {
                                        let lx = i64::from(lx_base) + i64::from(x);
                                        let px = surf.get_pixel(lx, ly);
                                        let dst = row_off + (x as usize) * 4;
                                        buf[dst..dst + 4].copy_from_slice(&px);
                                    }
                                }
                            },
                        )
                        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
                        png_entries.push((src_name.clone(), png));
                    }

                    (
                        layer.meta.offset_x.saturating_add(bx0),
                        layer.meta.offset_y.saturating_add(by0),
                    )
                }
            },
            None => {
                let empty_png = encode_png_rgba8(1, 1, &[0, 0, 0, 0])
                    .map_err(|e| ("ora_encode_failed", e.to_string()))?;
                png_entries.push((src_name.clone(), empty_png));
                (layer.meta.offset_x, layer.meta.offset_y)
            }
        };

        let mut mask_src_info: Option<(String, i32, i32)> = None;
        if let Some(mask) = &layer.mask
            && let Some([mbx0, mby0, mbx1, mby1]) = mask.bounds_px()
        {
            let mw = (mbx1 - mbx0).max(1) as u32;
            let mh = (mby1 - mby0).max(1) as u32;
            let mask_name = format!("data/mask_{idx}.png");
            let mask_png = encode_png_rgba8_by_strips(mw, mh, PNG_STRIP_ROWS, |y0, rows, buf| {
                for r in 0..rows {
                    let my = i64::from(mby0) + i64::from(y0 + r);
                    let row_off = (r as usize) * (mw as usize) * 4;
                    for x in 0..mw {
                        let mx = i64::from(mbx0) + i64::from(x);
                        let a = mask.get_alpha(mx, my);
                        let dst = row_off + (x as usize) * 4;
                        buf[dst..dst + 4].copy_from_slice(&[a, a, a, 255]);
                    }
                }
            })
            .map_err(|e| ("ora_encode_failed", e.to_string()))?;
            png_entries.push((mask_name.clone(), mask_png));
            mask_src_info = Some((
                mask_name,
                layer.meta.mask_offset_x.saturating_add(mbx0),
                layer.meta.mask_offset_y.saturating_add(mby0),
            ));
        }

        xml.start_element("layer");
        xml.write_attribute("name", &layer.meta.name);
        xml.write_attribute("src", &src_name);
        xml.write_attribute("x", &layer_x);
        xml.write_attribute("y", &layer_y);
        xml.write_attribute(
            "opacity",
            &format!("{:.6}", layer.meta.opacity.clamp(0.0, 1.0)),
        );
        xml.write_attribute(
            "visibility",
            if layer.meta.visible {
                "visible"
            } else {
                "hidden"
            },
        );
        xml.write_attribute("composite-op", blend_mode_to_ora(layer.meta.blend_mode));

        if layer.meta.clipped_to_below {
            xml.write_attribute("photon:clipped", "true");
        }
        if layer.meta.locked {
            xml.write_attribute("photon:locked", "true");
        }
        if layer.meta.alpha_lock {
            xml.write_attribute("photon:alpha-lock", "true");
        }
        if let Some(ref vsrc) = vector_src_name {
            xml.write_attribute("photon:vector", vsrc);
            xml.write_attribute("photon:layer-offset-x", &layer.meta.offset_x);
            xml.write_attribute("photon:layer-offset-y", &layer.meta.offset_y);
        }
        if let Some(ref tsrc) = text_src_name {
            xml.write_attribute("photon:text", tsrc);
            xml.write_attribute("photon:layer-offset-x", &layer.meta.offset_x);
            xml.write_attribute("photon:layer-offset-y", &layer.meta.offset_y);
        }
        if let Some(ref asrc) = adjustment_src_name {
            xml.write_attribute("photon:adjustment", asrc);
        }
        if let Some(mask) = &layer.mask {
            if layer.meta.mask_enabled
                && layer.render_surface().and_then(|s| s.bounds_px()).is_some()
            {
                xml.write_attribute("photon:raw-src", &format!("data/raw_layer_{idx}.png"));
            }
            xml.write_attribute("photon:mask-default", &mask.default_value());
            xml.write_attribute(
                "photon:mask-enabled",
                if layer.meta.mask_enabled {
                    "true"
                } else {
                    "false"
                },
            );
            xml.write_attribute(
                "photon:mask-linked",
                if layer.meta.mask_linked {
                    "true"
                } else {
                    "false"
                },
            );
            if let Some((msrc, mx, my)) = mask_src_info {
                xml.write_attribute("photon:mask-src", &msrc);
                xml.write_attribute("photon:mask-x", &mx);
                xml.write_attribute("photon:mask-y", &my);
            } else {
                xml.write_attribute("photon:mask-x", &layer.meta.mask_offset_x);
                xml.write_attribute("photon:mask-y", &layer.meta.mask_offset_y);
            }
        }
        xml.end_element();
    }

    xml.end_element(); // </stack>

    // Persist Photon named Saved Selections as compact tight-bounds grayscale PNGs
    for saved in &doc.saved_selections {
        let Some([sx0, sy0, sx1, sy1]) = saved.mask.bounds_px() else {
            continue;
        };
        let sw = (sx1 - sx0) as u32;
        let sh = (sy1 - sy0) as u32;
        if sw == 0 || sh == 0 {
            continue;
        }
        let ssrc = format!("data/selection_{}.png", saved.id);
        let mut srgba = vec![0u8; (sw as usize) * (sh as usize) * 4];
        let mut rd = SelectionReader::new(&saved.mask);
        for y in 0..sh {
            let cy = sy0.saturating_add(y as i32);
            let row_off = (y as usize) * (sw as usize) * 4;
            for x in 0..sw {
                let v = rd.get(sx0.saturating_add(x as i32), cy);
                let off = row_off + (x as usize) * 4;
                srgba[off] = v;
                srgba[off + 1] = v;
                srgba[off + 2] = v;
                srgba[off + 3] = 255;
            }
        }
        let spng = encode_png_rgba8(sw, sh, &srgba)
            .map_err(|e| ("ora_encode_failed", format!("selection png encode: {e}")))?;
        png_entries.push((ssrc.clone(), spng));
        xml.start_element("photon:saved-selection");
        xml.write_attribute("id", &saved.id);
        xml.write_attribute("name", &saved.name);
        xml.write_attribute("src", &ssrc);
        xml.write_attribute("x", &sx0);
        xml.write_attribute("y", &sy0);
        xml.end_element();
    }

    xml.end_element(); // </image>
    let xml_str = xml.end_document();

    zip.start_file("stack.xml", deflated_opts)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.write_all(xml_str.as_bytes())
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;

    for (name, bytes) in png_entries {
        zip.start_file(&name, deflated_opts)
            .map_err(|e| ("ora_encode_failed", e.to_string()))?;
        zip.write_all(&bytes)
            .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    }

    // Streamed mergedimage.png (max 256 rows buffer at a time, safe for 16K sparse canvases)
    let merged_png = encode_png_rgba8_by_strips(
        doc.canvas_width,
        doc.canvas_height,
        PNG_STRIP_ROWS,
        |y0, rows, buf| {
            doc.composite_rect(0, y0 as i32, doc.canvas_width, rows, buf);
        },
    )
    .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.start_file("mergedimage.png", deflated_opts)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.write_all(&merged_png)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;

    // Thumbnails/thumbnail.png <= 256x256 sampled directly without allocating full canvas
    let (tw, th) = if doc.canvas_width <= 256 && doc.canvas_height <= 256 {
        (doc.canvas_width.max(1), doc.canvas_height.max(1))
    } else {
        let scale = (256.0 / f64::from(doc.canvas_width.max(1)))
            .min(256.0 / f64::from(doc.canvas_height.max(1)));
        (
            ((f64::from(doc.canvas_width) * scale).round() as u32).max(1),
            ((f64::from(doc.canvas_height) * scale).round() as u32).max(1),
        )
    };
    let mut thumb_rgba = vec![0u8; (tw as usize) * (th as usize) * 4];
    for ty in 0..th {
        let cy = (((f64::from(ty) + 0.5) / f64::from(th)) * f64::from(doc.canvas_height))
            .floor()
            .clamp(0.0, f64::from(doc.canvas_height.saturating_sub(1))) as i32;
        for tx in 0..tw {
            let cx = (((f64::from(tx) + 0.5) / f64::from(tw)) * f64::from(doc.canvas_width))
                .floor()
                .clamp(0.0, f64::from(doc.canvas_width.saturating_sub(1)))
                as i32;
            let off = ((ty * tw + tx) * 4) as usize;
            doc.composite_rect(cx, cy, 1, 1, &mut thumb_rgba[off..off + 4]);
        }
    }
    let thumb_png =
        encode_png_rgba8(tw, th, &thumb_rgba).map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.start_file("Thumbnails/thumbnail.png", deflated_opts)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    zip.write_all(&thumb_png)
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;

    let cursor = zip
        .finish()
        .map_err(|e| ("ora_encode_failed", e.to_string()))?;
    Ok(cursor.into_inner())
}

#[derive(Debug)]
struct ParsedOraLayer {
    name: String,
    src: String,
    raw_src: Option<String>,
    x: i32,
    y: i32,
    opacity: f32,
    visible: bool,
    blend_mode: BlendMode,
    clipped_to_below: bool,
    locked: bool,
    alpha_lock: bool,
    mask_default: Option<u8>,
    mask_enabled: bool,
    mask_linked: bool,
    mask_src: Option<String>,
    mask_x: i32,
    mask_y: i32,
    vector_src: Option<String>,
    text_src: Option<String>,
    adjustment_src: Option<String>,
    vector_offset_x: Option<i32>,
    vector_offset_y: Option<i32>,
}

fn photon_attr<'a>(node: roxmltree::Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.attribute((PHOTON_ORA_NS, local)).or_else(|| {
        let prefixed = format!("photon:{local}");
        node.attribute(prefixed.as_str())
    })
}

fn collect_stack_layers(
    stack_node: roxmltree::Node<'_, '_>,
    parent_x: i32,
    parent_y: i32,
    parent_opacity: f32,
    parent_visible: bool,
    out_top_to_bottom: &mut Vec<ParsedOraLayer>,
) {
    let sx = stack_node
        .attribute("x")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    let sy = stack_node
        .attribute("y")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    let s_op = stack_node
        .attribute("opacity")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let s_vis = stack_node.attribute("visibility") != Some("hidden");

    let cur_x = parent_x.saturating_add(sx);
    let cur_y = parent_y.saturating_add(sy);
    let cur_op = (parent_opacity * s_op).clamp(0.0, 1.0);
    let cur_vis = parent_visible && s_vis;

    for child in stack_node.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "stack" => {
                collect_stack_layers(child, cur_x, cur_y, cur_op, cur_vis, out_top_to_bottom)
            }
            "layer" => {
                let Some(src) = child.attribute("src").filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                let name = child
                    .attribute("name")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Layer")
                    .to_owned();
                let lx = child
                    .attribute("x")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                let ly = child
                    .attribute("y")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                let lop = child
                    .attribute("opacity")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                let lvis = child.attribute("visibility") != Some("hidden");
                let blend_mode = child
                    .attribute("composite-op")
                    .map(ora_to_blend_mode)
                    .unwrap_or(BlendMode::Normal);

                let clipped_to_below = photon_attr(child, "clipped") == Some("true");
                let locked = photon_attr(child, "locked") == Some("true");
                let alpha_lock = photon_attr(child, "alpha-lock") == Some("true");
                let raw_src = photon_attr(child, "raw-src")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let mask_default =
                    photon_attr(child, "mask-default").and_then(|v| v.parse::<u8>().ok());
                let mask_enabled = photon_attr(child, "mask-enabled")
                    .map(|v| v != "false")
                    .unwrap_or(true);
                let mask_linked = photon_attr(child, "mask-linked")
                    .map(|v| v != "false")
                    .unwrap_or(true);
                let mask_src = photon_attr(child, "mask-src")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let mask_x = photon_attr(child, "mask-x")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                let mask_y = photon_attr(child, "mask-y")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                let vector_src = photon_attr(child, "vector")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let text_src = photon_attr(child, "text")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let adjustment_src = photon_attr(child, "adjustment")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let vector_offset_x =
                    photon_attr(child, "layer-offset-x").and_then(|v| v.parse::<i32>().ok());
                let vector_offset_y =
                    photon_attr(child, "layer-offset-y").and_then(|v| v.parse::<i32>().ok());

                out_top_to_bottom.push(ParsedOraLayer {
                    name,
                    src: src.to_owned(),
                    raw_src,
                    x: cur_x.saturating_add(lx),
                    y: cur_y.saturating_add(ly),
                    opacity: (cur_op * lop).clamp(0.0, 1.0),
                    visible: cur_vis && lvis,
                    blend_mode,
                    clipped_to_below,
                    locked,
                    alpha_lock,
                    mask_default,
                    mask_enabled,
                    mask_linked,
                    mask_src,
                    mask_x,
                    mask_y,
                    vector_src,
                    text_src,
                    adjustment_src,
                    vector_offset_x,
                    vector_offset_y,
                });
            }
            _ => {}
        }
    }
}

fn read_zip_entry_bounded(
    archive: &mut ZipArchive<BufReader<File>>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, (&'static str, String)> {
    let entry = archive
        .by_name(name)
        .map_err(|e| ("decode_failed", format!("ORA missing entry '{name}': {e}")))?;
    if entry.size() > limit {
        return Err((
            "ram_budget_exceeded",
            format!(
                "ORA entry '{name}' ({} bytes) exceeds limit ({limit} bytes)",
                entry.size()
            ),
        ));
    }
    let mut out = Vec::with_capacity(entry.size().min(4 * 1024 * 1024) as usize);
    let mut limited = entry.take(limit + 1);
    limited.read_to_end(&mut out).map_err(|e| {
        (
            "decode_failed",
            format!("failed reading ORA entry '{name}': {e}"),
        )
    })?;
    if out.len() as u64 > limit {
        return Err((
            "ram_budget_exceeded",
            format!("ORA entry '{name}' uncompressed payload exceeds limit ({limit} bytes)"),
        ));
    }
    Ok(out)
}

/// Decoded OpenRaster document payload including optional pinned canvas background metadata.
pub struct DecodedOraDocument {
    pub width: u32,
    pub height: u32,
    pub background: Option<[u8; 3]>,
    pub background_visible: bool,
    pub layers: Vec<Layer>,
    pub saved_selections: Vec<SavedSelection>,
}

/// Read an OpenRaster (`.ora`) file into `(canvas_width, canvas_height, layers)` (bottom-to-top)
/// while enforcing `ram_budget_bytes` without silent downscaling.
pub fn read_ora_document(
    path: &Path,
    ram_budget_bytes: u64,
    alloc_layer_id: &mut dyn FnMut() -> LayerId,
) -> Result<(u32, u32, Vec<Layer>), (&'static str, String)> {
    let decoded = read_ora_document_full(path, ram_budget_bytes, alloc_layer_id)?;
    Ok((decoded.width, decoded.height, decoded.layers))
}

/// Same as [`read_ora_document`], also returning `photon:canvas-bg` and `photon:canvas-bg-visible`.
pub fn read_ora_document_full(
    path: &Path,
    ram_budget_bytes: u64,
    alloc_layer_id: &mut dyn FnMut() -> LayerId,
) -> Result<DecodedOraDocument, (&'static str, String)> {
    let file = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (
                "file_not_found",
                format!("file not found: {}", path.display()),
            )
        } else {
            (
                "io_error",
                format!("failed to open {}: {e}", path.display()),
            )
        }
    })?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|e| {
        (
            "decode_failed",
            format!("invalid ORA archive {}: {e}", path.display()),
        )
    })?;

    let xml_bytes = read_zip_entry_bounded(&mut archive, "stack.xml", MAX_ORA_XML_BYTES)?;
    let xml_str = std::str::from_utf8(&xml_bytes).map_err(|e| {
        (
            "decode_failed",
            format!("stack.xml is not valid UTF-8: {e}"),
        )
    })?;
    let xml_doc = roxmltree::Document::parse(xml_str)
        .map_err(|e| ("decode_failed", format!("invalid stack.xml: {e}")))?;

    let image_node = xml_doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "image")
        .ok_or_else(|| {
            (
                "decode_failed",
                "stack.xml missing <image> element".to_owned(),
            )
        })?;
    let canvas_w = image_node
        .attribute("w")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    let canvas_h = image_node
        .attribute("h")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    if !(1..=16_384).contains(&canvas_w) || !(1..=16_384).contains(&canvas_h) {
        return Err((
            "invalid_dimensions",
            format!("ORA dimensions {canvas_w}x{canvas_h} outside 1..=16384"),
        ));
    }

    let background = image_node
        .attribute((PHOTON_ORA_NS, "canvas-bg"))
        .or_else(|| image_node.attribute("photon:canvas-bg"))
        .and_then(parse_ora_hex_rgb);
    let background_visible = image_node
        .attribute((PHOTON_ORA_NS, "canvas-bg-visible"))
        .or_else(|| image_node.attribute("photon:canvas-bg-visible"))
        .map(|v| !v.eq_ignore_ascii_case("false") && v != "0")
        .unwrap_or(true);

    let mut top_to_bottom = Vec::new();
    for child in image_node.children().filter(|n| n.is_element()) {
        if child.tag_name().name() == "stack" {
            collect_stack_layers(child, 0, 0, 1.0, true, &mut top_to_bottom);
        }
    }

    let mut parsed_bottom_to_top: Vec<ParsedOraLayer> = top_to_bottom.into_iter().rev().collect();
    if parsed_bottom_to_top.is_empty() && archive.by_name("mergedimage.png").is_ok() {
        parsed_bottom_to_top.push(ParsedOraLayer {
            name: "Background".to_owned(),
            src: "mergedimage.png".to_owned(),
            raw_src: None,
            x: 0,
            y: 0,
            opacity: 1.0,
            visible: true,
            blend_mode: BlendMode::Normal,
            clipped_to_below: false,
            locked: false,
            alpha_lock: false,
            mask_default: None,
            mask_enabled: true,
            mask_linked: true,
            mask_src: None,
            mask_x: 0,
            mask_y: 0,
            vector_src: None,
            text_src: None,
            adjustment_src: None,
            vector_offset_x: None,
            vector_offset_y: None,
        });
    }
    if parsed_bottom_to_top.is_empty() {
        return Err((
            "decode_failed",
            "ORA archive contains neither stack layers nor mergedimage.png".to_owned(),
        ));
    }

    let mut layers = Vec::with_capacity(parsed_bottom_to_top.len());
    let mut accumulated_bytes = 0u64;

    for spec in parsed_bottom_to_top {
        let pixel_entry = spec.raw_src.as_deref().unwrap_or(&spec.src);
        let png_bytes = read_zip_entry_bounded(&mut archive, pixel_entry, MAX_ORA_ENTRY_BYTES)?;
        let (pw, ph) = probe_png_bytes_dimensions(&png_bytes).map_err(|e| {
            (
                "decode_failed",
                format!("invalid layer PNG '{pixel_entry}': {e}"),
            )
        })?;
        if pw > 16_384 || ph > 16_384 {
            return Err((
                "invalid_dimensions",
                format!("ORA layer '{pixel_entry}' {pw}x{ph} exceeds max editor dimension (16384)"),
            ));
        }
        let est_rgba_bytes = u64::from(pw)
            .saturating_mul(u64::from(ph))
            .saturating_mul(4);
        if accumulated_bytes.saturating_add(est_rgba_bytes) > ram_budget_bytes {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "ORA layer '{pixel_entry}' ({pw}x{ph}) exceeds remaining layer RAM budget ({} MiB)",
                    ram_budget_bytes / (1024 * 1024)
                ),
            ));
        }

        let (dw, dh, rgba) = decode_png_bytes(&png_bytes).map_err(|e| {
            (
                "decode_failed",
                format!("failed decoding '{pixel_entry}': {e}"),
            )
        })?;
        let surface = TiledSurface::from_rgba8(dw, dh, &rgba);
        let surf_bytes = (surface.tile_count() as u64) * (CPU_TILE_RGBA_BYTES as u64);
        accumulated_bytes = accumulated_bytes.saturating_add(surf_bytes);
        if accumulated_bytes > ram_budget_bytes {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "ORA layer tiles ({} MiB) exceed remaining layer RAM budget ({} MiB)",
                    accumulated_bytes.div_ceil(1024 * 1024),
                    ram_budget_bytes / (1024 * 1024)
                ),
            ));
        }

        let mut mask = if let Some(default_v) = spec.mask_default {
            Some(if default_v == 0 {
                TiledMask::hide_all()
            } else {
                TiledMask::reveal_all()
            })
        } else if spec.mask_src.is_some() {
            Some(TiledMask::reveal_all())
        } else {
            None
        };

        if let (Some(msrc), Some(m)) = (spec.mask_src.as_deref(), mask.as_mut()) {
            let m_bytes = read_zip_entry_bounded(&mut archive, msrc, MAX_ORA_ENTRY_BYTES)?;
            let (mw, mh) = probe_png_bytes_dimensions(&m_bytes)
                .map_err(|e| ("decode_failed", format!("invalid mask PNG '{msrc}': {e}")))?;
            if mw == 0 || mh == 0 || mw > 16_384 || mh > 16_384 {
                return Err((
                    "invalid_dimensions",
                    format!("ORA mask PNG dimensions {mw}x{mh} exceed 1..=16384"),
                ));
            }
            let est_mask_decode = u64::from(mw)
                .saturating_mul(u64::from(mh))
                .saturating_mul(4);
            if accumulated_bytes.saturating_add(est_mask_decode) > ram_budget_bytes {
                return Err((
                    "ram_budget_exceeded",
                    format!(
                        "ORA mask '{msrc}' ({mw}x{mh}) exceeds remaining layer RAM budget ({} MiB)",
                        ram_budget_bytes / (1024 * 1024)
                    ),
                ));
            }
            let (dmw, dmh, mrgba) = decode_png_bytes(&m_bytes).map_err(|e| {
                (
                    "decode_failed",
                    format!("failed decoding mask '{msrc}': {e}"),
                )
            })?;
            for y in 0..dmh {
                for x in 0..dmw {
                    let v = mrgba[((y * dmw + x) * 4) as usize];
                    if v != m.default_value() {
                        m.set_alpha(i64::from(x), i64::from(y), v);
                    }
                }
            }
            let mask_tile_bytes = (m.tile_count() as u64) * (CPU_TILE_MASK_BYTES as u64);
            accumulated_bytes = accumulated_bytes.saturating_add(mask_tile_bytes);
            if accumulated_bytes > ram_budget_bytes {
                return Err((
                    "ram_budget_exceeded",
                    format!(
                        "ORA mask tiles exceed remaining layer RAM budget ({} MiB)",
                        ram_budget_bytes / (1024 * 1024)
                    ),
                ));
            }
        }

        let (content, final_off_x, final_off_y, tile_count) = if let Some(ref vsrc) =
            spec.vector_src
            && let Ok(vbytes) = read_zip_entry_bounded(&mut archive, vsrc, MAX_ORA_XML_BYTES)
            && let Ok(vdata) = VectorLayerData::from_json_bytes(&vbytes)
        {
            let tc = vdata.cached_surface.tile_count();
            (
                LayerContent::Vector(vdata),
                spec.vector_offset_x.unwrap_or(0),
                spec.vector_offset_y.unwrap_or(0),
                tc,
            )
        } else if let Some(ref tsrc) = spec.text_src
            && let Ok(tbytes) = read_zip_entry_bounded(&mut archive, tsrc, MAX_ORA_XML_BYTES)
            && let Ok(tdata) = TextLayerData::from_json_bytes(&tbytes)
        {
            let tc = tdata.cached_surface.tile_count();
            (
                LayerContent::Text(tdata),
                spec.vector_offset_x.unwrap_or(0),
                spec.vector_offset_y.unwrap_or(0),
                tc,
            )
        } else if let Some(ref asrc) = spec.adjustment_src
            && let Ok(abytes) = read_zip_entry_bounded(&mut archive, asrc, MAX_ORA_XML_BYTES)
            && let Ok(aspec) = serde_json::from_slice::<AdjustmentSpec>(&abytes)
        {
            (LayerContent::Adjustment(aspec), 0, 0, 0)
        } else {
            let tc = surface.tile_count();
            (LayerContent::Raster(surface), spec.x, spec.y, tc)
        };

        let thumb_revision = if tile_count > 0 || mask.as_ref().is_some_and(|m| m.tile_count() > 0)
        {
            2
        } else {
            1
        };

        let mask_thumb_revision = if mask.is_some() { 2 } else { 1 };
        layers.push(Layer {
            meta: LayerMetadata {
                id: alloc_layer_id(),
                name: spec.name,
                visible: spec.visible,
                locked: spec.locked,
                alpha_lock: spec.alpha_lock,
                opacity: spec.opacity,
                blend_mode: spec.blend_mode,
                offset_x: final_off_x,
                offset_y: final_off_y,
                clipped_to_below: spec.clipped_to_below,
                mask_enabled: spec.mask_enabled,
                mask_linked: spec.mask_linked,
                mask_offset_x: spec.mask_x,
                mask_offset_y: spec.mask_y,
                properties: None,
                parent_id: None,
                group_expanded: true,
            },
            content,
            mask,
            thumb_revision,
            mask_thumb_revision,
        });
    }

    let mut saved_selections: Vec<SavedSelection> = Vec::new();
    for child in image_node.children().filter(|n| n.is_element()) {
        if child.tag_name().name() != "saved-selection" {
            continue;
        }
        let Some(src) = child.attribute("src") else {
            continue;
        };
        let sid = child
            .attribute("id")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or((saved_selections.len() + 1) as u64);
        let name = child
            .attribute("name")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Selection {sid}"));
        let sx = child
            .attribute("x")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(0);
        let sy = child
            .attribute("y")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(0);
        if let Ok(s_bytes) = read_zip_entry_bounded(&mut archive, src, MAX_ORA_ENTRY_BYTES)
            && let Ok((sw, sh, srgba)) = decode_png_bytes(&s_bytes)
        {
            let mut tm = TiledMask::hide_all();
            for y in 0..sh {
                for x in 0..sw {
                    let v = srgba[((y * sw + x) * 4) as usize];
                    if v != 0 {
                        tm.set_alpha(
                            i64::from(sx) + i64::from(x),
                            i64::from(sy) + i64::from(y),
                            v,
                        );
                    }
                }
            }
            if let Some(mask) = SelectionMask::from_tiled_mask(tm, canvas_w, canvas_h) {
                saved_selections.push(SavedSelection {
                    id: sid,
                    name,
                    mask,
                });
            }
        }
    }

    Ok(DecodedOraDocument {
        width: canvas_w,
        height: canvas_h,
        background,
        background_visible,
        layers,
        saved_selections,
    })
}

fn parse_ora_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let h = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Decode a multi-layer `.psd` file via `comp_image::decode_psd_stack`, enforcing `ram_budget_bytes`.
pub fn load_psd_layers(
    path: &Path,
    ram_budget_bytes: u64,
    alloc_layer_id: &mut dyn FnMut() -> LayerId,
) -> Result<(u32, u32, Vec<Layer>), (&'static str, String)> {
    let max_pixels_for_budget = (ram_budget_bytes / 4).min(16_384 * 16_384);
    if max_pixels_for_budget == 0 {
        return Err((
            "ram_budget_exceeded",
            format!(
                "layer RAM budget ({} MiB) exhausted before decoding PSD",
                ram_budget_bytes / (1024 * 1024)
            ),
        ));
    }
    let limits = DecodeLimits {
        max_file_bytes: 512 * 1024 * 1024,
        max_dimension: 16_384,
        max_pixels: max_pixels_for_budget,
    };
    let stack = decode_psd_stack(path, &limits).map_err(|e| match e {
        ImageCodecError::NotFound(m) => ("file_not_found", m),
        ImageCodecError::DimensionsExceeded {
            width,
            height,
            max_dimension,
            ..
        } if width <= max_dimension && height <= max_dimension => (
            "ram_budget_exceeded",
            format!(
                "PSD {width}x{height} requires {} MiB which exceeds remaining layer RAM budget ({} MiB)",
                (u64::from(width) * u64::from(height) * 4).div_ceil(1024 * 1024),
                ram_budget_bytes / (1024 * 1024)
            ),
        ),
        ImageCodecError::DimensionsExceeded {
            width,
            height,
            max_dimension,
            ..
        } => (
            "invalid_dimensions",
            format!("PSD {width}x{height} exceeds max editor dimension ({max_dimension} px)"),
        ),
        ImageCodecError::UnsupportedFormat(f) => {
            ("unsupported_format", format!("unsupported image format: {f}"))
        }
        other => ("decode_failed", other.to_string()),
    })?;

    let mut layers = Vec::with_capacity(stack.layers.len());
    let mut accumulated_bytes = 0u64;
    for psd_layer in stack.layers {
        let surface = TiledSurface::from_rgba8(psd_layer.width, psd_layer.height, &psd_layer.rgba);
        let tile_bytes = (surface.tile_count() as u64) * (CPU_TILE_RGBA_BYTES as u64);
        accumulated_bytes = accumulated_bytes.saturating_add(tile_bytes);
        if accumulated_bytes > ram_budget_bytes {
            return Err((
                "ram_budget_exceeded",
                format!(
                    "PSD layer tiles ({} MiB) exceed remaining layer RAM budget ({} MiB)",
                    accumulated_bytes.div_ceil(1024 * 1024),
                    ram_budget_bytes / (1024 * 1024)
                ),
            ));
        }
        let mut layer = Layer::new_raster_with_surface(alloc_layer_id(), psd_layer.name, surface);
        layer.meta.visible = psd_layer.visible;
        layer.meta.opacity = psd_layer.opacity.clamp(0.0, 1.0);
        layer.meta.blend_mode = parse_blend_mode_name(&psd_layer.blend_mode);
        layer.meta.clipped_to_below = psd_layer.clipped_to_below;
        layers.push(layer);
    }

    Ok((stack.width, stack.height, layers))
}

/// Save `doc` non-destructively (to `.ora`, or to a single-layer unmasked/unclipped flat image)
/// via `fw_storage::backup_existing_file` + `fw_storage::write_bytes_atomically`.
pub fn save_document(
    doc: &mut EditorDocument,
    raw_path: Option<&str>,
    backup_on_save: bool,
    ram_budget_bytes: u64,
) -> Result<PathBuf, (&'static str, String)> {
    let dest = match raw_path {
        Some(p) => normalize_fs_path(p)?,
        None => doc.save_path.clone().ok_or_else(|| {
            (
                "no_save_path",
                "document has no writable project path; specify a '.ora' path with Save As"
                    .to_owned(),
            )
        })?,
    };
    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let bytes = if is_openraster_extension(&ext) {
        encode_ora_bytes(doc)?
    } else {
        if let Some(detail) = flatten_warning_details(doc, &ext) {
            return Err(("flatten_confirmation_required", detail));
        }
        encode_flat_document(doc, &ext, 92, ram_budget_bytes)?
    };

    if backup_on_save {
        let _ = backup_existing_file(&dest);
    }
    write_bytes_atomically(&bytes, &dest)
        .map_err(|e| ("io_error", format!("failed saving {}: {e}", dest.display())))?;

    doc.save_path = Some(dest.clone());
    doc.title = dest
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_owned();
    doc.saved_revision = Some(doc.doc_revision);
    Ok(dest)
}

/// Export a delivery copy of `doc` without mutating `source_path`, `save_path`, `saved_revision`,
/// or `is_dirty()`. Refuses overwriting source/project files and refuses silent flatten unless
/// `confirm_flatten == true`.
pub fn export_document(
    doc: &EditorDocument,
    raw_path: &str,
    confirm_flatten: bool,
    quality: Option<u8>,
    backup_on_save: bool,
    ram_budget_bytes: u64,
) -> Result<PathBuf, (&'static str, String)> {
    let dest = normalize_fs_path(raw_path)?;
    if doc
        .source_path
        .as_deref()
        .is_some_and(|s| paths_equal(s, &dest))
        || doc
            .save_path
            .as_deref()
            .is_some_and(|s| paths_equal(s, &dest))
    {
        return Err((
            "cannot_overwrite_source",
            format!(
                "export destination '{}' matches the open source/project file; choose a different path",
                dest.display()
            ),
        ));
    }

    let ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let bytes = if is_openraster_extension(&ext) {
        encode_ora_bytes(doc)?
    } else {
        if !confirm_flatten && let Some(detail) = flatten_warning_details(doc, &ext) {
            return Err(("flatten_confirmation_required", detail));
        }
        encode_flat_document(doc, &ext, quality.unwrap_or(92), ram_budget_bytes)?
    };

    if backup_on_save {
        let _ = backup_existing_file(&dest);
    }
    write_bytes_atomically(&bytes, &dest).map_err(|e| {
        (
            "io_error",
            format!("failed exporting {}: {e}", dest.display()),
        )
    })?;
    Ok(dest)
}

fn encode_flat_document(
    doc: &EditorDocument,
    ext: &str,
    jpeg_quality: u8,
    ram_budget_bytes: u64,
) -> Result<Vec<u8>, (&'static str, String)> {
    let w = doc.canvas_width;
    let h = doc.canvas_height;
    let rgba_bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
    if rgba_bytes > ram_budget_bytes {
        return Err((
            "ram_budget_exceeded",
            format!(
                "flat export composite for {w}x{h} requires {} MiB which exceeds layer RAM budget ({} MiB)",
                rgba_bytes.div_ceil(1024 * 1024),
                ram_budget_bytes / (1024 * 1024)
            ),
        ));
    }
    let mut rgba = vec![0u8; rgba_bytes as usize];
    doc.composite_rect(0, 0, w, h, &mut rgba);
    encode_image_rgba8(&rgba, w, h, ext, jpeg_quality).map_err(|e| match e {
        ImageCodecError::UnsupportedFormat(f) => (
            "unsupported_format",
            format!("unsupported export format: {f}"),
        ),
        other => ("encode_failed", other.to_string()),
    })
}
