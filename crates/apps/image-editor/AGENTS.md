# AI Agent Rules — Photon Image Editor (`crates/apps/image-editor/*`)

Tuân thủ đồng thời `AGENTS.md` gốc và `.agents/skills/image-editor-engineer/SKILL.md`.

## Kiến trúc & Ranh giới Bắt buộc

1. **6-Crate Isolation**:
   - `editor-protocol`: thuần DTO/command/query/event/config — `0` runtime/decoder/GUI deps.
   - `editor-core`: single authoritative owner cho `EditorDocument`, sparse `256×256` CoW `TiledSurface`/`TiledMask`, incremental compositor, Undo/Redo history với memory/step budgets — `0` GUI deps.
   - `editor-host`: lifecycle, IPC, journal, config/recent persistence, sandbox replay — `0` GUI deps.
   - `editor-headless`: pure headless service & replay runner — `0` GUI deps.
   - `editor-cli` (`photon-image-editorctl`): lightweight CLI & MCP stdio controller — `0` GUI, `0` image decoder, `0` `fw-runtime`/`editor-core`/`editor-host`.
   - `editor-gui` (`photon-image-editor`): `eframe/glow` + `comp-egui-kit` + `comp-egui-viewport` — chỉ giữ ephemeral UI state, interaction state và GPU tile pool.
2. **Non-Destructive & Tiled Canvas**:
   - Không clone full document cho mỗi edit; dùng metadata transaction + tile delta.
   - Không cấp phát full-canvas RGBA buffer cho empty layer hoặc CoW duplicate layer.
   - Không dùng full-document RGBA composite làm đường render mặc định cho mỗi frame.
   - Mọi công cụ chưa triển khai trong Phase 9 phải `disabled` / đánh dấu rõ chưa hỗ trợ, không tạo fake functionality.
3. **Config & UI Rules**:
   - `config.json` độc lập tại `~/.config/photon-image-editor[-dev]/config.json` tách biệt với `ui_state.json`.
   - Tuân thủ toàn bộ 8 Luật Thiết kế Giao diện Dùng Chung trong `AGENTS.md` gốc.
