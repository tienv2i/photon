//! Region tool state machine (canvas side): arm → drag → commit, with pan priority and
//! `Escape` handling. All authoritative state lives in `ViewerState.region_tool`; this module
//! derives generic `InvokePluginAction` / `SetPluginPanelTool` commands for the active plugin.

use std::collections::BTreeMap;

use egui::{Pos2, Rect};

use viewer_protocol::{
    PluginRegionEntry, RegionToolState, ViewerCommand, ViewerPluginActionRequest,
    ViewerRegionSelection, ViewerState,
};

use super::region_mapper::{RegionMapper, SourceRegion};

/// A committed selection: normalized source rect plus the canvas rect it was drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionSelection {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub canvas: Rect,
}

impl RegionSelection {
    pub fn from_wire(sel: &ViewerRegionSelection) -> Self {
        Self {
            x: sel.x,
            y: sel.y,
            width: sel.width,
            height: sel.height,
            canvas: Rect::from_min_size(
                Pos2::new(sel.canvas_x, sel.canvas_y),
                egui::vec2(sel.canvas_width, sel.canvas_height),
            ),
        }
    }

    pub fn from_entry(entry: &PluginRegionEntry) -> Self {
        Self {
            x: entry.x,
            y: entry.y,
            width: entry.width,
            height: entry.height,
            canvas: Rect::NOTHING,
        }
    }

    pub fn into_wire(self) -> ViewerRegionSelection {
        ViewerRegionSelection {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            layout: "single".to_owned(),
            canvas_x: self.canvas.min.x,
            canvas_y: self.canvas.min.y,
            canvas_width: self.canvas.width(),
            canvas_height: self.canvas.height(),
        }
    }

    pub fn action_request(
        self,
        plugin_id: &str,
        action_id: &str,
        hook: Option<&str>,
        panel_id: Option<&str>,
        params: &BTreeMap<String, serde_json::Value>,
        target_region_id: Option<String>,
    ) -> ViewerPluginActionRequest {
        ViewerPluginActionRequest {
            plugin_id: plugin_id.to_owned(),
            action_id: action_id.to_owned(),
            hook: hook.map(str::to_owned),
            panel_id: panel_id.map(str::to_owned),
            params: params.clone(),
            region: Some(self.into_wire()),
            target_region_id,
            preview: false,
        }
        .sanitized()
    }
}

/// Pointer intent resolved for one canvas frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasPointer {
    /// Marquee selection (left drag while a region plugin tool is armed).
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

/// `Escape` semantics: drag/pending → cancel job; showing/error → clear panel results; armed → pointer mode.
pub fn escape_command(state: &ViewerState) -> Option<ViewerCommand> {
    match &state.region_tool {
        RegionToolState::Dragging { .. } | RegionToolState::Pending { .. } => {
            Some(ViewerCommand::CancelPluginJob {
                job_id: None,
                plugin_id: None,
            })
        }
        RegionToolState::ShowingResult {
            panel_unique_id, ..
        }
        | RegionToolState::Error {
            panel_unique_id, ..
        } => Some(ViewerCommand::ClearPluginPanelResults {
            panel_unique_id: panel_unique_id.clone(),
        }),
        RegionToolState::Armed { panel_unique_id } => Some(ViewerCommand::SetPluginPanelTool {
            panel_unique_id: panel_unique_id.clone(),
            pointer_mode: true,
        }),
        RegionToolState::Inactive => state
            .active_region_panel_id
            .as_ref()
            .filter(|uid| {
                state
                    .plugin_panels
                    .get(*uid)
                    .is_some_and(|panel| !panel.regions.is_empty())
            })
            .map(|uid| ViewerCommand::ClearPluginPanelResults {
                panel_unique_id: uid.clone(),
            }),
    }
}

/// Target plugin action metadata used when turning a canvas drag into a domain command.
pub struct RegionActionTarget<'a> {
    pub plugin_id: &'a str,
    pub action_id: &'a str,
    pub hook: Option<&'a str>,
    pub panel_id: Option<&'a str>,
    pub params: &'a BTreeMap<String, serde_json::Value>,
}

/// Turn a finished canvas drag into a `ViewerCommand::InvokePluginAction`.
pub fn commit_action_command(
    target: RegionActionTarget<'_>,
    mapper: &RegionMapper,
    drag: Rect,
    min_edge_pt: f32,
) -> Option<ViewerCommand> {
    if target.plugin_id.trim().is_empty()
        || !mapper.is_usable()
        || drag.width() < min_edge_pt
        || drag.height() < min_edge_pt
    {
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
    Some(ViewerCommand::InvokePluginAction {
        request: selection.action_request(
            target.plugin_id,
            target.action_id,
            target.hook,
            target.panel_id,
            target.params,
            None,
        ),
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
    fn pointer_priority_prefers_pan_over_selection() {
        assert_eq!(resolve_pointer(true, true, false), CanvasPointer::Pan);
        assert_eq!(resolve_pointer(true, false, true), CanvasPointer::Pan);
        assert_eq!(resolve_pointer(true, false, false), CanvasPointer::Select);
        assert_eq!(resolve_pointer(false, false, false), CanvasPointer::Ignore);
    }

    #[test]
    fn escape_disarms_cancels_or_clears() {
        let puid = "plugin:photon.ocr-translate:ocr_translate".to_owned();
        let mut state = ViewerState {
            region_tool: RegionToolState::Armed {
                panel_unique_id: puid.clone(),
            },
            ..ViewerState::default()
        };
        assert_eq!(
            escape_command(&state),
            Some(ViewerCommand::SetPluginPanelTool {
                panel_unique_id: puid.clone(),
                pointer_mode: true,
            })
        );
        state.region_tool = RegionToolState::Pending {
            panel_unique_id: puid.clone(),
            job_id: "j".to_owned(),
        };
        assert_eq!(
            escape_command(&state),
            Some(ViewerCommand::CancelPluginJob {
                job_id: None,
                plugin_id: None,
            })
        );
        state.region_tool = RegionToolState::Inactive;
        assert!(escape_command(&state).is_none());
    }

    #[test]
    fn commit_requires_a_meaningful_drag() {
        let m = mapper();
        let tiny = drag_rect(Pos2::new(20.0, 20.0), Pos2::new(25.0, 25.0));
        assert!(
            commit_action_command(
                RegionActionTarget {
                    plugin_id: "photon.ocr-translate",
                    action_id: "run_ocr_translate",
                    hook: None,
                    panel_id: Some("ocr_translate"),
                    params: &BTreeMap::new(),
                },
                &m,
                tiny,
                24.0,
            )
            .is_none()
        );
        let ok = drag_rect(Pos2::new(20.0, 20.0), Pos2::new(120.0, 70.0));
        let Some(ViewerCommand::InvokePluginAction { request }) = commit_action_command(
            RegionActionTarget {
                plugin_id: "photon.ocr-translate",
                action_id: "run_ocr_translate",
                hook: Some("viewer.image_region_action.v1"),
                panel_id: Some("ocr_translate"),
                params: &BTreeMap::new(),
            },
            &m,
            ok,
            24.0,
        ) else {
            panic!("expected InvokePluginAction command");
        };
        let region = request.region.expect("region");
        assert!((region.x - 0.05).abs() < 1e-4);
        assert!((region.y - 0.1).abs() < 1e-4);
        assert!((region.width - 0.5).abs() < 1e-4);
        assert!((region.height - 0.5).abs() < 1e-4);
        assert_eq!(region.canvas_width, 100.0);
    }

    #[test]
    fn degenerate_mappers_never_emit_jobs() {
        let m = RegionMapper::new(Rect::NOTHING, false, false, 0);
        let drag = drag_rect(Pos2::new(0.0, 0.0), Pos2::new(100.0, 100.0));
        assert!(
            commit_action_command(
                RegionActionTarget {
                    plugin_id: "photon.ocr-translate",
                    action_id: "run_ocr_translate",
                    hook: None,
                    panel_id: None,
                    params: &BTreeMap::new(),
                },
                &m,
                drag,
                24.0,
            )
            .is_none()
        );
    }
}
