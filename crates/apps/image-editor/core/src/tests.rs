//! Unit & golden tests for Milestone 9C:
//! - Sparse CoW `TiledSurface` & `TiledMask` invariants
//! - All 7 W3C Straight RGBA8 blend modes + opacity + mask + clipping mask
//! - Dependency invalidation (0 dirty tiles for metadata-only ops)
//! - Deterministic Undo/Redo/JumpHistory, gesture coalescing, and RAM/step budget eviction
//! - Real `OpenFile` / `ImportLayer` PNG decoding & lazy `48×48` thumbnails

use std::collections::HashSet;

use comp_image::encode_png_rgba8;
use editor_protocol::{
    BlendMode, EditorCommand, EditorConfig, EditorTool, LayerEditTarget, LayerId, LayerMaskMode,
};
use fw_protocol::{ClientKind, Envelope};

use crate::{
    CPU_TILE_RGBA_BYTES, CpuCompositeCache, DocumentHistory, EditorCore, GPU_TILE_CONTENT_PX,
    GPU_TILE_GUARD_PX, GPU_TILE_SIZE_PX, HistoryOp, HistoryRecord, Layer, TileCoord, TileEntry,
    TiledMask, TiledSurface, append_live_brush_points, begin_live_brush_stroke, build_level_dims,
    build_padded_gpu_tile_rgba, cancel_live_brush_stroke, commit_live_brush_stroke,
    composite_overview_rgba, composite_overview_subrect_rgba, composite_pixel_straight,
    composite_rect_layers, compute_overview_size, fetch_layer_mask_preview,
    fetch_layer_mask_thumbnail, fetch_layer_thumbnail, render_document_preview_rgba,
    sample_document_color,
};

fn env(id: &str, cmd: EditorCommand) -> Envelope<EditorCommand> {
    Envelope::new(id, ClientKind::Cli, cmd)
}

#[test]
fn sparse_empty_layer_allocates_zero_tiles_on_16k_canvas() {
    let mut core = EditorCore::new(EditorConfig::default());
    let r = core.dispatch_inner(env(
        "1",
        EditorCommand::NewDocument {
            title: Some("Huge Sparse".to_owned()),
            width: 16_384,
            height: 16_384,
        },
    ));
    assert!(r.ok);
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.width, 16_384);
    assert_eq!(doc.height, 16_384);
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].pixel_tile_count, 0);

    let metrics = core.doc_store().read().unwrap().compute_ram_metrics();
    assert_eq!(metrics.allocated_layer_tiles, 0);
    assert_eq!(metrics.unique_layer_tiles, 0);
    assert_eq!(metrics.layer_tile_bytes, 0);

    // PaintBucket and Gradient are now implemented tools
    let ok_grad = core.dispatch_inner(env(
        "2",
        EditorCommand::SetActiveTool {
            tool: EditorTool::Gradient,
        },
    ));
    assert!(ok_grad.ok);
    assert_eq!(core.state().active_tool, EditorTool::Gradient);
    let ok_bucket = core.dispatch_inner(env(
        "3",
        EditorCommand::SetActiveTool {
            tool: EditorTool::PaintBucket,
        },
    ));
    assert!(ok_bucket.ok);
    assert_eq!(core.state().active_tool, EditorTool::PaintBucket);
}

#[test]
fn cow_duplicate_shares_tiles_and_detaches_only_mutated_tile() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("CoW".to_owned()),
                width: 1024,
                height: 1024,
            },
        ))
        .ok
    );

    let doc_id = core.state().active_doc_id.unwrap();
    let layer1_id = core.state().active_document().unwrap().layers[0].id;

    // Populate 4 tiles (512x512 solid red)
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 512, 512, [220, 40, 40, 255]);
    }

    // Duplicate layer via command -> CoW must share all 4 tiles (0 extra unique tile bytes!)
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::DuplicateLayer {
                layer_id: layer1_id,
            },
        ))
        .ok
    );

    let m_after_dup = core.doc_store().read().unwrap().compute_ram_metrics();
    assert_eq!(m_after_dup.allocated_layer_tiles, 8);
    assert_eq!(m_after_dup.unique_layer_tiles, 4);
    assert_eq!(m_after_dup.layer_tile_bytes, 4 * CPU_TILE_RGBA_BYTES as u64);

    // Mutate 1 pixel in tile (0, 0) of the duplicated layer -> detaches ONLY that 1 tile
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[1]
            .raster_surface_mut()
            .unwrap()
            .set_pixel(10, 10, [10, 200, 30, 255]);
        assert_eq!(
            doc.layers[0].raster_surface().unwrap().get_pixel(10, 10),
            [220, 40, 40, 255]
        );
        assert_eq!(
            doc.layers[1].raster_surface().unwrap().get_pixel(10, 10),
            [10, 200, 30, 255]
        );
    }

    let m_after_mut = core.doc_store().read().unwrap().compute_ram_metrics();
    assert_eq!(m_after_mut.allocated_layer_tiles, 8);
    assert_eq!(m_after_mut.unique_layer_tiles, 5);
}

#[test]
fn negative_offsets_and_sparse_trimming_never_panic() {
    let mut surf = TiledSurface::new();
    assert_eq!(surf.tile_count(), 0);
    surf.set_pixel(-1, -1, [100, 150, 200, 255]);
    surf.set_pixel(-257, -513, [50, 60, 70, 128]);
    assert_eq!(surf.tile_count(), 2);
    assert_eq!(surf.get_pixel(-1, -1), [100, 150, 200, 255]);
    assert_eq!(surf.get_pixel(-257, -513), [50, 60, 70, 128]);

    // Clearing pixels back to alpha 0 automatically trims tiles to 0
    surf.set_pixel(-1, -1, [0, 0, 0, 0]);
    surf.set_pixel(-257, -513, [0, 0, 0, 0]);
    assert_eq!(surf.tile_count(), 0);
    assert!(surf.bounds_px().is_none());

    // Sparse TiledMask zero-alloc & trimming
    let mut mask = TiledMask::reveal_all();
    assert_eq!(mask.tile_count(), 0);
    assert_eq!(mask.get_alpha(-42, 99), 255);
    mask.set_alpha(-42, 99, 128);
    assert_eq!(mask.tile_count(), 1);
    assert_eq!(mask.get_alpha(-42, 99), 128);
    mask.set_alpha(-42, 99, 255);
    assert_eq!(mask.tile_count(), 0);
}

#[test]
fn blend_modes_opacity_mask_and_clipping_golden() {
    let dst = [200, 100, 50, 255];
    let src = [100, 200, 150, 255];

    // Normal opaque
    assert_eq!(
        composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Normal),
        src
    );
    // Multiply: round(200/255 * 100/255 * 255) = 78, round(100*200/255)=78, round(50*150/255)=29
    let mul = composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Multiply);
    assert_eq!(mul, [78, 78, 29, 255]);
    // Screen: 255 - (55*155)/255 = 222, 255 - (155*55)/255 = 222, 255 - (205*105)/255 = 171
    let scr = composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Screen);
    assert_eq!(scr, [222, 222, 171, 255]);
    // Darken & Lighten
    assert_eq!(
        composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Darken),
        [100, 100, 50, 255]
    );
    assert_eq!(
        composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Lighten),
        [200, 200, 150, 255]
    );
    // Difference
    assert_eq!(
        composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Difference),
        [100, 100, 100, 255]
    );
    // Overlay: dst_r=200/255>0.5, dst_g=100/255<0.5, dst_b=50/255<0.5
    let ov = composite_pixel_straight(dst, src, 1.0, 255, 255, BlendMode::Overlay);
    assert_eq!(ov[3], 255);
    assert!((i32::from(ov[0]) - 188).abs() <= 2);
    assert!((i32::from(ov[1]) - 157).abs() <= 2);
    assert!((i32::from(ov[2]) - 59).abs() <= 2);

    // Layer stack test with TiledMask + Clipping Mask
    let mut base = Layer::new_empty_raster(LayerId(1), "Base".to_owned());
    base.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 4, 4, [255, 0, 0, 255]); // Red in [0..4, 0..4]

    let mut top = Layer::new_empty_raster(LayerId(2), "Clipped".to_owned());
    top.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 8, 8, [0, 0, 255, 255]); // Blue in [0..8, 0..8]
    top.meta.clipped_to_below = true;
    let mut mask = TiledMask::reveal_all();
    mask.fill_rect(0, 0, 2, 4, 0); // Hide left half [0..2, 0..4]
    top.mask = Some(mask);
    top.meta.mask_enabled = true;

    let mut out = vec![0u8; 8 * 8 * 4];
    composite_rect_layers(&[base, top], None, 0, 0, 8, 8, &mut out);

    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 8 + x) * 4;
        [out[i], out[i + 1], out[i + 2], out[i + 3]]
    };
    // (1, 1): inside base, masked out on top -> stays red
    assert_eq!(px(1, 1), [255, 0, 0, 255]);
    // (3, 1): inside base, revealed on top -> blue over red = blue
    assert_eq!(px(3, 1), [0, 0, 255, 255]);
    // (6, 6): outside base -> clipped top contributes 0 alpha -> transparent
    assert_eq!(px(6, 6), [0, 0, 0, 0]);
}

#[test]
fn metadata_only_ops_invalidate_zero_dirty_tiles() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("DirtyCheck".to_owned()),
                width: 512,
                height: 512,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let lid = core.state().active_document().unwrap().layers[0].id;
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 128, 128, [255, 255, 255, 255]);
        doc.dirty_tiles.clear();
    }

    // Metadata-only commands must produce 0 dirty tiles
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::RenameLayer {
                layer_id: lid,
                name: "Renamed".to_owned(),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerLocked {
                layer_id: lid,
                locked: true,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SetLayerAlphaLock {
                layer_id: lid,
                alpha_lock: true,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("5", EditorCommand::AddEmptyLayer { name: None },))
            .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        assert_eq!(store.get(doc_id).unwrap().dirty_tiles.len(), 0);
    }

    // Visual op (opacity on populated layer) marks dirty tile (0, 0)
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SetLayerOpacity {
                layer_id: lid,
                opacity: 0.5,
                gesture_id: None,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        assert!(!store.get(doc_id).unwrap().dirty_tiles.is_empty());
    }
}

#[test]
fn undo_redo_jump_history_and_gesture_coalescing() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("UndoTest".to_owned()),
                width: 512,
                height: 512,
            },
        ))
        .ok
    );
    let lid = core.state().active_document().unwrap().layers[0].id;

    // 15 continuous drag updates sharing one gesture_id -> MUST coalesce into 1 history entry
    for i in 1..=15 {
        assert!(
            core.dispatch_inner(env(
                &format!("m{i}"),
                EditorCommand::MoveLayer {
                    layer_id: lid,
                    offset_x: i * 4,
                    offset_y: i * 2,
                    gesture_id: Some("drag-1".to_owned()),
                },
            ))
            .ok
        );
    }
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers[0].offset_x, 60);
    assert_eq!(doc.layers[0].offset_y, 30);
    // History has 2 entries: [0] New Document, [1] Coalesced Move
    assert_eq!(doc.history.len(), 2);
    assert_eq!(doc.history_cursor, 1);

    // Single Undo restores (0, 0)!
    assert!(core.dispatch_inner(env("u1", EditorCommand::Undo)).ok);
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers[0].offset_x, 0);
    assert_eq!(doc.layers[0].offset_y, 0);
    assert!(!doc.can_undo);
    assert!(doc.can_redo);

    // Redo restores (60, 30)
    assert!(core.dispatch_inner(env("r1", EditorCommand::Redo)).ok);
    assert_eq!(
        core.state().active_document().unwrap().layers[0].offset_x,
        60
    );

    // Add layer + Rename + JumpHistory back to 0
    assert!(
        core.dispatch_inner(env(
            "a1",
            EditorCommand::AddEmptyLayer {
                name: Some("Top".to_owned()),
            },
        ))
        .ok
    );
    assert_eq!(core.state().active_document().unwrap().layers.len(), 2);
    assert!(
        core.dispatch_inner(env("j0", EditorCommand::JumpHistory { index: 0 }))
            .ok
    );
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].offset_x, 0);
}

#[test]
fn history_step_and_ram_budget_eviction() {
    // Step budget = 3
    let mut hist = DocumentHistory::new("Init", 3, 64 * 1024 * 1024);
    let empty = HashSet::new();
    for i in 0..7 {
        hist.push(
            HistoryRecord::new(
                format!("Rename {i}"),
                HistoryOp::RenameLayer {
                    layer_id: LayerId(1),
                    old_name: format!("L{i}"),
                    new_name: format!("L{}", i + 1),
                },
                None,
            ),
            &empty,
            &empty,
        );
    }
    // Base entry (0) + 3 retained records = 4 summaries
    assert_eq!(hist.entry_count(), 4);

    // RAM budget = 1 MiB (4 tiles of 256 KiB); pushing 6 distinct 512 KiB deltas evicts oldest
    let mut ram_hist = DocumentHistory::new("Init", 64, 1024 * 1024);
    for i in 0..6u64 {
        let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
        buf[3] = 255;
        let t_before = TileEntry::from_bytes(buf.clone(), i * 2 + 1);
        let t_after = TileEntry::from_bytes(buf, i * 2 + 2);
        ram_hist.push(
            HistoryRecord::new(
                format!("Paint {i}"),
                HistoryOp::TilePixelDelta {
                    layer_id: LayerId(1),
                    tiles: vec![(TileCoord::new(0, 0), Some(t_before), Some(t_after))],
                },
                None,
            ),
            &empty,
            &empty,
        );
    }
    assert!(ram_hist.unique_history_bytes(&empty, &empty) <= 1024 * 1024);
    assert!(ram_hist.entry_count() <= 3); // base + at most 2 records of 512 KiB each
}

#[test]
fn open_file_and_import_layer_real_png_and_thumbnails() {
    let dir = std::env::temp_dir().join(format!("photon-editor-9c-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let png_path = dir.join("sample.png");

    let mut rgba = vec![0u8; 64 * 64 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[40, 140, 240, 255]);
    }
    let png_bytes = encode_png_rgba8(64, 64, &rgba).expect("encode test png");
    std::fs::write(&png_path, png_bytes).expect("write test png");

    let mut core = EditorCore::new(EditorConfig::default());
    let path_str = png_path.to_string_lossy().into_owned();
    let r_open = core.dispatch_inner(env(
        "open-1",
        EditorCommand::OpenFile {
            path: path_str.clone(),
        },
    ));
    assert!(r_open.ok, "open failed: {:?}", r_open.error);
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.width, 64);
    assert_eq!(doc.height, 64);
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].pixel_tile_count, 1);

    // Lazy 48x48 thumbnail generation
    let thumb = fetch_layer_thumbnail(core.doc_store(), doc.id, doc.layers[0].id)
        .expect("thumbnail generated");
    assert_eq!(thumb.size, 48);
    assert_eq!(thumb.rgba8.len(), 48 * 48 * 4);
    // Center pixel of thumbnail should be blue [40, 140, 240, 255]
    let center_off = (24 * 48 + 24) * 4;
    assert_eq!(
        &thumb.rgba8[center_off..center_off + 4],
        &[40, 140, 240, 255]
    );

    // Import second layer from PNG and verify Undo removes it cleanly
    let r_imp = core.dispatch_inner(env("imp-1", EditorCommand::ImportLayer { path: path_str }));
    assert!(r_imp.ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 2);

    assert!(core.dispatch_inner(env("undo-imp", EditorCommand::Undo)).ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cpu_composite_cache_selective_invalidation_keeps_untouched_tiles() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new-1",
            EditorCommand::NewDocument {
                title: Some("CompTest".to_owned()),
                width: 1024,
                height: 1024,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;

    // Paint a small pixel in tile (0, 0)
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 10, 40, 40, [220, 40, 40, 255]);
        doc.dirty_tiles.mark_canvas_rect_dirty(
            [10, 10, 50, 50],
            doc.canvas_width,
            doc.canvas_height,
        );
    }

    let mut cache = CpuCompositeCache::new(16 * 1024 * 1024);
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let _ = cache.get_or_composite_tile(doc, TileCoord::new(0, 0));
        let _ = cache.get_or_composite_tile(doc, TileCoord::new(1, 0));
        let _ = cache.get_or_composite_tile(doc, TileCoord::new(0, 1));
        let _ = cache.get_or_composite_tile(doc, TileCoord::new(1, 1));
    }
    assert_eq!(cache.stats().tiles_computed, 4);

    // Metadata-only op (RenameLayer) produces 0 dirty tiles -> 0 recomposites!
    {
        let mut store = core.doc_store().write().unwrap();
        store.get_mut(doc_id).unwrap().dirty_tiles.clear();
    }
    assert!(
        core.dispatch_inner(env(
            "ren-1",
            EditorCommand::RenameLayer {
                layer_id,
                name: "Renamed".to_owned(),
            },
        ))
        .ok
    );
    let dirty_after_rename = {
        let mut store = core.doc_store().write().unwrap();
        store.get_mut(doc_id).unwrap().dirty_tiles.drain_all()
    };
    assert!(dirty_after_rename.is_empty());

    // Re-querying all 4 tiles hits cache with 0 additional recomposites
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        for &(tx, ty) in &[(0, 0), (1, 0), (0, 1), (1, 1)] {
            let _ = cache.get_or_composite_tile(doc, TileCoord::new(tx, ty));
        }
    }
    assert_eq!(cache.stats().tiles_computed, 4);
    assert_eq!(cache.stats().hits, 4);

    // Invalidate ONLY tile (0, 0): untouched tiles (1,0), (0,1), (1,1) remain cached
    let removed = cache.invalidate_tiles(doc_id, &[TileCoord::new(0, 0)]);
    assert_eq!(removed, 1);
    assert!(!cache.contains(doc_id, TileCoord::new(0, 0)));
    assert!(cache.contains(doc_id, TileCoord::new(1, 0)));
    assert!(cache.contains(doc_id, TileCoord::new(1, 1)));
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        for &(tx, ty) in &[(0, 0), (1, 0), (0, 1), (1, 1)] {
            let _ = cache.get_or_composite_tile(doc, TileCoord::new(tx, ty));
        }
    }
    assert_eq!(cache.stats().tiles_computed, 5); // only 1 tile recomposited!
}

#[test]
fn cpu_composite_cache_enforces_lru_byte_budget() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new-lru",
            EditorCommand::NewDocument {
                title: None,
                width: 4096,
                height: 4096,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    // 4 MiB budget = 16 tiles of 256 KiB each
    let budget = 4 * 1024 * 1024;
    let mut cache = CpuCompositeCache::new(budget);
    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    for tx in 0..10 {
        for ty in 0..3 {
            let _ = cache.get_or_composite_tile(doc, TileCoord::new(tx, ty));
        }
    }
    assert!(cache.cached_bytes() <= budget);
    assert!(cache.cached_tile_count() <= 16);
}

#[test]
fn padded_gpu_tile_guard_border_and_overview_subrect_match_reference() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new-pad",
            EditorCommand::NewDocument {
                title: None,
                width: 1200,
                height: 900,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        let surf = doc.layers[0].raster_surface_mut().unwrap();
        // Paint across the 510px GPU tile boundary so tile (0,0) and (1,0) share a seam
        surf.fill_rect(500, 100, 40, 40, [30, 200, 120, 200]);
    }

    let mut cache = CpuCompositeCache::new(32 * 1024 * 1024);
    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    let level_dims = build_level_dims(doc.canvas_width, doc.canvas_height);
    assert!(level_dims.len() >= 2);

    let t0 = build_padded_gpu_tile_rgba(doc, &mut cache, &level_dims, 0, 0, 0).unwrap();
    let t1 = build_padded_gpu_tile_rgba(doc, &mut cache, &level_dims, 0, 1, 0).unwrap();
    assert_eq!(t0.content_width, GPU_TILE_CONTENT_PX);
    assert_eq!(
        t0.rgba8.len(),
        (GPU_TILE_SIZE_PX * GPU_TILE_SIZE_PX * 4) as usize
    );

    // Right guard pixel of tile (0,0) at row y=105 (canvas x=510, y=105) must equal
    // the first content pixel of tile (1,0) at row y=105 (canvas x=510, y=105) -> 0 seam!
    let py = 105 + GPU_TILE_GUARD_PX as usize;
    let right_guard_px = (GPU_TILE_GUARD_PX + GPU_TILE_CONTENT_PX) as usize;
    let left_content_px = GPU_TILE_GUARD_PX as usize;
    let idx0 = (py * GPU_TILE_SIZE_PX as usize + right_guard_px) * 4;
    let idx1 = (py * GPU_TILE_SIZE_PX as usize + left_content_px) * 4;
    assert_eq!(&t0.rgba8[idx0..idx0 + 4], &t1.rgba8[idx1..idx1 + 4]);
    assert_eq!(&t0.rgba8[idx0..idx0 + 4], &[30, 200, 120, 200]);

    // Overview subrect update matches full overview pixel-for-pixel inside the dirty region
    let ov_size = compute_overview_size(doc.canvas_width, doc.canvas_height);
    let full_ov = composite_overview_rgba(doc, &mut cache, ov_size);
    let sub =
        composite_overview_subrect_rgba(doc, &mut cache, ov_size, [480, 80, 560, 160]).unwrap();
    for sy in 0..sub.size[1] as usize {
        for sx in 0..sub.size[0] as usize {
            let full_x = sub.pos[0] + sx;
            let full_y = sub.pos[1] + sy;
            let f_idx = (full_y * ov_size[0] as usize + full_x) * 4;
            let s_idx = (sy * sub.size[0] as usize + sx) * 4;
            assert_eq!(
                &sub.rgba8[s_idx..s_idx + 4],
                &full_ov[f_idx..f_idx + 4],
                "overview subrect mismatch at ({full_x}, {full_y})"
            );
        }
    }
}

#[test]
fn document_switching_and_eviction_isolates_composite_cache() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "doc-a",
            EditorCommand::NewDocument {
                title: Some("A".to_owned()),
                width: 512,
                height: 512,
            },
        ))
        .ok
    );
    let doc_a = core.state().active_doc_id.unwrap();
    assert!(
        core.dispatch_inner(env(
            "doc-b",
            EditorCommand::NewDocument {
                title: Some("B".to_owned()),
                width: 512,
                height: 512,
            },
        ))
        .ok
    );
    let doc_b = core.state().active_doc_id.unwrap();
    assert_ne!(doc_a, doc_b);

    let mut cache = CpuCompositeCache::new(16 * 1024 * 1024);
    {
        let store = core.doc_store().read().unwrap();
        let _ = cache.get_or_composite_tile(store.get(doc_a).unwrap(), TileCoord::new(0, 0));
        let _ = cache.get_or_composite_tile(store.get(doc_b).unwrap(), TileCoord::new(0, 0));
    }
    assert!(cache.contains(doc_a, TileCoord::new(0, 0)));
    assert!(cache.contains(doc_b, TileCoord::new(0, 0)));

    let evicted = cache.evict_document(doc_a);
    assert_eq!(evicted, 1);
    assert!(!cache.contains(doc_a, TileCoord::new(0, 0)));
    assert!(cache.contains(doc_b, TileCoord::new(0, 0)));
}

fn make_temp_test_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("photon-editor-core-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_synthetic_multilayer_psd(w: u32, h: u32) -> Vec<u8> {
    fn push_be16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_be32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_ibe32(out: &mut Vec<u8>, v: i32) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    struct Spec<'a> {
        blend: &'a [u8; 4],
        opacity: u8,
        clipping: u8,
        flags: u8,
        name: &'a str,
        rgba: [u8; 4],
    }
    // Stored top-to-bottom in PSD file so `psd` crate yields bottom-to-top [Base, Accent]
    let specs = [
        Spec {
            blend: b"mul ",
            opacity: 128,
            clipping: 1,
            flags: 0x02,
            name: "Accent",
            rgba: [40, 120, 220, 255],
        },
        Spec {
            blend: b"norm",
            opacity: 255,
            clipping: 0,
            flags: 0x02,
            name: "Base",
            rgba: [220, 60, 40, 255],
        },
    ];

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    push_be16(&mut out, 1);
    out.extend_from_slice(&[0u8; 6]);
    push_be16(&mut out, 4);
    push_be32(&mut out, h);
    push_be32(&mut out, w);
    push_be16(&mut out, 8);
    push_be16(&mut out, 3);
    push_be32(&mut out, 0);
    push_be32(&mut out, 0);

    let mut layer_info = Vec::new();
    layer_info.extend_from_slice(&(specs.len() as i16).to_be_bytes());
    let mut channel_blobs = Vec::new();
    let plane_len = (w * h) as usize;
    let ch_len = (2 + plane_len) as u32;
    for l in &specs {
        push_ibe32(&mut layer_info, 0);
        push_ibe32(&mut layer_info, 0);
        push_ibe32(&mut layer_info, h as i32);
        push_ibe32(&mut layer_info, w as i32);
        push_be16(&mut layer_info, 4);
        for (cid, val) in [
            (-1i16, l.rgba[3]),
            (0, l.rgba[0]),
            (1, l.rgba[1]),
            (2, l.rgba[2]),
        ] {
            layer_info.extend_from_slice(&cid.to_be_bytes());
            push_be32(&mut layer_info, ch_len);
            push_be16(&mut channel_blobs, 0);
            channel_blobs.resize(channel_blobs.len() + plane_len, val);
        }
        layer_info.extend_from_slice(b"8BIM");
        layer_info.extend_from_slice(l.blend);
        layer_info.push(l.opacity);
        layer_info.push(l.clipping);
        layer_info.push(l.flags);
        layer_info.push(0);
        let nb = l.name.as_bytes();
        let pad = (4 - ((nb.len() + 1) % 4)) % 4;
        push_be32(&mut layer_info, (8 + 1 + nb.len() + pad) as u32);
        push_be32(&mut layer_info, 0);
        push_be32(&mut layer_info, 0);
        layer_info.push(nb.len() as u8);
        layer_info.extend_from_slice(nb);
        layer_info.resize(layer_info.len() + pad, 0);
    }
    layer_info.extend_from_slice(&channel_blobs);

    let mut section = Vec::new();
    push_be32(&mut section, layer_info.len() as u32);
    section.extend_from_slice(&layer_info);
    push_be32(&mut section, 0);
    push_be32(&mut out, section.len() as u32);
    out.extend_from_slice(&section);

    push_be16(&mut out, 0);
    for c in [220u8, 60, 40, 255] {
        out.resize(out.len() + plane_len, c);
    }
    out
}

#[test]
fn ora_roundtrip_preserves_layout_masks_clipping_offsets_and_sparse_empty() {
    use std::io::Read;

    let dir = make_temp_test_dir("ora-roundtrip");
    let ora_path = dir.join("project.ora");

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Layered".to_owned()),
                width: 320,
                height: 240,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let base_id = core.state().active_document().unwrap().layers[0].id;

    // Layer 0 (Base): painted rect + negative offset + mask hiding left half (enabled!)
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddLayerMask {
                layer_id: base_id,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 80, 60, [240, 30, 50, 255]);
        doc.layers[0].meta.offset_x = -12;
        doc.layers[0].meta.offset_y = -8;
        doc.layers[0].meta.mask_offset_x = -12;
        doc.layers[0].meta.mask_offset_y = -8;
        doc.layers[0]
            .mask
            .as_mut()
            .unwrap()
            .fill_rect(0, 0, 20, 60, 0);
    }

    // Layer 1 (Clipped Overlay): clipped to Base, Multiply blend, 75% opacity
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddEmptyLayer {
                name: Some("Shade".to_owned()),
            },
        ))
        .ok
    );
    let shade_id = core.state().active_document().unwrap().layers[1].id;
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[1]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 10, 40, 40, [60, 120, 220, 255]);
    }
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SetLayerClipped {
                layer_id: shade_id,
                clipped: true
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::SetLayerBlendMode {
                layer_id: shade_id,
                blend_mode: BlendMode::Multiply
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SetLayerOpacity {
                layer_id: shade_id,
                opacity: 0.75,
                gesture_id: None
            }
        ))
        .ok
    );

    // Layer 2 (Sparse Empty): 0 tiles
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::AddEmptyLayer {
                name: Some("EmptyNote".to_owned()),
            },
        ))
        .ok
    );

    // Capture expected composite BEFORE save
    let mut expected_comp = vec![0u8; 320 * 240 * 4];
    {
        let store = core.doc_store().read().unwrap();
        store
            .get(doc_id)
            .unwrap()
            .composite_rect(0, 0, 320, 240, &mut expected_comp);
    }

    // Save to `.ora`
    let save_resp = core.dispatch_inner(env(
        "8",
        EditorCommand::SaveDocument {
            path: Some(ora_path.to_string_lossy().into_owned()),
        },
    ));
    assert!(save_resp.ok, "save ora failed: {:?}", save_resp.error);
    let summary = core.state().active_document().unwrap();
    assert!(!summary.dirty);
    assert_eq!(
        summary.save_path.as_deref(),
        Some(ora_path.to_str().unwrap())
    );

    // Inspect ZIP archive invariants: mimetype Stored FIRST, mergedimage.png, thumbnail <= 256x256
    {
        let file = std::fs::File::open(&ora_path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        {
            let first = zip.by_index(0).unwrap();
            assert_eq!(first.name(), "mimetype");
            assert_eq!(first.compression(), zip::CompressionMethod::Stored);
            let mut mt = Vec::new();
            first.take(64).read_to_end(&mut mt).unwrap();
            assert_eq!(mt.as_slice(), b"image/openraster");
        }
        {
            let mut merged_entry = zip.by_name("mergedimage.png").unwrap();
            let mut merged_bytes = Vec::new();
            merged_entry.read_to_end(&mut merged_bytes).unwrap();
            let (mw, mh, merged_px) = comp_image::decode_png_bytes(&merged_bytes).unwrap();
            assert_eq!((mw, mh), (320, 240));
            assert_eq!(merged_px, expected_comp);
        }
        {
            let mut thumb_entry = zip.by_name("Thumbnails/thumbnail.png").unwrap();
            let mut thumb_bytes = Vec::new();
            thumb_entry.read_to_end(&mut thumb_bytes).unwrap();
            let (tw, th, _) = comp_image::decode_png_bytes(&thumb_bytes).unwrap();
            assert!(tw <= 256 && th <= 256);
        }
        // Interop: baked layer_2.png (Base is bottom, index 2 in top-to-bottom stack) has mask baked!
        assert!(zip.by_name("data/raw_layer_2.png").is_ok());
    }

    // Reload in a fresh EditorCore and verify lossless fidelity
    let mut core2 = EditorCore::new(EditorConfig::default());
    let open_resp = core2.dispatch_inner(env(
        "o1",
        EditorCommand::OpenFile {
            path: ora_path.to_string_lossy().into_owned(),
        },
    ));
    assert!(open_resp.ok, "open ora failed: {:?}", open_resp.error);
    let doc2_id = core2.state().active_doc_id.unwrap();
    let doc2_sum = core2.state().active_document().unwrap();
    assert!(!doc2_sum.dirty);
    assert_eq!(
        doc2_sum.save_path.as_deref(),
        Some(ora_path.to_str().unwrap())
    );
    assert_eq!(doc2_sum.layers.len(), 3);
    assert_eq!(doc2_sum.layers[0].offset_x, -12);
    assert_eq!(doc2_sum.layers[0].offset_y, -8);
    assert!(doc2_sum.layers[0].has_mask);
    assert!(doc2_sum.layers[1].clipped_to_below);
    assert_eq!(doc2_sum.layers[1].blend_mode, BlendMode::Multiply);
    assert!((doc2_sum.layers[1].opacity - 0.75).abs() < 1e-4);
    assert_eq!(doc2_sum.layers[2].name, "EmptyNote");
    assert_eq!(doc2_sum.layers[2].pixel_tile_count, 0);

    let mut reloaded_comp = vec![0u8; 320 * 240 * 4];
    {
        let store2 = core2.doc_store().read().unwrap();
        store2
            .get(doc2_id)
            .unwrap()
            .composite_rect(0, 0, 320, 240, &mut reloaded_comp);
    }
    assert_eq!(reloaded_comp, expected_comp);

    // Disabling mask after reload MUST restore masked-out pixels (via `photon:raw-src`)
    let reloaded_base_id = core2.state().active_document().unwrap().layers[0].id;
    assert!(
        core2
            .dispatch_inner(env(
                "o2",
                EditorCommand::SetLayerMaskEnabled {
                    layer_id: reloaded_base_id,
                    enabled: false,
                },
            ))
            .ok
    );
    let store2 = core2.doc_store().read().unwrap();
    let mut px = [0u8; 4];
    // Canvas (0, 0) was covered by mask alpha=0 at local (12, 8); with mask disabled it must be red!
    store2
        .get(doc2_id)
        .unwrap()
        .composite_rect(0, 0, 1, 1, &mut px);
    assert_eq!(px, [240, 30, 50, 255]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ora_nested_stack_and_mergedimage_fallback_decode_correctly() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let dir = make_temp_test_dir("ora-nested");
    let nested_ora = dir.join("nested.ora");
    let fallback_ora = dir.join("fallback.ora");

    let red_png = encode_png_rgba8(10, 10, &[255, 0, 0, 255].repeat(100)).unwrap();
    let blue_png = encode_png_rgba8(10, 10, &[0, 0, 255, 255].repeat(100)).unwrap();

    // Nested stack with parent (x=10, y=20, opacity=0.5) + child (x=5, y=6, opacity=0.8)
    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&nested_ora).unwrap());
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let defl =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("mimetype", stored).unwrap();
        zw.write_all(b"image/openraster").unwrap();
        zw.start_file("stack.xml", defl).unwrap();
        zw.write_all(
            br#"<image version="0.0.5" w="64" h="64"><stack><stack x="10" y="20" opacity="0.5"><layer name="TopNested" src="data/top.png" x="5" y="6" opacity="0.8" visibility="visible" composite-op="svg:screen"/></stack><layer name="Bottom" src="data/bot.png" x="0" y="0" opacity="1.0" visibility="hidden"/></stack></image>"#,
        )
        .unwrap();
        zw.start_file("data/top.png", defl).unwrap();
        zw.write_all(&blue_png).unwrap();
        zw.start_file("data/bot.png", defl).unwrap();
        zw.write_all(&red_png).unwrap();
        zw.finish().unwrap();
    }

    // Empty stack -> mergedimage.png fallback
    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&fallback_ora).unwrap());
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let defl =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("mimetype", stored).unwrap();
        zw.write_all(b"image/openraster").unwrap();
        zw.start_file("stack.xml", defl).unwrap();
        zw.write_all(br#"<image version="0.0.5" w="10" h="10"><stack/></image>"#)
            .unwrap();
        zw.start_file("mergedimage.png", defl).unwrap();
        zw.write_all(&red_png).unwrap();
        zw.finish().unwrap();
    }

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "n1",
            EditorCommand::OpenFile {
                path: nested_ora.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers.len(), 2);
    // Bottom is index 0 (hidden), TopNested is index 1 (x=15, y=26, op=0.4, Screen)
    assert_eq!(doc.layers[0].name, "Bottom");
    assert!(!doc.layers[0].visible);
    assert_eq!(doc.layers[1].name, "TopNested");
    assert_eq!((doc.layers[1].offset_x, doc.layers[1].offset_y), (15, 26));
    assert!((doc.layers[1].opacity - 0.4).abs() < 1e-4);
    assert_eq!(doc.layers[1].blend_mode, BlendMode::Screen);

    assert!(
        core.dispatch_inner(env(
            "f1",
            EditorCommand::OpenFile {
                path: fallback_ora.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let doc_fb = core.state().active_document().unwrap();
    assert_eq!(doc_fb.layers.len(), 1);
    assert_eq!(doc_fb.layers[0].name, "Background");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn psd_open_and_multilayer_import_with_atomic_single_step_undo_and_ram_budget() {
    let dir = make_temp_test_dir("psd-import");
    let psd_path = dir.join("sample.psd");
    std::fs::write(&psd_path, build_synthetic_multilayer_psd(16, 12)).unwrap();

    // 1. Open PSD via `file://` URI -> multi-layer loaded, `save_path` MUST be None
    let uri = format!("file://{}", psd_path.display());
    let mut core = EditorCore::new(EditorConfig::default());
    let r = core.dispatch_inner(env("p1", EditorCommand::OpenFile { path: uri.clone() }));
    assert!(r.ok, "open psd failed: {:?}", r.error);
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.width, 16);
    assert_eq!(doc.height, 12);
    assert_eq!(doc.save_path, None);
    assert_eq!(doc.path.as_deref(), Some(psd_path.to_str().unwrap()));
    assert!(!doc.dirty);
    assert_eq!(doc.layers.len(), 2);
    assert_eq!(doc.layers[0].name, "Base");
    assert_eq!(doc.layers[1].name, "Accent");
    assert!(doc.layers[1].clipped_to_below);
    assert_eq!(doc.layers[1].blend_mode, BlendMode::Multiply);

    // 2. Import multi-layer PSD into a NewDocument -> single-step atomic Undo/Redo
    assert!(
        core.dispatch_inner(env(
            "n1",
            EditorCommand::NewDocument {
                title: Some("Host".to_owned()),
                width: 32,
                height: 32,
            },
        ))
        .ok
    );
    assert_eq!(core.state().active_document().unwrap().layers.len(), 1);
    assert!(
        core.dispatch_inner(env("imp1", EditorCommand::ImportLayer { path: uri }))
            .ok
    );
    assert_eq!(core.state().active_document().unwrap().layers.len(), 3);
    assert_eq!(
        core.state().active_document().unwrap().layers[1].name,
        "Base"
    );
    assert_eq!(
        core.state().active_document().unwrap().layers[2].name,
        "Accent"
    );

    // 1 Undo removes both imported layers
    assert!(core.dispatch_inner(env("u1", EditorCommand::Undo)).ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 1);
    // 1 Redo restores both imported layers
    assert!(core.dispatch_inner(env("r1", EditorCommand::Redo)).ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 3);

    // 3. RAM budget enforcement without silent downscale
    let big_png = dir.join("big.png");
    let big_rgba = [10u8, 20, 30, 255].repeat(512 * 512);
    std::fs::write(&big_png, encode_png_rgba8(512, 512, &big_rgba).unwrap()).unwrap();
    core.set_layer_ram_budget_override(Some(512 * 1024)); // 512 KiB < 1 MiB needed for 512x512
    let tight_err = core.dispatch_inner(env(
        "ram1",
        EditorCommand::OpenFile {
            path: big_png.to_string_lossy().into_owned(),
        },
    ));
    assert!(!tight_err.ok);
    assert_eq!(
        tight_err.error.as_ref().map(|e| e.code.as_str()),
        Some("ram_budget_exceeded")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_and_export_enforce_no_silent_flatten_overwrite_guard_and_backups() {
    let dir = make_temp_test_dir("save-export");
    let src_png = dir.join("source.png");
    std::fs::write(
        &src_png,
        encode_png_rgba8(32, 24, &[20u8, 180, 90, 255].repeat(32 * 24)).unwrap(),
    )
    .unwrap();

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "o1",
            EditorCommand::OpenFile {
                path: src_png.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    // Opening a PNG leaves save_path = None
    assert_eq!(core.state().active_document().unwrap().save_path, None);

    // SaveDocument { path: None } must return no_save_path
    let no_path = core.dispatch_inner(env("s0", EditorCommand::SaveDocument { path: None }));
    assert!(!no_path.ok);
    assert_eq!(
        no_path.error.as_ref().map(|e| e.code.as_str()),
        Some("no_save_path")
    );

    // Add a second layer -> doc is now multi-layer & dirty
    assert!(
        core.dispatch_inner(env(
            "l2",
            EditorCommand::AddEmptyLayer {
                name: Some("Overlay".to_owned()),
            },
        ))
        .ok
    );
    assert!(core.state().active_document().unwrap().dirty);

    // SaveDocument to flat PNG must refuse silent flatten
    let flat_save = dir.join("flat_save.png");
    let err_flat_save = core.dispatch_inner(env(
        "s1",
        EditorCommand::SaveDocument {
            path: Some(flat_save.to_string_lossy().into_owned()),
        },
    ));
    assert!(!err_flat_save.ok);
    assert_eq!(
        err_flat_save.error.as_ref().map(|e| e.code.as_str()),
        Some("flatten_confirmation_required")
    );
    assert!(!flat_save.exists());

    // SaveDocument to `.ora` succeeds, sets save_path, clears dirty; second save creates `.ora.bak`
    let proj_ora = dir.join("proj.ora");
    let s2 = core.dispatch_inner(env(
        "s2",
        EditorCommand::SaveDocument {
            path: Some(proj_ora.to_string_lossy().into_owned()),
        },
    ));
    assert!(s2.ok, "save ora failed: {:?}", s2.error);
    assert!(proj_ora.is_file());
    assert!(!core.state().active_document().unwrap().dirty);
    assert_eq!(
        core.state().active_document().unwrap().save_path.as_deref(),
        Some(proj_ora.to_str().unwrap())
    );

    let bak_ora = dir.join("proj.ora.bak");
    assert!(!bak_ora.exists());
    assert!(
        core.dispatch_inner(env("s3", EditorCommand::SaveDocument { path: None }))
            .ok
    );
    assert!(bak_ora.is_file());

    // ExportDocument refuses overwriting source.png OR proj.ora
    let err_src = core.dispatch_inner(env(
        "e1",
        EditorCommand::ExportDocument {
            path: format!("file://{}", src_png.display()),
            confirm_flatten: true,
            quality: Some(90),
        },
    ));
    assert_eq!(
        err_src.error.as_ref().map(|e| e.code.as_str()),
        Some("cannot_overwrite_source")
    );
    let err_proj = core.dispatch_inner(env(
        "e2",
        EditorCommand::ExportDocument {
            path: proj_ora.to_string_lossy().into_owned(),
            confirm_flatten: false,
            quality: None,
        },
    ));
    assert_eq!(
        err_proj.error.as_ref().map(|e| e.code.as_str()),
        Some("cannot_overwrite_source")
    );

    // ExportDocument to flat format without confirm_flatten refuses silent flatten
    let export_jpg = dir.join("out.jpg");
    let err_unconfirmed = core.dispatch_inner(env(
        "e3",
        EditorCommand::ExportDocument {
            path: export_jpg.to_string_lossy().into_owned(),
            confirm_flatten: false,
            quality: Some(85),
        },
    ));
    assert_eq!(
        err_unconfirmed.error.as_ref().map(|e| e.code.as_str()),
        Some("flatten_confirmation_required")
    );
    assert!(!export_jpg.exists());

    // Make document dirty again before exporting -> Export MUST NOT alter dirty/source_path/save_path
    assert!(
        core.dispatch_inner(env(
            "l3",
            EditorCommand::AddEmptyLayer {
                name: Some("DirtyCheck".to_owned()),
            },
        ))
        .ok
    );
    assert!(core.state().active_document().unwrap().dirty);

    for ext in ["png", "jpg", "webp", "tiff", "bmp", "tga", "qoi"] {
        let out_file = dir.join(format!("export.{ext}"));
        let ok_exp = core.dispatch_inner(env(
            &format!("exp-{ext}"),
            EditorCommand::ExportDocument {
                path: out_file.to_string_lossy().into_owned(),
                confirm_flatten: true,
                quality: Some(88),
            },
        ));
        assert!(ok_exp.ok, "export {ext} failed: {:?}", ok_exp.error);
        assert!(out_file.is_file());
    }
    let after_export = core.state().active_document().unwrap();
    assert!(after_export.dirty);
    assert_eq!(
        after_export.save_path.as_deref(),
        Some(proj_ora.to_str().unwrap())
    );

    // Overwriting existing export creates `.bak` when backup_on_save == true
    let export_png = dir.join("export.png");
    assert!(
        core.dispatch_inner(env(
            "exp-bak",
            EditorCommand::ExportDocument {
                path: export_png.to_string_lossy().into_owned(),
                confirm_flatten: true,
                quality: None,
            },
        ))
        .ok
    );
    assert!(dir.join("export.png.bak").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_rejects_traversal_and_symlink_overwrite_without_creating_dirs() {
    let dir = make_temp_test_dir("export-traversal");
    let src_png = dir.join("source.png");
    let src_bytes = encode_png_rgba8(16, 16, &[10u8, 20, 30, 255].repeat(16 * 16)).unwrap();
    std::fs::write(&src_png, &src_bytes).unwrap();

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "o1",
            EditorCommand::OpenFile {
                path: src_png.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );

    // 1. Traversal via non-existent intermediate directory against source_path
    let trav_src = dir.join("nonexistent_dir/../source.png");
    let r_trav_src = core.dispatch_inner(env(
        "e1",
        EditorCommand::ExportDocument {
            path: trav_src.to_string_lossy().into_owned(),
            confirm_flatten: true,
            quality: None,
        },
    ));
    assert!(!r_trav_src.ok);
    assert_eq!(
        r_trav_src.error.as_ref().map(|e| e.code.as_str()),
        Some("cannot_overwrite_source")
    );
    assert!(!dir.join("nonexistent_dir").exists());
    assert_eq!(std::fs::read(&src_png).unwrap(), src_bytes);

    // 2. Save as `.ora` (`save_path = rel.ora`), then export via `newsub/../rel.ora`
    let rel_ora = dir.join("rel.ora");
    assert!(
        core.dispatch_inner(env(
            "s1",
            EditorCommand::SaveDocument {
                path: Some(rel_ora.to_string_lossy().into_owned()),
            },
        ))
        .ok
    );
    let ora_before = std::fs::read(&rel_ora).unwrap();

    let trav_save = dir.join("newsub/../rel.ora");
    let r_trav_save = core.dispatch_inner(env(
        "e2",
        EditorCommand::ExportDocument {
            path: trav_save.to_string_lossy().into_owned(),
            confirm_flatten: true,
            quality: None,
        },
    ));
    assert!(!r_trav_save.ok);
    assert_eq!(
        r_trav_save.error.as_ref().map(|e| e.code.as_str()),
        Some("cannot_overwrite_source")
    );
    assert!(!dir.join("newsub").exists());
    assert_eq!(std::fs::read(&rel_ora).unwrap(), ora_before);

    // 3. Symlink file and symlink ancestor directory
    #[cfg(unix)]
    {
        let link_src = dir.join("link_source.png");
        std::os::unix::fs::symlink(&src_png, &link_src).unwrap();
        let r_link = core.dispatch_inner(env(
            "e3",
            EditorCommand::ExportDocument {
                path: link_src.to_string_lossy().into_owned(),
                confirm_flatten: true,
                quality: None,
            },
        ));
        assert!(!r_link.ok);
        assert_eq!(
            r_link.error.as_ref().map(|e| e.code.as_str()),
            Some("cannot_overwrite_source")
        );

        let link_dir = dir.join("link_dir");
        std::os::unix::fs::symlink(&dir, &link_dir).unwrap();
        let r_anc_src = core.dispatch_inner(env(
            "e4",
            EditorCommand::ExportDocument {
                path: link_dir
                    .join("nonexistent_sub/../source.png")
                    .to_string_lossy()
                    .into_owned(),
                confirm_flatten: true,
                quality: None,
            },
        ));
        assert!(!r_anc_src.ok);
        assert_eq!(
            r_anc_src.error.as_ref().map(|e| e.code.as_str()),
            Some("cannot_overwrite_source")
        );
        assert!(!dir.join("nonexistent_sub").exists());

        let r_anc_ora = core.dispatch_inner(env(
            "e5",
            EditorCommand::ExportDocument {
                path: link_dir.join("rel.ora").to_string_lossy().into_owned(),
                confirm_flatten: true,
                quality: None,
            },
        ));
        assert!(!r_anc_ora.ok);
        assert_eq!(
            r_anc_ora.error.as_ref().map(|e| e.code.as_str()),
            Some("cannot_overwrite_source")
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ora_rejects_oversized_mask_png_dimensions() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let dir = make_temp_test_dir("ora-mask-dims");
    let ora_path = dir.join("wide_mask.ora");

    let layer_png = encode_png_rgba8(4, 4, &[255, 0, 0, 255].repeat(16)).unwrap();
    let wide_mask_png = encode_png_rgba8(20_000, 1, &[255, 255, 255, 255].repeat(20_000)).unwrap();

    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&ora_path).unwrap());
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let defl =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("mimetype", stored).unwrap();
        zw.write_all(b"image/openraster").unwrap();
        zw.start_file("stack.xml", defl).unwrap();
        zw.write_all(
            br#"<image version="0.0.5" w="4" h="4" xmlns:photon="https://github.com/tienv2i/photon/ns/ora"><stack><layer name="L" src="data/l.png" photon:mask-src="data/m.png"/></stack></image>"#,
        )
        .unwrap();
        zw.start_file("data/l.png", defl).unwrap();
        zw.write_all(&layer_png).unwrap();
        zw.start_file("data/m.png", defl).unwrap();
        zw.write_all(&wide_mask_png).unwrap();
        zw.finish().unwrap();
    }

    let mut next_id = 1u64;
    let res = crate::io::read_ora_document(&ora_path, 64 * 1024 * 1024, &mut || {
        let id = LayerId(next_id);
        next_id += 1;
        id
    });
    assert!(
        matches!(res, Err(("invalid_dimensions", _))),
        "expected invalid_dimensions error, got: {res:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_extensionless_ora_with_zip_extra_field_and_unprefixed_blend_modes() {
    use std::io::Write;
    use zip::write::{FullFileOptions, SimpleFileOptions};

    let dir = make_temp_test_dir("ora-extra-blend");
    let ora_no_ext = dir.join("project_no_ext");
    let plain_zip_no_ext = dir.join("plain_zip_no_ext");

    let px_png = encode_png_rgba8(8, 8, &[10, 20, 30, 255].repeat(64)).unwrap();

    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&ora_no_ext).unwrap());
        let mut stored_extra =
            FullFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        stored_extra
            .add_extra_data(0x5554, vec![0x01u8; 24].into_boxed_slice(), false)
            .unwrap();
        let defl =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        zw.start_file("mimetype", stored_extra).unwrap();
        zw.write_all(b"image/openraster").unwrap();
        zw.start_file("stack.xml", defl).unwrap();
        zw.write_all(
            br#"<image version="0.0.5" w="8" h="8"><stack><layer name="Diff" src="data/l.png" composite-op="difference"/><layer name="Light" src="data/l.png" composite-op="lighten"/><layer name="Dark" src="data/l.png" composite-op="darken"/><layer name="Over" src="data/l.png" composite-op="overlay"/><layer name="Scr" src="data/l.png" composite-op="screen"/><layer name="Mul" src="data/l.png" composite-op="multiply"/></stack></image>"#,
        )
        .unwrap();
        zw.start_file("data/l.png", defl).unwrap();
        zw.write_all(&px_png).unwrap();
        zw.finish().unwrap();
    }

    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&plain_zip_no_ext).unwrap());
        let defl =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("hello.txt", defl).unwrap();
        zw.write_all(b"not an ora archive").unwrap();
        zw.finish().unwrap();
    }

    let mut core = EditorCore::new(EditorConfig::default());
    let r = core.dispatch_inner(env(
        "open-extra",
        EditorCommand::OpenFile {
            path: ora_no_ext.to_string_lossy().into_owned(),
        },
    ));
    assert!(
        r.ok,
        "extensionless ORA with ZIP extra field failed: {:?}",
        r.error
    );
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers.len(), 6);
    assert_eq!(doc.layers[0].blend_mode, BlendMode::Multiply);
    assert_eq!(doc.layers[1].blend_mode, BlendMode::Screen);
    assert_eq!(doc.layers[2].blend_mode, BlendMode::Overlay);
    assert_eq!(doc.layers[3].blend_mode, BlendMode::Darken);
    assert_eq!(doc.layers[4].blend_mode, BlendMode::Lighten);
    assert_eq!(doc.layers[5].blend_mode, BlendMode::Difference);

    let r_zip = core.dispatch_inner(env(
        "open-plain-zip",
        EditorCommand::OpenFile {
            path: plain_zip_no_ext.to_string_lossy().into_owned(),
        },
    ));
    assert!(!r_zip.ok);

    let _ = std::fs::remove_dir_all(&dir);
}

fn w3c_reference_blend(mode: BlendMode, dst: [u8; 4], src: [u8; 4], opacity: f32) -> [u8; 4] {
    let sa = (f32::from(src[3]) / 255.0) * opacity.clamp(0.0, 1.0);
    if sa <= 1e-5 {
        return dst;
    }
    let da = f32::from(dst[3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return [0, 0, 0, 0];
    }
    let ch = |dc: u8, sc: u8| -> u8 {
        let dc_f = f32::from(dc) / 255.0;
        let sc_f = f32::from(sc) / 255.0;
        if da <= 1e-5 && mode == BlendMode::Normal {
            return (sc_f * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        let b = match mode {
            BlendMode::Normal => sc_f,
            BlendMode::Multiply => dc_f * sc_f,
            BlendMode::Screen => dc_f + sc_f - dc_f * sc_f,
            BlendMode::Overlay => {
                if dc_f <= 0.5 {
                    2.0 * dc_f * sc_f
                } else {
                    1.0 - 2.0 * (1.0 - dc_f) * (1.0 - sc_f)
                }
            }
            BlendMode::Darken => dc_f.min(sc_f),
            BlendMode::Lighten => dc_f.max(sc_f),
            BlendMode::Difference => (dc_f - sc_f).abs(),
        };
        let c_eff = (1.0 - da) * sc_f + da * b;
        let oc = (sa * c_eff + (1.0 - sa) * da * dc_f) / out_a;
        (oc * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [
        ch(dst[0], src[0]),
        ch(dst[1], src[1]),
        ch(dst[2], src[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

#[test]
fn blend_modes_semi_transparent_and_transparent_compositing_golden() {
    let dst = [64, 180, 220, 180];
    let src = [210, 90, 40, 140];
    let opacity = 0.65_f32;
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::Difference,
    ];

    for mode in modes {
        let mut base = Layer::new_empty_raster(LayerId(1), "Base".to_owned());
        base.raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 8, 8, dst);
        let mut top = Layer::new_empty_raster(LayerId(2), "Top".to_owned());
        top.meta.blend_mode = mode;
        top.meta.opacity = opacity;
        top.raster_surface_mut().unwrap().fill_rect(0, 0, 8, 8, src);

        let doc = crate::document::EditorDocument::new(
            editor_protocol::DocumentId(1),
            "BlendGolden".to_owned(),
            None,
            8,
            8,
            vec![base, top],
            "New",
            16,
            8 * 1024 * 1024,
        );
        let mut out = vec![0u8; 8 * 8 * 4];
        doc.composite_rect(0, 0, 8, 8, &mut out);
        let expected = w3c_reference_blend(mode, dst, src, opacity);
        assert_eq!(
            &out[0..4],
            &expected,
            "semi-transparent golden mismatch for blend mode {mode:?}"
        );
    }

    // Transparent-over-transparent & transparent-over-opaque edge cases
    let mut empty_base = Layer::new_empty_raster(LayerId(1), "Empty".to_owned());
    empty_base
        .raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 2, 2, [0, 0, 0, 0]);
    let mut semi = Layer::new_empty_raster(LayerId(2), "Semi".to_owned());
    semi.meta.opacity = 0.5;
    semi.meta.blend_mode = BlendMode::Multiply;
    semi.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 2, 2, [120, 200, 80, 160]);
    let doc = crate::document::EditorDocument::new(
        editor_protocol::DocumentId(2),
        "Trans".to_owned(),
        None,
        4,
        4,
        vec![empty_base, semi],
        "New",
        16,
        8 * 1024 * 1024,
    );
    let mut out = vec![0u8; 4 * 4 * 4];
    doc.composite_rect(0, 0, 4, 4, &mut out);
    assert_eq!(
        &out[0..4],
        &w3c_reference_blend(BlendMode::Multiply, [0, 0, 0, 0], [120, 200, 80, 160], 0.5)
    );
    // Unpainted pixel (3,3) remains pure transparent [0, 0, 0, 0]
    let p33 = (3 * 4 + 3) * 4;
    assert_eq!(&out[p33..p33 + 4], &[0, 0, 0, 0]);
}

#[test]
fn layer_ordering_unlinked_mask_and_clipping_chain_golden() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("ClipOrder".to_owned()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let base_id = core.state().active_document().unwrap().layers[0].id;
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddEmptyLayer {
                name: Some("Clip1".to_owned()),
            },
        ))
        .ok
    );
    let clip1_id = core.state().active_document().unwrap().layers[1].id;
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddEmptyLayer {
                name: Some("Clip2".to_owned()),
            },
        ))
        .ok
    );
    let clip2_id = core.state().active_document().unwrap().layers[2].id;

    // Paint base at [0..20, 0..20], clip1 at [0..30, 0..30], clip2 at [5..30, 5..30]
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 20, 20, [200, 40, 40, 255]);
        doc.layers[1]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 30, 30, [40, 200, 40, 255]);
        doc.layers[2]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(5, 5, 25, 25, [40, 40, 220, 255]);
    }
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SetLayerClipped {
                layer_id: clip1_id,
                clipped: true,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::SetLayerClipped {
                layer_id: clip2_id,
                clipped: true,
            },
        ))
        .ok
    );

    let mut comp = vec![0u8; 64 * 64 * 4];
    {
        let store = core.doc_store().read().unwrap();
        store
            .get(doc_id)
            .unwrap()
            .composite_rect(0, 0, 64, 64, &mut comp);
    }
    // Inside base (10,10): Clip2 covers Clip1 -> blue
    let p_in = (10 * 64 + 10) * 4;
    assert_eq!(&comp[p_in..p_in + 4], &[40, 40, 220, 255]);
    // Outside base (25,25): even though Clip1 & Clip2 cover (25,25), clipped chain contributes 0!
    let p_out = (25 * 64 + 25) * 4;
    assert_eq!(&comp[p_out..p_out + 4], &[0, 0, 0, 0]);

    // Hidden clip base suppresses all clipped children
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SetLayerVisibility {
                layer_id: base_id,
                visible: false,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        store
            .get(doc_id)
            .unwrap()
            .composite_rect(0, 0, 64, 64, &mut comp);
    }
    assert_eq!(&comp[p_in..p_in + 4], &[0, 0, 0, 0]);

    // Restore base visibility + add unlinked mask (reveal_all, hiding [0..10, 0..20])
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::SetLayerVisibility {
                layer_id: base_id,
                visible: true,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::AddLayerMask {
                layer_id: base_id,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0].meta.mask_linked = false;
        doc.layers[0]
            .mask
            .as_mut()
            .unwrap()
            .fill_rect(0, 0, 10, 20, 0);
    }
    // Move base by (+10, 0): unlinked mask stays at mask_offset_x = 0!
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::MoveLayer {
                layer_id: base_id,
                offset_x: 10,
                offset_y: 0,
                gesture_id: None,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        assert_eq!(doc.layers[0].meta.offset_x, 10);
        assert_eq!(doc.layers[0].meta.mask_offset_x, 0);
        doc.composite_rect(0, 0, 64, 64, &mut comp);
    }
    // Pixel (15, 10) is inside moved base [10..30] AND unmasked (>10) -> visible blue
    let p_unmasked = (10 * 64 + 15) * 4;
    assert_eq!(&comp[p_unmasked..p_unmasked + 4], &[40, 40, 220, 255]);

    // Reorder Clip1 above Clip2 changes composite color at (15,10) to green!
    assert!(
        core.dispatch_inner(env(
            "10",
            EditorCommand::ReorderLayer {
                layer_id: clip1_id,
                new_index: 2,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        store
            .get(doc_id)
            .unwrap()
            .composite_rect(0, 0, 64, 64, &mut comp);
    }
    assert_eq!(&comp[p_unmasked..p_unmasked + 4], &[40, 200, 40, 255]);
}

#[test]
fn tile_pixel_delta_and_structural_undo_redo_pixel_exact() {
    use crate::history::{HistoryOp, HistoryRecord};
    use crate::tile::TileCoord;

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("UndoPixels".to_owned()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;

    let snap = |core: &EditorCore| -> Vec<u8> {
        let mut buf = vec![0u8; 128 * 128 * 4];
        let store = core.doc_store().read().unwrap();
        store
            .get(doc_id)
            .unwrap()
            .composite_rect(0, 0, 128, 128, &mut buf);
        buf
    };

    let s0 = snap(&core);

    // Step 1: TilePixelDelta stroke
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        let coord = TileCoord::new(0, 0);
        let before = doc.layers[0]
            .raster_surface()
            .unwrap()
            .get_tile(coord)
            .cloned();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(16, 16, 48, 48, [230, 80, 30, 255]);
        let after = doc.layers[0]
            .raster_surface()
            .unwrap()
            .get_tile(coord)
            .cloned();
        let op = HistoryOp::TilePixelDelta {
            layer_id,
            tiles: vec![(coord, before, after)],
        };
        doc.layers[0].thumb_revision += 1;
        doc.invalidate_layer_region(0, None);
        doc.doc_revision += 1;
        doc.push_history(HistoryRecord::new("Paint Rect", op, None));
    }
    let s1 = snap(&core);
    assert_ne!(s1, s0);

    // Step 2: AddLayer + Opacity + BlendMode + Clip
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddEmptyLayer {
                name: Some("Top".to_owned()),
            },
        ))
        .ok
    );
    let top_id = core.state().active_document().unwrap().layers[1].id;
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        let coord = TileCoord::new(0, 0);
        let before = doc.layers[1]
            .raster_surface()
            .unwrap()
            .get_tile(coord)
            .cloned();
        doc.layers[1]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(24, 24, 64, 64, [30, 140, 240, 200]);
        let after = doc.layers[1]
            .raster_surface()
            .unwrap()
            .get_tile(coord)
            .cloned();
        let op = HistoryOp::TilePixelDelta {
            layer_id: top_id,
            tiles: vec![(coord, before, after)],
        };
        doc.invalidate_layer_region(1, None);
        doc.doc_revision += 1;
        doc.push_history(HistoryRecord::new("Paint Top", op, None));
    }
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerBlendMode {
                layer_id: top_id,
                blend_mode: BlendMode::Overlay,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SetLayerOpacity {
                layer_id: top_id,
                opacity: 0.5,
                gesture_id: None,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::SetLayerClipped {
                layer_id: top_id,
                clipped: true,
            },
        ))
        .ok
    );
    let s_final = snap(&core);
    assert_ne!(s_final, s1);

    // Undo all steps back to s0 (checking s1 on the way!)
    for _ in 0..5 {
        assert!(core.dispatch_inner(env("u", EditorCommand::Undo)).ok);
    }
    assert_eq!(snap(&core), s1, "undo to step 1 must be pixel-identical");
    assert!(core.dispatch_inner(env("u0", EditorCommand::Undo)).ok);
    assert_eq!(
        snap(&core),
        s0,
        "undo to initial empty doc must be pixel-identical"
    );

    // Redo all steps forward back to s_final
    for _ in 0..6 {
        assert!(core.dispatch_inner(env("r", EditorCommand::Redo)).ok);
    }
    assert_eq!(
        snap(&core),
        s_final,
        "redo to final state must be pixel-identical"
    );
}

#[test]
fn fractional_zoom_510px_tile_seam_guard_borders_match() {
    use crate::compositor::{
        GPU_TILE_CONTENT_PX, GPU_TILE_SIZE_PX, build_level_dims, build_padded_gpu_tile_rgba,
    };

    let mut base = Layer::new_empty_raster(LayerId(1), "SeamGrid".to_owned());
    {
        let surf = base.raster_surface_mut().unwrap();
        for y in 0..16 {
            for x in 505..516 {
                surf.set_pixel(
                    x,
                    y,
                    [(x % 256) as u8, ((x >> 4) & 0xFF) as u8, y as u8, 255],
                );
            }
        }
    }
    let doc = crate::document::EditorDocument::new(
        editor_protocol::DocumentId(1),
        "SeamTest".to_owned(),
        None,
        1024,
        64,
        vec![base],
        "New",
        8,
        8 * 1024 * 1024,
    );
    let level_dims = build_level_dims(1024, 64);
    let mut cache = CpuCompositeCache::new(16 * 1024 * 1024);
    let t0 = build_padded_gpu_tile_rgba(&doc, &mut cache, &level_dims, 0, 0, 0).unwrap();
    let t1 = build_padded_gpu_tile_rgba(&doc, &mut cache, &level_dims, 0, 1, 0).unwrap();

    assert_eq!(t0.content_width, GPU_TILE_CONTENT_PX);
    assert_eq!(t1.content_width, GPU_TILE_CONTENT_PX);

    let stride = (GPU_TILE_SIZE_PX as usize) * 4;
    let px = |buf: &[u8], gx: usize, gy: usize| -> [u8; 4] {
        let off = gy * stride + gx * 4;
        [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
    };

    for y in 0..16 {
        // Rightmost content of tile 0 (gx = 510 -> doc x = 509) == left guard of tile 1 (gx = 0)
        assert_eq!(px(&t0.rgba8, 510, y + 1), px(&t1.rgba8, 0, y + 1));
        // Right guard of tile 0 (gx = 511 -> doc x = 510) == leftmost content of tile 1 (gx = 1)
        assert_eq!(px(&t0.rgba8, 511, y + 1), px(&t1.rgba8, 1, y + 1));
    }
}

#[test]
fn clipboard_copy_layer_copy_merged_and_paste_undo_redo_work() {
    let doc_store = crate::new_shared_document_store();
    let clip_slot = crate::new_shared_clipboard_slot();
    let mut core = EditorCore::with_options(crate::EditorCoreOptions {
        doc_store: doc_store.clone(),
        clipboard_slot: clip_slot.clone(),
        ..Default::default()
    });
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Clip".to_owned()),
                width: 200,
                height: 120,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    {
        let mut guard = doc_store.write().unwrap();
        let doc = guard.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 20, 40, 30, [20, 180, 240, 255]);
    }

    let (copied, _) =
        crate::copy_active_layer_to_clipboard(&doc_store, &clip_slot, doc_id).unwrap();
    assert_eq!((copied.width, copied.height), (40, 30));

    let paste_resp = core.dispatch_inner(env(
        "2",
        EditorCommand::PasteClipboardLayer {
            name: Some("FromClip".to_owned()),
            offset_x: 0,
            offset_y: 0,
            center_in_canvas: true,
        },
    ));
    assert!(paste_resp.ok, "paste failed: {:?}", paste_resp.error);
    let doc_sum = core.state().active_document().unwrap();
    assert_eq!(doc_sum.layers.len(), 2);
    let pasted = &doc_sum.layers[1];
    assert_eq!(pasted.name, "FromClip");
    assert_eq!(pasted.offset_x, (200 - 40) / 2);
    assert_eq!(pasted.offset_y, (120 - 30) / 2);

    assert!(core.dispatch_inner(env("u", EditorCommand::Undo)).ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 1);
    assert!(core.dispatch_inner(env("r", EditorCommand::Redo)).ok);
    assert_eq!(core.state().active_document().unwrap().layers.len(), 2);

    let merged = crate::copy_merged_document_to_clipboard(&doc_store, &clip_slot, doc_id).unwrap();
    assert_eq!((merged.width, merged.height), (200, 120));
}

#[test]
fn tile_aligned_blitter_matches_pixel_reference_all_modes_masks_and_clipping() {
    use crate::blend::{composite_pixel_straight, composite_rect_layers};
    use crate::tile::TiledMask;

    let all_modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::Difference,
    ];

    for (mi, &mode) in all_modes.iter().enumerate() {
        let mut base = Layer::new_empty_raster(LayerId(1), "Base".to_owned());
        base.meta.offset_x = -13;
        base.meta.offset_y = 7;
        base.raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 300, 300, [180, 90, 45, 200]);

        let mut top = Layer::new_empty_raster(LayerId(2), "Top".to_owned());
        top.meta.blend_mode = mode;
        top.meta.opacity = if mi % 2 == 0 { 1.0 } else { 0.65 };
        top.meta.offset_x = 19;
        top.meta.offset_y = -11;
        top.meta.clipped_to_below = mi % 3 == 0;
        top.raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 280, 280, [40, 210, 160, 185]);
        if mi % 2 == 1 {
            let mut mask = TiledMask::hide_all();
            mask.fill_rect(5, 5, 260, 260, 190);
            top.mask = Some(mask);
            top.meta.mask_enabled = true;
            top.meta.mask_offset_x = 3;
            top.meta.mask_offset_y = -4;
        }

        let layers = vec![base, top];
        let w = 270u32;
        let h = 270u32;
        let mut fast = vec![0u8; (w * h * 4) as usize];
        composite_rect_layers(&layers, Some([24, 30, 38]), 0, 0, w, h, &mut fast);

        // Compute pixel-by-pixel reference using `composite_pixel_straight`
        let mut reference = vec![0u8; (w * h * 4) as usize];
        for px in reference.as_chunks_mut::<4>().0 {
            *px = [24, 30, 38, 255];
        }
        for (idx, layer) in layers.iter().enumerate() {
            let surf = layer.raster_surface().unwrap();
            let clip_base = if layer.meta.clipped_to_below && idx > 0 {
                Some(&layers[0])
            } else {
                None
            };
            for cy in 0..i64::from(h) {
                for cx in 0..i64::from(w) {
                    let src = surf.get_pixel(
                        cx - i64::from(layer.meta.offset_x),
                        cy - i64::from(layer.meta.offset_y),
                    );
                    let mask_a = if layer.meta.mask_enabled {
                        layer
                            .mask
                            .as_ref()
                            .map(|m| {
                                m.get_alpha(
                                    cx - i64::from(layer.meta.mask_offset_x),
                                    cy - i64::from(layer.meta.mask_offset_y),
                                )
                            })
                            .unwrap_or(255)
                    } else {
                        255
                    };
                    let clip_a = if let Some(b) = clip_base {
                        let bs = b.raster_surface().unwrap();
                        let ba = bs.get_pixel(
                            cx - i64::from(b.meta.offset_x),
                            cy - i64::from(b.meta.offset_y),
                        )[3];
                        ((f32::from(ba) / 255.0) * b.meta.opacity * 255.0)
                            .round()
                            .clamp(0.0, 255.0) as u8
                    } else {
                        255
                    };
                    let off = ((cy as usize) * (w as usize) + (cx as usize)) * 4;
                    let dst = [
                        reference[off],
                        reference[off + 1],
                        reference[off + 2],
                        reference[off + 3],
                    ];
                    let res = composite_pixel_straight(
                        dst,
                        src,
                        layer.meta.opacity,
                        mask_a,
                        clip_a,
                        layer.meta.blend_mode,
                    );
                    reference[off..off + 4].copy_from_slice(&res);
                }
            }
        }

        let max_diff = fast
            .iter()
            .zip(reference.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 1,
            "mode {:?} diverged by {} LSB from W3C reference",
            mode,
            max_diff
        );
    }
}

#[test]
fn mipmap_pyramid_lod_native_and_incremental_move_zero_mip_rebuilds() {
    use editor_protocol::DocumentId;

    use crate::compositor::{
        build_level_dims, build_padded_gpu_tile_rgba_snapshot, composite_overview_rgba_snapshot,
        compute_overview_size,
    };

    let mut bg = Layer::new_empty_raster(LayerId(1), "BG".to_owned());
    bg.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 2048, 2048, [60, 110, 180, 255]);
    let mut fg = Layer::new_empty_raster(LayerId(2), "FG".to_owned());
    fg.raster_surface_mut()
        .unwrap()
        .fill_rect(256, 256, 1024, 1024, [240, 80, 60, 220]);

    let mut doc = crate::document::EditorDocument::new(
        DocumentId(42),
        "Large8K".to_owned(),
        None,
        8192,
        8192,
        vec![bg, fg],
        "New",
        16,
        16 * 1024 * 1024,
    );

    let mut cache = CpuCompositeCache::new(64 * 1024 * 1024);
    let ov_size = compute_overview_size(doc.canvas_width, doc.canvas_height);
    assert_eq!(ov_size, [1024, 1024]);

    // First overview build lazily builds mip pyramid at LOD 3 (8192 -> 1024)
    let snap1 = doc.render_snapshot();
    let ov1 = composite_overview_rgba_snapshot(&snap1, &mut cache, ov_size, None).unwrap();
    assert_eq!(ov1.len(), (ov_size[0] * ov_size[1] * 4) as usize);
    let mips_after_first = cache.stats().mip_tiles_built;
    assert!(mips_after_first > 0, "expected lazy mip tiles built");

    // Verify LOD 2 GPU tile renders directly from LOD-2 composite tiles without touching LOD 0
    let level_dims = build_level_dims(doc.canvas_width, doc.canvas_height);
    let gpu_tile =
        build_padded_gpu_tile_rgba_snapshot(&snap1, &mut cache, &level_dims, 2, 0, 0, None)
            .unwrap();
    assert_eq!(gpu_tile.content_width, 510);

    // Move foreground layer -> 0 mipmap rebuilds needed!
    doc.layers[1].meta.offset_x = 512;
    doc.layers[1].meta.offset_y = 256;
    doc.doc_revision += 1;
    cache.invalidate_tiles(doc.id, &[TileCoord::new(0, 0), TileCoord::new(1, 1)]);
    let snap2 = doc.render_snapshot();
    let mips_before_move = cache.stats().mip_tiles_built;
    let ov2 = composite_overview_rgba_snapshot(&snap2, &mut cache, ov_size, None).unwrap();
    assert_eq!(
        cache.stats().mip_tiles_built,
        mips_before_move,
        "MoveLayer must reuse cached layer mipmaps with 0 rebuilds"
    );
    assert_ne!(ov1, ov2);
}

#[test]
fn three_tier_projection_cache_matches_full_stack_with_clipping_and_blend_modes() {
    use editor_protocol::DocumentId;

    use crate::tile::CPU_TILE_SIZE;
    let mut l0 = Layer::new_empty_raster(LayerId(1), "BG".to_owned());
    l0.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 256, 256, [120, 80, 200, 255]);

    let mut l1 = Layer::new_empty_raster(LayerId(2), "Mid1".to_owned());
    l1.meta.blend_mode = BlendMode::Multiply;
    l1.meta.opacity = 0.7;
    l1.raster_surface_mut()
        .unwrap()
        .fill_rect(20, 20, 200, 200, [200, 180, 100, 220]);

    let mut l2 = Layer::new_empty_raster(LayerId(3), "ActiveBase".to_owned());
    l2.raster_surface_mut()
        .unwrap()
        .fill_rect(40, 40, 140, 140, [40, 220, 130, 210]);

    let mut l3 = Layer::new_empty_raster(LayerId(4), "ActiveClippedChild".to_owned());
    l3.meta.clipped_to_below = true;
    l3.meta.blend_mode = BlendMode::Overlay;
    l3.raster_surface_mut()
        .unwrap()
        .fill_rect(60, 60, 160, 160, [250, 90, 40, 200]);

    let mut l4 = Layer::new_empty_raster(LayerId(5), "TopNormal1".to_owned());
    l4.meta.opacity = 0.5;
    l4.raster_surface_mut()
        .unwrap()
        .fill_rect(10, 10, 180, 180, [255, 255, 255, 160]);

    let mut l5 = Layer::new_empty_raster(LayerId(6), "TopNormal2".to_owned());
    l5.meta.opacity = 0.4;
    l5.raster_surface_mut()
        .unwrap()
        .fill_rect(80, 80, 150, 150, [20, 40, 90, 200]);

    let mut doc = crate::document::EditorDocument::new(
        DocumentId(77),
        "ThreeTier".to_owned(),
        None,
        256,
        256,
        vec![l0, l1, l2, l3, l4, l5],
        "New",
        16,
        16 * 1024 * 1024,
    );
    doc.active_layer_id = Some(LayerId(3));

    let mut cache = CpuCompositeCache::new(32 * 1024 * 1024);
    let snap1 = doc.render_snapshot();
    let tile1 = cache.get_or_composite_tile_snapshot_lod(&snap1, 0, TileCoord::new(0, 0));

    let mut ref1 = vec![0u8; CPU_TILE_RGBA_BYTES];
    doc.composite_rect(0, 0, CPU_TILE_SIZE, CPU_TILE_SIZE, &mut ref1);
    let max_diff1 = tile1
        .iter()
        .zip(ref1.iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff1 <= 1,
        "3-tier projection initial pass diverged by {} LSB from full-stack composite",
        max_diff1
    );

    // Now move the active layer and invalidate tile (0,0) -> below & above projection caches hit!
    doc.layers[2].meta.offset_x = 18;
    doc.layers[2].meta.offset_y = -12;
    cache.invalidate_tiles(doc.id, &[TileCoord::new(0, 0)]);

    let snap2 = doc.render_snapshot();
    let tile2 = cache.get_or_composite_tile_snapshot_lod(&snap2, 0, TileCoord::new(0, 0));
    assert!(
        cache.stats().projection_hits >= 1,
        "expected 3-tier projection cache hits on active layer move"
    );

    let mut ref2 = vec![0u8; CPU_TILE_RGBA_BYTES];
    doc.composite_rect(0, 0, CPU_TILE_SIZE, CPU_TILE_SIZE, &mut ref2);
    let max_diff = tile2
        .iter()
        .zip(ref2.iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff <= 1,
        "3-tier projection diverged by {} LSB from full-stack composite",
        max_diff
    );
}

#[test]
fn cooperative_cancellation_aborts_compositing_immediately() {
    use std::sync::atomic::AtomicU64;

    use editor_protocol::DocumentId;

    use crate::compositor::{
        CancelToken, build_level_dims, build_padded_gpu_tile_rgba_snapshot,
        composite_overview_rgba_snapshot, compute_overview_size,
    };

    let mut l0 = Layer::new_empty_raster(LayerId(1), "BG".to_owned());
    l0.raster_surface_mut()
        .unwrap()
        .fill_rect(0, 0, 512, 512, [10, 20, 30, 255]);
    let doc = crate::document::EditorDocument::new(
        DocumentId(88),
        "Cancel".to_owned(),
        None,
        1024,
        1024,
        vec![l0],
        "New",
        16,
        16 * 1024 * 1024,
    );
    let snap = doc.render_snapshot();
    let mut cache = CpuCompositeCache::new(16 * 1024 * 1024);
    let epoch = AtomicU64::new(5);
    let cancelled = CancelToken::new(&epoch, 4);

    let level_dims = build_level_dims(doc.canvas_width, doc.canvas_height);
    assert!(
        build_padded_gpu_tile_rgba_snapshot(
            &snap,
            &mut cache,
            &level_dims,
            0,
            0,
            0,
            Some(cancelled)
        )
        .is_none()
    );
    let ov_size = compute_overview_size(doc.canvas_width, doc.canvas_height);
    assert!(
        composite_overview_rgba_snapshot(&snap, &mut cache, ov_size, Some(cancelled)).is_none()
    );
    assert_eq!(cache.stats().tiles_computed, 0);
}

#[test]
fn tight_pixel_bounds_do_not_overhang_to_256px_tile_edges() {
    // Non-multiple-of-256 image: 1000×700 should report [0, 0, 1000, 700], NOT [0, 0, 1024, 768]
    let rgba = vec![255u8; 1000 * 700 * 4];
    let mut surf = TiledSurface::from_rgba8(1000, 700, &rgba);
    assert_eq!(surf.bounds_px(), Some([0, 0, 1000, 700]));

    // Erasing the bottom-right strip shrinks bounds accurately
    surf.fill_rect(900, 0, 100, 700, [0, 0, 0, 0]);
    assert_eq!(surf.bounds_px(), Some([0, 0, 900, 700]));

    // Single pixel at negative coordinate
    let mut small = TiledSurface::new();
    small.set_pixel(-13, 42, [10, 20, 30, 255]);
    assert_eq!(small.bounds_px(), Some([-13, 42, -12, 43]));
    small.set_pixel(-13, 42, [0, 0, 0, 0]);
    assert_eq!(small.bounds_px(), None);
}

#[test]
fn canvas_background_zero_tile_ram_undo_redo_and_ora_roundtrip() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("BgTest".to_owned()),
                width: 400,
                height: 300,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    assert_eq!(
        core.state().active_document().unwrap().canvas_background,
        None
    );
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .canvas_background_visible
    );

    // Setting solid background allocates 0 raster tiles and composites solid RGB
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetCanvasBackground {
                color: Some([250, 240, 230]),
                visible: true,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        assert_eq!(doc.allocated_tile_count(), 0);
        let mut px = [0u8; 4];
        doc.composite_rect(10, 10, 1, 1, &mut px);
        assert_eq!(px, [250, 240, 230, 255]);
    }

    // Toggling background visibility off yields transparent without losing chosen color
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetCanvasBackground {
                color: Some([250, 240, 230]),
                visible: false,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        assert_eq!(doc.background, Some([250, 240, 230]));
        assert!(!doc.background_visible);
        let mut px = [99u8; 4];
        doc.composite_rect(10, 10, 1, 1, &mut px);
        assert_eq!(px, [0, 0, 0, 0]);
    }

    // Save & reload `.ora` preserves both canvas_background and canvas_background_visible
    let ora_path = std::env::temp_dir().join("photon_canvas_bg_roundtrip.ora");
    let _ = std::fs::remove_file(&ora_path);
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SaveDocument {
                path: Some(ora_path.to_string_lossy().into_owned()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::OpenFile {
                path: ora_path.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let reopened = core.state().active_document().unwrap();
    assert_eq!(reopened.canvas_background, Some([250, 240, 230]));
    assert!(!reopened.canvas_background_visible);
    let _ = std::fs::remove_file(&ora_path);

    // Undo restores previous background visibility on original doc
    assert!(
        core.dispatch_inner(env("6", EditorCommand::SelectDocument { doc_id }))
            .ok
    );
    assert!(core.dispatch_inner(env("7", EditorCommand::Undo)).ok);
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .canvas_background_visible
    );
}

#[test]
fn fit_layer_to_canvas_and_resize_canvas_support_undo_redo() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("FitTest".to_owned()),
                width: 200,
                height: 100,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 400, 400, [40, 120, 220, 255]);
    }

    // Fit 400×400 layer proportionally into 200×100 canvas -> 100×100 centered at x=50, y=0
    assert!(
        core.dispatch_inner(env("2", EditorCommand::FitLayerToCanvas { layer_id }))
            .ok
    );
    let l_after = &core.state().active_document().unwrap().layers[0];
    assert_eq!(l_after.bounds_px, Some([50, 0, 150, 100]));

    // Undo restores original 400×400 layer
    assert!(core.dispatch_inner(env("3", EditorCommand::Undo)).ok);
    let l_undone = &core.state().active_document().unwrap().layers[0];
    assert_eq!(l_undone.bounds_px, Some([0, 0, 400, 400]));

    // Expand canvas to 400×400 and verify Undo
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::ResizeCanvas {
                width: 400,
                height: 400,
                anchor_x: 0.0,
                anchor_y: 0.0,
                background: None,
            },
        ))
        .ok
    );
    let d_resized = core.state().active_document().unwrap();
    assert_eq!((d_resized.width, d_resized.height), (400, 400));
    assert!(core.dispatch_inner(env("5", EditorCommand::Undo)).ok);
    let d_undone = core.state().active_document().unwrap();
    assert_eq!((d_undone.width, d_undone.height), (200, 100));
}

#[test]
fn duplicate_document_cow_shares_tiles_and_preserves_bg_and_guides() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Poster".to_owned()),
                width: 600,
                height: 400,
            },
        ))
        .ok
    );
    let src_id = core.state().active_doc_id.unwrap();
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(src_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 10, 64, 64, [200, 50, 80, 255]);
    }
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetCanvasBackground {
                color: Some([240, 240, 235]),
                visible: true,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddGuide {
                orientation: editor_protocol::GuideOrientation::Vertical,
                position_px: 300.0,
            },
        ))
        .ok
    );

    let before_unique = core
        .doc_store()
        .read()
        .unwrap()
        .compute_ram_metrics()
        .unique_layer_tiles;
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::DuplicateDocument {
                doc_id: Some(src_id),
                title: None,
            },
        ))
        .ok
    );
    let after_unique = core
        .doc_store()
        .read()
        .unwrap()
        .compute_ram_metrics()
        .unique_layer_tiles;
    assert_eq!(
        before_unique, after_unique,
        "CoW duplicate must allocate 0 new tiles"
    );

    let dup = core.state().active_document().unwrap();
    assert_ne!(dup.id, src_id);
    assert_eq!(dup.title, "Poster copy");
    assert_eq!((dup.width, dup.height), (600, 400));
    assert_eq!(dup.canvas_background, Some([240, 240, 235]));
    assert!(dup.canvas_background_visible);
    assert_eq!(dup.guides.len(), 1);
    assert_eq!(dup.guides[0].position_px, 300.0);
    assert!(dup.dirty);
}

// ─────────────────────────── Phase S1: selection engine ───────────────────────────

mod selection_s1 {
    use std::sync::Arc;

    use editor_protocol::{
        DocumentId, EditorCommand, EditorConfig, EditorTool, GuideOrientation, LayerId,
        SelectionMode,
    };

    use super::env;
    use crate::{
        EditorCore, SelectionMask, TileCoord, TiledSurface, apply_masked_write,
        copy_active_layer_to_clipboard, copy_merged_document_to_clipboard,
        new_shared_clipboard_slot,
    };

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn run(core: &mut EditorCore, cmd: EditorCommand) -> fw_protocol::CommandResponse {
        core.dispatch_inner(env("t", cmd))
    }

    fn ok(core: &mut EditorCore, cmd: EditorCommand) {
        let r = run(core, cmd.clone());
        assert!(r.ok, "{cmd:?} failed: {:?}", r.error);
    }

    fn err_code(core: &mut EditorCore, cmd: EditorCommand) -> String {
        let r = run(core, cmd);
        assert!(!r.ok);
        r.error.unwrap().code
    }

    /// New `w×h` doc whose single layer is solid red.
    fn red_doc(w: u32, h: u32) -> (EditorCore, DocumentId, LayerId) {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: None,
                width: w,
                height: h,
            },
        );
        let doc_id = core.state().active_doc_id.unwrap();
        let lid = core.state().active_document().unwrap().layers[0].id;
        {
            let mut store = core.doc_store().write().unwrap();
            let doc = store.get_mut(doc_id).unwrap();
            doc.layers[0]
                .raster_surface_mut()
                .unwrap()
                .fill_rect(0, 0, w, h, RED);
        }
        (core, doc_id, lid)
    }

    fn px(core: &EditorCore, doc_id: DocumentId, layer_idx: usize, x: i32, y: i32) -> [u8; 4] {
        let store = core.doc_store().read().unwrap();
        let l = &store.get(doc_id).unwrap().layers[layer_idx];
        l.raster_surface().unwrap().get_pixel(
            i64::from(x) - i64::from(l.meta.offset_x),
            i64::from(y) - i64::from(l.meta.offset_y),
        )
    }

    fn sel_rect(core: &mut EditorCore, rect: [i32; 4], mode: SelectionMode) {
        ok(
            core,
            EditorCommand::SelectRect {
                rect,
                mode,
                feather_px: 0.0,
            },
        );
    }

    fn with_doc<T>(
        core: &EditorCore,
        id: DocumentId,
        f: impl FnOnce(&crate::EditorDocument) -> T,
    ) -> T {
        let store = core.doc_store().read().unwrap();
        f(store.get(id).unwrap())
    }

    #[test]
    fn select_all_and_empty_selection_allocate_zero_tiles() {
        let (mut core, id, _) = red_doc(16_384, 16_384);
        assert!(core.state().show_selection_edges);
        ok(&mut core, EditorCommand::SelectAll);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.tile_count(), 0);
            assert_eq!(s.bounds_px(), Some([0, 0, 16_384, 16_384]));
            assert!(s.is_rect());
            assert_eq!(s.alpha_at(16_383, 16_383), 255);
            assert_eq!(s.alpha_at(16_384, 0), 0);
            assert_eq!(d.selection_contours().len(), 4);
        });
        let sum = core.state().active_document().unwrap().selection.unwrap();
        assert_eq!(sum.bounds_px, [0, 0, 16_384, 16_384]);
        assert!(sum.is_rect);
        // Rect completely outside canvas + Replace => deselect
        sel_rect(
            &mut core,
            [20_000, 20_000, 21_000, 21_000],
            SelectionMode::Replace,
        );
        assert!(core.state().active_document().unwrap().selection.is_none());
        assert!(core.state().active_document().unwrap().can_reselect);
        with_doc(&core, id, |d| assert!(d.selection_contours().is_empty()));
        // Inverting a full-canvas selection is empty
        ok(&mut core, EditorCommand::SelectAll);
        ok(&mut core, EditorCommand::InvertSelection);
        assert!(core.state().active_document().unwrap().selection.is_none());
        let metrics = core.doc_store().read().unwrap().compute_ram_metrics();
        assert_eq!(metrics.layer_tile_bytes, 16_384u64 * 16_384 * 4);
    }

    #[test]
    fn rect_selection_summary_contours_undo_redo_reselect() {
        let (mut core, id, _) = red_doc(400, 300);
        sel_rect(&mut core, [10, 20, 110, 70], SelectionMode::Replace);
        let s1 = core.state().active_document().unwrap().selection.unwrap();
        assert_eq!(s1.bounds_px, [10, 20, 110, 70]);
        assert!(s1.is_rect);
        let contours = with_doc(&core, id, |d| d.selection_contours());
        assert_eq!(contours.len(), 4);
        let again = with_doc(&core, id, |d| d.selection_contours());
        assert!(
            Arc::ptr_eq(&contours, &again),
            "contours cached by revision"
        );

        // reversed corner order is normalized, clipped to canvas
        sel_rect(&mut core, [500, 400, 350, 250], SelectionMode::Replace);
        let s2 = core.state().active_document().unwrap().selection.unwrap();
        assert_eq!(s2.bounds_px, [350, 250, 400, 300]);
        assert_ne!(s2.revision, s1.revision);
        let c2 = with_doc(&core, id, |d| d.selection_contours());
        assert!(!Arc::ptr_eq(&contours, &c2));

        ok(&mut core, EditorCommand::Undo);
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [10, 20, 110, 70]
        );
        ok(&mut core, EditorCommand::Redo);
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [350, 250, 400, 300]
        );
        ok(&mut core, EditorCommand::Deselect);
        let d = core.state().active_document().unwrap();
        assert!(d.selection.is_none() && d.can_reselect);
        ok(&mut core, EditorCommand::Reselect);
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [350, 250, 400, 300]
        );
        ok(&mut core, EditorCommand::Undo);
        assert!(core.state().active_document().unwrap().selection.is_none());
        // selection edits never dirty the document
        assert!(!core.state().active_document().unwrap().dirty);
    }

    #[test]
    fn ellipse_antialias_and_hard_edges() {
        let aa = SelectionMask::from_ellipse([20, 20, 120, 120], 200, 200, 0.0, true).unwrap();
        let hard = SelectionMask::from_ellipse([20, 20, 120, 120], 200, 200, 0.0, false).unwrap();
        assert_eq!(aa.bounds_px(), Some([20, 20, 120, 120]));
        assert!(!aa.is_rect());
        assert_eq!(aa.alpha_at(70, 70), 255);
        assert_eq!(aa.alpha_at(21, 21), 0, "corner outside the ellipse");
        assert_eq!(aa.alpha_at(10, 70), 0);
        let mut partial = 0;
        let mut area_aa = 0f64;
        let mut area_hard = 0f64;
        for y in 0..200 {
            for x in 0..200 {
                let a = aa.alpha_at(x, y);
                if a != 0 && a != 255 {
                    partial += 1;
                }
                area_aa += f64::from(a) / 255.0;
                let hv = hard.alpha_at(x, y);
                assert!(hv == 0 || hv == 255);
                area_hard += f64::from(hv) / 255.0;
            }
        }
        assert!(
            partial > 40,
            "AA ellipse has partial-coverage edge pixels ({partial})"
        );
        let exact = std::f64::consts::PI * 50.0 * 50.0;
        assert!(
            (area_aa - exact).abs() / exact < 0.01,
            "aa area {area_aa} vs {exact}"
        );
        assert!((area_hard - exact).abs() / exact < 0.02);
        // 4-fold symmetry
        assert_eq!(aa.alpha_at(30, 70), aa.alpha_at(109, 70));
        assert_eq!(aa.alpha_at(70, 30), aa.alpha_at(70, 109));
        // degenerate
        assert!(SelectionMask::from_ellipse([5, 5, 5, 50], 100, 100, 0.0, true).is_none());
    }

    #[test]
    fn large_ellipse_is_sparse_inside_tiles_and_has_closed_contour() {
        let sel = SelectionMask::from_ellipse([0, 0, 1000, 1000], 1000, 1000, 0.0, true).unwrap();
        assert!(sel.tile_count() <= 16);
        let segs = sel.extract_selection_contours(1000, 1000);
        assert!(segs.len() > 1500);
        // Closed loop: every endpoint is shared by exactly two segments.
        let key = |p: [f32; 2]| {
            (
                (p[0] * 1000.0).round() as i64,
                (p[1] * 1000.0).round() as i64,
            )
        };
        let mut deg = std::collections::HashMap::new();
        for (a, b) in &segs {
            *deg.entry(key(*a)).or_insert(0) += 1;
            *deg.entry(key(*b)).or_insert(0) += 1;
        }
        let bad: Vec<_> = deg.iter().filter(|&(_, &n)| n != 2).take(5).collect();
        assert!(
            bad.is_empty(),
            "contour must be a closed loop: {bad:?} of {}",
            deg.len()
        );
        for (a, b) in &segs {
            for p in [a, b] {
                assert!(p[0] >= -0.5 && p[0] <= 1000.5 && p[1] >= -0.5 && p[1] <= 1000.5);
            }
        }
    }

    #[test]
    fn feather_blurs_edge_and_expands_bounds() {
        let sharp = SelectionMask::from_rect([100, 100, 200, 200], 400, 400, 0.0).unwrap();
        let f = SelectionMask::from_rect([100, 100, 200, 200], 400, 400, 10.0).unwrap();
        assert!(!f.is_rect());
        let [bx0, by0, bx1, by1] = f.bounds_px().unwrap();
        assert!(bx0 < 100 && by0 < 100 && bx1 > 200 && by1 > 200);
        assert_eq!(f.alpha_at(150, 150), 255);
        let inside_edge = f.alpha_at(100, 150);
        let outside_edge = f.alpha_at(99, 150);
        assert!(inside_edge > 128 && inside_edge < 255, "{inside_edge}");
        assert!(outside_edge > 0 && outside_edge < 128, "{outside_edge}");
        assert_eq!(f.alpha_at(60, 150), 0);
        // monotonic falloff across the edge
        let mut prev = 0;
        for x in 85..120 {
            let a = f.alpha_at(x, 150);
            assert!(a >= prev);
            prev = a;
        }
        // feathering preserves total coverage (±2 %)
        let sum = |s: &SelectionMask| {
            let mut t = 0u64;
            for y in 0..400 {
                for x in 0..400 {
                    t += u64::from(s.alpha_at(x, y));
                }
            }
            t as f64
        };
        let (a, b) = (sum(&sharp), sum(&f));
        assert!((a - b).abs() / a < 0.02, "{a} vs {b}");
        // feather at the canvas border keeps the edge solid (edge replicate)
        let edge = SelectionMask::from_rect([0, 0, 100, 100], 300, 300, 10.0).unwrap();
        assert_eq!(edge.alpha_at(0, 0), 255);
        assert_eq!(edge.alpha_at(0, 50), 255);
        // FeatherSelection command on an existing rect
        let (mut core, id, _) = red_doc(400, 400);
        sel_rect(&mut core, [100, 100, 200, 200], SelectionMode::Replace);
        ok(
            &mut core,
            EditorCommand::FeatherSelection { radius_px: 8.0 },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert!(!s.is_rect());
            assert!(s.bounds_px().unwrap()[0] < 100);
        });
        ok(&mut core, EditorCommand::Undo);
        with_doc(&core, id, |d| assert!(d.selection().unwrap().is_rect()));
    }

    #[test]
    fn boolean_modes() {
        let (mut core, id, _) = red_doc(300, 300);
        sel_rect(&mut core, [10, 10, 110, 110], SelectionMode::Replace);
        sel_rect(&mut core, [60, 60, 160, 160], SelectionMode::Add);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([10, 10, 160, 160]));
            assert!(!s.is_rect());
            assert_eq!(s.alpha_at(20, 20), 255);
            assert_eq!(s.alpha_at(140, 140), 255);
            assert_eq!(s.alpha_at(140, 20), 0);
        });
        sel_rect(&mut core, [0, 0, 80, 80], SelectionMode::Subtract);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(20, 20), 0);
            assert_eq!(s.alpha_at(79, 79), 0);
            assert_eq!(s.alpha_at(100, 100), 255);
            assert_eq!(s.alpha_at(140, 140), 255);
            assert_eq!(s.alpha_at(100, 20), 255);
        });
        sel_rect(&mut core, [90, 90, 130, 400], SelectionMode::Intersect);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([90, 90, 130, 160]));
            assert_eq!(s.alpha_at(100, 100), 255);
            assert_eq!(s.alpha_at(140, 140), 0);
            assert_eq!(s.alpha_at(100, 89), 0);
        });
        // Intersect of two hard rects stays a hard rect
        sel_rect(&mut core, [0, 0, 100, 100], SelectionMode::Replace);
        sel_rect(&mut core, [50, 50, 200, 200], SelectionMode::Intersect);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert!(s.is_rect());
            assert_eq!(s.bounds_px(), Some([50, 50, 100, 100]));
        });
        // Subtract everything => empty => deselected
        sel_rect(&mut core, [0, 0, 300, 300], SelectionMode::Subtract);
        assert!(core.state().active_document().unwrap().selection.is_none());
        // Add onto SelectAll keeps it pristine (0 tiles)
        ok(&mut core, EditorCommand::SelectAll);
        sel_rect(&mut core, [5, 5, 50, 50], SelectionMode::Add);
        with_doc(&core, id, |d| {
            assert_eq!(d.selection().unwrap().tile_count(), 0)
        });
        // Subtract from SelectAll keeps default-255 sparse storage and tight bounds
        sel_rect(&mut core, [0, 0, 150, 300], SelectionMode::Subtract);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([150, 0, 300, 300]));
            assert_eq!(s.alpha_at(149, 10), 0);
            assert_eq!(s.alpha_at(150, 10), 255);
            assert_eq!(s.alpha_at(299, 299), 255);
            assert_eq!(s.alpha_at(300, 10), 0);
        });
        // Ellipse Add in a second mode
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [0, 0, 100, 100],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [40, 40, 140, 140],
                mode: SelectionMode::Intersect,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(70, 70), 255);
            assert_eq!(s.alpha_at(10, 50), 0);
            assert_eq!(s.alpha_at(130, 130), 0);
        });
    }

    #[test]
    fn invert_and_offset() {
        let (mut core, id, _) = red_doc(300, 200);
        sel_rect(&mut core, [50, 40, 150, 120], SelectionMode::Replace);
        ok(&mut core, EditorCommand::InvertSelection);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([0, 0, 300, 200]));
            assert_eq!(s.alpha_at(100, 80), 0);
            assert_eq!(s.alpha_at(10, 10), 255);
            assert_eq!(s.alpha_at(299, 199), 255);
            assert_eq!(s.alpha_at(300, 10), 0, "outside canvas stays unselected");
            assert!(s.tile_count() <= 2);
            let contours = d.selection_contours();
            assert!(contours.len() > 8);
        });
        ok(&mut core, EditorCommand::InvertSelection);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([50, 40, 150, 120]));
            assert_eq!(s.alpha_at(100, 80), 255);
            assert_eq!(s.alpha_at(10, 10), 0);
        });
        ok(
            &mut core,
            EditorCommand::OffsetSelection { dx: 30, dy: -10 },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([80, 30, 180, 110]));
        });
        // moves past the canvas edge: clipped
        ok(&mut core, EditorCommand::OffsetSelection { dx: 200, dy: 0 });
        with_doc(&core, id, |d| {
            assert_eq!(
                d.selection().unwrap().bounds_px(),
                Some([280, 30, 300, 110])
            );
        });
        // ellipse offset keeps shape
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [10, 10, 90, 70],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        let before: Vec<u8> = with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            (10..90)
                .flat_map(|x| (10..70).map(move |y| (x, y)))
                .map(|(x, y)| s.alpha_at(x, y))
                .collect()
        });
        ok(
            &mut core,
            EditorCommand::OffsetSelection { dx: 137, dy: 55 },
        );
        let after: Vec<u8> = with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            (10..90)
                .flat_map(|x| (10..70).map(move |y| (x + 137, y + 55)))
                .map(|(x, y)| s.alpha_at(x, y))
                .collect()
        });
        assert_eq!(before, after);
        // inverting SelectAll-with-hole then offset keeps working
        ok(&mut core, EditorCommand::SelectAll);
        sel_rect(&mut core, [0, 0, 100, 200], SelectionMode::Subtract);
        ok(&mut core, EditorCommand::OffsetSelection { dx: -50, dy: 0 });
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([50, 0, 250, 200]));
            assert_eq!(s.alpha_at(49, 5), 0);
            assert_eq!(s.alpha_at(50, 5), 255);
            assert_eq!(s.alpha_at(249, 5), 255);
            assert_eq!(s.alpha_at(250, 5), 0);
        });
        // fresh document has nothing to reselect
        let (mut fresh, _, _) = red_doc(50, 50);
        assert_eq!(
            err_code(&mut fresh, EditorCommand::Reselect),
            "nothing_to_reselect"
        );
    }

    #[test]
    fn fill_only_touches_selection_and_never_detaches_untouched_tiles() {
        let (mut core, id, lid) = red_doc(768, 768);
        ok(&mut core, EditorCommand::DuplicateLayer { layer_id: lid });
        // active = duplicate (top); layer 0 shares every tile with it
        let ptrs_before: Vec<(TileCoord, usize)> = with_doc(&core, id, |d| {
            let surf = d.layers[1].raster_surface().unwrap();
            surf.tiles().iter().map(|(c, e)| (*c, e.ptr_id())).collect()
        });
        assert_eq!(ptrs_before.len(), 9);
        // Selection inside tile (0,0) only
        sel_rect(&mut core, [10, 10, 50, 50], SelectionMode::Replace);
        ok(&mut core, EditorCommand::FillSelection { rgba: BLUE });
        with_doc(&core, id, |d| {
            let surf = d.layers[1].raster_surface().unwrap();
            for (c, ptr) in &ptrs_before {
                let now = surf.get_tile(*c).unwrap().ptr_id();
                if *c == TileCoord::new(0, 0) {
                    assert_ne!(now, *ptr, "touched tile detached");
                } else {
                    assert_eq!(now, *ptr, "untouched tile {c:?} must stay shared (0 CoW)");
                }
            }
            // layer 0 completely untouched
            assert_eq!(d.layers[0].raster_surface().unwrap().get_pixel(20, 20), RED);
        });
        assert_eq!(px(&core, id, 1, 20, 20), BLUE);
        assert_eq!(px(&core, id, 1, 9, 20), RED);
        assert_eq!(px(&core, id, 1, 50, 20), RED);
        assert_eq!(px(&core, id, 1, 20, 50), RED);
        assert_eq!(px(&core, id, 1, 49, 49), BLUE);
        // history: 1 tile delta only
        let rec_bytes = with_doc(&core, id, |d| {
            d.history.summaries().last().unwrap().approx_bytes
        });
        assert!(rec_bytes < 3 * crate::CPU_TILE_RGBA_BYTES);
        ok(&mut core, EditorCommand::Undo);
        assert_eq!(px(&core, id, 1, 20, 20), RED);
        ok(&mut core, EditorCommand::Redo);
        assert_eq!(px(&core, id, 1, 20, 20), BLUE);

        // Selection spanning multiple tiles with an ellipse: pixels outside have 0 change
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [100, 100, 600, 500],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: false,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [0, 255, 0, 255],
            },
        );
        let sel = with_doc(&core, id, |d| d.selection().unwrap().clone());
        for y in (0..768).step_by(7) {
            for x in (0..768).step_by(5) {
                let p = px(&core, id, 1, x, y);
                let s = sel.alpha_at(x, y);
                if s == 255 {
                    assert_eq!(p, [0, 255, 0, 255], "inside at {x},{y}");
                } else if s == 0 {
                    let expect = if (10..50).contains(&x) && (10..50).contains(&y) {
                        BLUE
                    } else {
                        RED
                    };
                    assert_eq!(p, expect, "outside at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn feathered_fill_lerps_and_no_selection_fills_canvas() {
        let (mut core, id, _) = red_doc(200, 200);
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [50, 50, 150, 150],
                mode: SelectionMode::Replace,
                feather_px: 12.0,
            },
        );
        let sel = with_doc(&core, id, |d| d.selection().unwrap().clone());
        ok(&mut core, EditorCommand::FillSelection { rgba: BLUE });
        assert_eq!(px(&core, id, 0, 100, 100), BLUE);
        assert_eq!(px(&core, id, 0, 2, 2), RED);
        let (x, y) = (50, 100);
        let s = sel.alpha_at(x, y);
        assert!(s > 0 && s < 255);
        let p = px(&core, id, 0, x, y);
        let expect_b = (f32::from(s) / 255.0 * 255.0).round() as i32;
        assert!(
            (i32::from(p[2]) - expect_b).abs() <= 1,
            "{p:?} vs {expect_b}"
        );
        assert!((i32::from(p[0]) - (255 - expect_b)).abs() <= 1);
        assert_eq!(p[3], 255);

        ok(&mut core, EditorCommand::Deselect);
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [1, 2, 3, 255],
            },
        );
        assert_eq!(px(&core, id, 0, 0, 0), [1, 2, 3, 255]);
        assert_eq!(px(&core, id, 0, 199, 199), [1, 2, 3, 255]);
    }

    #[test]
    fn clear_selection_pixels_trims_tiles() {
        let (mut core, id, _) = red_doc(512, 512);
        sel_rect(&mut core, [0, 0, 256, 512], SelectionMode::Replace);
        ok(&mut core, EditorCommand::ClearSelectionPixels);
        assert_eq!(px(&core, id, 0, 100, 100)[3], 0);
        assert_eq!(px(&core, id, 0, 300, 100), RED);
        with_doc(&core, id, |d| {
            assert_eq!(d.layers[0].tile_count(), 2, "cleared tiles are removed");
        });
        ok(&mut core, EditorCommand::Undo);
        assert_eq!(px(&core, id, 0, 100, 100), RED);
        with_doc(&core, id, |d| assert_eq!(d.layers[0].tile_count(), 4));
    }

    #[test]
    fn layer_interop_blocks_locked_hidden_alpha_lock_and_selection_survives_layer_ops() {
        let (mut core, id, lid) = red_doc(200, 200);
        sel_rect(&mut core, [20, 20, 120, 120], SelectionMode::Replace);

        ok(
            &mut core,
            EditorCommand::SetLayerLocked {
                layer_id: lid,
                locked: true,
            },
        );
        for cmd in [
            EditorCommand::FillSelection { rgba: BLUE },
            EditorCommand::ClearSelectionPixels,
            EditorCommand::LayerViaCut,
        ] {
            assert_eq!(err_code(&mut core, cmd), "layer_locked");
        }
        assert_eq!(px(&core, id, 0, 50, 50), RED);
        ok(
            &mut core,
            EditorCommand::SetLayerLocked {
                layer_id: lid,
                locked: false,
            },
        );

        ok(
            &mut core,
            EditorCommand::SetLayerVisibility {
                layer_id: lid,
                visible: false,
            },
        );
        for cmd in [
            EditorCommand::FillSelection { rgba: BLUE },
            EditorCommand::ClearSelectionPixels,
            EditorCommand::LayerViaCut,
        ] {
            assert_eq!(err_code(&mut core, cmd), "layer_hidden");
        }
        ok(
            &mut core,
            EditorCommand::SetLayerVisibility {
                layer_id: lid,
                visible: true,
            },
        );

        // Selection survives active-layer switch / reorder / visibility changes
        let rev = core
            .state()
            .active_document()
            .unwrap()
            .selection
            .unwrap()
            .revision;
        ok(&mut core, EditorCommand::AddEmptyLayer { name: None });
        let top = core.state().active_document().unwrap().layers[1].id;
        ok(
            &mut core,
            EditorCommand::ReorderLayer {
                layer_id: top,
                new_index: 0,
            },
        );
        ok(
            &mut core,
            EditorCommand::SelectLayers {
                layer_ids: vec![lid],
                active_layer_id: Some(lid),
            },
        );
        let s = core.state().active_document().unwrap().selection.unwrap();
        assert_eq!(s.bounds_px, [20, 20, 120, 120]);
        assert_eq!(s.revision, rev);

        // Alpha lock: transparent pixels untouched, alpha preserved, clear refused
        ok(
            &mut core,
            EditorCommand::SelectLayers {
                layer_ids: vec![top],
                active_layer_id: Some(top),
            },
        );
        {
            let mut store = core.doc_store().write().unwrap();
            let doc = store.get_mut(id).unwrap();
            let l = doc.layers.iter_mut().find(|l| l.meta.id == top).unwrap();
            l.raster_surface_mut()
                .unwrap()
                .set_pixel(30, 30, [10, 20, 30, 128]);
        }
        ok(
            &mut core,
            EditorCommand::SetLayerAlphaLock {
                layer_id: top,
                alpha_lock: true,
            },
        );
        ok(&mut core, EditorCommand::FillSelection { rgba: BLUE });
        let idx = with_doc(&core, id, |d| {
            d.layers.iter().position(|l| l.meta.id == top).unwrap()
        });
        assert_eq!(
            px(&core, id, idx, 30, 30),
            [0, 0, 255, 128],
            "alpha preserved, color replaced"
        );
        assert_eq!(
            px(&core, id, idx, 31, 30),
            [0, 0, 0, 0],
            "transparent pixel untouched"
        );
        with_doc(&core, id, |d| assert_eq!(d.layers[idx].tile_count(), 1));
        assert_eq!(
            err_code(&mut core, EditorCommand::ClearSelectionPixels),
            "layer_alpha_locked"
        );
    }

    #[test]
    fn masked_writer_makes_no_change_outside_selection() {
        let (core, id, _) = red_doc(600, 600);
        let sel = SelectionMask::from_ellipse([100, 100, 500, 400], 600, 600, 6.0, true).unwrap();
        let store = core.doc_store().read().unwrap();
        let layer = &store.get(id).unwrap().layers[0];
        let op = apply_masked_write(layer, Some(&sel), [0, 0, 600, 600], |_, _, _| BLUE)
            .unwrap()
            .unwrap();
        let crate::HistoryOp::TilePixelDelta { tiles, .. } = &op else {
            panic!("expected tile delta");
        };
        assert!(!tiles.is_empty() && tiles.len() <= 4);
        let mut checked = 0;
        for (c, before, after) in tiles {
            let b = before.as_ref().unwrap();
            let a = after.as_ref().unwrap();
            for y in 0..256i32 {
                for x in 0..256i32 {
                    let (cx, cy) = (c.tx * 256 + x, c.ty * 256 + y);
                    if cx >= 600 || cy >= 600 {
                        continue;
                    }
                    let off = ((y * 256 + x) * 4) as usize;
                    let s = sel.alpha_at(cx, cy);
                    if s == 0 {
                        assert_eq!(a.data[off..off + 4], b.data[off..off + 4]);
                        checked += 1;
                    } else if s == 255 {
                        assert_eq!(a.data[off..off + 4], BLUE);
                    }
                }
            }
        }
        assert!(checked > 10_000);
        // empty selection rect => no op at all
        assert!(
            apply_masked_write(layer, Some(&sel), [0, 0, 50, 50], |_, _, _| BLUE)
                .unwrap()
                .is_none()
        );
        // offset layer maps canvas -> local coordinates
        drop(store);
        let mut core = core;
        ok(
            &mut core,
            EditorCommand::MoveLayer {
                layer_id: LayerId(1),
                offset_x: 40,
                offset_y: 30,
                gesture_id: None,
            },
        );
        sel_rect(&mut core, [100, 100, 110, 110], SelectionMode::Replace);
        ok(&mut core, EditorCommand::FillSelection { rgba: BLUE });
        assert_eq!(px(&core, id, 0, 105, 105), BLUE);
        assert_eq!(px(&core, id, 0, 99, 105), RED);
        with_doc(&core, id, |d| {
            let s = d.layers[0].raster_surface().unwrap();
            assert_eq!(s.get_pixel(65, 75), BLUE);
            assert_eq!(s.get_pixel(59, 75), RED);
        });
    }

    #[test]
    fn copy_and_copy_merged_respect_selection() {
        let (mut core, id, _) = red_doc(300, 200);
        let slot = new_shared_clipboard_slot();
        let store = core.doc_store().clone();
        // no selection => full-layer copy
        let (full, _) = copy_active_layer_to_clipboard(&store, &slot, id).unwrap();
        assert_eq!((full.width, full.height), (300, 200));

        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [50, 40, 150, 140],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        let (clip, _) = copy_active_layer_to_clipboard(&store, &slot, id).unwrap();
        assert_eq!((clip.width, clip.height), (100, 100));
        let at = |x: usize, y: usize| clip.rgba8[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4].to_vec();
        assert_eq!(at(50, 50), vec![255, 0, 0, 255]);
        assert_eq!(at(1, 1)[3], 0, "outside the ellipse alpha is 0");
        let edge_partial = (0..100).any(|i| {
            let a = at(i, 10)[3];
            a != 0 && a != 255
        });
        assert!(edge_partial);
        let merged = copy_merged_document_to_clipboard(&store, &slot, id).unwrap();
        assert_eq!((merged.width, merged.height), (100, 100));
        assert_eq!(
            &merged.rgba8[(50 * 100 + 50) * 4..(50 * 100 + 50) * 4 + 4],
            &[255, 0, 0, 255]
        );
        assert_eq!(merged.rgba8[3], 0);
        // after the selection is gone both copy the full image again
        ok(&mut core, EditorCommand::Deselect);
        let full = copy_merged_document_to_clipboard(&store, &slot, id).unwrap();
        assert_eq!((full.width, full.height), (300, 200));
    }

    #[test]
    fn layer_via_copy_and_cut() {
        let (mut core, id, lid) = red_doc(400, 300);
        // no selection: duplicate
        ok(&mut core, EditorCommand::LayerViaCopy);
        assert_eq!(core.state().active_document().unwrap().layers.len(), 2);
        ok(&mut core, EditorCommand::Undo);
        assert_eq!(core.state().active_document().unwrap().layers.len(), 1);
        assert_eq!(
            err_code(&mut core, EditorCommand::LayerViaCut),
            "no_selection"
        );

        sel_rect(&mut core, [100, 50, 300, 250], SelectionMode::Replace);
        ok(&mut core, EditorCommand::LayerViaCopy);
        {
            let d = core.state().active_document().unwrap();
            assert_eq!(d.layers.len(), 2);
            let nl = &d.layers[1];
            assert_eq!((nl.offset_x, nl.offset_y), (100, 50));
            assert_eq!(nl.bounds_px, Some([100, 50, 300, 250]));
            assert_eq!(d.active_layer_id, Some(nl.id));
            assert!(d.selection.is_some());
        }
        assert_eq!(px(&core, id, 1, 150, 100), RED);
        assert_eq!(px(&core, id, 1, 99, 100)[3], 0);
        assert_eq!(px(&core, id, 0, 150, 100), RED, "source untouched by copy");
        ok(&mut core, EditorCommand::Undo);
        assert_eq!(core.state().active_document().unwrap().layers.len(), 1);

        ok(&mut core, EditorCommand::LayerViaCut);
        let cursor_after = core.state().active_document().unwrap().history_cursor;
        {
            let d = core.state().active_document().unwrap();
            assert_eq!(d.layers.len(), 2);
            assert_eq!(d.layers[1].bounds_px, Some([100, 50, 300, 250]));
            assert_eq!(d.active_layer_id, Some(d.layers[1].id));
        }
        assert_eq!(px(&core, id, 0, 150, 100)[3], 0, "source cleared");
        assert_eq!(px(&core, id, 0, 50, 100), RED);
        assert_eq!(px(&core, id, 1, 150, 100), RED);
        // single atomic undo step
        ok(&mut core, EditorCommand::Undo);
        let d = core.state().active_document().unwrap();
        assert_eq!(d.history_cursor, cursor_after - 1);
        assert_eq!(d.layers.len(), 1);
        assert_eq!(d.active_layer_id, Some(lid));
        assert_eq!(px(&core, id, 0, 150, 100), RED);
        ok(&mut core, EditorCommand::Redo);
        assert_eq!(core.state().active_document().unwrap().layers.len(), 2);
        assert_eq!(px(&core, id, 0, 150, 100)[3], 0);

        // Empty region => nothing_to_copy
        ok(
            &mut core,
            EditorCommand::SelectLayers {
                layer_ids: vec![lid],
                active_layer_id: Some(lid),
            },
        );
        sel_rect(&mut core, [120, 70, 200, 200], SelectionMode::Replace);
        assert_eq!(
            err_code(&mut core, EditorCommand::LayerViaCopy),
            "nothing_to_copy"
        );
    }

    #[test]
    fn crop_to_selection_is_atomic_and_shifts_everything() {
        let (mut core, id, lid) = red_doc(400, 300);
        ok(
            &mut core,
            EditorCommand::AddGuide {
                orientation: GuideOrientation::Vertical,
                position_px: 150.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::AddGuide {
                orientation: GuideOrientation::Horizontal,
                position_px: 90.0,
            },
        );
        ok(&mut core, EditorCommand::AddEmptyLayer { name: None });
        let top = core.state().active_document().unwrap().layers[1].id;
        {
            let mut store = core.doc_store().write().unwrap();
            let doc = store.get_mut(id).unwrap();
            doc.layers[1]
                .raster_surface_mut()
                .unwrap()
                .fill_rect(120, 70, 10, 10, BLUE);
        }
        let composite = |core: &EditorCore, x0: i32, y0: i32| {
            with_doc(core, id, |d| {
                let mut out = vec![0u8; 4];
                d.composite_rect(x0, y0, 1, 1, &mut out);
                out
            })
        };
        let before = composite(&core, 125, 75);
        assert_eq!(before, BLUE.to_vec());
        sel_rect(&mut core, [100, 60, 300, 260], SelectionMode::Replace);
        let cursor = core.state().active_document().unwrap().history_cursor;
        ok(&mut core, EditorCommand::CropToSelection);
        {
            let d = core.state().active_document().unwrap();
            assert_eq!((d.width, d.height), (200, 200));
            assert!(d.selection.is_none());
            assert_eq!(d.history_cursor, cursor + 1);
            assert_eq!(d.layers[0].offset_x, -100);
            assert_eq!(d.layers[0].offset_y, -60);
            assert_eq!(d.layers[1].offset_x, -100);
            let g: Vec<f32> = d.guides.iter().map(|g| g.position_px).collect();
            assert_eq!(g, vec![50.0, 30.0]);
        }
        assert_eq!(composite(&core, 25, 15), before);
        ok(&mut core, EditorCommand::Undo);
        {
            let d = core.state().active_document().unwrap();
            assert_eq!((d.width, d.height), (400, 300));
            assert_eq!(d.history_cursor, cursor);
            assert_eq!(d.layers[0].offset_x, 0);
            assert_eq!(d.layers[1].offset_y, 0);
            assert_eq!(d.selection.unwrap().bounds_px, [100, 60, 300, 260]);
            let g: Vec<f32> = d.guides.iter().map(|g| g.position_px).collect();
            assert_eq!(g, vec![150.0, 90.0]);
        }
        assert_eq!(composite(&core, 125, 75), before);
        ok(&mut core, EditorCommand::Redo);
        assert_eq!(core.state().active_document().unwrap().width, 200);
        // no selection => error, full-canvas selection => no-op
        ok(&mut core, EditorCommand::Undo);
        ok(&mut core, EditorCommand::Deselect);
        assert_eq!(
            err_code(&mut core, EditorCommand::CropToSelection),
            "no_selection"
        );
        ok(&mut core, EditorCommand::SelectAll);
        let c = core.state().active_document().unwrap().history_cursor;
        ok(&mut core, EditorCommand::CropToSelection);
        assert_eq!(core.state().active_document().unwrap().history_cursor, c);
        let _ = (lid, top);
    }

    #[test]
    fn crop_canvas_shifts_layers_masks_guides_and_undoes_cleanly() {
        let (mut core, id, lid) = red_doc(400, 300);
        ok(
            &mut core,
            EditorCommand::AddGuide {
                orientation: GuideOrientation::Vertical,
                position_px: 150.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::AddGuide {
                orientation: GuideOrientation::Horizontal,
                position_px: 90.0,
            },
        );
        ok(&mut core, EditorCommand::AddEmptyLayer { name: None });
        let top = core.state().active_document().unwrap().layers[1].id;
        {
            let mut store = core.doc_store().write().unwrap();
            let doc = store.get_mut(id).unwrap();
            doc.layers[1]
                .raster_surface_mut()
                .unwrap()
                .fill_rect(120, 70, 20, 20, BLUE);
        }
        ok(
            &mut core,
            EditorCommand::AddLayerMask {
                layer_id: top,
                mode: editor_protocol::LayerMaskMode::RevealAll,
            },
        );
        ok(
            &mut core,
            EditorCommand::MoveLayerMask {
                layer_id: top,
                offset_x: 15,
                offset_y: 25,
                gesture_id: None,
            },
        );
        sel_rect(&mut core, [80, 50, 200, 180], SelectionMode::Replace);

        let composite = |core: &EditorCore, x0: i32, y0: i32| {
            with_doc(core, id, |d| {
                let mut out = vec![0u8; 4];
                d.composite_rect(x0, y0, 1, 1, &mut out);
                out
            })
        };
        let before = composite(&core, 125, 75);
        assert_eq!(before, BLUE.to_vec());

        // Crop with bounds extending slightly past right/bottom to verify clamping.
        let cursor = core.state().active_document().unwrap().history_cursor;
        ok(
            &mut core,
            EditorCommand::CropCanvas {
                rect: [100, 60, 500, 260],
            },
        );
        {
            let d = core.state().active_document().unwrap();
            assert_eq!((d.width, d.height), (300, 200));
            assert!(d.selection.is_none());
            assert!(d.can_reselect);
            assert_eq!(d.history_cursor, cursor + 1);
            assert_eq!((d.layers[0].offset_x, d.layers[0].offset_y), (-100, -60));
            assert_eq!((d.layers[1].offset_x, d.layers[1].offset_y), (-100, -60));
            assert_eq!(
                (d.layers[1].mask_offset_x, d.layers[1].mask_offset_y),
                (-85, -35)
            );
            let g: Vec<f32> = d.guides.iter().map(|g| g.position_px).collect();
            assert_eq!(g, vec![50.0, 30.0]);
        }
        assert_eq!(composite(&core, 25, 15), before);

        // Undo restores dimensions, layer & mask offsets, guides, and selection.
        ok(&mut core, EditorCommand::Undo);
        {
            let d = core.state().active_document().unwrap();
            assert_eq!((d.width, d.height), (400, 300));
            assert_eq!(d.history_cursor, cursor);
            assert_eq!((d.layers[0].offset_x, d.layers[0].offset_y), (0, 0));
            assert_eq!((d.layers[1].offset_x, d.layers[1].offset_y), (0, 0));
            assert_eq!(
                (d.layers[1].mask_offset_x, d.layers[1].mask_offset_y),
                (15, 25)
            );
            assert_eq!(d.selection.unwrap().bounds_px, [80, 50, 200, 180]);
            let g: Vec<f32> = d.guides.iter().map(|g| g.position_px).collect();
            assert_eq!(g, vec![150.0, 90.0]);
        }
        assert_eq!(composite(&core, 125, 75), before);

        // Redo reapplies crop cleanly.
        ok(&mut core, EditorCommand::Redo);
        {
            let d = core.state().active_document().unwrap();
            assert_eq!((d.width, d.height), (300, 200));
            assert!(d.selection.is_none());
            assert_eq!(
                (d.layers[1].mask_offset_x, d.layers[1].mask_offset_y),
                (-85, -35)
            );
        }

        // Full-canvas crop with no selection is a no-op.
        let c = core.state().active_document().unwrap().history_cursor;
        ok(
            &mut core,
            EditorCommand::CropCanvas {
                rect: [0, 0, 300, 200],
            },
        );
        assert_eq!(core.state().active_document().unwrap().history_cursor, c);

        // Invalid / empty / out-of-bounds rects return invalid_crop_rect.
        for bad in [
            [10, 10, 10, 50],
            [50, 10, 10, 50],
            [10, 50, 50, 10],
            [-50, -50, 0, 0],
            [300, 0, 400, 100],
        ] {
            assert_eq!(
                err_code(&mut core, EditorCommand::CropCanvas { rect: bad }),
                "invalid_crop_rect",
                "expected invalid_crop_rect for {bad:?}"
            );
        }
        let _ = lid;
    }

    #[test]
    fn add_mask_from_selection_with_undo_redo() {
        let (mut core, id, lid) = red_doc(200, 200);
        assert_eq!(
            err_code(
                &mut core,
                EditorCommand::AddMaskFromSelection { layer_id: lid }
            ),
            "no_selection"
        );
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [50, 50, 150, 150],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        ok(
            &mut core,
            EditorCommand::AddMaskFromSelection { layer_id: lid },
        );
        let composite = |core: &EditorCore, x: i32, y: i32| {
            with_doc(core, id, |d| {
                let mut out = vec![0u8; 4];
                d.composite_rect(x, y, 1, 1, &mut out);
                out
            })
        };
        assert!(core.state().active_document().unwrap().layers[0].has_mask);
        assert_eq!(composite(&core, 100, 100), RED.to_vec());
        assert_eq!(
            composite(&core, 5, 5)[3],
            0,
            "outside selection hidden by mask"
        );
        assert_eq!(
            err_code(
                &mut core,
                EditorCommand::AddMaskFromSelection { layer_id: lid }
            ),
            "layer_has_mask"
        );
        ok(&mut core, EditorCommand::Undo);
        assert!(!core.state().active_document().unwrap().layers[0].has_mask);
        assert_eq!(composite(&core, 5, 5), RED.to_vec());
        ok(&mut core, EditorCommand::Redo);
        assert_eq!(composite(&core, 5, 5)[3], 0);
        // Select All => reveal-all mask with 0 tiles
        ok(&mut core, EditorCommand::RemoveLayerMask { layer_id: lid });
        ok(&mut core, EditorCommand::SelectAll);
        ok(
            &mut core,
            EditorCommand::AddMaskFromSelection { layer_id: lid },
        );
        with_doc(&core, id, |d| {
            assert_eq!(d.layers[0].mask.as_ref().unwrap().tile_count(), 0);
        });
        assert_eq!(composite(&core, 5, 5), RED.to_vec());
    }

    #[test]
    fn mask_respects_moved_layer_mask_offset() {
        let (mut core, id, lid) = red_doc(200, 200);
        ok(
            &mut core,
            EditorCommand::MoveLayer {
                layer_id: lid,
                offset_x: 30,
                offset_y: 0,
                gesture_id: None,
            },
        );
        sel_rect(&mut core, [80, 80, 120, 120], SelectionMode::Replace);
        ok(
            &mut core,
            EditorCommand::AddMaskFromSelection { layer_id: lid },
        );
        with_doc(&core, id, |d| {
            let mut inside = vec![0u8; 4];
            let mut outside = vec![0u8; 4];
            d.composite_rect(100, 100, 1, 1, &mut inside);
            d.composite_rect(130, 100, 1, 1, &mut outside);
            assert_eq!(inside, RED.to_vec());
            assert_eq!(outside[3], 0);
        });
    }

    #[test]
    fn load_selection_from_layer_modes() {
        let (mut core, id, lid) = red_doc(300, 300);
        {
            let mut store = core.doc_store().write().unwrap();
            let doc = store.get_mut(id).unwrap();
            let surf = doc.layers[0].raster_surface_mut().unwrap();
            *surf = TiledSurface::new();
            surf.fill_rect(40, 50, 60, 70, RED);
            surf.set_pixel(200, 200, [1, 2, 3, 128]);
        }
        ok(
            &mut core,
            EditorCommand::LoadSelectionFromLayer {
                layer_id: lid,
                mode: SelectionMode::Replace,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([40, 50, 201, 201]));
            assert_eq!(s.alpha_at(50, 60), 255);
            assert_eq!(s.alpha_at(200, 200), 128);
            assert_eq!(s.alpha_at(150, 150), 0);
        });
        sel_rect(&mut core, [0, 0, 70, 300], SelectionMode::Intersect);
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([40, 50, 70, 120]));
        });
        // transparent layer => selection_empty
        ok(&mut core, EditorCommand::AddEmptyLayer { name: None });
        let top = core.state().active_document().unwrap().layers[1].id;
        assert_eq!(
            err_code(
                &mut core,
                EditorCommand::LoadSelectionFromLayer {
                    layer_id: top,
                    mode: SelectionMode::Replace
                }
            ),
            "selection_empty"
        );
    }

    #[test]
    fn tool_gating_and_toggle_edges() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::SetActiveTool {
                tool: EditorTool::SelectRect,
            },
        );
        ok(
            &mut core,
            EditorCommand::SetActiveTool {
                tool: EditorTool::SelectEllipse,
            },
        );
        assert_eq!(core.state().active_tool, EditorTool::SelectEllipse);
        for t in [
            EditorTool::SelectLasso,
            EditorTool::SelectPolyLasso,
            EditorTool::SelectMagneticLasso,
            EditorTool::SelectMagicWand,
            EditorTool::Crop,
            EditorTool::Brush,
            EditorTool::Eraser,
            EditorTool::Eyedropper,
            EditorTool::Shape,
            EditorTool::Pen,
            EditorTool::PathSelect,
            EditorTool::PaintBucket,
            EditorTool::Gradient,
        ] {
            ok(&mut core, EditorCommand::SetActiveTool { tool: t });
            assert_eq!(core.state().active_tool, t);
        }
        assert!(core.state().show_selection_edges);
        ok(&mut core, EditorCommand::ToggleSelectionEdges);
        assert!(!core.state().show_selection_edges);
        // no document => selection commands fail cleanly
        assert_eq!(
            err_code(&mut core, EditorCommand::SelectAll),
            "no_active_document"
        );
    }

    #[test]
    fn selection_history_budget_counts_masks_once() {
        let (mut core, id, _) = red_doc(1024, 1024);
        for i in 0..5 {
            ok(
                &mut core,
                EditorCommand::SelectEllipse {
                    rect: [10 + i, 10, 900, 900],
                    mode: SelectionMode::Replace,
                    feather_px: 0.0,
                    anti_alias: true,
                },
            );
        }
        with_doc(&core, id, |d| {
            assert!(d.history.can_undo());
            assert!(d.history.summaries().len() >= 6);
        });
        let metrics = core.doc_store().read().unwrap().compute_ram_metrics();
        assert!(metrics.undo_bytes > 0);
    }

    #[test]
    fn select_polygon_aa_feather_and_boolean_modes() {
        let (mut core, id, _) = red_doc(128, 128);
        // Right triangle (10,10) -> (110,10) -> (10,110)
        ok(
            &mut core,
            EditorCommand::SelectPolygon {
                points: vec![[10.0, 10.0], [110.0, 10.0], [10.0, 110.0]],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(20, 20), 255);
            assert_eq!(s.alpha_at(100, 100), 0);
            // Hypotenuse passes through (60, 60): anti-aliased edge pixel should be partial (1..=254)
            let edge_a = s.alpha_at(59, 60);
            assert!(
                edge_a > 0 && edge_a < 255,
                "expected AA hypotenuse pixel in 1..254, got {edge_a}"
            );
        });
        // Hard edge (anti_alias = false) produces only 0 or 255
        ok(
            &mut core,
            EditorCommand::SelectPolygon {
                points: vec![[10.0, 10.0], [110.0, 10.0], [10.0, 110.0]],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: false,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            for y in 10..110 {
                for x in 10..110 {
                    let a = s.alpha_at(x, y);
                    assert!(a == 0 || a == 255, "hard polygon must be binary, got {a}");
                }
            }
        });
        // Add a second triangle in the bottom-right corner
        ok(
            &mut core,
            EditorCommand::SelectPolygon {
                points: vec![[110.0, 110.0], [70.0, 110.0], [110.0, 70.0]],
                mode: SelectionMode::Add,
                feather_px: 0.0,
                anti_alias: false,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(20, 20), 255);
            assert_eq!(s.alpha_at(100, 100), 255);
        });
    }

    #[test]
    fn select_magic_wand_contiguous_global_and_sample_all_layers() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("Wand".to_owned()),
                width: 64,
                height: 64,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        // Paint two separated blue squares on layer 1: [4..20, 4..20] and [40..56, 40..56]
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [4, 4, 20, 20],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [20, 80, 220, 255],
            },
        );
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [40, 40, 56, 56],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [25, 85, 225, 255],
            },
        );
        ok(&mut core, EditorCommand::Deselect);

        // Contiguous Magic Wand on first square should NOT select second square
        ok(
            &mut core,
            EditorCommand::SelectMagicWand {
                seed_px: [10, 10],
                tolerance: 15,
                contiguous: true,
                sample_all_layers: false,
                anti_alias: false,
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(10, 10), 255);
            assert_eq!(s.alpha_at(48, 48), 0);
            assert_eq!(s.bounds_px(), Some([4, 4, 20, 20]));
        });

        // Non-contiguous Magic Wand should select BOTH squares
        ok(
            &mut core,
            EditorCommand::SelectMagicWand {
                seed_px: [10, 10],
                tolerance: 15,
                contiguous: false,
                sample_all_layers: false,
                anti_alias: false,
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.alpha_at(10, 10), 255);
            assert_eq!(s.alpha_at(48, 48), 255);
            assert_eq!(s.alpha_at(30, 30), 0);
        });

        // Add empty layer 2 on top; sample_all_layers = true still sees blue square below
        ok(
            &mut core,
            EditorCommand::AddEmptyLayer {
                name: Some("Top".to_owned()),
            },
        );
        ok(
            &mut core,
            EditorCommand::SelectMagicWand {
                seed_px: [10, 10],
                tolerance: 10,
                contiguous: true,
                sample_all_layers: true,
                anti_alias: false,
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        with_doc(&core, id, |d| {
            let s = d.selection().unwrap();
            assert_eq!(s.bounds_px(), Some([4, 4, 20, 20]));
        });
    }

    #[test]
    fn expand_and_contract_selection_rect_and_ellipse_undo() {
        let (mut core, id, _) = red_doc(128, 128);
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [30, 30, 70, 70],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(&mut core, EditorCommand::ExpandSelection { radius_px: 5 });
        with_doc(&core, id, |d| {
            assert_eq!(d.selection_bounds(), Some([25, 25, 75, 75]));
        });
        ok(
            &mut core,
            EditorCommand::ContractSelection { radius_px: 10 },
        );
        with_doc(&core, id, |d| {
            assert_eq!(d.selection_bounds(), Some([35, 35, 65, 65]));
        });
        ok(&mut core, EditorCommand::Undo);
        with_doc(&core, id, |d| {
            assert_eq!(d.selection_bounds(), Some([25, 25, 75, 75]));
        });

        // Non-rect (ellipse) circular EDT expand & contract
        ok(
            &mut core,
            EditorCommand::SelectEllipse {
                rect: [40, 40, 80, 80],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        );
        ok(&mut core, EditorCommand::ExpandSelection { radius_px: 6 });
        with_doc(&core, id, |d| {
            let b = d.selection_bounds().unwrap();
            assert!(
                b[0] <= 35 && b[2] >= 85 && b[1] <= 35 && b[3] >= 85,
                "expanded bounds {b:?}"
            );
        });
        ok(&mut core, EditorCommand::ContractSelection { radius_px: 6 });
        with_doc(&core, id, |d| {
            let b = d.selection_bounds().unwrap();
            assert!(
                b[0] >= 39 && b[2] <= 81 && b[1] >= 39 && b[3] <= 81,
                "contracted bounds {b:?}"
            );
        });
    }

    #[test]
    fn magnetic_lasso_snaps_to_high_contrast_edge() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("Mag".to_owned()),
                width: 120,
                height: 120,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        // Paint a sharp high-contrast white square [30..90, 30..90] on transparent background
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [30, 30, 90, 90],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [255, 255, 255, 255],
            },
        );
        ok(&mut core, EditorCommand::Deselect);

        // Ask magnetic snapper to route from (36, 30) to (84, 30) with slightly offset endpoints (36, 34) -> (84, 34)
        // The high-contrast top edge sits at y = 30, within width = 12 px; midpoint should pull toward y = 30.
        with_doc(&core, id, |d| {
            let pts = crate::snap_magnetic_segment(d, [36.0, 34.0], [84.0, 34.0], 12, 10, false);
            assert!(pts.len() >= 2);
            let min_y = pts.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            assert!(
                min_y <= 32.0,
                "expected magnetic path to pull toward sharp edge y=30, got min_y={min_y} ({pts:?})"
            );
        });
    }

    #[test]
    fn quick_mask_toggle_and_rubylith_sampling() {
        let mut core = EditorCore::new(EditorConfig::default());
        assert!(!core.state().quick_mask_mode);
        ok(&mut core, EditorCommand::ToggleQuickMask);
        assert!(core.state().quick_mask_mode);
        ok(&mut core, EditorCommand::ToggleQuickMask);
        assert!(!core.state().quick_mask_mode);

        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("QM".to_owned()),
                width: 100,
                height: 100,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [20, 20, 80, 80],
                mode: SelectionMode::Replace,
                feather_px: 4.0,
            },
        );
        with_doc(&core, id, |d| {
            let sel = d.selection().unwrap();
            let (tw, th, rgba) = sel.sample_quick_mask_rgba(100, 100, 100);
            assert_eq!((tw, th), (100, 100));
            let px = |x: usize, y: usize| {
                let o = (y * 100 + x) * 4;
                [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
            };
            // Inside selection center: transparent rubylith (alpha 0)
            assert_eq!(px(50, 50)[3], 0);
            // Far outside selection: full rubylith tint [220, 32, 32, 130]
            assert_eq!(px(2, 2), [220, 32, 32, 130]);
            // On feathered boundary: partial alpha
            let edge_a = px(20, 50)[3];
            assert!(
                edge_a > 0 && edge_a < 130,
                "expected partial feather alpha, got {edge_a}"
            );
        });
    }

    #[test]
    fn paste_into_selection_creates_masked_layer_and_atomic_undo() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("PasteInto".to_owned()),
                width: 120,
                height: 100,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        let clip_slot = core.clipboard_slot.clone();
        // Prepare a 100x80 solid green image in clipboard slot
        assert!(crate::set_shared_clipboard_rgba8(
            &clip_slot,
            100,
            80,
            [20u8, 210, 60, 255].repeat(100 * 80),
        ));

        // Without selection, PasteIntoSelection must fail with no_selection
        let resp = core.dispatch_inner(env(
            "no-sel",
            EditorCommand::PasteIntoSelection {
                name: Some("Into".to_owned()),
            },
        ));
        assert!(!resp.ok);
        assert_eq!(
            resp.error.as_ref().map(|e| e.code.as_str()),
            Some("no_selection")
        );

        // Select [20, 20, 80, 70] and Paste Into
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [20, 20, 80, 70],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::PasteIntoSelection {
                name: Some("Into".to_owned()),
            },
        );
        let doc_sum = core.state().active_document().unwrap();
        assert_eq!(doc_sum.layers.len(), 2);
        assert!(doc_sum.selection.is_none());
        let pasted = &doc_sum.layers[1];
        assert_eq!(pasted.name, "Into");
        assert!(pasted.has_mask);
        assert!(pasted.mask_enabled);

        // Composited canvas must show green inside [20..80, 20..70] and transparent outside
        with_doc(&core, id, |d| {
            let mut buf = vec![0u8; 120 * 100 * 4];
            crate::blend::composite_rect_layers(
                &d.layers,
                d.effective_background(),
                0,
                0,
                120,
                100,
                &mut buf,
            );
            let px = |x: usize, y: usize| {
                let o = (y * 120 + x) * 4;
                [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
            };
            assert_eq!(px(50, 45), [20, 210, 60, 255]);
            assert_eq!(px(5, 5)[3], 0);
            assert_eq!(px(95, 85)[3], 0);
        });

        // Single Undo removes the pasted layer AND restores the selection
        ok(&mut core, EditorCommand::Undo);
        let doc_sum = core.state().active_document().unwrap();
        assert_eq!(doc_sum.layers.len(), 1);
        assert_eq!(doc_sum.selection.unwrap().bounds_px, [20, 20, 80, 70]);

        // Redo restores the masked layer and clears selection again
        ok(&mut core, EditorCommand::Redo);
        let doc_sum = core.state().active_document().unwrap();
        assert_eq!(doc_sum.layers.len(), 2);
        assert!(doc_sum.layers[1].has_mask);
        assert!(doc_sum.selection.is_none());
    }

    #[test]
    fn move_selected_pixels_coalesces_gesture_preserves_outside_and_undos() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("FloatMove".to_owned()),
                width: 100,
                height: 100,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        // Fill whole canvas red
        ok(&mut core, EditorCommand::SelectAll);
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [200, 40, 40, 255],
            },
        );
        // Select [10..30, 10..30] and fill blue
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [10, 10, 30, 30],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [30, 80, 240, 255],
            },
        );
        let hist_before = core.state().active_document().unwrap().history.len();

        // Coalesced 2-step drag: (+15, +10) then (+10, +5) => total (+25, +15)
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: 15,
                dy: 10,
                gesture_id: Some("drag-1".to_owned()),
            },
        );
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: 10,
                dy: 5,
                gesture_id: Some("drag-1".to_owned()),
            },
        );

        let doc_sum = core.state().active_document().unwrap();
        // Must coalesce into 1 history entry
        assert_eq!(doc_sum.history.len(), hist_before + 1);
        assert_eq!(doc_sum.selection.unwrap().bounds_px, [35, 25, 55, 45]);

        with_doc(&core, id, |d| {
            let surf = d.layers[0].raster_surface().unwrap();
            // Destination has moved blue pixels
            assert_eq!(surf.get_pixel(45, 35), [30, 80, 240, 255]);
            // Source hole was cleared
            assert_eq!(surf.get_pixel(15, 15)[3], 0);
            // Outside pixels completely untouched (still red)
            assert_eq!(surf.get_pixel(5, 5), [200, 40, 40, 255]);
            assert_eq!(surf.get_pixel(80, 80), [200, 40, 40, 255]);
            // Intermediate drag position (25, 20) was NOT left with a trail
            assert_eq!(surf.get_pixel(25, 20)[3], 0);
        });

        // Single Undo restores original blue square, red destination, and original selection
        ok(&mut core, EditorCommand::Undo);
        let doc_sum = core.state().active_document().unwrap();
        assert_eq!(doc_sum.selection.unwrap().bounds_px, [10, 10, 30, 30]);
        with_doc(&core, id, |d| {
            let surf = d.layers[0].raster_surface().unwrap();
            assert_eq!(surf.get_pixel(15, 15), [30, 80, 240, 255]);
            assert_eq!(surf.get_pixel(45, 35), [200, 40, 40, 255]);
        });

        // Locked layer blocks MoveSelectedPixels
        let lid = core.state().active_document().unwrap().layers[0].id;
        ok(
            &mut core,
            EditorCommand::SetLayerLocked {
                layer_id: lid,
                locked: true,
            },
        );
        let locked_resp = core.dispatch_inner(env(
            "locked",
            EditorCommand::MoveSelectedPixels {
                dx: 5,
                dy: 5,
                gesture_id: None,
            },
        ));
        assert!(!locked_resp.ok);
        assert_eq!(
            locked_resp.error.as_ref().map(|e| e.code.as_str()),
            Some("layer_locked")
        );
    }

    #[test]
    fn save_load_delete_selection_and_ora_roundtrip() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("SavedSel".to_owned()),
                width: 120,
                height: 100,
            },
        );
        // Select [10, 10, 50, 50] and save as "Box A"
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [10, 10, 50, 50],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::SaveSelection {
                name: "Box A".to_owned(),
                overwrite_id: None,
                mode: SelectionMode::Replace,
            },
        );
        let saved = core
            .state()
            .active_document()
            .unwrap()
            .saved_selections
            .clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Box A");
        assert_eq!(saved[0].bounds_px, [10, 10, 50, 50]);
        let ch_id = saved[0].id;

        // Combine [40, 40, 80, 80] into "Box A" via Add
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [40, 40, 80, 80],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::SaveSelection {
                name: "Box A+B".to_owned(),
                overwrite_id: Some(ch_id),
                mode: SelectionMode::Add,
            },
        );
        let saved2 = core
            .state()
            .active_document()
            .unwrap()
            .saved_selections
            .clone();
        assert_eq!(saved2.len(), 1);
        assert_eq!(saved2[0].name, "Box A+B");
        assert_eq!(saved2[0].bounds_px, [10, 10, 80, 80]);

        // Deselect, then LoadSavedSelection with invert=false -> bounds [10, 10, 80, 80]
        ok(&mut core, EditorCommand::Deselect);
        assert!(core.state().active_document().unwrap().selection.is_none());
        ok(
            &mut core,
            EditorCommand::LoadSavedSelection {
                id: ch_id,
                mode: SelectionMode::Replace,
                invert: false,
            },
        );
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [10, 10, 80, 80]
        );

        // LoadSavedSelection with invert=true -> covers full canvas [0, 0, 120, 100]
        ok(
            &mut core,
            EditorCommand::LoadSavedSelection {
                id: ch_id,
                mode: SelectionMode::Replace,
                invert: true,
            },
        );
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [0, 0, 120, 100]
        );

        // Save to .ora and reopen -> saved selection survives roundtrip!
        let ora_path = std::env::temp_dir().join(format!(
            "photon-saved-sel-roundtrip-{}.ora",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&ora_path);
        ok(
            &mut core,
            EditorCommand::SaveDocument {
                path: Some(ora_path.to_string_lossy().into_owned()),
            },
        );
        ok(
            &mut core,
            EditorCommand::OpenFile {
                path: ora_path.to_string_lossy().into_owned(),
            },
        );
        let _ = std::fs::remove_file(&ora_path);
        let reopened = core.state().active_document().unwrap();
        assert_eq!(reopened.saved_selections.len(), 1);
        assert_eq!(reopened.saved_selections[0].name, "Box A+B");
        assert_eq!(reopened.saved_selections[0].bounds_px, [10, 10, 80, 80]);

        // Delete saved selection
        let reopened_id = reopened.saved_selections[0].id;
        ok(
            &mut core,
            EditorCommand::DeleteSavedSelection { id: reopened_id },
        );
        assert!(
            core.state()
                .active_document()
                .unwrap()
                .saved_selections
                .is_empty()
        );
    }

    #[test]
    fn floating_move_persists_across_drags_and_edge_excursions_until_deselect() {
        let mut core = EditorCore::new(EditorConfig::default());
        ok(
            &mut core,
            EditorCommand::NewDocument {
                title: Some("PersistFloat".to_owned()),
                width: 100,
                height: 100,
            },
        );
        let id = core.state().active_doc_id.unwrap();
        // Fill entire canvas red
        ok(&mut core, EditorCommand::SelectAll);
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [200, 40, 40, 255],
            },
        );
        // Select [20..40, 20..40] and fill blue
        ok(
            &mut core,
            EditorCommand::SelectRect {
                rect: [20, 20, 40, 40],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        );
        ok(
            &mut core,
            EditorCommand::FillSelection {
                rgba: [30, 80, 240, 255],
            },
        );

        // Drag 1: (+30, 0) -> [50..70, 20..40]
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: 30,
                dy: 0,
                gesture_id: Some("drag-1".to_owned()),
            },
        );
        // Drag 2 (new gesture after mouse release): (+20, +20) -> [70..90, 40..60]
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: 20,
                dy: 20,
                gesture_id: Some("drag-2".to_owned()),
            },
        );
        with_doc(&core, id, |d| {
            let surf = d.layers[0].raster_surface().unwrap();
            // Intermediate stop (60, 30) must STILL be red (not carved out!)
            assert_eq!(surf.get_pixel(60, 30), [200, 40, 40, 255]);
            // Original lifted hole (30, 30) is transparent
            assert_eq!(surf.get_pixel(30, 30)[3], 0);
            // Current destination (80, 50) is blue
            assert_eq!(surf.get_pixel(80, 50), [30, 80, 240, 255]);
        });

        // Drag 3: push past right canvas edge (+25, 0) -> [95..115, 40..60] (clipped to 95..100)
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: 25,
                dy: 0,
                gesture_id: Some("drag-3".to_owned()),
            },
        );
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [95, 40, 100, 60]
        );

        // Drag 4: pull back inside (-45, 0) -> [50..70, 40..60] must NOT be cropped!
        ok(
            &mut core,
            EditorCommand::MoveSelectedPixels {
                dx: -45,
                dy: 0,
                gesture_id: Some("drag-4".to_owned()),
            },
        );
        assert_eq!(
            core.state()
                .active_document()
                .unwrap()
                .selection
                .unwrap()
                .bounds_px,
            [50, 40, 70, 60]
        );
        with_doc(&core, id, |d| {
            let surf = d.layers[0].raster_surface().unwrap();
            // Right half of the floating block (which went off-canvas in Drag 3) is intact!
            assert_eq!(surf.get_pixel(68, 50), [30, 80, 240, 255]);
            // Previous intermediate stop (80, 50) is restored to red!
            assert_eq!(surf.get_pixel(80, 50), [200, 40, 40, 255]);
        });

        // Deselect commits permanently
        ok(&mut core, EditorCommand::Deselect);
        with_doc(&core, id, |d| {
            let surf = d.layers[0].raster_surface().unwrap();
            assert_eq!(surf.get_pixel(68, 50), [30, 80, 240, 255]);
            assert_eq!(surf.get_pixel(80, 50), [200, 40, 40, 255]);
            assert_eq!(surf.get_pixel(30, 30)[3], 0);
        });
    }
}

#[test]
fn layer_mask_modes_cow_and_undo_redo() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Masks".to_owned()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let l0 = core.state().active_document().unwrap().layers[0].id;

    // RevealSelection & HideSelection fail without selection
    let err1 = core.dispatch_inner(env(
        "2",
        EditorCommand::AddLayerMask {
            layer_id: l0,
            mode: LayerMaskMode::RevealSelection,
        },
    ));
    assert!(!err1.ok);
    assert_eq!(err1.error.unwrap().code, "no_selection");

    let err2 = core.dispatch_inner(env(
        "3",
        EditorCommand::AddLayerMask {
            layer_id: l0,
            mode: LayerMaskMode::HideSelection,
        },
    ));
    assert!(!err2.ok);
    assert_eq!(err2.error.unwrap().code, "no_selection");

    // HideAll allocates 0 tiles!
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::AddLayerMask {
                layer_id: l0,
                mode: LayerMaskMode::HideAll,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.tile_count(), 0);
        assert_eq!(mask.default_value(), 0);
        assert_eq!(mask.get_alpha(10, 10), 0);
    }

    // Invert 0-byte HideAll -> 0-byte RevealAll
    assert!(
        core.dispatch_inner(env("5", EditorCommand::InvertLayerMask { layer_id: l0 }))
            .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.tile_count(), 0);
        assert_eq!(mask.default_value(), 255);
        assert_eq!(mask.get_alpha(10, 10), 255);
    }

    // Undo invert -> back to HideAll; Undo add -> no mask
    assert!(core.dispatch_inner(env("6", EditorCommand::Undo)).ok);
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.default_value(), 0);
    }
    assert!(core.dispatch_inner(env("7", EditorCommand::Undo)).ok);
    assert!(!core.state().active_document().unwrap().layers[0].has_mask);

    // Select [10..30, 10..30] and test HideSelection
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::SelectRect {
                rect: [10, 10, 30, 30],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::AddLayerMask {
                layer_id: l0,
                mode: LayerMaskMode::HideSelection,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.default_value(), 255);
        assert_eq!(mask.get_alpha(20, 20), 0);
        assert_eq!(mask.get_alpha(5, 5), 255);
    }

    // LoadSelectionFromMask replaces selection with inverted region (outside [10..30, 10..30])
    assert!(
        core.dispatch_inner(env(
            "10",
            EditorCommand::LoadSelectionFromMask {
                layer_id: l0,
                mode: editor_protocol::SelectionMode::Replace,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let sel = store.get(doc_id).unwrap().selection().unwrap();
        assert_eq!(sel.alpha_at(20, 20), 0);
        assert_eq!(sel.alpha_at(5, 5), 255);
    }
}

#[test]
fn add_layer_with_options_clipping_and_solo_visibility() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Opts".to_owned()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let l0 = core.state().active_document().unwrap().layers[0].id;

    // Cannot clip bottom layer
    let clip_err = core.dispatch_inner(env(
        "2",
        EditorCommand::SetLayerClipped {
            layer_id: l0,
            clipped: true,
        },
    ));
    assert!(!clip_err.ok);
    assert_eq!(clip_err.error.unwrap().code, "cannot_clip_bottom_layer");

    // AddLayerWithOptions inserts above active layer with specified properties
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddLayerWithOptions {
                name: Some("Shade".to_owned()),
                blend_mode: BlendMode::Multiply,
                opacity: 0.6,
                clipped_to_below: true,
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    assert_eq!(doc.layers.len(), 2);
    let l1 = doc.layers[1].id;
    assert_eq!(doc.layers[1].name, "Shade");
    assert_eq!(doc.layers[1].blend_mode, BlendMode::Multiply);
    assert!((doc.layers[1].opacity - 0.6).abs() < 1e-5);
    assert!(doc.layers[1].clipped_to_below);

    // Add a 3rd layer
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::AddEmptyLayer {
                name: Some("Top".to_owned()),
            },
        ))
        .ok
    );

    // Solo l1 -> only l1 visible
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::SoloLayerVisibility { layer_id: l1 }
        ))
        .ok
    );
    let layers = &core.state().active_document().unwrap().layers;
    assert!(!layers[0].visible);
    assert!(layers[1].visible);
    assert!(!layers[2].visible);

    // Solo l1 again -> all layers visible
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SoloLayerVisibility { layer_id: l1 }
        ))
        .ok
    );
    let layers = &core.state().active_document().unwrap().layers;
    assert!(layers[0].visible && layers[1].visible && layers[2].visible);

    // Undo restores solo state in 1 step
    assert!(core.dispatch_inner(env("7", EditorCommand::Undo)).ok);
    let layers = &core.state().active_document().unwrap().layers;
    assert!(!layers[0].visible && layers[1].visible && !layers[2].visible);
}

#[test]
fn apply_transfer_move_coalesce_and_mask_target_editing() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("MaskEdit".to_owned()),
                width: 100,
                height: 100,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let l0 = core.state().active_document().unwrap().layers[0].id;

    // Paint [0..40, 0..40] opaque red on l0
    {
        let mut store = core.doc_store().write().unwrap();
        store.get_mut(doc_id).unwrap().layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 40, 40, [255, 0, 0, 255]);
    }

    // Add RevealAll mask
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddLayerMask {
                layer_id: l0,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );

    // Switch edit target to Mask
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerEditTarget {
                layer_id: l0,
                target: LayerEditTarget::Mask,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().active_edit_target,
        LayerEditTarget::Mask
    );

    // Select [0..20, 0..40] and ClearSelectionPixels -> clears mask to 0, leaving RGB pixels intact!
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::SelectRect {
                rect: [0, 0, 20, 40],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("5", EditorCommand::ClearSelectionPixels))
            .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let layer = &store.get(doc_id).unwrap().layers[0];
        assert_eq!(layer.mask.as_ref().unwrap().get_alpha(10, 10), 0);
        assert_eq!(layer.mask.as_ref().unwrap().get_alpha(30, 10), 255);
        assert_eq!(
            layer.raster_surface().unwrap().get_pixel(10, 10),
            [255, 0, 0, 255]
        );
    }

    // FillSelection with mid-gray [128, 128, 128, 255] on Mask target
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::FillSelection {
                rgba: [128, 128, 128, 255],
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.get_alpha(10, 10), 128);
        assert_eq!(mask.get_alpha(30, 10), 255);
    }

    // MoveLayerMask with gesture coalescing
    let hist_before = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::MoveLayerMask {
                layer_id: l0,
                offset_x: 5,
                offset_y: 0,
                gesture_id: Some("mask-drag".to_owned()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::MoveLayerMask {
                layer_id: l0,
                offset_x: 10,
                offset_y: 0,
                gesture_id: Some("mask-drag".to_owned()),
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist_before + 1
    );
    assert_eq!(
        core.state().active_document().unwrap().layers[0].mask_offset_x,
        10
    );

    // SetLayerMaskLinked is metadata-only (0 dirty tiles)
    {
        let mut store = core.doc_store().write().unwrap();
        store.get_mut(doc_id).unwrap().dirty_tiles.clear();
    }
    assert!(
        core.dispatch_inner(env(
            "8b",
            EditorCommand::SetLayerMaskLinked {
                layer_id: l0,
                linked: false,
            },
        ))
        .ok
    );
    assert!(!core.state().active_document().unwrap().layers[0].mask_linked);
    {
        let store = core.doc_store().read().unwrap();
        assert_eq!(store.get(doc_id).unwrap().dirty_tiles.len(), 0);
    }

    // Mask thumbnail & preview helpers
    let thumb = fetch_layer_mask_thumbnail(core.doc_store(), doc_id, l0).unwrap();
    assert_eq!(thumb.size, 48);
    assert_eq!(thumb.rgba8.len(), 48 * 48 * 4);
    let (pw, ph, preview) =
        fetch_layer_mask_preview(core.doc_store(), doc_id, l0, 50, true).unwrap();
    assert_eq!((pw, ph), (50, 50));
    assert_eq!(preview.len(), 50 * 50 * 4);

    // TransferLayerMask (copy = true) shares CoW Arc tile pointers!
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::AddEmptyLayer {
                name: Some("Dest".to_owned()),
            },
        ))
        .ok
    );
    let l1 = core.state().active_document().unwrap().layers[1].id;
    assert!(
        core.dispatch_inner(env(
            "10",
            EditorCommand::TransferLayerMask {
                from_layer_id: l0,
                to_layer_id: l1,
                copy: true,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let m0 = doc.layers[0].mask.as_ref().unwrap();
        let m1 = doc.layers[1].mask.as_ref().unwrap();
        assert_eq!(doc.layers[1].meta.mask_offset_x, 10);
        let p0 = m0.get_tile(TileCoord::new(0, 0)).unwrap().ptr_id();
        let p1 = m1.get_tile(TileCoord::new(0, 0)).unwrap().ptr_id();
        assert_eq!(p0, p1, "copying mask must share CoW Arc tile pointers");
    }

    // ApplyLayerMask on l0 bakes mask alpha into pixels and removes mask in 1 Undo step
    assert!(
        core.dispatch_inner(env("11", EditorCommand::ApplyLayerMask { layer_id: l0 }))
            .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let layer = &store.get(doc_id).unwrap().layers[0];
        assert!(layer.mask.is_none());
        // At canvas (15, 10), mask_offset_x = 10 -> mask local (5, 10) == 128
        assert_eq!(
            layer.raster_surface().unwrap().get_pixel(15, 10),
            [255, 0, 0, 128]
        );
        // At canvas (35, 10), mask_offset_x = 10 -> mask local (25, 10) == 255
        assert_eq!(
            layer.raster_surface().unwrap().get_pixel(35, 10),
            [255, 0, 0, 255]
        );
    }
    // Single Undo restores both mask and original pixel alpha
    assert!(core.dispatch_inner(env("12", EditorCommand::Undo)).ok);
    {
        let store = core.doc_store().read().unwrap();
        let layer = &store.get(doc_id).unwrap().layers[0];
        assert!(layer.mask.is_some());
        assert_eq!(
            layer.raster_surface().unwrap().get_pixel(15, 10),
            [255, 0, 0, 255]
        );
    }
}

#[test]
fn rename_document_updates_title_without_dirtying_tiles_and_rejects_empty() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Original Title".to_owned()),
                width: 512,
                height: 512,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Populate a tile and clear dirty_tiles so we can verify 0 dirty tiles & no pixel reallocation.
    let tile_ptr_before = {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 64, 64, [10, 20, 30, 255]);
        doc.dirty_tiles.clear();
        doc.layers[0]
            .raster_surface()
            .unwrap()
            .get_tile(TileCoord::new(0, 0))
            .unwrap()
            .ptr_id()
    };
    let metrics_before = core.doc_store().read().unwrap().compute_ram_metrics();

    // Reject empty and whitespace-only titles with `invalid_name`.
    for (idx, bad_title) in ["", "   ", "\t\n"].iter().enumerate() {
        let err = core.dispatch_inner(env(
            &format!("bad-{idx}"),
            EditorCommand::RenameDocument {
                doc_id: None,
                title: (*bad_title).to_owned(),
            },
        ));
        assert!(!err.ok);
        assert_eq!(
            err.error.as_ref().map(|e| e.code.as_str()),
            Some("invalid_name")
        );
    }
    assert_eq!(
        core.state().active_document().unwrap().title,
        "Original Title"
    );

    // Valid rename trims whitespace and updates active doc title.
    let ok = core.dispatch_inner(env(
        "rename-ok",
        EditorCommand::RenameDocument {
            doc_id: None,
            title: "  Renamed Canvas  ".to_owned(),
        },
    ));
    assert!(ok.ok, "rename failed: {:?}", ok.error);
    assert_eq!(
        core.state().active_document().unwrap().title,
        "Renamed Canvas"
    );

    // Metadata-only op: 0 dirty tiles and exact same tile allocation pointer / RAM metrics.
    let (dirty_count, tile_ptr_after) = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let ptr = doc.layers[0]
            .raster_surface()
            .unwrap()
            .get_tile(TileCoord::new(0, 0))
            .unwrap()
            .ptr_id();
        (doc.dirty_tiles.len(), ptr)
    };
    assert_eq!(dirty_count, 0);
    assert_eq!(tile_ptr_after, tile_ptr_before);
    let metrics_after = core.doc_store().read().unwrap().compute_ram_metrics();
    assert_eq!(
        metrics_after.allocated_layer_tiles,
        metrics_before.allocated_layer_tiles
    );
    assert_eq!(
        metrics_after.unique_layer_tiles,
        metrics_before.unique_layer_tiles
    );
    assert_eq!(
        metrics_after.layer_tile_bytes,
        metrics_before.layer_tile_bytes
    );
}

#[test]
fn rename_document_file_renames_on_disk_and_validates_errors() {
    let dir = make_temp_test_dir("rename-doc-file");

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new-1",
            EditorCommand::NewDocument {
                title: Some("Unsaved".to_owned()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );

    // Unsaved document must fail with `no_file_path`.
    let unsaved_err = core.dispatch_inner(env(
        "err-unsaved",
        EditorCommand::RenameDocumentFile {
            doc_id: None,
            new_file_name: "renamed.ora".to_owned(),
        },
    ));
    assert!(!unsaved_err.ok);
    assert_eq!(
        unsaved_err.error.as_ref().map(|e| e.code.as_str()),
        Some("no_file_path")
    );

    // Save document to a temp `.ora` file.
    let old_path = dir.join("original.ora");
    let save_res = core.dispatch_inner(env(
        "save-1",
        EditorCommand::SaveDocument {
            path: Some(old_path.to_string_lossy().into_owned()),
        },
    ));
    assert!(save_res.ok, "save failed: {:?}", save_res.error);
    assert!(old_path.is_file());

    // Invalid file names (`/` and `..`) must fail with `invalid_file_name`.
    for (idx, bad_name) in ["sub/file.ora", "..", "../escape.ora", ""]
        .iter()
        .enumerate()
    {
        let err = core.dispatch_inner(env(
            &format!("err-name-{idx}"),
            EditorCommand::RenameDocumentFile {
                doc_id: None,
                new_file_name: (*bad_name).to_owned(),
            },
        ));
        assert!(!err.ok, "expected invalid_file_name for {bad_name:?}");
        assert_eq!(
            err.error.as_ref().map(|e| e.code.as_str()),
            Some("invalid_file_name")
        );
    }

    // Collision with an existing file must fail with `file_exists`.
    let existing_path = dir.join("existing.ora");
    std::fs::write(&existing_path, b"occupied").expect("write collision file");
    let exists_err = core.dispatch_inner(env(
        "err-exists",
        EditorCommand::RenameDocumentFile {
            doc_id: None,
            new_file_name: "existing.ora".to_owned(),
        },
    ));
    assert!(!exists_err.ok);
    assert_eq!(
        exists_err.error.as_ref().map(|e| e.code.as_str()),
        Some("file_exists")
    );
    assert!(old_path.is_file());

    // Valid rename updates on-disk file and doc.title, doc.path, doc.save_path.
    let new_path = dir.join("renamed_project.ora");
    let rename_res = core.dispatch_inner(env(
        "rename-file-ok",
        EditorCommand::RenameDocumentFile {
            doc_id: None,
            new_file_name: "renamed_project.ora".to_owned(),
        },
    ));
    assert!(rename_res.ok, "rename file failed: {:?}", rename_res.error);
    assert!(!old_path.exists());
    assert!(new_path.is_file());

    let doc = core.state().active_document().unwrap();
    let expected_path = new_path.to_string_lossy().into_owned();
    assert_eq!(doc.title, "renamed_project.ora");
    assert_eq!(doc.path.as_deref(), Some(expected_path.as_str()));
    assert_eq!(doc.save_path.as_deref(), Some(expected_path.as_str()));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn brush_stroke_basic_undo_redo_and_sparsity() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("BrushBasic".into()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 20.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [220, 40, 80, 255],
    };
    let res = core.dispatch_inner(env(
        "2",
        EditorCommand::ApplyBrushStroke {
            params,
            points: vec![[40.0, 40.0], [80.0, 40.0]],
        },
    ));
    assert!(res.ok, "brush failed: {:?}", res.error);

    let after_px = sample_document_color(core.doc_store(), doc_id, 60, 40, false).unwrap();
    assert_eq!(after_px, [220, 40, 80, 255]);
    assert!(
        core.doc_store()
            .read()
            .unwrap()
            .get(doc_id)
            .unwrap()
            .allocated_tile_count()
            > 0
    );

    // Undo restores 0 tiles / 0 bytes on empty layer
    assert!(core.dispatch_inner(env("3", EditorCommand::Undo)).ok);
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        assert_eq!(doc.allocated_tile_count(), 0);
    }
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 60, 40, false).unwrap(),
        [0, 0, 0, 0]
    );

    // Redo restores exact pixels
    assert!(core.dispatch_inner(env("4", EditorCommand::Redo)).ok);
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 60, 40, false).unwrap(),
        [220, 40, 80, 255]
    );
}

#[test]
fn brush_stroke_opacity_cap_no_overlapping_blotches() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("OpacityCap".into()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Paint back-and-forth 6 times over the exact same line with opacity = 0.5
    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 20.0,
        hardness: 1.0,
        opacity: 0.5,
        flow: 1.0,
        spacing: 0.1,
        rgba: [100, 180, 250, 255],
    };
    let points = vec![
        [30.0, 64.0],
        [90.0, 64.0],
        [30.0, 64.0],
        [90.0, 64.0],
        [30.0, 64.0],
        [90.0, 64.0],
    ];
    assert!(
        core.dispatch_inner(env("2", EditorCommand::ApplyBrushStroke { params, points },))
            .ok
    );

    // Every pixel along the stroke must have alpha <= 128 (50%), never blotching up to 255!
    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    let surf = doc.layers[0].raster_surface().unwrap();
    let mut max_a = 0u8;
    for y in 0..128 {
        for x in 0..128 {
            let px = surf.get_pixel(x, y);
            max_a = max_a.max(px[3]);
        }
    }
    assert_eq!(max_a, 128, "opacity=0.5 stroke must cap alpha at 128");
    let center = surf.get_pixel(60, 64);
    assert_eq!(center, [100, 180, 250, 128]);
}

#[test]
fn brush_stroke_respects_alpha_lock() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("AlphaLock".into()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;

    // Fill left half [0..32, 0..64] with semi-opaque blue
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(0, 0, 32, 64, [0, 0, 200, 180]);
    }
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetLayerAlphaLock {
                layer_id,
                alpha_lock: true,
            },
        ))
        .ok
    );

    // Paint red across the boundary x=16..48
    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 16.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.15,
        rgba: [255, 0, 0, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::ApplyBrushStroke {
                params,
                points: vec![[16.0, 32.0], [48.0, 32.0]],
            },
        ))
        .ok
    );

    // Inside painted opaque region: RGB changed to red, alpha preserved at 180!
    let inside = sample_document_color(core.doc_store(), doc_id, 20, 32, false).unwrap();
    assert_eq!(inside, [255, 0, 0, 180]);
    // Outside opaque region (transparent half): stays [0, 0, 0, 0]!
    let outside = sample_document_color(core.doc_store(), doc_id, 44, 32, false).unwrap();
    assert_eq!(outside, [0, 0, 0, 0]);

    // Eraser with alpha_lock == true is a no-op
    let eraser = BrushStrokeParams {
        kind: BrushKind::Eraser,
        ..params
    };
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::ApplyBrushStroke {
                params: eraser,
                points: vec![[20.0, 32.0]],
            },
        ))
        .ok
    );
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 20, 32, false).unwrap(),
        [255, 0, 0, 180]
    );
}

#[test]
fn brush_stroke_respects_selection_zero_bleed() {
    use editor_protocol::{BrushKind, BrushStrokeParams, SelectionMode};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("SelClip".into()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Select [30, 30, 60, 60]
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SelectRect {
                rect: [30, 30, 60, 60],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );

    // Paint a huge brush across the entire canvas
    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 60.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [50, 220, 90, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::ApplyBrushStroke {
                params,
                points: vec![[10.0, 45.0], [100.0, 45.0]],
            },
        ))
        .ok
    );

    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    let surf = doc.layers[0].raster_surface().unwrap();
    for y in 0..128 {
        for x in 0..128 {
            let px = surf.get_pixel(x, y);
            let inside_sel = (30..60).contains(&x) && (30..60).contains(&y);
            if !inside_sel {
                assert_eq!(px[3], 0, "bleed outside selection at ({x}, {y})");
            }
        }
    }
    assert_eq!(surf.get_pixel(45, 45), [50, 220, 90, 255]);
}

#[test]
fn brush_stroke_respects_canvas_bounds_with_layer_offset() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("CanvasClip".into()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;

    // Move layer to a non-zero offset (15, -10)
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::MoveLayer {
                layer_id,
                offset_x: 15,
                offset_y: -10,
                gesture_id: None,
            },
        ))
        .ok
    );

    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 20.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [255, 200, 0, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::ApplyBrushStroke {
                params,
                points: vec![[-20.0, 10.0], [20.0, 10.0]],
            },
        ))
        .ok
    );

    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    let layer = &doc.layers[0];
    let surf = layer.raster_surface().unwrap();
    // Canvas-space bounds must stay strictly within [0..64, 0..64]
    let [bx0, by0, bx1, by1] = layer.canvas_bounds_px().expect("painted pixels");
    assert!(bx0 >= 0 && by0 >= 0 && bx1 <= 64 && by1 <= 64);
    // Pixel at canvas (-1, 10) -> local (-16, 20) must be transparent
    assert_eq!(surf.get_pixel(-1 - 15, 10 - (-10))[3], 0);
    // Pixel at canvas (10, 10) -> local (-5, 20) must be painted
    assert_eq!(surf.get_pixel(10 - 15, 10 - (-10)), [255, 200, 0, 255]);
}

#[test]
fn brush_stroke_on_layer_mask_with_tile_mask_delta_undo_redo() {
    use editor_protocol::{BrushKind, BrushStrokeParams, LayerEditTarget, LayerMaskMode};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("MaskBrush".into()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core.state().active_document().unwrap().layers[0].id;

    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddLayerMask {
                layer_id,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerEditTarget {
                layer_id,
                target: LayerEditTarget::Mask,
            },
        ))
        .ok
    );

    // Paint black (luma 0) on RevealAll mask
    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 14.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [0, 0, 0, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::ApplyBrushStroke {
                params,
                points: vec![[32.0, 32.0]],
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.get_alpha(32, 32), 0);
        assert_eq!(mask.get_alpha(0, 0), 255);
    }

    // Undo restores RevealAll (255, 0 mask tiles)
    assert!(core.dispatch_inner(env("5", EditorCommand::Undo)).ok);
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.get_alpha(32, 32), 255);
        assert_eq!(mask.tile_count(), 0);
    }

    // Redo restores black hole in mask
    assert!(core.dispatch_inner(env("6", EditorCommand::Redo)).ok);
    {
        let store = core.doc_store().read().unwrap();
        let mask = store.get(doc_id).unwrap().layers[0].mask.as_ref().unwrap();
        assert_eq!(mask.get_alpha(32, 32), 0);
    }
}

#[test]
fn brush_stroke_in_quick_mask_mode_edits_selection() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("QuickMaskBrush".into()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    assert!(
        core.dispatch_inner(env("2", EditorCommand::ToggleQuickMask))
            .ok
    );
    assert!(core.state().quick_mask_mode);

    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 16.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [255, 255, 255, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::ApplyBrushStroke {
                params,
                points: vec![[32.0, 32.0]],
            },
        ))
        .ok
    );

    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let sel = doc
            .selection()
            .expect("quick mask stroke created selection");
        assert_eq!(sel.mask().get_alpha(32, 32), 255);
        assert_eq!(sel.mask().get_alpha(2, 2), 0);
        // Raster layer itself was NOT modified
        assert_eq!(doc.allocated_tile_count(), 0);
    }

    // Undo clears selection
    assert!(core.dispatch_inner(env("4", EditorCommand::Undo)).ok);
    assert!(core.state().active_document().unwrap().selection.is_none());
}

#[test]
fn eraser_reduces_alpha_and_trims_empty_tiles() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("EraserTrim".into()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Paint small 6px dot at (32, 32)
    let brush = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 6.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [255, 255, 255, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::ApplyBrushStroke {
                params: brush,
                points: vec![[32.0, 32.0]],
            },
        ))
        .ok
    );
    assert_eq!(
        core.doc_store()
            .read()
            .unwrap()
            .get(doc_id)
            .unwrap()
            .allocated_tile_count(),
        1
    );

    // Erase completely with a larger 20px hard eraser
    let eraser = BrushStrokeParams {
        kind: BrushKind::Eraser,
        size_px: 20.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.2,
        rgba: [0, 0, 0, 255],
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::ApplyBrushStroke {
                params: eraser,
                points: vec![[32.0, 32.0]],
            },
        ))
        .ok
    );
    // Fully erased tile must be trimmed back to 0 tiles / 0 bytes!
    assert_eq!(
        core.doc_store()
            .read()
            .unwrap()
            .get(doc_id)
            .unwrap()
            .allocated_tile_count(),
        0
    );
}

#[test]
fn live_brush_stroke_matches_atomic_bit_for_bit_and_cancel_is_clean() {
    use editor_protocol::{BrushKind, BrushStrokeParams};

    let params = BrushStrokeParams {
        kind: BrushKind::Brush,
        size_px: 18.0,
        hardness: 0.4,
        opacity: 0.75,
        flow: 0.6,
        spacing: 0.15,
        rgba: [45, 160, 230, 255],
    };
    let points = vec![[15.25, 20.5], [42.0, 28.0], [75.5, 55.25], [90.0, 30.0]];

    // Core A: atomic ApplyBrushStroke
    let mut core_a = EditorCore::new(EditorConfig::default());
    assert!(
        core_a
            .dispatch_inner(env(
                "1",
                EditorCommand::NewDocument {
                    title: Some("A".into()),
                    width: 128,
                    height: 128,
                },
            ))
            .ok
    );
    let doc_a = core_a.state().active_doc_id.unwrap();
    assert!(
        core_a
            .dispatch_inner(env(
                "2",
                EditorCommand::ApplyBrushStroke {
                    params,
                    points: points.clone(),
                },
            ))
            .ok
    );

    // Core B: live stroke (begin -> append in chunks -> commit)
    let mut core_b = EditorCore::new(EditorConfig::default());
    assert!(
        core_b
            .dispatch_inner(env(
                "1",
                EditorCommand::NewDocument {
                    title: Some("B".into()),
                    width: 128,
                    height: 128,
                },
            ))
            .ok
    );
    let doc_b = core_b.state().active_doc_id.unwrap();

    // First test cancel_live_brush_stroke: must restore exact empty state with 0 Undo entries
    begin_live_brush_stroke(core_b.doc_store(), doc_b, params, points[0], false).unwrap();
    append_live_brush_points(core_b.doc_store(), doc_b, &points[1..3]);
    assert!(cancel_live_brush_stroke(core_b.doc_store(), doc_b).is_some());
    core_b.sync_state_after_store_mutation();
    assert!(!core_b.state().active_document().unwrap().can_undo);
    assert_eq!(
        core_b
            .doc_store()
            .read()
            .unwrap()
            .get(doc_b)
            .unwrap()
            .allocated_tile_count(),
        0
    );

    // Now run live stroke to commit
    begin_live_brush_stroke(core_b.doc_store(), doc_b, params, points[0], false).unwrap();
    append_live_brush_points(core_b.doc_store(), doc_b, &points[1..2]);
    append_live_brush_points(core_b.doc_store(), doc_b, &points[2..]);
    let committed = commit_live_brush_stroke(core_b.doc_store(), doc_b).unwrap();
    assert_eq!(committed.1, points);
    core_b.sync_state_after_store_mutation();
    assert!(core_b.state().active_document().unwrap().can_undo);

    // Compare full 128x128 composite bit-for-bit!
    let mut buf_a = vec![0u8; 128 * 128 * 4];
    let mut buf_b = vec![0u8; 128 * 128 * 4];
    core_a
        .doc_store()
        .read()
        .unwrap()
        .get(doc_a)
        .unwrap()
        .composite_rect(0, 0, 128, 128, &mut buf_a);
    core_b
        .doc_store()
        .read()
        .unwrap()
        .get(doc_b)
        .unwrap()
        .composite_rect(0, 0, 128, 128, &mut buf_b);
    assert_eq!(
        buf_a, buf_b,
        "live stroke must be bit-for-bit identical to atomic"
    );
}

#[test]
fn sample_document_color_composite_and_active_layer() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("SampleColor".into()),
                width: 32,
                height: 32,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    // Solid canvas background
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetCanvasBackground {
                color: Some([200, 100, 50]),
                visible: true,
            },
        ))
        .ok
    );
    // Active layer is empty, so single-layer sample is transparent while composite sample is background
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 10, 10, false),
        Some([0, 0, 0, 0])
    );
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 10, 10, true),
        Some([200, 100, 50, 255])
    );
    // Out-of-bounds returns None
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, -1, 0, true),
        None
    );
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 32, 10, true),
        None
    );
}

#[test]
fn resize_canvas_anchored_shifts_layers_masks_guides_selection_and_background_atomically() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("CanvasAnchor".into()),
                width: 100,
                height: 80,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let l1 = core.state().active_document().unwrap().layers[0].id;
    // Paint [10..30, 10..30] on l1 and add an unlinked mask on l1 + a linked mask on l2
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 10, 20, 20, [255, 0, 0, 255]);
    }
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddLayerMask {
                layer_id: l1,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerMaskLinked {
                layer_id: l1,
                linked: false,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::AddEmptyLayer {
                name: Some("LinkedMaskLayer".into()),
            },
        ))
        .ok
    );
    let l2 = core.state().active_document().unwrap().layers[1].id;
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::AddLayerMask {
                layer_id: l2,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::AddGuide {
                orientation: editor_protocol::GuideOrientation::Vertical,
                position_px: 25.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::AddGuide {
                orientation: editor_protocol::GuideOrientation::Horizontal,
                position_px: 40.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::SelectRect {
                rect: [10, 10, 30, 30],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );

    let history_before = core.state().active_document().unwrap().history.len();

    // Expand 100×80 -> 200×120 centered (0.5, 0.5) => shift = (+50, +20), solid white background
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::ResizeCanvas {
                width: 200,
                height: 120,
                anchor_x: 0.5,
                anchor_y: 0.5,
                background: Some(Some([255, 255, 255])),
            },
        ))
        .ok
    );

    let doc = core.state().active_document().unwrap();
    assert_eq!((doc.width, doc.height), (200, 120));
    assert_eq!(doc.canvas_background, Some([255, 255, 255]));
    assert!(doc.canvas_background_visible);
    // Single atomic Undo entry
    assert_eq!(doc.history.len(), history_before + 1);
    assert_eq!((doc.layers[0].offset_x, doc.layers[0].offset_y), (50, 20));
    assert_eq!(
        (doc.layers[0].mask_offset_x, doc.layers[0].mask_offset_y),
        (50, 20)
    );
    assert_eq!((doc.layers[1].offset_x, doc.layers[1].offset_y), (50, 20));
    assert_eq!(
        (doc.layers[1].mask_offset_x, doc.layers[1].mask_offset_y),
        (50, 20)
    );
    assert_eq!(doc.layers[0].bounds_px, Some([60, 30, 80, 50]));
    assert_eq!(doc.guides[0].position_px, 75.0);
    assert_eq!(doc.guides[1].position_px, 60.0);
    assert_eq!(doc.selection.unwrap().bounds_px, [60, 30, 80, 50]);

    // 1 Undo restores everything cleanly (without double-shifting linked mask!)
    assert!(core.dispatch_inner(env("10", EditorCommand::Undo)).ok);
    let undone = core.state().active_document().unwrap();
    assert_eq!((undone.width, undone.height), (100, 80));
    assert_eq!(undone.canvas_background, None);
    assert_eq!(
        (undone.layers[0].offset_x, undone.layers[0].offset_y),
        (0, 0)
    );
    assert_eq!(
        (
            undone.layers[0].mask_offset_x,
            undone.layers[0].mask_offset_y
        ),
        (0, 0)
    );
    assert_eq!(
        (undone.layers[1].offset_x, undone.layers[1].offset_y),
        (0, 0)
    );
    assert_eq!(
        (
            undone.layers[1].mask_offset_x,
            undone.layers[1].mask_offset_y
        ),
        (0, 0)
    );
    assert_eq!(undone.layers[0].bounds_px, Some([10, 10, 30, 30]));
    assert_eq!(undone.guides[0].position_px, 25.0);
    assert_eq!(undone.guides[1].position_px, 40.0);
    assert_eq!(undone.selection.unwrap().bounds_px, [10, 10, 30, 30]);

    // Redo re-applies cleanly
    assert!(core.dispatch_inner(env("11", EditorCommand::Redo)).ok);
    let redone = core.state().active_document().unwrap();
    assert_eq!((redone.width, redone.height), (200, 120));
    assert_eq!(redone.canvas_background, Some([255, 255, 255]));
    assert_eq!(
        (
            redone.layers[1].mask_offset_x,
            redone.layers[1].mask_offset_y
        ),
        (50, 20)
    );
}

#[test]
fn resize_image_exact_and_pad_fill_preserve_sparsity_masks_guides_selection_and_undo() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("ResizeImg".into()),
                width: 100,
                height: 50,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let l1 = core.state().active_document().unwrap().layers[0].id;
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .raster_surface_mut()
            .unwrap()
            .fill_rect(10, 5, 40, 20, [20, 180, 90, 255]);
    }
    // Add an edited mask on layer 1 (non-empty)
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddLayerMask {
                layer_id: l1,
                mode: LayerMaskMode::HideAll,
            },
        ))
        .ok
    );
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        doc.layers[0]
            .mask
            .as_mut()
            .unwrap()
            .fill_rect(10, 5, 40, 20, 255);
    }
    // Add an empty layer (0 tiles) with an unedited RevealAll mask (0 tiles)
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddEmptyLayer {
                name: Some("Empty".into()),
            },
        ))
        .ok
    );
    let l2 = core.state().active_document().unwrap().layers[1].id;
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::AddLayerMask {
                layer_id: l2,
                mode: LayerMaskMode::RevealAll,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::AddGuide {
                orientation: editor_protocol::GuideOrientation::Vertical,
                position_px: 50.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SelectEllipse {
                rect: [20, 10, 60, 30],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        ))
        .ok
    );

    let history_before = core.state().active_document().unwrap().history.len();

    // 1. Exact 2x scale: 100×50 -> 200×100 (Nearest)
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::ResizeImage {
                width: 200,
                height: 100,
                resample: editor_protocol::EditorResample::Nearest,
                pad_rgba: None,
            },
        ))
        .ok
    );

    let doc = core.state().active_document().unwrap();
    assert_eq!((doc.width, doc.height), (200, 100));
    assert_eq!(doc.history.len(), history_before + 1);
    assert_eq!(doc.layers[0].bounds_px, Some([20, 10, 100, 50]));
    // Empty layer & empty mask stay 0 tiles!
    assert_eq!(doc.layers[1].pixel_tile_count, 0);
    assert_eq!(doc.guides[0].position_px, 100.0);
    assert_eq!(doc.selection.unwrap().bounds_px, [40, 20, 120, 60]);
    {
        let store = core.doc_store().read().unwrap();
        let raw = store.get(doc_id).unwrap();
        assert_eq!(raw.layers[1].mask.as_ref().unwrap().tile_count(), 0);
        // Scaled mask reveals inside [20..100, 10..50] and hides outside
        let m0 = raw.layers[0].mask.as_ref().unwrap();
        let mox = i64::from(raw.layers[0].meta.mask_offset_x);
        let moy = i64::from(raw.layers[0].meta.mask_offset_y);
        assert_eq!(m0.get_alpha(50 - mox, 30 - moy), 255);
        assert_eq!(m0.get_alpha(5 - mox, 5 - moy), 0);
    }

    // Undo restores 100×50 exactly
    assert!(core.dispatch_inner(env("8", EditorCommand::Undo)).ok);
    let undone = core.state().active_document().unwrap();
    assert_eq!((undone.width, undone.height), (100, 50));
    assert_eq!(undone.layers[0].bounds_px, Some([10, 5, 50, 25]));
    assert_eq!(undone.guides[0].position_px, 50.0);
    assert_eq!(undone.selection.unwrap().bounds_px, [20, 10, 60, 30]);

    // 2. Pad Fill: 100×50 -> 200×200 with blue pad [10, 20, 200, 255]
    // s = min(2.0, 4.0) = 2.0 => fit = 200×100, pad_x = 0, pad_y = 50
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::ResizeImage {
                width: 200,
                height: 200,
                resample: editor_protocol::EditorResample::Bilinear,
                pad_rgba: Some([10, 20, 200, 255]),
            },
        ))
        .ok
    );
    let padded = core.state().active_document().unwrap();
    assert_eq!((padded.width, padded.height), (200, 200));
    assert_eq!(padded.canvas_background, Some([10, 20, 200]));
    assert!(padded.canvas_background_visible);
    assert_eq!(padded.layers[0].bounds_px, Some([20, 60, 100, 100]));
    assert_eq!(padded.layers[1].pixel_tile_count, 0);
    assert_eq!(padded.guides[0].position_px, 100.0);
    assert_eq!(padded.selection.unwrap().bounds_px, [40, 70, 120, 110]);

    // Undo Pad Fill restores original 100×50 + transparent background
    assert!(core.dispatch_inner(env("10", EditorCommand::Undo)).ok);
    let undone2 = core.state().active_document().unwrap();
    assert_eq!((undone2.width, undone2.height), (100, 50));
    assert_eq!(undone2.canvas_background, None);
    assert_eq!(undone2.layers[0].bounds_px, Some([10, 5, 50, 25]));
}

#[test]
fn render_document_preview_rgba_respects_max_dim_and_revision() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("Preview".into()),
                width: 800,
                height: 400,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetCanvasBackground {
                color: Some([12, 34, 56]),
                visible: true,
            },
        ))
        .ok
    );
    let expected_rev = core.state().active_document().unwrap().doc_revision;
    let (pw, ph, rev, rgba) =
        render_document_preview_rgba(core.doc_store(), doc_id, 200).expect("preview");
    assert_eq!((pw, ph, rev), (200, 100, expected_rev));
    assert_eq!(rgba.len(), 200 * 100 * 4);
    assert_eq!(&rgba[0..4], &[12, 34, 56, 255]);

    // Small doc <= max_dim renders 1:1
    let (pw2, ph2, rev2, rgba2) =
        render_document_preview_rgba(core.doc_store(), doc_id, 1024).expect("preview 1:1");
    assert_eq!((pw2, ph2, rev2), (800, 400, expected_rev));
    assert_eq!(rgba2.len(), 800 * 400 * 4);
    assert_eq!(&rgba2[0..4], &[12, 34, 56, 255]);
}

#[test]
fn vector_layer_shapes_bezier_rasterize_resize_and_ora_roundtrip() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, LayerKind, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
        VectorPathCommand, VectorStrokeStyle,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("VectorDoc".into()),
                width: 256,
                height: 256,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // 1. Add Vector Layer + Polygon/Star + Cubic Bézier Path
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::AddVectorLayer {
                name: Some("Shapes".into()),
            },
        ))
        .ok
    );
    let vec_layer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == vec_layer_id)
            .unwrap()
            .kind,
        LayerKind::Vector
    );

    let star_item = VectorItem {
        id: VectorItemId(0),
        name: None,
        visible: true,
        locked: false,
        geometry: VectorGeometry::Polygon {
            cx: 128.0,
            cy: 128.0,
            radius: 60.0,
            sides: 5,
            star: true,
            inner_radius_ratio: 0.45,
            rotation_deg: 0.0,
        },
        fill_rgba: Some([220, 40, 40, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: Some(VectorStrokeStyle {
            rgba: [20, 20, 20, 255],
            width_px: 4.0,
            ..Default::default()
        }),
        transform: IDENTITY_AFFINE_2D,
    };
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddVectorItem {
                layer_id: Some(vec_layer_id),
                item: star_item,
                force_new_layer: false,
            },
        ))
        .ok
    );

    let bezier_item = VectorItem {
        id: VectorItemId(0),
        name: None,
        visible: true,
        locked: false,
        geometry: VectorGeometry::Path {
            commands: vec![
                VectorPathCommand::MoveTo { x: 20.0, y: 20.0 },
                VectorPathCommand::CubicTo {
                    cx1: 80.0,
                    cy1: 10.0,
                    cx2: 100.0,
                    cy2: 90.0,
                    x: 40.0,
                    y: 90.0,
                },
                VectorPathCommand::Close,
            ],
            closed: true,
        },
        fill_rgba: Some([30, 120, 240, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
    };
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::AddVectorItem {
                layer_id: Some(vec_layer_id),
                item: bezier_item,
                force_new_layer: false,
            },
        ))
        .ok
    );

    // Verify center of star is filled red
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let layer = doc
            .layers
            .iter()
            .find(|l| l.meta.id == vec_layer_id)
            .unwrap();
        assert_eq!(layer.vector_data().unwrap().items.len(), 2);
        let center_px = layer.render_surface().unwrap().get_pixel(128, 128);
        assert_eq!(center_px, [220, 40, 40, 255]);
    }

    // 2. Gesture coalescing on UpdateVectorItem
    let hist_before_update = core.state().active_document().unwrap().history.len();
    let item1 = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        doc.layers
            .iter()
            .find(|l| l.meta.id == vec_layer_id)
            .unwrap()
            .vector_data()
            .unwrap()
            .items[0]
            .clone()
    };
    for step in 1..=3 {
        let mut moved = item1.clone();
        moved.transform[4] = f64::from(step * 4);
        assert!(
            core.dispatch_inner(env(
                &format!("upd-{step}"),
                EditorCommand::UpdateVectorItem {
                    layer_id: vec_layer_id,
                    item: moved,
                    gesture_id: Some("drag-star".into()),
                },
            ))
            .ok
        );
    }
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist_before_update + 1
    );

    // 3. ORA save & reload preserves Vector layer + items
    let tmp_ora = std::env::temp_dir().join("photon_vector_roundtrip_test.ora");
    assert!(
        core.dispatch_inner(env(
            "save",
            EditorCommand::SaveDocument {
                path: Some(tmp_ora.to_string_lossy().into_owned()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "open",
            EditorCommand::OpenFile {
                path: tmp_ora.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let reopened_id = core.state().active_doc_id.unwrap();
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(reopened_id).unwrap();
        let vlayer = doc
            .layers
            .iter()
            .find(|l| l.content.kind() == LayerKind::Vector)
            .expect("reopened vector layer");
        assert_eq!(vlayer.vector_data().unwrap().items.len(), 2);
        assert_eq!(
            vlayer.render_surface().unwrap().get_pixel(140, 128),
            [220, 40, 40, 255]
        );
    }
    let _ = std::fs::remove_file(&tmp_ora);

    // 4. ResizeImage 2x preserves Vector kind and scales crisp geometry
    assert!(
        core.dispatch_inner(env(
            "resize2x",
            EditorCommand::ResizeImage {
                width: 512,
                height: 512,
                resample: editor_protocol::EditorResample::Bicubic,
                pad_rgba: None,
            },
        ))
        .ok
    );
    let resized_vlayer_id = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(reopened_id).unwrap();
        let vlayer = doc
            .layers
            .iter()
            .find(|l| l.content.kind() == LayerKind::Vector)
            .expect("still vector after resize");
        assert_eq!(
            vlayer.render_surface().unwrap().get_pixel(280, 256),
            [220, 40, 40, 255]
        );
        vlayer.meta.id
    };

    // 5. RasterizeLayer converts Vector -> Raster and Undo restores Vector
    assert!(
        core.dispatch_inner(env(
            "rast",
            EditorCommand::RasterizeLayer {
                layer_id: resized_vlayer_id,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == resized_vlayer_id)
            .unwrap()
            .kind,
        LayerKind::Raster
    );
    assert!(
        core.dispatch_inner(env("undo-rast", EditorCommand::Undo))
            .ok
    );
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == resized_vlayer_id)
            .unwrap()
            .kind,
        LayerKind::Vector
    );
}

#[test]
fn pen_path_to_selection_and_stroke_path_with_brush() {
    use editor_protocol::{BrushKind, BrushStrokeParams, SelectionMode, VectorPathCommand};

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("PenDoc".into()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let cmds = vec![
        VectorPathCommand::MoveTo { x: 20.0, y: 20.0 },
        VectorPathCommand::LineTo { x: 100.0, y: 20.0 },
        VectorPathCommand::CubicTo {
            cx1: 110.0,
            cy1: 60.0,
            cx2: 110.0,
            cy2: 90.0,
            x: 60.0,
            y: 100.0,
        },
        VectorPathCommand::Close,
    ];

    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::ConvertPathToSelection {
                commands: cmds.clone(),
                closed: true,
                mode: SelectionMode::Replace,
                feather_px: 0.0,
                anti_alias: true,
            },
        ))
        .ok
    );
    let sel_summary = core
        .state()
        .active_document()
        .unwrap()
        .selection
        .expect("selection created from Bézier path");
    assert!(sel_summary.bounds_px[2] > 90 && sel_summary.bounds_px[3] > 90);

    assert!(core.dispatch_inner(env("3", EditorCommand::Deselect)).ok);
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::StrokePathWithBrush {
                commands: cmds,
                closed: true,
                params: BrushStrokeParams {
                    kind: BrushKind::Brush,
                    size_px: 8.0,
                    hardness: 1.0,
                    opacity: 1.0,
                    flow: 1.0,
                    spacing: 0.15,
                    rgba: [10, 220, 30, 255],
                },
            },
        ))
        .ok
    );
    let store = core.doc_store().read().unwrap();
    let doc = store.get(doc_id).unwrap();
    let px = doc.layers[0].raster_surface().unwrap().get_pixel(60, 20);
    assert_eq!(px, [10, 220, 30, 255]);
}

#[test]
fn rigid_affine_homography_and_document_rotation_transforms() {
    use editor_protocol::{
        EditorResample, GuideOrientation, QuickTransformKind, SelectionMode, TransformSpec,
        TransformTargetKind,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("TransformDoc".into()),
                width: 120,
                height: 80,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    // Paint an asymmetric 20x10 pattern at (10, 10)
    {
        let mut store = core.doc_store().write().unwrap();
        let doc = store.get_mut(doc_id).unwrap();
        let surf = doc.layers[0].raster_surface_mut().unwrap();
        surf.fill_rect(10, 10, 20, 10, [100, 150, 200, 255]);
        surf.set_pixel(10, 10, [255, 0, 0, 255]);
        surf.set_pixel(29, 19, [0, 255, 0, 255]);
    }
    let snapshot_before: Vec<[u8; 4]> = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let surf = doc.layers[0].raster_surface().unwrap();
        let ox = doc.layers[0].meta.offset_x;
        let oy = doc.layers[0].meta.offset_y;
        (10..20)
            .flat_map(|y| {
                (10..30).map(move |x| surf.get_pixel(i64::from(x - ox), i64::from(y - oy)))
            })
            .collect()
    };

    // 1. Rotate90Cw × 4 returns exact original pixels (lossless!)
    for i in 0..4 {
        assert!(
            core.dispatch_inner(env(
                &format!("rot90-{i}"),
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::Rotate90Cw,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            ))
            .ok
        );
    }
    let snapshot_after_rot4: Vec<[u8; 4]> = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let surf = doc.layers[0].raster_surface().unwrap();
        let ox = doc.layers[0].meta.offset_x;
        let oy = doc.layers[0].meta.offset_y;
        (10..20)
            .flat_map(|y| {
                (10..30).map(move |x| surf.get_pixel(i64::from(x - ox), i64::from(y - oy)))
            })
            .collect()
    };
    assert_eq!(snapshot_before, snapshot_after_rot4);

    // 2. FlipHorizontal × 2 returns exact original pixels
    for i in 0..2 {
        assert!(
            core.dispatch_inner(env(
                &format!("fliph-{i}"),
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::FlipHorizontal,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            ))
            .ok
        );
    }
    let snapshot_after_flip2: Vec<[u8; 4]> = {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let surf = doc.layers[0].raster_surface().unwrap();
        let ox = doc.layers[0].meta.offset_x;
        let oy = doc.layers[0].meta.offset_y;
        (10..20)
            .flat_map(|y| {
                (10..30).map(move |x| surf.get_pixel(i64::from(x - ox), i64::from(y - oy)))
            })
            .collect()
    };
    assert_eq!(snapshot_before, snapshot_after_flip2);

    // 3. Affine translate + scale (2x)
    assert!(
        core.dispatch_inner(env(
            "affine",
            EditorCommand::CommitTransform {
                spec: TransformSpec::Affine {
                    matrix: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                },
                resample: EditorResample::Bilinear,
                target: TransformTargetKind::ActiveLayerOrSelection,
            },
        ))
        .ok
    );
    {
        let store = core.doc_store().read().unwrap();
        let doc = store.get(doc_id).unwrap();
        let b = doc.layers[0].canvas_bounds_px().unwrap();
        assert!(b[2] - b[0] >= 38 && b[3] - b[1] >= 18);
    }

    // 4. Projective Homography (convex quad succeeds, concave quad rejected)
    let bad_resp = core.dispatch_inner(env(
        "bad-homog",
        EditorCommand::CommitTransform {
            spec: TransformSpec::Homography {
                src_rect: [20.0, 20.0, 60.0, 40.0],
                dst_quad: [[20.0, 20.0], [60.0, 40.0], [60.0, 20.0], [20.0, 40.0]],
            },
            resample: EditorResample::Bilinear,
            target: TransformTargetKind::ActiveLayerOrSelection,
        },
    ));
    assert!(!bad_resp.ok);

    assert!(
        core.dispatch_inner(env(
            "good-homog",
            EditorCommand::CommitTransform {
                spec: TransformSpec::Homography {
                    src_rect: [20.0, 20.0, 60.0, 40.0],
                    dst_quad: [[22.0, 20.0], [58.0, 20.0], [64.0, 44.0], [16.0, 44.0]],
                },
                resample: EditorResample::Bicubic,
                target: TransformTargetKind::ActiveLayerOrSelection,
            },
        ))
        .ok
    );

    // 5. RotateImageDocument swaps canvas 120x80 -> 80x120 and rotates guides & selection atomically
    assert!(
        core.dispatch_inner(env(
            "add-guide",
            EditorCommand::AddGuide {
                orientation: GuideOrientation::Vertical,
                position_px: 30.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "sel",
            EditorCommand::SelectRect {
                rect: [10, 10, 50, 30],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "rot-doc",
            EditorCommand::RotateImageDocument {
                kind: QuickTransformKind::Rotate90Cw,
            },
        ))
        .ok
    );
    let doc_sum = core.state().active_document().unwrap();
    assert_eq!((doc_sum.width, doc_sum.height), (80, 120));
    assert_eq!(doc_sum.guides[0].orientation, GuideOrientation::Horizontal);
    assert!(doc_sum.selection.is_some());

    // Undo restores 120x80 and vertical guide
    assert!(core.dispatch_inner(env("undo-doc", EditorCommand::Undo)).ok);
    let doc_sum_undo = core.state().active_document().unwrap();
    assert_eq!((doc_sum_undo.width, doc_sum_undo.height), (120, 80));
    assert_eq!(
        doc_sum_undo.guides[0].orientation,
        GuideOrientation::Vertical
    );
}

#[test]
fn text_layer_create_update_rasterize_resize_and_ora_roundtrip() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("TextDoc".to_owned()),
                width: 240,
                height: 120,
            },
        ))
        .ok
    );
    let spec = editor_protocol::TextLayerSpec {
        text: "Photon".to_owned(),
        x: 20.0,
        y: 20.0,
        font_size: 40.0,
        color: [255, 128, 0, 255],
        align: editor_protocol::TextAlign::Left,
        bold: true,
        italic: false,
        line_height: 1.2,
        letter_spacing: 0.0,
        max_width: None,
    };
    assert!(
        core.dispatch_inner(env(
            "add-text",
            EditorCommand::AddTextLayer {
                name: Some("Headline".to_owned()),
                spec: spec.clone(),
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let layer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    let layer_sum = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .unwrap()
        .clone();
    assert_eq!(layer_sum.kind, editor_protocol::LayerKind::Text);
    assert_eq!(layer_sum.text_preview.as_deref(), Some("Photon"));
    assert!(
        layer_sum.bounds_px.is_some(),
        "text layer must rasterize visible pixels"
    );

    // Update text with gesture coalescing
    let mut spec2 = spec.clone();
    spec2.text = "Hello!".to_owned();
    assert!(
        core.dispatch_inner(env(
            "upd-text",
            EditorCommand::UpdateTextLayer {
                layer_id,
                spec: spec2,
                gesture_id: Some("g1".to_owned()),
            },
        ))
        .ok
    );

    // Save & reload ORA preserves LayerKind::Text
    let dir = std::env::temp_dir().join("photon_test_text_ora");
    let _ = std::fs::create_dir_all(&dir);
    let ora_path = dir.join("text_roundtrip.ora");
    assert!(
        core.dispatch_inner(env(
            "save-ora",
            EditorCommand::SaveDocument {
                path: Some(ora_path.to_string_lossy().into_owned()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "open-ora",
            EditorCommand::OpenFile {
                path: ora_path.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let reopened = core.state().active_document().unwrap();
    let reopened_text = reopened
        .layers
        .iter()
        .find(|l| l.kind == editor_protocol::LayerKind::Text)
        .expect("reopened ORA must preserve Text layer");
    assert_eq!(reopened_text.text_preview.as_deref(), Some("Hello!"));

    // Rasterize Text Layer -> Raster in 1 Undo step
    assert!(
        core.dispatch_inner(env("sel-orig", EditorCommand::SelectDocument { doc_id },))
            .ok
    );
    assert!(
        core.dispatch_inner(env(
            "rasterize-text",
            EditorCommand::RasterizeLayer { layer_id },
        ))
        .ok
    );
    let after_rast = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .unwrap();
    assert_eq!(after_rast.kind, editor_protocol::LayerKind::Raster);
    assert!(
        core.dispatch_inner(env("undo-rast", EditorCommand::Undo))
            .ok
    );
    let after_undo = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .unwrap();
    assert_eq!(after_undo.kind, editor_protocol::LayerKind::Text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adjustment_layer_zero_ram_mask_clipping_and_ora_roundtrip() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("AdjDoc".to_owned()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    // Fill base paint layer with solid (40, 80, 120, 255)
    assert!(core.dispatch_inner(env("sa", EditorCommand::SelectAll)).ok);
    assert!(
        core.dispatch_inner(env(
            "fill",
            EditorCommand::FillSelection {
                rgba: [40, 80, 120, 255],
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("desel", EditorCommand::Deselect))
            .ok
    );

    // Add non-destructive Invert Adjustment Layer -> 0 pixel tiles allocated
    assert!(
        core.dispatch_inner(env(
            "add-adj",
            EditorCommand::AddAdjustmentLayer {
                name: Some("Invert Adj".to_owned()),
                spec: editor_protocol::AdjustmentSpec::Invert,
            },
        ))
        .ok
    );
    let adj_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    let adj_sum = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == adj_id)
        .unwrap();
    assert_eq!(adj_sum.kind, editor_protocol::LayerKind::Adjustment);
    assert_eq!(
        adj_sum.pixel_tile_count, 0,
        "Adjustment layer must allocate 0 pixel tiles"
    );
    assert!(
        adj_sum.has_mask,
        "Adjustment layer defaults to RevealAll mask"
    );

    // Composite must show inverted color (215, 175, 135, 255)
    let doc_id = core.state().active_doc_id.unwrap();
    let rgba = {
        let store = core.doc_store();
        let guard = store.read().unwrap();
        let doc = guard.get(doc_id).unwrap();
        let mut out = vec![0u8; 64 * 64 * 4];
        composite_rect_layers(&doc.layers, None, 0, 0, 64, 64, &mut out);
        out
    };
    assert_eq!(&rgba[0..4], &[215, 175, 135, 255]);

    // Save & reload ORA preserves Adjustment Layer
    let dir = std::env::temp_dir().join("photon_test_adj_ora");
    let _ = std::fs::create_dir_all(&dir);
    let ora_path = dir.join("adj_roundtrip.ora");
    assert!(
        core.dispatch_inner(env(
            "save-ora",
            EditorCommand::SaveDocument {
                path: Some(ora_path.to_string_lossy().into_owned()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "open-ora",
            EditorCommand::OpenFile {
                path: ora_path.to_string_lossy().into_owned(),
            },
        ))
        .ok
    );
    let reopened = core.state().active_document().unwrap();
    assert!(
        reopened
            .layers
            .iter()
            .any(|l| l.kind == editor_protocol::LayerKind::Adjustment),
        "reopened ORA must preserve Adjustment layer"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_adjustments_curves_hsv_and_filters_with_selection_and_mask() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("FilterDoc".to_owned()),
                width: 300,
                height: 64,
            },
        ))
        .ok
    );
    // Paint left half (0..150) dark gray (60,60,60) and right half (150..300) mid gray (180,180,180)
    // crossing the 256px tile seam!
    assert!(
        core.dispatch_inner(env(
            "s1",
            EditorCommand::SelectRect {
                rect: [0, 0, 150, 64],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "f1",
            EditorCommand::FillSelection {
                rgba: [60, 60, 60, 255],
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "s2",
            EditorCommand::SelectRect {
                rect: [150, 0, 300, 64],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "f2",
            EditorCommand::FillSelection {
                rgba: [180, 180, 180, 255],
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("desel", EditorCommand::Deselect))
            .ok
    );

    // AutoContrast stretches [60, 180] -> [0, 255]
    assert!(
        core.dispatch_inner(env(
            "auto-c",
            EditorCommand::ApplyAutoAdjustment {
                kind: editor_protocol::AutoAdjustmentKind::AutoContrast,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();
    let sample_px = |core: &EditorCore, x: i64, y: i64| -> [u8; 4] {
        let store = core.doc_store();
        let guard = store.read().unwrap();
        let doc = guard.get(doc_id).unwrap();
        doc.layers[0].raster_surface().unwrap().get_pixel(x, y)
    };
    assert_eq!(sample_px(&core, 10, 10)[0], 0);
    assert_eq!(sample_px(&core, 260, 10)[0], 255);

    // Restrict selection to [10..40, 10..40] and apply Invert -> outside selection MUST stay untouched!
    assert!(
        core.dispatch_inner(env(
            "sel-sub",
            EditorCommand::SelectRect {
                rect: [10, 10, 40, 40],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "inv-sel",
            EditorCommand::ApplyColorAdjustment {
                spec: editor_protocol::AdjustmentSpec::Invert,
            },
        ))
        .ok
    );
    assert_eq!(sample_px(&core, 20, 20)[0], 255);
    assert_eq!(sample_px(&core, 5, 5)[0], 0);

    // Deselect and apply GaussianBlur across the x=256 tile boundary -> zero seam (both sides uniform 255)
    assert!(
        core.dispatch_inner(env("desel2", EditorCommand::Deselect))
            .ok
    );
    assert!(
        core.dispatch_inner(env(
            "blur",
            EditorCommand::ApplyFilter {
                spec: editor_protocol::FilterSpec::GaussianBlur { radius: 3.0 },
            },
        ))
        .ok
    );
    assert_eq!(sample_px(&core, 255, 32)[0], 255);
    assert_eq!(sample_px(&core, 256, 32)[0], 255);

    // Curves LUT monotonic check (no overshoot)
    let curve_lut = crate::filters::build_curve_lut(&[
        editor_protocol::CurvePoint { x: 0.0, y: 0.0 },
        editor_protocol::CurvePoint { x: 0.25, y: 0.15 },
        editor_protocol::CurvePoint { x: 0.75, y: 0.85 },
        editor_protocol::CurvePoint { x: 1.0, y: 1.0 },
    ]);
    assert!(curve_lut.windows(2).all(|w| w[1] >= w[0]));
}

#[test]
fn align_distribute_spacing_and_set_layer_position_with_selection_and_undo() {
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("AlignDoc".to_owned()),
                width: 200,
                height: 100,
            },
        ))
        .ok
    );
    // Create 3 raster layers with 20x20 boxes at x=0, x=30, x=140
    let mut ids = Vec::new();
    for (idx, x0) in [(0, 0), (1, 30), (2, 140)] {
        if idx > 0 {
            assert!(
                core.dispatch_inner(env(
                    &format!("add-{idx}"),
                    EditorCommand::AddEmptyLayer {
                        name: Some(format!("Box {idx}")),
                    },
                ))
                .ok
            );
        }
        let lid = core
            .state()
            .active_document()
            .unwrap()
            .active_layer_id
            .unwrap();
        ids.push(lid);
        assert!(
            core.dispatch_inner(env(
                &format!("sel-{idx}"),
                EditorCommand::SelectRect {
                    rect: [x0, 10, x0 + 20, 30],
                    mode: editor_protocol::SelectionMode::Replace,
                    feather_px: 0.0,
                },
            ))
            .ok
        );
        assert!(
            core.dispatch_inner(env(
                &format!("fill-{idx}"),
                EditorCommand::FillSelection {
                    rgba: [255, 0, 0, 255],
                },
            ))
            .ok
        );
    }
    assert!(
        core.dispatch_inner(env("desel", EditorCommand::Deselect))
            .ok
    );

    // Align single layer (ids[0]) to Canvas CenterX/CenterY (Auto reference)
    assert!(
        core.dispatch_inner(env(
            "align-cx",
            EditorCommand::AlignLayers {
                layer_ids: vec![ids[0]],
                kind: editor_protocol::AlignKind::CenterX,
                reference: editor_protocol::AlignReference::Auto,
            },
        ))
        .ok
    );
    let b0 = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == ids[0])
        .unwrap()
        .bounds_px
        .unwrap();
    assert_eq!(b0[0], 90);
    assert_eq!(b0[2], 110);
    assert!(core.dispatch_inner(env("undo-cx", EditorCommand::Undo)).ok);

    // Distribute spacing horizontally across all 3 layers (x0=0..20, x2=140..160 -> middle box should land at x=70..90)
    assert!(
        core.dispatch_inner(env(
            "dist-h",
            EditorCommand::DistributeLayerSpacing {
                layer_ids: ids.clone(),
                axis: editor_protocol::AlignAxis::Horizontal,
                gap_px: None,
                key_layer_id: None,
            },
        ))
        .ok
    );
    let b1 = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == ids[1])
        .unwrap()
        .bounds_px
        .unwrap();
    assert_eq!(b1[0], 70);
    assert_eq!(b1[2], 90);

    // Single atomic Undo restores middle box back to x=30..50
    assert!(
        core.dispatch_inner(env("undo-dist", EditorCommand::Undo))
            .ok
    );
    let b1_undo = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == ids[1])
        .unwrap()
        .bounds_px
        .unwrap();
    assert_eq!(b1_undo[0], 30);

    // Align to Selection bounds
    assert!(
        core.dispatch_inner(env(
            "sel-align",
            EditorCommand::SelectRect {
                rect: [50, 40, 150, 80],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "align-right-sel",
            EditorCommand::AlignLayers {
                layer_ids: vec![ids[0]],
                kind: editor_protocol::AlignKind::Right,
                reference: editor_protocol::AlignReference::Selection,
            },
        ))
        .ok
    );
    let b0_sel = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == ids[0])
        .unwrap()
        .bounds_px
        .unwrap();
    assert_eq!(b0_sel[2], 150);
}

#[test]
fn shape_auto_naming_and_force_new_layer_mode() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
    };
    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("ShapeNames".to_owned()),
                width: 256,
                height: 256,
            },
        ))
        .ok
    );
    let rect_item = VectorItem {
        id: VectorItemId(0),
        name: None,
        visible: true,
        locked: false,
        geometry: VectorGeometry::Rect {
            x: 10.0,
            y: 10.0,
            width: 60.0,
            height: 40.0,
            corner_radius: 4.0,
        },
        fill_rgba: Some([255, 0, 0, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
    };
    // Drawing on Paint layer auto-creates "Rectangle 1"
    assert!(
        core.dispatch_inner(env(
            "r1",
            EditorCommand::AddVectorItem {
                layer_id: None,
                item: rect_item.clone(),
                force_new_layer: false,
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    let active = doc
        .layers
        .iter()
        .find(|l| Some(l.id) == doc.active_layer_id)
        .unwrap();
    assert_eq!(active.name, "Rectangle 1");
    assert_eq!(active.vector_item_count, 1);

    // Drawing on Vector layer with force_new_layer=false appends to "Rectangle 1"
    let ellipse_item = VectorItem {
        id: VectorItemId(0),
        name: None,
        visible: true,
        locked: false,
        geometry: VectorGeometry::Ellipse {
            cx: 120.0,
            cy: 120.0,
            rx: 30.0,
            ry: 20.0,
        },
        fill_rgba: Some([0, 255, 0, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
    };
    assert!(
        core.dispatch_inner(env(
            "e1",
            EditorCommand::AddVectorItem {
                layer_id: None,
                item: ellipse_item,
                force_new_layer: false,
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    let active = doc
        .layers
        .iter()
        .find(|l| Some(l.id) == doc.active_layer_id)
        .unwrap();
    assert_eq!(active.name, "Rectangle 1");
    assert_eq!(active.vector_item_count, 2);

    // Drawing Star with force_new_layer=true creates new layer "Star 1"
    let star_item = VectorItem {
        id: VectorItemId(0),
        name: None,
        visible: true,
        locked: false,
        geometry: VectorGeometry::Polygon {
            cx: 180.0,
            cy: 180.0,
            radius: 30.0,
            sides: 5,
            star: true,
            inner_radius_ratio: 0.45,
            rotation_deg: 0.0,
        },
        fill_rgba: Some([0, 0, 255, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
    };
    assert!(
        core.dispatch_inner(env(
            "s1",
            EditorCommand::AddVectorItem {
                layer_id: None,
                item: star_item,
                force_new_layer: true,
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    let active = doc
        .layers
        .iter()
        .find(|l| Some(l.id) == doc.active_layer_id)
        .unwrap();
    assert_eq!(active.name, "Star 1");

    // Drawing another Rect with force_new_layer=true creates "Rectangle 2"
    assert!(
        core.dispatch_inner(env(
            "r2",
            EditorCommand::AddVectorItem {
                layer_id: None,
                item: rect_item,
                force_new_layer: true,
            },
        ))
        .ok
    );
    let doc = core.state().active_document().unwrap();
    let active = doc
        .layers
        .iter()
        .find(|l| Some(l.id) == doc.active_layer_id)
        .unwrap();
    assert_eq!(active.name, "Rectangle 2");
}

#[test]
fn object_align_distribute_transform_and_delete_use_one_undo_each() {
    use editor_protocol::{
        AlignKind, IDENTITY_AFFINE_2D, ObjectAlignReference, VectorFillRule, VectorGeometry,
        VectorItem, VectorItemId, VectorItemTransform,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("Object Ops".to_owned()),
                width: 640,
                height: 480,
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("vec", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();

    let mut ids = Vec::new();
    for (i, (tx, ty)) in [(20.0_f64, 40.0_f64), (160.0, 80.0), (320.0, 120.0)]
        .into_iter()
        .enumerate()
    {
        let mut t = IDENTITY_AFFINE_2D;
        t[4] = tx;
        t[5] = ty;
        assert!(
            core.dispatch_inner(env(
                &format!("item-{i}"),
                EditorCommand::AddVectorItem {
                    layer_id: Some(layer_id),
                    item: VectorItem {
                        id: VectorItemId(0),
                        name: None,
                        visible: true,
                        locked: false,
                        geometry: VectorGeometry::Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 40.0,
                            height: 30.0,
                            corner_radius: 0.0
                        },
                        fill_rgba: Some([200, 60, 60, 255]),
                        fill_rule: VectorFillRule::NonZero,
                        stroke: None,
                        transform: t,
                    },
                    force_new_layer: false,
                },
            ))
            .ok
        );
        ids.push(VectorItemId((i + 1) as u64));
    }

    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "align",
            EditorCommand::AlignVectorItems {
                layer_id,
                item_ids: ids.clone(),
                kind: AlignKind::Top,
                reference: ObjectAlignReference::Auto,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );
    let items = core.doc_store().read().unwrap();
    let doc = items
        .get(core.state().active_document().unwrap().id)
        .unwrap();
    let layer = doc.layers.iter().find(|l| l.meta.id == layer_id).unwrap();
    let top = layer
        .vector_data()
        .unwrap()
        .items
        .iter()
        .map(|it| it.transform[5])
        .collect::<Vec<_>>();
    assert_eq!(top, vec![40.0, 40.0, 40.0]);
    drop(items);

    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "spread",
            EditorCommand::DistributeVectorItemSpacing {
                layer_id,
                item_ids: ids.clone(),
                axis: editor_protocol::AlignAxis::Horizontal,
                gap_px: Some(16),
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );

    let hist = core.state().active_document().unwrap().history.len();
    let moved = VectorItemTransform {
        id: ids[0],
        transform: [1.0, 0.0, 0.0, 1.0, 8.0, 8.0],
    };
    assert!(
        core.dispatch_inner(env(
            "move",
            EditorCommand::TransformVectorItems {
                layer_id,
                transforms: vec![moved],
                gesture_id: Some("drag-objects".to_owned()),
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );

    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "delete",
            EditorCommand::DeleteVectorItems {
                layer_id,
                item_ids: vec![ids[1], ids[2]]
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );
    let store = core.doc_store().read().unwrap();
    let doc = store
        .get(core.state().active_document().unwrap().id)
        .unwrap();
    let layer = doc.layers.iter().find(|l| l.meta.id == layer_id).unwrap();
    assert_eq!(layer.vector_data().unwrap().items.len(), 1);
}

#[test]
fn cross_layer_object_transform_and_child_metadata_use_one_undo_each() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, ObjectTransformTarget, VectorFillRule, VectorGeometry, VectorItem,
        VectorItemId,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("Object First".to_owned()),
                width: 320,
                height: 240,
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("vec1", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer1 = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env("vec2", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer2 = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();

    for (tag, layer_id) in [("item1", layer1), ("item2", layer2)] {
        assert!(
            core.dispatch_inner(env(
                tag,
                EditorCommand::AddVectorItem {
                    layer_id: Some(layer_id),
                    item: VectorItem {
                        id: VectorItemId(1),
                        name: None,
                        visible: true,
                        locked: false,
                        geometry: VectorGeometry::Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 20.0,
                            height: 20.0,
                            corner_radius: 0.0,
                        },
                        fill_rgba: Some([255, 0, 0, 255]),
                        fill_rule: VectorFillRule::NonZero,
                        stroke: None,
                        transform: IDENTITY_AFFINE_2D,
                    },
                    force_new_layer: false,
                },
            ))
            .ok
        );
    }

    let mut t = IDENTITY_AFFINE_2D;
    t[4] = 12.0;
    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "xform",
            EditorCommand::TransformObjects {
                targets: vec![
                    ObjectTransformTarget::Layer {
                        layer_id: layer1,
                        offset_x: 8,
                        offset_y: 4,
                    },
                    ObjectTransformTarget::VectorItem {
                        layer_id: layer1,
                        item_id: VectorItemId(1),
                        transform: t,
                    },
                    ObjectTransformTarget::VectorItem {
                        layer_id: layer2,
                        item_id: VectorItemId(1),
                        transform: t,
                    },
                ],
                gesture_id: None,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );
    {
        let guard = core.doc_store().read().unwrap();
        let doc = guard
            .get(core.state().active_document().unwrap().id)
            .unwrap();
        let l1 = doc.layers.iter().find(|l| l.meta.id == layer1).unwrap();
        let l2 = doc.layers.iter().find(|l| l.meta.id == layer2).unwrap();
        assert_eq!((l1.meta.offset_x, l1.meta.offset_y), (8, 4));
        assert_eq!(l1.vector_data().unwrap().items[0].transform, t);
        assert_eq!(l2.vector_data().unwrap().items[0].transform, t);
    }
    assert!(core.dispatch_inner(env("undo", EditorCommand::Undo)).ok);
    {
        let guard = core.doc_store().read().unwrap();
        let doc = guard
            .get(core.state().active_document().unwrap().id)
            .unwrap();
        let l1 = doc.layers.iter().find(|l| l.meta.id == layer1).unwrap();
        let l2 = doc.layers.iter().find(|l| l.meta.id == layer2).unwrap();
        assert_eq!((l1.meta.offset_x, l1.meta.offset_y), (0, 0));
        assert_eq!(
            l1.vector_data().unwrap().items[0].transform,
            IDENTITY_AFFINE_2D
        );
        assert_eq!(
            l2.vector_data().unwrap().items[0].transform,
            IDENTITY_AFFINE_2D
        );
    }

    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "rename",
            EditorCommand::RenameVectorItem {
                layer_id: layer2,
                item_id: VectorItemId(1),
                name: "Hero Path".to_owned(),
            },
        ))
        .ok
    );
    // Editing after Undo branches history: the undone Transform entry is replaced by Rename,
    // so the summary length stays the same while the new label becomes current.
    assert_eq!(core.state().active_document().unwrap().history.len(), hist);
    let guard = core.doc_store().read().unwrap();
    let doc = guard
        .get(core.state().active_document().unwrap().id)
        .unwrap();
    let l2 = doc.layers.iter().find(|l| l.meta.id == layer2).unwrap();
    assert_eq!(
        l2.vector_data().unwrap().items[0].name.as_deref(),
        Some("Hero Path")
    );
}

#[test]
fn move_vector_path_nodes_cross_layer_is_one_undo_step() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
        VectorPathCommand, VectorPathNodeRef, VectorPathNodeTarget,
    };

    fn path_item(id: u64, x: f32) -> VectorItem {
        VectorItem {
            id: VectorItemId(id),
            name: None,
            visible: true,
            locked: false,
            geometry: VectorGeometry::Path {
                commands: vec![
                    VectorPathCommand::MoveTo { x, y: 0.0 },
                    VectorPathCommand::CubicTo {
                        cx1: x + 10.0,
                        cy1: 0.0,
                        cx2: x + 20.0,
                        cy2: 10.0,
                        x: x + 20.0,
                        y: 20.0,
                    },
                    VectorPathCommand::LineTo {
                        x: x + 40.0,
                        y: 20.0,
                    },
                ],
                closed: false,
            },
            fill_rgba: None,
            fill_rule: VectorFillRule::NonZero,
            stroke: None,
            transform: IDENTITY_AFFINE_2D,
        }
    }

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("Path Nodes".to_owned()),
                width: 240,
                height: 180,
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("vec1", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer1 = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env(
            "item1",
            EditorCommand::AddVectorItem {
                layer_id: Some(layer1),
                item: path_item(1, 0.0),
                force_new_layer: false,
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env("vec2", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer2 = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env(
            "item2",
            EditorCommand::AddVectorItem {
                layer_id: Some(layer2),
                item: VectorItem {
                    geometry: VectorGeometry::Ellipse {
                        cx: 80.0,
                        cy: 20.0,
                        rx: 10.0,
                        ry: 20.0,
                    },
                    ..path_item(2, 80.0)
                },
                force_new_layer: false,
            }
        ))
        .ok
    );

    let anchor = VectorPathNodeRef {
        layer_id: layer1,
        item_id: VectorItemId(1),
        cmd_idx: 1,
        slot: 0,
    };
    let handle = VectorPathNodeRef {
        layer_id: layer1,
        item_id: VectorItemId(1),
        cmd_idx: 1,
        slot: 1,
    };
    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "move_nodes",
            EditorCommand::MoveVectorPathNodes {
                nodes: vec![
                    VectorPathNodeTarget {
                        layer_id: anchor.layer_id,
                        item_id: anchor.item_id,
                        cmd_idx: anchor.cmd_idx,
                        slot: anchor.slot,
                        x: 100.0,
                        y: 100.0,
                    },
                    VectorPathNodeTarget {
                        layer_id: handle.layer_id,
                        item_id: handle.item_id,
                        cmd_idx: handle.cmd_idx,
                        slot: handle.slot,
                        x: 5.0,
                        y: 5.0,
                    },
                    VectorPathNodeTarget {
                        layer_id: layer2,
                        item_id: VectorItemId(2),
                        cmd_idx: 0,
                        slot: 0,
                        x: 90.0,
                        y: 30.0,
                    },
                ],
                gesture_id: Some("node-drag-test".to_owned()),
            }
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "move_nodes_next_frame",
            EditorCommand::MoveVectorPathNodes {
                nodes: vec![VectorPathNodeTarget {
                    layer_id: anchor.layer_id,
                    item_id: anchor.item_id,
                    cmd_idx: anchor.cmd_idx,
                    slot: anchor.slot,
                    x: 110.0,
                    y: 110.0,
                }],
                gesture_id: Some("node-drag-test".to_owned()),
            }
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );
    {
        let guard = core.doc_store().read().unwrap();
        let doc = guard
            .get(core.state().active_document().unwrap().id)
            .unwrap();
        let l1 = doc.layers.iter().find(|l| l.meta.id == layer1).unwrap();
        let l2 = doc.layers.iter().find(|l| l.meta.id == layer2).unwrap();
        let VectorGeometry::Path { commands, .. } = &l1.vector_data().unwrap().items[0].geometry
        else {
            panic!("expected path");
        };
        let VectorPathCommand::CubicTo {
            cx1,
            cy1,
            cx2,
            cy2,
            x,
            y,
        } = commands[1]
        else {
            panic!("expected cubic");
        };
        assert_eq!((x, y), (110.0, 110.0));
        // The anchor drag carries its incoming tangent; the explicit handle target then wins.
        assert_eq!((cx2, cy2), (110.0, 100.0));
        assert_eq!((cx1, cy1), (5.0, 5.0));
        let VectorGeometry::Path { commands, .. } = &l2.vector_data().unwrap().items[0].geometry
        else {
            panic!("expected path");
        };
        assert!(matches!(
            commands[0],
            VectorPathCommand::MoveTo { x, y } if x == 90.0 && y == 30.0
        ));
        assert!(matches!(
            commands[4],
            VectorPathCommand::CubicTo {
                x: 90.0,
                y: 30.0,
                ..
            }
        ));
    }
    assert!(core.dispatch_inner(env("undo", EditorCommand::Undo)).ok);
    {
        let guard = core.doc_store().read().unwrap();
        let doc = guard
            .get(core.state().active_document().unwrap().id)
            .unwrap();
        let l1 = doc.layers.iter().find(|l| l.meta.id == layer1).unwrap();
        let l2 = doc.layers.iter().find(|l| l.meta.id == layer2).unwrap();
        assert!(matches!(
            l2.vector_data().unwrap().items[0].geometry,
            VectorGeometry::Ellipse {
                cx: 80.0,
                cy: 20.0,
                ..
            }
        ));
        let VectorGeometry::Path { commands, .. } = &l1.vector_data().unwrap().items[0].geometry
        else {
            panic!("expected path");
        };
        assert!(matches!(
            commands[1],
            VectorPathCommand::CubicTo {
                cx1: 10.0,
                cy1: 0.0,
                cx2: 20.0,
                cy2: 10.0,
                x: 20.0,
                y: 20.0,
            }
        ));
    }
}

#[test]
fn rasterize_shape_to_new_layer_is_one_undo_step() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "new",
            EditorCommand::NewDocument {
                title: Some("Raster Shape".to_owned()),
                width: 200,
                height: 160,
            }
        ))
        .ok
    );
    let before_layers = core.state().active_document().unwrap().layers.len();
    let hist = core.state().active_document().unwrap().history.len();
    assert!(
        core.dispatch_inner(env(
            "shape",
            EditorCommand::RasterizeShapeToNewLayer {
                item: VectorItem {
                    id: VectorItemId(0),
                    name: None,
                    visible: true,
                    locked: false,
                    geometry: VectorGeometry::Rect {
                        x: 20.0,
                        y: 20.0,
                        width: 80.0,
                        height: 60.0,
                        corner_radius: 0.0,
                    },
                    fill_rgba: Some([30, 210, 120, 255]),
                    fill_rule: VectorFillRule::NonZero,
                    stroke: None,
                    transform: IDENTITY_AFFINE_2D,
                },
                name: None,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state().active_document().unwrap().history.len(),
        hist + 1
    );
    assert_eq!(
        core.state().active_document().unwrap().layers.len(),
        before_layers + 1
    );
    assert!(core.dispatch_inner(env("undo", EditorCommand::Undo)).ok);
    assert_eq!(
        core.state().active_document().unwrap().layers.len(),
        before_layers
    );
}

#[test]
fn flood_fill_and_gradient_respect_selection_tolerance_and_undo() {
    use editor_protocol::{
        GradientKind, GradientParams, GradientRepeat, GradientStop, SelectionMode,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("FillGrad".to_owned()),
                width: 64,
                height: 64,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Flood fill entire transparent canvas with blue
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::FloodFill {
                x: 8,
                y: 8,
                rgba: [10, 40, 220, 255],
                opacity: 1.0,
                tolerance: 16,
                contiguous: true,
                sample_all_layers: false,
                blend_mode: BlendMode::Normal,
            },
        ))
        .ok
    );
    let px_all = sample_document_color(core.doc_store(), doc_id, 50, 50, false).unwrap();
    assert_eq!(px_all, [10, 40, 220, 255]);

    // Select a 20x20 box and apply a Red->Green linear gradient inside selection only
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SelectRect {
                rect: [10, 10, 30, 30],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::DrawGradient {
                params: GradientParams {
                    start: [10.0, 20.0],
                    end: [30.0, 20.0],
                    stops: vec![
                        GradientStop {
                            pos: 0.0,
                            color: [255, 0, 0],
                            alpha: 1.0,
                        },
                        GradientStop {
                            pos: 1.0,
                            color: [0, 255, 0],
                            alpha: 1.0,
                        },
                    ],
                    kind: GradientKind::Linear,
                    repeat: GradientRepeat::None,
                    blend_mode: BlendMode::Normal,
                    opacity: 1.0,
                    reverse: false,
                    dither: false,
                },
            },
        ))
        .ok
    );
    // Outside selection must stay untouched blue
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 5, 20, false).unwrap(),
        [10, 40, 220, 255]
    );
    // Left edge of selection is reddish, right edge is greenish
    let left_px = sample_document_color(core.doc_store(), doc_id, 10, 20, false).unwrap();
    let right_px = sample_document_color(core.doc_store(), doc_id, 29, 20, false).unwrap();
    assert!(left_px[0] > 230 && left_px[1] < 30);
    assert!(right_px[1] > 230 && right_px[0] < 30);

    // Undo restores pure blue inside selection
    assert!(core.dispatch_inner(env("5", EditorCommand::Undo)).ok);
    assert_eq!(
        sample_document_color(core.doc_store(), doc_id, 10, 20, false).unwrap(),
        [10, 40, 220, 255]
    );
}

#[test]
fn path_boolean_ops_blend_reverse_simplify_and_liquify_undo_cleanly() {
    use editor_protocol::{
        IDENTITY_AFFINE_2D, LiquifyMode, LiquifyStrokeParams, PathBooleanOp, VectorFillRule,
        VectorGeometry, VectorItem, VectorItemId, VectorStrokeStyle,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    assert!(
        core.dispatch_inner(env(
            "1",
            EditorCommand::NewDocument {
                title: Some("PathAndLiquify".to_owned()),
                width: 128,
                height: 128,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_doc_id.unwrap();

    // Liquify test on raster layer: paint a red square in the center, push it right, then reconstruct & undo
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SelectRect {
                rect: [30, 30, 60, 60],
                mode: editor_protocol::SelectionMode::Replace,
                feather_px: 0.0,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::FillSelection {
                rgba: [240, 20, 20, 255],
            },
        ))
        .ok
    );
    assert!(core.dispatch_inner(env("4", EditorCommand::Deselect)).ok);
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::LiquifyStroke {
                points: vec![[45.0, 45.0], [72.0, 45.0]],
                params: LiquifyStrokeParams {
                    mode: LiquifyMode::Push,
                    radius_px: 24.0,
                    strength: 0.9,
                },
                gesture_id: Some("liq-1".to_owned()),
            },
        ))
        .ok
    );
    let pushed = sample_document_color(core.doc_store(), doc_id, 65, 45, false).unwrap();
    assert!(
        pushed[0] > 100 && pushed[3] > 100,
        "liquify push should move red pixels right"
    );
    assert!(core.dispatch_inner(env("6", EditorCommand::Undo)).ok);
    let after_undo = sample_document_color(core.doc_store(), doc_id, 65, 45, false).unwrap();
    assert_eq!(after_undo[3], 0);

    // Vector Path operations: add 2 overlapping rects -> Union, Divide, Blend, Stroke to Path, Reverse, Simplify
    let rect_a = VectorItem {
        id: VectorItemId(0),
        name: Some("Rect A".to_owned()),
        visible: true,
        locked: false,
        geometry: VectorGeometry::Rect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 40.0,
            corner_radius: 0.0,
        },
        fill_rgba: Some([220, 40, 40, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: Some(VectorStrokeStyle {
            rgba: [20, 20, 20, 255],
            width_px: 4.0,
            ..Default::default()
        }),
        transform: IDENTITY_AFFINE_2D,
    };
    let rect_b = VectorItem {
        id: VectorItemId(0),
        name: Some("Rect B".to_owned()),
        visible: true,
        locked: false,
        geometry: VectorGeometry::Rect {
            x: 30.0,
            y: 20.0,
            width: 40.0,
            height: 40.0,
            corner_radius: 0.0,
        },
        fill_rgba: Some([40, 80, 220, 255]),
        fill_rule: VectorFillRule::NonZero,
        stroke: None,
        transform: IDENTITY_AFFINE_2D,
    };
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::AddVectorItem {
                layer_id: None,
                item: rect_a,
                force_new_layer: true,
            },
        ))
        .ok
    );
    let vlayer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::AddVectorItem {
                layer_id: Some(vlayer_id),
                item: rect_b,
                force_new_layer: false,
            },
        ))
        .ok
    );
    let ids: Vec<VectorItemId> = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == vlayer_id)
        .unwrap()
        .vector_items
        .iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids.len(), 2);

    // Blend 3 steps -> 2 + 3 = 5 items, then Undo back to 2
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::BlendVectorItems {
                layer_id: vlayer_id,
                item_a: ids[0],
                item_b: ids[1],
                steps: 3,
            },
        ))
        .ok
    );
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == vlayer_id)
            .unwrap()
            .vector_items
            .len(),
        5
    );
    assert!(core.dispatch_inner(env("10", EditorCommand::Undo)).ok);

    // Union -> collapses 2 overlapping rects into 1 combined path
    assert!(
        core.dispatch_inner(env(
            "11",
            EditorCommand::BooleanVectorPaths {
                layer_id: vlayer_id,
                item_ids: ids.clone(),
                boolean_op: PathBooleanOp::Union,
            },
        ))
        .ok
    );
    let union_items = &core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == vlayer_id)
        .unwrap()
        .vector_items;
    assert_eq!(union_items.len(), 1);
    let union_id = union_items[0].id;

    // Reverse, Simplify, and Stroke to Path all succeed cleanly
    assert!(
        core.dispatch_inner(env(
            "12",
            EditorCommand::ReverseVectorPath {
                layer_id: vlayer_id,
                item_id: union_id,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "13",
            EditorCommand::SimplifyVectorPath {
                layer_id: vlayer_id,
                item_id: union_id,
                tolerance_px: 1.5,
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "14",
            EditorCommand::StrokeVectorItemToPath {
                layer_id: vlayer_id,
                item_id: union_id,
            },
        ))
        .ok
    );
}

#[test]
fn layer_properties_set_coalesce_undo_redo_and_default_normalization() {
    let mut core = EditorCore::new(EditorConfig::default());
    let _ = core.dispatch_inner(env(
        "1",
        EditorCommand::NewDocument {
            title: Some("PropsDoc".into()),
            width: 64,
            height: 64,
        },
    ));
    let layer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .unwrap()
            .properties
            .is_none(),
        "new layers default to properties: None"
    );

    // Gesture-coalesced updates merge into 1 history step
    let p1 = editor_protocol::LayerProperties {
        fill_opacity: 0.75,
        color_tag: Some([224, 72, 72]),
        ..Default::default()
    };
    let p2 = editor_protocol::LayerProperties {
        fill_opacity: 0.5,
        color_tag: Some([78, 144, 232]),
        blend_if_enabled: true,
        blend_if_this_range: [16, 240],
        ..Default::default()
    };
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::SetLayerProperties {
                layer_id,
                properties: Some(p1),
                gesture_id: Some("g-props".into()),
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::SetLayerProperties {
                layer_id,
                properties: Some(p2.clone()),
                gesture_id: Some("g-props".into()),
            },
        ))
        .ok
    );
    let cur = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .unwrap()
        .properties
        .clone();
    assert_eq!(cur, Some(p2.clone()));

    // Single Undo restores None because the two gesture updates coalesced
    assert!(core.dispatch_inner(env("4", EditorCommand::Undo)).ok);
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .unwrap()
            .properties
            .is_none()
    );
    // Redo restores p2
    assert!(core.dispatch_inner(env("5", EditorCommand::Redo)).ok);
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .unwrap()
            .properties,
        Some(p2)
    );

    // Passing default LayerProperties normalizes cleanly to None
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SetLayerProperties {
                layer_id,
                properties: Some(editor_protocol::LayerProperties::default()),
                gesture_id: None,
            },
        ))
        .ok
    );
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .unwrap()
            .properties
            .is_none()
    );
}

#[test]
fn path_node_ops_delete_add_corner_smooth_round_join_break_and_undo() {
    use editor_protocol::{
        PathNodeOp, VectorFillRule, VectorGeometry, VectorPathCommand, VectorPathNodeRef,
    };

    let mut core = EditorCore::new(EditorConfig::default());
    let _ = core.dispatch_inner(env(
        "1",
        EditorCommand::NewDocument {
            title: Some("NodeOps".into()),
            width: 256,
            height: 256,
        },
    ));
    assert!(
        core.dispatch_inner(env("2", EditorCommand::AddVectorLayer { name: None }))
            .ok
    );
    let layer_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();

    // Add a 4-vertex closed square path
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddVectorItem {
                layer_id: Some(layer_id),
                item: editor_protocol::VectorItem {
                    id: editor_protocol::VectorItemId(0),
                    name: Some("Square".into()),
                    visible: true,
                    locked: false,
                    geometry: VectorGeometry::Path {
                        commands: vec![
                            VectorPathCommand::MoveTo { x: 20.0, y: 20.0 },
                            VectorPathCommand::LineTo { x: 120.0, y: 20.0 },
                            VectorPathCommand::LineTo { x: 120.0, y: 120.0 },
                            VectorPathCommand::LineTo { x: 20.0, y: 120.0 },
                            VectorPathCommand::Close,
                        ],
                        closed: true,
                    },
                    fill_rgba: Some([80, 140, 220, 255]),
                    fill_rule: VectorFillRule::NonZero,
                    stroke: None,
                    transform: editor_protocol::IDENTITY_AFFINE_2D,
                },
                force_new_layer: false,
            },
        ))
        .ok
    );
    let item_id = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.id == layer_id)
        .unwrap()
        .vector_items[0]
        .id;

    let n1 = VectorPathNodeRef {
        layer_id,
        item_id,
        cmd_idx: 1,
        slot: 0,
    };

    // 1. AddMidpoint inserts a node after index 1 (4 -> 5 anchors)
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::AddMidpoint,
            },
        ))
        .ok
    );
    let doc_id = core.state().active_document().unwrap().id;
    let count_anchors = |core: &EditorCore| -> usize {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        match &l.vector_data().unwrap().items[0].geometry {
            VectorGeometry::Path { commands, .. } => commands
                .iter()
                .filter(|c| !matches!(c, VectorPathCommand::Close))
                .count(),
            _ => 0,
        }
    };
    assert_eq!(count_anchors(&core), 5);

    // 2. Delete removes index 1 (5 -> 4 anchors)
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::Delete,
            },
        ))
        .ok
    );
    assert_eq!(count_anchors(&core), 4);

    // 3. ToSmooth converts segments around index 1 to CubicTo, ToCorner restores LineTo
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::ToSmooth,
            },
        ))
        .ok
    );
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        if let VectorGeometry::Path { commands, .. } = &l.vector_data().unwrap().items[0].geometry {
            assert!(matches!(commands[1], VectorPathCommand::CubicTo { .. }));
        } else {
            panic!("expected Path");
        }
    }
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::ToCorner,
            },
        ))
        .ok
    );

    // 4. RoundCorner replaces 1 corner node with 2 nodes (LineTo + CubicTo fillet)
    assert!(
        core.dispatch_inner(env(
            "8",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::RoundCorner { radius_px: 15.0 },
            },
        ))
        .ok
    );
    assert_eq!(count_anchors(&core), 5);

    // 5. Break opens the closed path; Join closes it back
    assert!(
        core.dispatch_inner(env(
            "9",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n1],
                node_op: PathNodeOp::Break,
            },
        ))
        .ok
    );
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        if let VectorGeometry::Path { closed, .. } = &l.vector_data().unwrap().items[0].geometry {
            assert!(!closed, "Break should open closed path");
        }
    }
    let n0 = VectorPathNodeRef {
        layer_id,
        item_id,
        cmd_idx: 0,
        slot: 0,
    };
    assert!(
        core.dispatch_inner(env(
            "10",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n0, n1],
                node_op: PathNodeOp::Join,
            },
        ))
        .ok
    );
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        if let VectorGeometry::Path { closed, .. } = &l.vector_data().unwrap().items[0].geometry {
            assert!(*closed, "Join on same open path should close it");
        }
    }

    // Undo restores open path
    assert!(core.dispatch_inner(env("11", EditorCommand::Undo)).ok);
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        if let VectorGeometry::Path { closed, .. } = &l.vector_data().unwrap().items[0].geometry {
            assert!(!closed, "Undo should restore open path");
        }
    }

    // 6. DeleteSegment on an open path splits it into 2 separate open paths omitting the segment
    let n2 = VectorPathNodeRef {
        layer_id,
        item_id,
        cmd_idx: 2,
        slot: 0,
    };
    let n3 = VectorPathNodeRef {
        layer_id,
        item_id,
        cmd_idx: 3,
        slot: 0,
    };
    assert!(
        core.dispatch_inner(env(
            "12",
            EditorCommand::EditVectorPathNodes {
                layer_id,
                nodes: vec![n2, n3],
                node_op: PathNodeOp::DeleteSegment,
            },
        ))
        .ok
    );
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        assert_eq!(
            l.vector_data().unwrap().items.len(),
            2,
            "DeleteSegment in middle of open path splits into 2 open paths"
        );
    }
    assert!(core.dispatch_inner(env("13", EditorCommand::Undo)).ok);
    {
        let g = core.doc_store().read().unwrap();
        let l = g
            .get(doc_id)
            .unwrap()
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        assert_eq!(
            l.vector_data().unwrap().items.len(),
            1,
            "Undo restores single open path"
        );
    }
}

#[test]
fn layer_properties_blend_if_gates_pixels_by_luminance() {
    let mut core = EditorCore::new(EditorConfig::default());
    let _ = core.dispatch_inner(env(
        "1",
        EditorCommand::NewDocument {
            title: Some("BlendIfDoc".into()),
            width: 8,
            height: 8,
        },
    ));
    // Fill bottom layer with solid white, add top layer filled with dark red (luma ~21)
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::FillSelection {
                rgba: [255, 255, 255, 255],
            },
        ))
        .ok
    );
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::AddEmptyLayer {
                name: Some("DarkTop".into()),
            },
        ))
        .ok
    );
    let top_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env(
            "4",
            EditorCommand::FillSelection {
                rgba: [100, 0, 0, 255],
            },
        ))
        .ok
    );

    let doc_id = core.state().active_document().unwrap().id;
    let sample_center = |core: &EditorCore| -> [u8; 4] {
        let (_, _, _, rgba) = render_document_preview_rgba(core.doc_store(), doc_id, 8).unwrap();
        let idx = (4 * 8 + 4) * 4;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    };
    assert_eq!(sample_center(&core), [100, 0, 0, 255]);

    // Enable Blend-If requiring this_luma >= 128 -> dark red pixel (luma ~21) is gated out -> white shows through
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::SetLayerProperties {
                layer_id: top_id,
                properties: Some(editor_protocol::LayerProperties {
                    blend_if_enabled: true,
                    blend_if_this_range: [128, 255],
                    ..Default::default()
                }),
                gesture_id: None,
            },
        ))
        .ok
    );
    assert_eq!(sample_center(&core), [255, 255, 255, 255]);
}

#[test]
fn mesh_warp_transform_and_layer_group_hierarchy_undo_redo() {
    use editor_protocol::{EditorResample, TransformSpec, TransformTargetKind};

    let mut core = EditorCore::new(EditorConfig::default());
    let _ = core.dispatch_inner(env(
        "1",
        EditorCommand::NewDocument {
            title: Some("WarpGroupDoc".into()),
            width: 64,
            height: 64,
        },
    ));
    let base_id = core
        .state()
        .active_document()
        .unwrap()
        .active_layer_id
        .unwrap();
    assert!(
        core.dispatch_inner(env(
            "2",
            EditorCommand::FillSelection {
                rgba: [40, 180, 90, 255],
            },
        ))
        .ok
    );

    // 1. MeshWarp (Arc preset) transforms pixels cleanly and supports Undo
    let src_rect = [0.0, 0.0, 64.0, 64.0];
    let grid = crate::warp_preset_grid(src_rect, "Arc", 0.35);
    assert!(
        core.dispatch_inner(env(
            "3",
            EditorCommand::CommitTransform {
                spec: TransformSpec::MeshWarp { src_rect, grid },
                target: TransformTargetKind::ActiveLayerOrSelection,
                resample: EditorResample::Bilinear,
            },
        ))
        .ok
    );
    assert!(core.dispatch_inner(env("4", EditorCommand::Undo)).ok);

    // 2. AddLayerGroup parents selected layer, hiding Group hides child in compositing, Undo removes Group
    assert!(
        core.dispatch_inner(env(
            "5",
            EditorCommand::AddLayerGroup {
                name: Some("Folder A".into()),
                member_ids: vec![base_id],
            },
        ))
        .ok
    );
    let doc_id = core.state().active_document().unwrap().id;
    let group_id = core
        .state()
        .active_document()
        .unwrap()
        .layers
        .iter()
        .find(|l| l.kind == editor_protocol::LayerKind::Group)
        .unwrap()
        .id;
    assert_eq!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == base_id)
            .unwrap()
            .parent_id,
        Some(group_id)
    );

    // Hiding the Group hides its child pixel on canvas
    assert!(
        core.dispatch_inner(env(
            "6",
            EditorCommand::SetLayerVisibility {
                layer_id: group_id,
                visible: false,
            },
        ))
        .ok
    );
    let (_, _, _, rgba) = render_document_preview_rgba(core.doc_store(), doc_id, 64).unwrap();
    assert_eq!(rgba[(32 * 64 + 32) * 4 + 3], 0, "hidden group hides child");

    // Collapse/expand toggle works
    assert!(
        core.dispatch_inner(env(
            "7",
            EditorCommand::SetGroupExpanded {
                layer_id: group_id,
                expanded: false,
            },
        ))
        .ok
    );
    assert!(
        !core
            .state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == group_id)
            .unwrap()
            .group_expanded
    );

    // Undo visibility + Undo AddLayerGroup restores unparented base layer
    assert!(core.dispatch_inner(env("8", EditorCommand::Undo)).ok);
    assert!(core.dispatch_inner(env("9", EditorCommand::Undo)).ok);
    assert!(
        core.state()
            .active_document()
            .unwrap()
            .layers
            .iter()
            .find(|l| l.id == base_id)
            .unwrap()
            .parent_id
            .is_none()
    );
}
