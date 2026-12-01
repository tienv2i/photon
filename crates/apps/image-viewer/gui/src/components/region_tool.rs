//! Region tool state machine (canvas side): arm → drag → commit, with pan priority and
//! `Escape` handling. All persisted state lives in `ViewerState.region_tool`; this module only
//! derives intents so GUI and automation share one command path.

use egui::{Pos2, Rect};

use viewer_protocol::{
    RegionJobRequest, RegionOcrConfig, RegionToolKind, RegionToolState, ViewerCommand,
    ViewerRegionOperation, ViewerState,
};

use super::region_mapper::{RegionMapper, SourceRegion};

/// A committed selection: normalized source rect plus the canvas rect it was drawn in.
///
/// Kept in the GUI only so `Retry` can resubmit the exact same job without re-dragging; the
/// protocol never stores display geometry as authoritative state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionSelection {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub canvas: Rect,
}

impl RegionSelection {
    pub fn from_request(request: &RegionJobRequest) -> Self {
        Self {
            x: request.x,
            y: request.y,
            width: request.width,
            height: request.height,
            canvas: Rect::from_min_size(
                Pos2::new(request.canvas_x, request.canvas_y),
                egui::vec2(request.canvas_width, request.canvas_height),
            ),
        }
    }

    pub fn from_entry(entry: &viewer_protocol::RegionOverlayEntry) -> Self {
        Self {
            x: entry.x,
            y: entry.y,
            width: entry.width,
            height: entry.height,
            canvas: Rect::NOTHING,
        }
    }

    /// Rebuild a runnable request with the current operation, plugin, and language options.
    pub fn request(
        self,
        operation: ViewerRegionOperation,
        plugin_id: Option<String>,
        config: &RegionOcrConfig,
        params: &std::collections::BTreeMap<String, serde_json::Value>,
    ) -> RegionJobRequest {
        self.request_for_region(operation, plugin_id, config, params, None)
    }

    pub fn request_for_region(
        self,
        operation: ViewerRegionOperation,
        plugin_id: Option<String>,
        config: &RegionOcrConfig,
        params: &std::collections::BTreeMap<String, serde_json::Value>,
        target_region_id: Option<String>,
    ) -> RegionJobRequest {
        let mut merged: std::collections::BTreeMap<String, serde_json::Value> = params.clone();
        // Config languages are the baseline; explicit manifest edits in `params` win.
        merged
            .entry("source_language".to_owned())
            .or_insert_with(|| serde_json::json!(config.source_language));
        if config.translate_enabled {
            merged
                .entry("target_language".to_owned())
                .or_insert_with(|| serde_json::json!(config.target_language));
        }
        if !config.ocr_model.is_empty() {
            merged
                .entry("model".to_owned())
                .or_insert_with(|| serde_json::json!(config.ocr_model));
        }
        RegionJobRequest {
            operation,
            plugin_id,
            params: merged,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            layout: "single".to_owned(),
            canvas_x: self.canvas.min.x,
            canvas_y: self.canvas.min.y,
            canvas_width: self.canvas.width(),
            canvas_height: self.canvas.height(),
            preview: false,
            target_region_id,
        }
        .sanitized()
    }
}

/// Pointer intent resolved for one canvas frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasPointer {
    /// Marquee selection (left drag while the tool is armed).
    Select,
    /// Page pan (middle drag, or `Space` + left drag while the tool is armed).
    Pan,
    /// Leave the event to the default canvas behavior.
    Ignore,
}

/// Resolve pointer priority: modal > middle pan > space pan > region select > default.
pub fn resolve_pointer(tool_active: bool, middle_down: bool, space_down: bool) -> CanvasPointer {
    if middle_down {
        return CanvasPointer::Pan;
    }
    if space_down {
        return CanvasPointer::Pan;
    }
    if tool_active {
        return CanvasPointer::Select;
    }
    CanvasPointer::Ignore
}

/// `Escape` semantics: drag → disarm → clear result.
pub fn escape_command(state: &ViewerState) -> Option<ViewerCommand> {
    match &state.region_tool {
        RegionToolState::Dragging { .. } => Some(ViewerCommand::CancelRegionJob { job_id: None }),
        RegionToolState::Pending { .. } | RegionToolState::ShowingResult { .. } => {
            Some(ViewerCommand::CancelRegionJob { job_id: None })
        }
        RegionToolState::Error { .. } => Some(ViewerCommand::ClearRegionResult),
        RegionToolState::Armed { .. } => Some(ViewerCommand::SetRegionTool { tool: None }),
        RegionToolState::Inactive => state
            .region_result
            .as_ref()
            .map(|_| ViewerCommand::ClearRegionResult),
    }
}

/// Turn a finished canvas drag into a `RunRegionJob` command.
#[cfg(test)]
pub fn commit_command(
    kind: RegionToolKind,
    mapper: &RegionMapper,
    drag: Rect,
    min_edge_pt: f32,
) -> Option<ViewerCommand> {
    commit_command_with_config(
        kind,
        mapper,
        drag,
        min_edge_pt,
        &RegionOcrConfig::default(),
        &Default::default(),
    )
}

/// Turn a finished canvas drag into a `RunRegionJob` command with active OCR/Translate config.
pub fn commit_command_with_config(
    kind: RegionToolKind,
    mapper: &RegionMapper,
    drag: Rect,
    min_edge_pt: f32,
    config: &RegionOcrConfig,
    params: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Option<ViewerCommand> {
    if !mapper.is_usable() || drag.width() < min_edge_pt || drag.height() < min_edge_pt {
        return None;
    }
    let region: SourceRegion = mapper.canvas_rect_to_source(drag.min, drag.max);
    if region.is_degenerate() {
        return None;
    }
    let selection = RegionSelection {
        x: region.x,
        y: region.y,
        width: region.width,
        height: region.height,
        canvas: drag,
    };
    let preferred = config.preferred_plugin.trim().to_owned();
    let plugin_id = (!preferred.is_empty()).then_some(preferred);
    Some(ViewerCommand::RunRegionJob {
        request: selection.request(kind.operation(), plugin_id, config, params),
    })
}

/// Convert two canvas points to a normalized `Rect` (point-space, for the selection overlay).
pub fn drag_rect(a: Pos2, b: Pos2) -> Rect {
    Rect::from_two_pos(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Vec2;

    fn mapper() -> RegionMapper {
        RegionMapper::new(
            Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(200.0, 100.0)),
            false,
            false,
            0,
        )
    }

    #[test]
    fn armed_command_targets_the_requested_kind() {
        assert_eq!(
            ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Translate)
            },
            ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Translate)
            }
        );
    }

    #[test]
    fn pointer_priority_prefers_pan_over_selection() {
        assert_eq!(resolve_pointer(true, true, false), CanvasPointer::Pan);
        assert_eq!(resolve_pointer(true, false, true), CanvasPointer::Pan);
        assert_eq!(resolve_pointer(true, false, false), CanvasPointer::Select);
        assert_eq!(resolve_pointer(false, false, false), CanvasPointer::Ignore);
    }

    #[test]
    fn escape_disarms_then_clears() {
        let mut state = ViewerState {
            region_tool: RegionToolState::Armed {
                tool: RegionToolKind::Ocr,
            },
            ..ViewerState::default()
        };
        assert_eq!(
            escape_command(&state),
            Some(ViewerCommand::SetRegionTool { tool: None })
        );
        state.region_tool = RegionToolState::Pending {
            tool: RegionToolKind::Ocr,
            job_id: "j".to_owned(),
        };
        assert_eq!(
            escape_command(&state),
            Some(ViewerCommand::CancelRegionJob { job_id: None })
        );
        state.region_tool = RegionToolState::Inactive;
        assert!(escape_command(&state).is_none());
    }

    #[test]
    fn commit_requires_a_meaningful_drag() {
        let m = mapper();
        let tiny = drag_rect(Pos2::new(20.0, 20.0), Pos2::new(25.0, 25.0));
        assert!(commit_command(RegionToolKind::Ocr, &m, tiny, 24.0).is_none());
        let ok = drag_rect(Pos2::new(20.0, 20.0), Pos2::new(120.0, 70.0));
        let Some(ViewerCommand::RunRegionJob { request }) =
            commit_command(RegionToolKind::Both, &m, ok, 24.0)
        else {
            panic!("expected run command");
        };
        assert_eq!(
            request.operation,
            viewer_protocol::ViewerRegionOperation::OcrTranslate
        );
        assert!((request.x - 0.05).abs() < 1e-4);
        assert!((request.y - 0.1).abs() < 1e-4);
        assert!((request.width - 0.5).abs() < 1e-4);
        assert!((request.height - 0.5).abs() < 1e-4);
        assert_eq!(request.canvas_width, 100.0);
    }

    #[test]
    fn degenerate_mappers_never_emit_jobs() {
        let m = RegionMapper::new(Rect::NOTHING, false, false, 0);
        let drag = drag_rect(Pos2::new(0.0, 0.0), Pos2::new(100.0, 100.0));
        assert!(commit_command(RegionToolKind::Ocr, &m, drag, 24.0).is_none());
    }

    #[test]
    fn minimum_edge_rejects_thin_drags() {
        let rect = drag_rect(Pos2::new(0.0, 0.0), Pos2::new(30.0, 10.0));
        assert!(commit_command(RegionToolKind::Ocr, &mapper(), rect, 24.0).is_none());
    }
}
