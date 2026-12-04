//! Shared right-side dockable Sidebar container & reorderable/collapsible/pinnable Panel cards (`L2`).
//!
//! Designed for reuse across Photon applications (`Viewer`, `Browser`, `Editor`) so multiple
//! domain panels (`Inspector`, `Color & Light`, future `Layers`, `Histogram`) share one clean,
//! borderless dock with:
//! - Per-panel title bar (collapse chevron, icon, title, Pin toggle, drag & `↑/↓` reordering)
//! - Conditional `Options` button (strictly hidden when `has_options == false`)
//! - Per-panel Close button (`✕`), hiding the sidebar automatically when 0 panels remain open
//! - Inter-panel vertical splitter (`sidebar_splitter`) where dragging upward lets the lower
//!   panel cover/clip the upper panel cleanly rather than allowing arbitrary solo resizing.

use std::collections::{BTreeMap, BTreeSet};

use egui::{
    Align, CornerRadius, CursorIcon, Frame, Layout, Margin, Pos2, Rect, Response, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::icons::{Icon, paint_icon};
use crate::theme::{DesignTokens, active_palette};

pub const MIN_SIDEBAR_PANEL_HEIGHT: f32 = 30.0;

/// Context-data key used by [`render_panel_card`] to tell [`sidebar_spring`] whether the current
/// panel body has a fixed height budget (docked panel, or floating panel resized by hand).
const SIDEBAR_SPRING_FILL_KEY: &str = "photon.sidebar.spring_fill";

fn spring_fill_id() -> egui::Id {
    egui::Id::unique(SIDEBAR_SPRING_FILL_KEY)
}

/// One vertical stack of tabbed panels in a dynamic sidebar dock.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DockTabGroup {
    pub id: String,
    pub tabs: Vec<String>,
    pub active_tab: usize,
}

/// Persistent state for a dynamic tabbed sidebar (Editor right dock).
///
/// This is additive: existing apps continue to use [`SidebarDockState`] unchanged.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TabbedSidebarDockState {
    pub groups: Vec<DockTabGroup>,
    pub collapsed: BTreeSet<String>,
    pub pinned: BTreeSet<String>,
    pub floating_groups: BTreeSet<String>,
    pub floating_rects: BTreeMap<String, [f32; 4]>,
    pub split_heights: BTreeMap<String, f32>,
    next_group_seq: u64,
}

impl TabbedSidebarDockState {
    pub fn new(default_groups: &[&[&str]]) -> Self {
        Self {
            groups: default_groups
                .iter()
                .enumerate()
                .map(|(i, tabs)| DockTabGroup {
                    id: format!("grp_{i}"),
                    tabs: tabs.iter().map(|t| (*t).to_owned()).collect(),
                    active_tab: 0,
                })
                .collect(),
            next_group_seq: default_groups.len() as u64,
            ..Self::default()
        }
    }

    fn normalize(&mut self) {
        self.groups.retain(|g| !g.tabs.is_empty());
        for (gi, g) in self.groups.iter_mut().enumerate() {
            if g.id.is_empty() {
                g.id = format!("grp_{gi}");
            }
            g.active_tab = g.active_tab.min(g.tabs.len() - 1);
        }
        let live: BTreeSet<String> = self.groups.iter().map(|g| g.id.clone()).collect();
        self.collapsed.retain(|id| live.contains(id));
        self.pinned.retain(|id| live.contains(id));
        self.floating_groups.retain(|id| live.contains(id));
        self.floating_rects.retain(|id, _| live.contains(id));
        self.split_heights.retain(|id, _| live.contains(id));
    }

    fn next_group_id(&mut self) -> String {
        loop {
            let id = format!("grp_{}", self.next_group_seq);
            self.next_group_seq += 1;
            if !self.groups.iter().any(|g| g.id == id) {
                return id;
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.normalize();
    }

    pub fn is_open(&self, tab_id: &str) -> bool {
        self.groups
            .iter()
            .any(|g| g.tabs.iter().any(|t| t == tab_id))
    }

    pub fn group_of(&self, tab_id: &str) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.tabs.iter().any(|t| t == tab_id))
    }

    pub fn is_collapsed(&self, group_id: &str) -> bool {
        self.collapsed.contains(group_id)
    }

    pub fn set_collapsed(&mut self, group_id: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(group_id.to_owned());
        } else {
            self.collapsed.remove(group_id);
        }
    }

    pub fn is_pinned(&self, group_id: &str) -> bool {
        self.pinned.contains(group_id)
    }

    pub fn set_pinned(&mut self, group_id: &str, pinned: bool) {
        if pinned {
            self.pinned.insert(group_id.to_owned());
        } else {
            self.pinned.remove(group_id);
        }
    }

    pub fn is_floating(&self, group_id: &str) -> bool {
        self.floating_groups.contains(group_id)
    }

    pub fn set_floating(&mut self, group_id: &str, floating: bool) {
        if floating {
            self.floating_groups.insert(group_id.to_owned());
        } else {
            self.floating_groups.remove(group_id);
        }
    }

    pub fn floating_rect(&self, group_id: &str) -> Option<[f32; 4]> {
        self.floating_rects.get(group_id).copied()
    }

    pub fn set_floating_rect(&mut self, group_id: &str, rect: [f32; 4]) {
        if rect.iter().all(|v| v.is_finite()) {
            self.floating_rects.insert(group_id.to_owned(), rect);
        }
    }

    pub fn split_height(&self, group_id: &str) -> Option<f32> {
        self.split_heights.get(group_id).copied()
    }

    pub fn set_split_height(&mut self, group_id: &str, height_pt: f32) {
        if height_pt.is_finite() {
            self.split_heights
                .insert(group_id.to_owned(), height_pt.max(MIN_SIDEBAR_PANEL_HEIGHT));
        }
    }

    pub fn clear_split_height(&mut self, group_id: &str) {
        self.split_heights.remove(group_id);
    }

    pub fn reorder_tab_in_group(&mut self, group_id: &str, from: usize, to: usize) -> bool {
        let Some(g) = self.groups.iter_mut().find(|g| g.id == group_id) else {
            return false;
        };
        if from == to || from >= g.tabs.len() || to >= g.tabs.len() {
            return false;
        }
        let tab = g.tabs.remove(from);
        g.tabs.insert(to, tab);
        g.active_tab = to;
        true
    }

    pub fn move_group_step(&mut self, group_id: &str, delta: isize) -> bool {
        let Some(from) = self.groups.iter().position(|g| g.id == group_id) else {
            return false;
        };
        let to = from as isize + delta;
        if to < 0 || to >= self.groups.len() as isize {
            return false;
        }
        let g = self.groups.remove(from);
        self.groups.insert(to as usize, g);
        true
    }

    pub fn move_tab_to_group(
        &mut self,
        tab_id: &str,
        target_group_id: &str,
        insert_idx: Option<usize>,
    ) -> bool {
        let Some(from_idx) = self.group_of(tab_id) else {
            return false;
        };
        let Some(to_idx) = self.groups.iter().position(|g| g.id == target_group_id) else {
            return false;
        };
        // `insert_idx` is a visual slot in the tab bar (before the tab currently at that
        // slot). Moving forward inside one group must account for the removal shift.
        let Some(tab_pos) = self.groups[from_idx].tabs.iter().position(|t| t == tab_id) else {
            return false;
        };
        if from_idx == to_idx {
            let Some(slot) = insert_idx else {
                return false;
            };
            let index = slot
                .saturating_sub(usize::from(slot > tab_pos))
                .min(self.groups[from_idx].tabs.len() - 1);
            return self.reorder_tab_in_group(target_group_id, tab_pos, index);
        }
        let tab = self.groups[from_idx].tabs.remove(tab_pos);
        self.normalize();
        let to_idx = self
            .groups
            .iter()
            .position(|g| g.id == target_group_id)
            .expect("destination group remains after removing the source tab");
        let g = &mut self.groups[to_idx];
        let idx = insert_idx.unwrap_or(g.tabs.len()).min(g.tabs.len());
        g.tabs.insert(idx, tab.clone());
        g.active_tab = idx;
        self.normalize();
        true
    }

    pub fn split_tab_to_new_group(&mut self, tab_id: &str, insert_group_idx: usize) -> bool {
        let Some(from_idx) = self.group_of(tab_id) else {
            return false;
        };
        // A single-tab group disappears when its tab is taken: only allow the split if the
        // new group lands somewhere other than the vacated slot.
        let vanishing = self.groups[from_idx].tabs.len() == 1;
        let insert_group_idx =
            if vanishing && (insert_group_idx == from_idx || insert_group_idx == from_idx + 1) {
                return false;
            } else if vanishing && from_idx < insert_group_idx {
                insert_group_idx - 1
            } else {
                insert_group_idx
            };
        let Some(tab_pos) = self.groups[from_idx].tabs.iter().position(|t| t == tab_id) else {
            return false;
        };
        let tab = self.groups[from_idx].tabs.remove(tab_pos);
        if vanishing {
            // Drop the now-empty source group before insertion so the target index refers to
            // the post-removal group list (the new group really lands at the requested slot).
            self.groups.remove(from_idx);
        }
        let id = self.next_group_id();
        let idx = insert_group_idx.min(self.groups.len());
        self.groups.insert(
            idx,
            DockTabGroup {
                id: id.clone(),
                tabs: vec![tab],
                active_tab: 0,
            },
        );
        self.normalize();
        true
    }

    pub fn open_tab(&mut self, tab_id: &str, preferred_group_id: Option<&str>) -> bool {
        if let Some(gi) = self.group_of(tab_id) {
            self.floating_groups.remove(&self.groups[gi].id.clone());
            self.collapsed.remove(&self.groups[gi].id.clone());
            self.groups[gi].active_tab = self.groups[gi]
                .tabs
                .iter()
                .position(|t| t == tab_id)
                .unwrap_or(0);
            return true;
        }
        let gi = preferred_group_id
            .and_then(|id| self.groups.iter().position(|g| g.id == id))
            .or_else(|| self.groups.first().map(|_| 0));
        if let Some(gi) = gi {
            self.groups[gi].tabs.push(tab_id.to_owned());
            self.groups[gi].active_tab = self.groups[gi].tabs.len() - 1;
        } else {
            let id = self.next_group_id();
            self.groups.push(DockTabGroup {
                id,
                tabs: vec![tab_id.to_owned()],
                active_tab: 0,
            });
        }
        self.normalize();
        true
    }

    pub fn close_tab(&mut self, tab_id: &str) -> bool {
        let Some(gi) = self.group_of(tab_id) else {
            return false;
        };
        let ti = self.groups[gi]
            .tabs
            .iter()
            .position(|t| t == tab_id)
            .unwrap();
        self.groups[gi].tabs.remove(ti);
        self.groups[gi].active_tab = self.groups[gi]
            .active_tab
            .min(self.groups[gi].tabs.len().saturating_sub(1));
        self.normalize();
        true
    }

    pub fn closed_tabs<'a>(&self, all_panel_ids: &[&'a str]) -> Vec<&'a str> {
        all_panel_ids
            .iter()
            .copied()
            .filter(|id| !self.is_open(id))
            .collect()
    }
}

/// Tracks panel vertical stacking order, collapsed state, pinned panels, detached floating panels,
/// saved floating panel geometry, live drag-reorder state, and per-panel upper split heights.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SidebarDockState {
    order: Vec<String>,
    collapsed: BTreeSet<String>,
    pinned: BTreeSet<String>,
    floating: BTreeSet<String>,
    floating_rects: BTreeMap<String, [f32; 4]>,
    split_heights: BTreeMap<String, f32>,
    natural_heights: BTreeMap<String, f32>,
    #[serde(skip)]
    dragging_id: Option<String>,
}

impl SidebarDockState {
    pub fn new(default_order: &[&str]) -> Self {
        Self::new_with_floating(default_order, &[])
    }

    pub fn new_with_floating(default_order: &[&str], default_floating: &[&str]) -> Self {
        Self {
            order: default_order.iter().map(|s| (*s).to_owned()).collect(),
            collapsed: BTreeSet::new(),
            pinned: BTreeSet::new(),
            floating: default_floating.iter().map(|s| (*s).to_owned()).collect(),
            floating_rects: BTreeMap::new(),
            split_heights: BTreeMap::new(),
            natural_heights: BTreeMap::new(),
            dragging_id: None,
        }
    }

    fn normalize_pin_order(&mut self) {
        let pinned = &self.pinned;
        let mut pinned_items = Vec::new();
        let mut unpinned_items = Vec::new();
        for id in self.order.drain(..) {
            if pinned.contains(&id) {
                pinned_items.push(id);
            } else {
                unpinned_items.push(id);
            }
        }
        self.order.extend(pinned_items);
        self.order.extend(unpinned_items);
    }

    /// Return `active_ids` sorted by current sidebar dock order (with pinned panels first),
    /// appending any unseen IDs at the end.
    pub fn ordered_visible_ids<'a>(&mut self, active_ids: &[&'a str]) -> Vec<&'a str> {
        for &id in active_ids {
            if !self.order.iter().any(|existing| existing == id) {
                self.order.push(id.to_owned());
            }
        }
        self.normalize_pin_order();
        let mut out = Vec::with_capacity(active_ids.len());
        for existing in &self.order {
            if let Some(&id) = active_ids.iter().find(|&&cand| cand == existing) {
                out.push(id);
            }
        }
        out
    }

    pub fn is_collapsed(&self, id: &str) -> bool {
        self.collapsed.contains(id)
    }

    pub fn set_collapsed(&mut self, id: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(id.to_owned());
        } else {
            self.collapsed.remove(id);
        }
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.contains(id)
    }

    /// Pin or unpin a panel; pinned panels always stay grouped at the top of the sidebar stack.
    pub fn set_pinned(&mut self, id: &str, pinned: bool) {
        if pinned {
            self.pinned.insert(id.to_owned());
        } else {
            self.pinned.remove(id);
        }
        self.normalize_pin_order();
    }

    pub fn record_natural_height(&mut self, id: &str, natural_h: f32) {
        if natural_h.is_finite() && natural_h > 0.0 {
            self.natural_heights.insert(id.to_owned(), natural_h);
        }
    }

    pub fn natural_height(&self, id: &str) -> Option<f32> {
        self.natural_heights.get(id).copied()
    }

    pub fn split_height(&self, id: &str) -> Option<f32> {
        self.split_heights.get(id).copied()
    }

    pub fn set_split_height(&mut self, id: &str, height_pt: f32) {
        if height_pt.is_finite() {
            self.split_heights
                .insert(id.to_owned(), height_pt.max(MIN_SIDEBAR_PANEL_HEIGHT));
        }
    }

    pub fn clear_split_height(&mut self, id: &str) {
        self.split_heights.remove(id);
    }

    /// Resolve whether visible slot `idx` can move one step (`delta = -1` / `+1`) respecting pin groups.
    pub fn can_move_step(&self, visible_ids: &[&str], idx: usize, delta: isize) -> bool {
        let target = (idx as isize) + delta;
        if target < 0 || target >= visible_ids.len() as isize {
            return false;
        }
        self.is_pinned(visible_ids[idx]) == self.is_pinned(visible_ids[target as usize])
    }

    /// Move `id` one visible slot up (`delta = -1`) or down (`delta = +1`) inside its pin group.
    pub fn move_step(&mut self, id: &str, visible_ids: &[&str], delta: isize) -> bool {
        let Some(vis_pos) = visible_ids.iter().position(|&v| v == id) else {
            return false;
        };
        if !self.can_move_step(visible_ids, vis_pos, delta) {
            return false;
        }
        let neighbor_id = visible_ids[((vis_pos as isize) + delta) as usize];
        let Some(idx_a) = self.order.iter().position(|s| s == id) else {
            return false;
        };
        let Some(idx_b) = self.order.iter().position(|s| s == neighbor_id) else {
            return false;
        };
        self.order.swap(idx_a, idx_b);
        true
    }

    /// Reorder `dragged_id` directly before or after `target_id` (within the same pin group).
    pub fn move_relative(&mut self, dragged_id: &str, target_id: &str, place_after: bool) -> bool {
        if dragged_id == target_id || self.is_pinned(dragged_id) != self.is_pinned(target_id) {
            return false;
        }
        let Some(from_idx) = self.order.iter().position(|s| s == dragged_id) else {
            return false;
        };
        let item = self.order.remove(from_idx);
        let Some(target_idx) = self.order.iter().position(|s| s == target_id) else {
            self.order.push(item);
            return false;
        };
        let insert_idx = if place_after {
            target_idx + 1
        } else {
            target_idx
        };
        self.order.insert(insert_idx.min(self.order.len()), item);
        true
    }

    pub fn dragging_id(&self) -> Option<&str> {
        self.dragging_id.as_deref()
    }

    pub fn set_dragging_id(&mut self, id: Option<&str>) {
        self.dragging_id = id.map(ToOwned::to_owned);
    }

    pub fn is_floating(&self, id: &str) -> bool {
        self.floating.contains(id)
    }

    pub fn set_floating(&mut self, id: &str, floating: bool) {
        if floating {
            self.floating.insert(id.to_owned());
        } else {
            self.floating.remove(id);
        }
    }

    pub fn docked_visible_ids<'a>(&mut self, active_ids: &[&'a str]) -> Vec<&'a str> {
        let docked: Vec<&'a str> = active_ids
            .iter()
            .copied()
            .filter(|id| !self.is_floating(id))
            .collect();
        self.ordered_visible_ids(&docked)
    }

    pub fn floating_visible_ids<'a>(&self, active_ids: &[&'a str]) -> Vec<&'a str> {
        active_ids
            .iter()
            .copied()
            .filter(|id| self.is_floating(id))
            .collect()
    }

    pub fn floating_rect(&self, id: &str) -> Option<[f32; 4]> {
        self.floating_rects.get(id).copied()
    }

    pub fn set_floating_rect(&mut self, id: &str, rect: [f32; 4]) {
        if rect.iter().all(|v| v.is_finite()) {
            self.floating_rects.insert(id.to_owned(), rect);
        }
    }

    pub fn floating_snapshot(&self) -> Vec<String> {
        self.floating.iter().cloned().collect()
    }

    pub fn floating_rects_snapshot(&self) -> BTreeMap<String, [f32; 4]> {
        self.floating_rects.clone()
    }

    pub fn order_snapshot(&self) -> Vec<String> {
        self.order.clone()
    }

    pub fn collapsed_snapshot(&self) -> Vec<String> {
        self.collapsed.iter().cloned().collect()
    }

    pub fn restore_session(&mut self, order: &[String], collapsed: &[String]) {
        if !order.is_empty() {
            self.order = order.to_vec();
        }
        self.collapsed = collapsed.iter().cloned().collect();
    }

    pub fn restore_floating_session(
        &mut self,
        floating: Option<&[String]>,
        floating_rects: &BTreeMap<String, [f32; 4]>,
    ) {
        if let Some(saved_floating) = floating {
            self.floating = saved_floating.iter().cloned().collect();
        }
        self.floating_rects = floating_rects.clone();
    }
}

/// Placement & sizing constraints for [`floating_panel`].
#[derive(Debug, Clone, Copy)]
pub struct FloatingPanelPlacement {
    pub default_pos: Pos2,
    pub default_width: f32,
    pub min_width: f32,
    pub max_height: f32,
    pub constrain_rect: Rect,
}

/// Interaction output returned by [`sidebar_panel`] and [`floating_panel`].
pub struct SidebarPanelOutcome {
    pub response: Response,
    pub close_clicked: bool,
    pub pin_clicked: bool,
    pub float_toggle_clicked: bool,
    pub options_clicked: bool,
    pub options_anchor: Option<Pos2>,
    pub options_rect: Option<Rect>,
    pub move_delta: isize,
    pub header_rect: Rect,
    pub header_drag_started: bool,
    pub header_dragging: bool,
    pub header_drag_stopped: bool,
    pub header_drag_delta: Vec2,
    pub natural_height_pt: f32,
    /// Index of the tab that is active after this frame (always `0` for untabbed panels).
    pub active_tab: usize,
    /// Bounds of each rendered tab in the header, in the same order as `spec.tabs`.
    pub tab_rects: Vec<Rect>,
    /// Tab index under a secondary (right) click, for app-level tab context menus.
    pub tab_secondary_clicked: Option<usize>,
    /// Pointer position of the tab secondary click (menu anchor).
    pub tab_secondary_pos: Option<Pos2>,
    /// Structured tab drag-and-drop intent, emitted once on pointer release.
    pub tab_drop: Option<SidebarTabDrop>,
}

/// Payload carried by the shared egui drag-and-drop plugin while a dock tab is held.
#[derive(Clone, Debug)]
pub struct TabDragPayload {
    pub tab_id: String,
    pub group_id: String,
    pub tab_label: String,
}

/// A completed tab drag, reported by the sidebar primitive for the app to apply to its
/// persistent [`TabbedSidebarDockState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarTabDrop {
    /// Insert/reorder `tab_id` at visual `index` of `group_id` (`index == len` means append).
    Insert {
        tab_id: String,
        group_id: String,
        index: usize,
    },
    /// Move `tab_id` into a new group directly above `group_id`.
    SplitBefore { tab_id: String, group_id: String },
    /// Move `tab_id` into a new group directly below `group_id`.
    SplitAfter { tab_id: String, group_id: String },
}

/// Tab descriptor rendered in a panel's title strip. A panel whose `spec.tabs` is non-empty
/// shows these tabs in place of the static `title` and passes the selected index to the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarPanelTab<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// Visual chrome model for a sidebar panel (`Card` for Viewer/Manager, `Seamless` for docked Editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelChrome {
    /// Independent card with rounded corners, `1.0pt` perimeter stroke, and gutter separation.
    #[default]
    Card,
    /// Borderless IDE dock section filling continuous `bg_surface` without outer radius/border/shadow.
    Seamless,
}

/// Visual layout model for an outer sidebar dock container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarDockStyle {
    /// Outer `bg_app` gutter margin around independent panel cards (for viewport overlays like Viewer).
    #[default]
    Card,
    /// Transparent outer wrapper over an app backdrop (`bg_app`) with `SPACE_SM` card gutters (Manager).
    CardTransparent,
    /// Edge-to-edge `bg_surface` dock with zero outer margin and an inner hairline canvas divider.
    Seamless,
}

/// Descriptor for a single panel inside [`sidebar_container`] or [`floating_panel`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SidebarPanelSpec<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub icon: Option<Icon>,
    /// Tabs rendered in the header title area; empty means a single static `title`.
    pub tabs: &'a [SidebarPanelTab<'a>],
    pub has_options: bool,
    pub options_text: Option<&'a str>,
    pub options_active: bool,
    pub options_tooltip: Option<&'a str>,
    pub pinned: bool,
    /// Code-level toggle enabling/disabling the Float/Dock button in the panel header.
    pub allow_floating: bool,
    /// `true` when rendered as a detached [`floating_panel`] (hides Up/Down move buttons).
    pub floating: bool,
    /// Visual chrome (`Card` or `Seamless`). Floating panels always fall back to `Card`.
    pub chrome: PanelChrome,
    pub min_height_pt: Option<f32>,
    pub max_height_pt: Option<f32>,
}

fn header_micro_text_btn(
    ui: &mut Ui,
    label: &str,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let pal = active_palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), sense);
    if ui.is_rect_visible(rect) {
        if enabled && resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_pressed);
        } else if enabled && resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_hover);
        } else if active {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_selected);
        }
        let fg = if !enabled {
            pal.text_muted.gamma_multiply(0.35)
        } else if active {
            pal.accent
        } else if resp.hovered() {
            pal.text_primary
        } else {
            pal.text_secondary
        };
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(12.5),
            fg,
        );
    }
    if enabled && !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

fn header_micro_btn(
    ui: &mut Ui,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let pal = active_palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), sense);
    if ui.is_rect_visible(rect) {
        if enabled && resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_pressed);
        } else if enabled && resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_hover);
        } else if active {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), pal.bg_selected);
        }
        let fg = if !enabled {
            pal.text_muted.gamma_multiply(0.35)
        } else if active {
            pal.accent
        } else if resp.hovered() {
            pal.text_primary
        } else {
            pal.text_secondary
        };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(11.5)),
            icon,
            fg,
        );
    }
    if enabled && !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

/// Side edge where a dockable sidebar container attaches (`Left` or `Right`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarSide {
    Left,
    Right,
}

/// Render a borderless, background-transparent outer Right Sidebar dock (`top_inset_pt` /
/// `bottom_inset_pt` dynamically adjust as overlay bars show or auto-hide).
pub fn sidebar_container(
    ui: &mut Ui,
    id_salt: &str,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    default_width_pt: f32,
    add_panels: impl FnOnce(&mut Ui),
) -> Response {
    sidebar_container_side(
        ui,
        id_salt,
        SidebarSide::Right,
        top_inset_pt,
        bottom_inset_pt,
        default_width_pt,
        268.0..=420.0,
        add_panels,
    )
}

/// Shared borderless Sidebar dock supporting both Left and Right window edges (`Card` default).
#[allow(clippy::too_many_arguments)]
pub fn sidebar_container_side(
    ui: &mut Ui,
    id_salt: &str,
    side: SidebarSide,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    default_width_pt: f32,
    width_range: std::ops::RangeInclusive<f32>,
    add_panels: impl FnOnce(&mut Ui),
) -> Response {
    sidebar_container_side_styled(
        ui,
        id_salt,
        side,
        SidebarDockStyle::Card,
        top_inset_pt,
        bottom_inset_pt,
        default_width_pt,
        width_range,
        add_panels,
    )
}

/// Styled Sidebar dock supporting both [`SidebarDockStyle::Card`] and [`SidebarDockStyle::Seamless`].
#[allow(clippy::too_many_arguments)]
pub fn sidebar_container_side_styled(
    ui: &mut Ui,
    id_salt: &str,
    side: SidebarSide,
    style: SidebarDockStyle,
    top_inset_pt: f32,
    bottom_inset_pt: f32,
    default_width_pt: f32,
    width_range: std::ops::RangeInclusive<f32>,
    add_panels: impl FnOnce(&mut Ui),
) -> Response {
    let pal = active_palette(ui.ctx());
    let (fill, side_margin, show_sep) = match style {
        SidebarDockStyle::Card => (pal.bg_app, DesignTokens::SPACE_SM as i8, false),
        SidebarDockStyle::CardTransparent => (
            egui::Color32::TRANSPARENT,
            DesignTokens::SPACE_SM as i8,
            false,
        ),
        SidebarDockStyle::Seamless => (pal.bg_surface, 0, true),
    };
    let frame = Frame::NONE
        .fill(fill)
        .inner_margin(Margin {
            left: side_margin,
            right: side_margin,
            top: top_inset_pt.round().max(0.0) as i8,
            bottom: bottom_inset_pt.round().max(0.0) as i8,
        })
        .stroke(Stroke::NONE);

    let panel = match side {
        SidebarSide::Left => egui::Panel::left(id_salt),
        SidebarSide::Right => egui::Panel::right(id_salt),
    };
    let resp = panel
        .default_size(default_width_pt)
        .size_range(width_range)
        .frame(frame)
        .show_separator_line(show_sep)
        .show(ui, |ui| match style {
            SidebarDockStyle::Card | SidebarDockStyle::CardTransparent => {
                ScrollArea::vertical()
                    .id_salt(("photon_sidebar_scroll", id_salt))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        add_panels(ui);
                    });
            }
            SidebarDockStyle::Seamless => {
                // Seamless docks allocate explicit panel budgets and scroll only within panel bodies,
                // so the outer dock container must never introduce a whole-sidebar scrollbar.
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    add_panels(ui);
                });
            }
        });

    resp.response
}

/// Interactive horizontal splitter placed *only* between two adjacent sidebar panels (`Card` gutter).
/// Returns `(drag_delta_y, reset_double_clicked)`.
pub fn sidebar_splitter(ui: &mut Ui, id_salt: &str) -> (f32, bool) {
    sidebar_splitter_styled(ui, id_salt, SidebarDockStyle::Card)
}

/// Inline horizontal splitter styled for [`SidebarDockStyle::Card`] (gutter + pill) or
/// [`SidebarDockStyle::Seamless`] (fallback `6pt` `bg_surface` hit band + single `1pt` hairline).
/// For exact `0pt`-gap Seamless panels, prefer [`sidebar_seamless_splitter`] after rendering the panels.
pub fn sidebar_splitter_styled(ui: &mut Ui, id_salt: &str, style: SidebarDockStyle) -> (f32, bool) {
    let pal = active_palette(ui.ctx());
    let w = ui.available_width().max(40.0);
    let _id = ui.make_persistent_id(("sidebar_splitter", id_salt));
    let band_h = match style {
        SidebarDockStyle::Card | SidebarDockStyle::CardTransparent => DesignTokens::SPACE_SM,
        SidebarDockStyle::Seamless => 6.0,
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, band_h), Sense::click_and_drag());
    let active = resp.hovered() || resp.dragged();
    if ui.is_rect_visible(rect) {
        match style {
            SidebarDockStyle::Card | SidebarDockStyle::CardTransparent => {
                let line_c = if resp.dragged() {
                    pal.accent
                } else if active {
                    pal.border_strong
                } else {
                    pal.border.gamma_multiply(0.55)
                };
                let pill_w = if active { 46.0 } else { 28.0 };
                let pill_r = Rect::from_center_size(rect.center(), Vec2::new(pill_w, 2.5));
                ui.painter()
                    .rect_filled(pill_r, CornerRadius::same(2), line_c);
            }
            SidebarDockStyle::Seamless => {
                ui.painter()
                    .rect_filled(rect, CornerRadius::ZERO, pal.bg_surface);
                let line_c = if resp.dragged() {
                    pal.accent
                } else if active {
                    pal.border_strong
                } else {
                    pal.border
                };
                let mid_y = rect.center().y;
                ui.painter().line_segment(
                    [
                        Pos2::new(rect.left(), mid_y),
                        Pos2::new(rect.right(), mid_y),
                    ],
                    Stroke::new(1.0, line_c),
                );
            }
        }
    }
    let resp = resp
        .on_hover_cursor(CursorIcon::ResizeVertical)
        .on_hover_text("Drag to resize adjacent panels (double-click to reset)");
    let dy = if resp.dragged() {
        resp.drag_delta().y
    } else {
        0.0
    };
    (dy, resp.double_clicked())
}

/// Overlay `>= 6pt` splitter hit strip + single shared `1.0pt` hairline rendered at `seam_y`
/// *after* two adjacent `PanelChrome::Seamless` panels so `(upper.bottom() - lower.top()) == 0`.
pub fn sidebar_seamless_splitter(
    ui: &mut Ui,
    id_salt: &str,
    seam_y: f32,
    x_range: egui::Rangef,
) -> (f32, bool) {
    let pal = active_palette(ui.ctx());
    let hit_rect = Rect::from_x_y_ranges(x_range, (seam_y - 4.0)..=(seam_y + 4.0));
    let id = ui.make_persistent_id(("sidebar_seamless_splitter", id_salt));
    let resp = ui.interact(hit_rect, id, Sense::click_and_drag());
    let active = resp.hovered() || resp.dragged();
    if ui.is_rect_visible(hit_rect) {
        let line_c = if resp.dragged() {
            pal.accent
        } else if active {
            pal.border_strong
        } else {
            pal.border
        };
        ui.painter().line_segment(
            [
                Pos2::new(x_range.min, seam_y),
                Pos2::new(x_range.max, seam_y),
            ],
            Stroke::new(1.0, line_c),
        );
    }
    let resp = resp
        .on_hover_cursor(CursorIcon::ResizeVertical)
        .on_hover_text("Drag to resize adjacent panels (double-click to reset)");
    let dy = if resp.dragged() {
        resp.drag_delta().y
    } else {
        0.0
    };
    (dy, resp.double_clicked())
}

/// Flexible vertical spacer ("spring") for sidebar panel bodies.
///
/// The spring paints nothing and never changes the size of the widgets around it: it only
/// absorbs the vertical space that is *left over* in the current panel body. In a docked panel —
/// or a floating panel that was resized by hand — that remainder is the slack up to the bottom of
/// the panel, so the body keeps filling the whole sidebar. In an auto-sized floating panel there
/// is no fixed remainder, so the spring collapses to zero and the panel keeps hugging its content.
///
/// Place it at the end of a body to keep the real content top-aligned, or between two groups to
/// pin the trailing group to the bottom of the panel (e.g. Layers controls below the layer list).
pub fn sidebar_spring(ui: &mut Ui) -> Response {
    sidebar_spring_reserving(ui, 0.0)
}

/// Same as [`sidebar_spring`], but leaves `reserve_pt` of vertical space for widgets that follow
/// the spring (e.g. a fixed control row that must stay pinned to the panel bottom).
pub fn sidebar_spring_reserving(ui: &mut Ui, reserve_pt: f32) -> Response {
    let fills_height = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(spring_fill_id()))
        .unwrap_or(false);
    if !fills_height {
        return ui.allocate_response(Vec2::ZERO, Sense::hover());
    }
    let available = ui.available_height();
    if !available.is_finite() {
        return ui.allocate_response(Vec2::ZERO, Sense::hover());
    }
    // A sub-point slack avoids rounding the ScrollArea content a fraction past its viewport,
    // which would otherwise show a spurious scrollbar in a perfectly filled panel.
    let reserve = if reserve_pt.is_finite() {
        reserve_pt.max(0.0)
    } else {
        0.0
    };
    let height = (available - reserve - 0.5).max(0.0);
    if height < 1.0 {
        return ui.allocate_response(Vec2::ZERO, Sense::hover());
    }
    ui.allocate_response(
        Vec2::new(ui.available_width().max(0.0), height),
        Sense::hover(),
    )
}

/// Reusable collapsible/reorderable Sidebar Panel card component:
/// - Title bar with collapse chevron, optional icon, draggable title, Up/Down move arrows (hidden
///   when `spec.floating == true`), optional Float/Dock toggle button (`spec.allow_floating`),
///   conditional `Options` button (hidden unless `spec.has_options == true`), and `Close`.
/// - When `spec.max_height_pt` clips the card shorter than its natural content height, the body
///   scrolls internally so the lower panel cleanly covers the clipped boundary without squishing controls.
#[allow(clippy::too_many_arguments)]
pub fn sidebar_panel(
    ui: &mut Ui,
    spec: SidebarPanelSpec<'_>,
    collapsed: &mut bool,
    can_move_up: bool,
    can_move_down: bool,
    add_body: impl FnOnce(&mut Ui),
) -> SidebarPanelOutcome {
    let mut single_tab = 0usize;
    let mut outcome = render_panel_card(
        ui,
        spec,
        &mut single_tab,
        collapsed,
        can_move_up,
        can_move_down,
        false,
        |ui, _| add_body(ui),
    );
    outcome.active_tab = 0;
    outcome
}

/// Tabbed variant of [`sidebar_panel`]: the header renders `spec.tabs` and the body closure
/// receives the selected tab index (persisted in `active_tab`).
#[allow(clippy::too_many_arguments)]
pub fn sidebar_panel_tabbed(
    ui: &mut Ui,
    spec: SidebarPanelSpec<'_>,
    active_tab: &mut usize,
    collapsed: &mut bool,
    can_move_up: bool,
    can_move_down: bool,
    add_body: impl FnOnce(&mut Ui, usize),
) -> SidebarPanelOutcome {
    render_panel_card(
        ui,
        spec,
        active_tab,
        collapsed,
        can_move_up,
        can_move_down,
        false,
        add_body,
    )
}

#[derive(Clone, Copy)]
struct FloatingResizeSpec {
    id_suffix: &'static str,
    rect: Rect,
    cursor: CursorIcon,
    left: bool,
    right: bool,
    bottom: bool,
    corner_grip: bool,
}

#[derive(Default, Clone, Copy)]
struct FloatingResizeAction {
    left: bool,
    right: bool,
    bottom: bool,
    drag_started: bool,
    dragging: bool,
    total_delta: Vec2,
    reset: bool,
}

fn handle_floating_resize_zones(
    ui: &mut Ui,
    area_id: egui::Id,
    card_rect: Rect,
    header_rect: Rect,
    can_drag_move: bool,
) -> FloatingResizeAction {
    let pal = active_palette(ui.ctx());
    let edge_t = 5.0_f32;
    let corner_sz = 14.0_f32;
    let body_top = header_rect.bottom().min(card_rect.bottom());
    let side_bot = (card_rect.bottom() - corner_sz).max(body_top);
    let zones = [
        FloatingResizeSpec {
            id_suffix: "resize_br",
            rect: Rect::from_min_max(
                card_rect.right_bottom() - Vec2::splat(corner_sz),
                card_rect.right_bottom(),
            ),
            cursor: CursorIcon::ResizeNwSe,
            left: false,
            right: true,
            bottom: true,
            corner_grip: true,
        },
        FloatingResizeSpec {
            id_suffix: "resize_bl",
            rect: Rect::from_min_max(
                Pos2::new(card_rect.left(), card_rect.bottom() - corner_sz),
                Pos2::new(
                    (card_rect.left() + corner_sz).min(card_rect.right()),
                    card_rect.bottom(),
                ),
            ),
            cursor: CursorIcon::ResizeNeSw,
            left: true,
            right: false,
            bottom: true,
            corner_grip: true,
        },
        FloatingResizeSpec {
            id_suffix: "resize_l",
            rect: Rect::from_min_max(
                Pos2::new(card_rect.left(), body_top),
                Pos2::new((card_rect.left() + edge_t).min(card_rect.right()), side_bot),
            ),
            cursor: CursorIcon::ResizeHorizontal,
            left: true,
            right: false,
            bottom: false,
            corner_grip: false,
        },
        FloatingResizeSpec {
            id_suffix: "resize_r",
            rect: Rect::from_min_max(
                Pos2::new((card_rect.right() - edge_t).max(card_rect.left()), body_top),
                Pos2::new(card_rect.right(), side_bot),
            ),
            cursor: CursorIcon::ResizeHorizontal,
            left: false,
            right: true,
            bottom: false,
            corner_grip: false,
        },
        FloatingResizeSpec {
            id_suffix: "resize_b",
            rect: Rect::from_min_max(
                Pos2::new(
                    card_rect.left() + corner_sz,
                    (card_rect.bottom() - edge_t).max(body_top),
                ),
                Pos2::new(
                    (card_rect.right() - corner_sz).max(card_rect.left() + corner_sz),
                    card_rect.bottom(),
                ),
            ),
            cursor: CursorIcon::ResizeVertical,
            left: false,
            right: false,
            bottom: true,
            corner_grip: false,
        },
    ];

    let mut action = FloatingResizeAction::default();
    for z in zones {
        if z.rect.width() < 2.0 || z.rect.height() < 2.0 {
            continue;
        }
        let resp = ui.interact(z.rect, area_id.with(z.id_suffix), Sense::click_and_drag());
        let active = resp.hovered() || resp.dragged();
        if active && can_drag_move {
            ui.ctx().set_cursor_icon(z.cursor);
        }
        let stroke_col = if resp.dragged() {
            pal.accent
        } else if resp.hovered() {
            pal.text_primary
        } else {
            pal.text_muted.gamma_multiply(0.55)
        };
        if z.corner_grip {
            let stroke = Stroke::new(1.25, stroke_col);
            let r = card_rect;
            if z.right {
                ui.painter().line_segment(
                    [
                        Pos2::new(r.right() - 9.0, r.bottom() - 2.0),
                        Pos2::new(r.right() - 2.0, r.bottom() - 9.0),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(r.right() - 5.0, r.bottom() - 2.0),
                        Pos2::new(r.right() - 2.0, r.bottom() - 5.0),
                    ],
                    stroke,
                );
            } else if z.left && active {
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 9.0, r.bottom() - 2.0),
                        Pos2::new(r.left() + 2.0, r.bottom() - 9.0),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 5.0, r.bottom() - 2.0),
                        Pos2::new(r.left() + 2.0, r.bottom() - 5.0),
                    ],
                    stroke,
                );
            }
        } else if active {
            let line_stroke = Stroke::new(2.0, stroke_col);
            if z.left {
                ui.painter().line_segment(
                    [
                        Pos2::new(card_rect.left() + 1.0, body_top),
                        Pos2::new(card_rect.left() + 1.0, card_rect.bottom()),
                    ],
                    line_stroke,
                );
            } else if z.right {
                ui.painter().line_segment(
                    [
                        Pos2::new(card_rect.right() - 1.0, body_top),
                        Pos2::new(card_rect.right() - 1.0, card_rect.bottom()),
                    ],
                    line_stroke,
                );
            } else if z.bottom {
                ui.painter().line_segment(
                    [
                        Pos2::new(card_rect.left(), card_rect.bottom() - 1.0),
                        Pos2::new(card_rect.right(), card_rect.bottom() - 1.0),
                    ],
                    line_stroke,
                );
            }
        }

        let resp = if z.corner_grip {
            resp.on_hover_text("Drag edge or corner to resize (double-click to reset)")
        } else {
            resp
        };
        if resp.drag_started() {
            action.drag_started = true;
        }
        if resp.dragged() {
            action.dragging = true;
            action.left |= z.left;
            action.right |= z.right;
            action.bottom |= z.bottom;
            if let Some(tot) = resp.total_drag_delta() {
                action.total_delta = tot;
            }
        }
        if resp.double_clicked() {
            action.reset = true;
        }
    }
    action
}

/// Render a detached floating panel card (drag header to reposition within `constrain_rect`,
/// drag left/right/bottom edges or bottom corners when expanded to resize freely up to
/// `constrain_rect`, double-click corner grip to reset size/auto-fit height, Up/Down arrows hidden).
/// Returns the same [`SidebarPanelOutcome`] as [`sidebar_panel`].
pub fn floating_panel(
    ctx: &egui::Context,
    spec: SidebarPanelSpec<'_>,
    placement: FloatingPanelPlacement,
    saved_rect: Option<&mut [f32; 4]>,
    collapsed: &mut bool,
    add_body: impl FnOnce(&mut Ui),
) -> SidebarPanelOutcome {
    let mut single_tab = 0usize;
    let mut outcome = floating_panel_tabbed(
        ctx,
        spec,
        &mut single_tab,
        placement,
        saved_rect,
        collapsed,
        |ui, _| add_body(ui),
    );
    outcome.active_tab = 0;
    outcome
}

/// Tabbed variant of [`floating_panel`]: the header renders `spec.tabs` and the body closure
/// receives the selected tab index (persisted in `active_tab`).
#[allow(clippy::too_many_arguments)]
pub fn floating_panel_tabbed(
    ctx: &egui::Context,
    mut spec: SidebarPanelSpec<'_>,
    active_tab: &mut usize,
    placement: FloatingPanelPlacement,
    saved_rect: Option<&mut [f32; 4]>,
    collapsed: &mut bool,
    add_body: impl FnOnce(&mut Ui, usize),
) -> SidebarPanelOutcome {
    spec.floating = true;
    let constrain = placement.constrain_rect;
    let min_w = placement
        .min_width
        .max(210.0)
        .min(constrain.width().max(210.0));
    let max_w = constrain.width().max(min_w);
    let min_h =
        (MIN_SIDEBAR_PANEL_HEIGHT + 36.0).min(constrain.height().max(MIN_SIDEBAR_PANEL_HEIGHT));
    let max_h = placement
        .max_height
        .max(min_h)
        .min(constrain.height().max(min_h));

    let temp_id = egui::Id::unique(("photon_floating_panel_rect", spec.id));
    let mut rect_arr = saved_rect.as_deref().copied().unwrap_or_else(|| {
        ctx.data(|d| d.get_temp::<[f32; 4]>(temp_id)).unwrap_or([
            placement.default_pos.x,
            placement.default_pos.y,
            placement.default_width,
            0.0,
        ])
    });
    if rect_arr[2] < 50.0 || !rect_arr[2].is_finite() {
        rect_arr = [
            placement.default_pos.x,
            placement.default_pos.y,
            placement.default_width,
            0.0,
        ];
    }

    let mut w = rect_arr[2].clamp(min_w, max_w);
    let mut manual_h = if rect_arr[3] > 1.0 && rect_arr[3].is_finite() {
        Some(rect_arr[3].clamp(min_h, max_h))
    } else {
        None
    };

    let est_h = if *collapsed {
        MIN_SIDEBAR_PANEL_HEIGHT + 4.0
    } else {
        manual_h.unwrap_or(max_h.min(280.0))
    };
    let clamp_pos = |x: f32, y: f32, cur_w: f32, cur_h: f32| -> Pos2 {
        let min_x = constrain.left();
        let max_x = (constrain.right() - cur_w).max(min_x);
        let min_y = constrain.top();
        let max_y = (constrain.bottom() - cur_h.min(constrain.height())).max(min_y);
        Pos2::new(x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    };
    let mut pos = clamp_pos(rect_arr[0], rect_arr[1], w, est_h);

    if *collapsed {
        spec.min_height_pt = None;
        spec.max_height_pt = None;
    } else {
        spec.min_height_pt = manual_h;
        spec.max_height_pt = Some(manual_h.unwrap_or(max_h));
    }

    let area_id = egui::Id::unique(("photon_floating_panel", spec.id));
    #[derive(Clone, Copy, Debug)]
    struct FloatingAnchorState {
        rel_x: f32,
        rel_y: f32,
        last_constrain: Rect,
    }
    let anchor_id = area_id.with("floating_anchor_rel");
    let compute_rel = |p: Pos2, cur_w: f32, cur_h: f32, c: Rect| -> (f32, f32) {
        let span_x = (c.width() - cur_w).max(0.0);
        let span_y = (c.height() - cur_h.min(c.height())).max(0.0);
        let rx = if span_x > 1.0 {
            ((p.x - c.left()) / span_x).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ry = if span_y > 1.0 {
            ((p.y - c.top()) / span_y).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (rx, ry)
    };
    let mut anchor_state = ctx.data(|d| d.get_temp::<FloatingAnchorState>(anchor_id));
    if let Some(st) = anchor_state
        && st.last_constrain != constrain
    {
        let span_x = (constrain.width() - w).max(0.0);
        let span_y = (constrain.height() - est_h.min(constrain.height())).max(0.0);
        pos = clamp_pos(
            constrain.left() + st.rel_x * span_x,
            constrain.top() + st.rel_y * span_y,
            w,
            est_h,
        );
    }
    let anchor_state = anchor_state.get_or_insert_with(|| {
        let (rx, ry) = compute_rel(pos, w, est_h, constrain);
        FloatingAnchorState {
            rel_x: rx,
            rel_y: ry,
            last_constrain: constrain,
        }
    });

    let reset_pass_id = area_id.with("reset_sizing_pass");
    let force_sizing_pass = ctx.data_mut(|d| {
        let v = d.get_temp::<bool>(reset_pass_id).unwrap_or(false);
        if v {
            d.remove::<bool>(reset_pass_id);
        }
        v
    });
    let mut card_outcome: Option<SidebarPanelOutcome> = None;
    let mut resize_action = FloatingResizeAction::default();
    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Middle)
        .fixed_pos(pos)
        .default_size(Vec2::new(w, est_h))
        .sizing_pass(force_sizing_pass)
        .constrain_to(constrain)
        .show(ctx, |ui| {
            ui.set_width(w);
            ui.set_max_width(w);
            let out = render_panel_card(
                ui, spec, active_tab, collapsed, false, false, true, add_body,
            );
            if !*collapsed {
                resize_action = handle_floating_resize_zones(
                    ui,
                    area_id,
                    out.response.rect,
                    out.header_rect,
                    true,
                );
            }
            card_outcome = Some(out);
        });

    let outcome = card_outcome.expect("floating_panel body must run");
    let card_rect = outcome.response.rect;

    if outcome.header_drag_started
        || (card_rect.contains(
            ctx.input(|i| i.pointer.interact_pos())
                .unwrap_or(Pos2::new(-1.0, -1.0)),
        ) && ctx.input(|i| i.pointer.any_pressed()))
    {
        ctx.move_to_top(area_resp.response.layer_id);
    }

    let resize_anchor_id = area_id.with("resize_start_rect");
    if resize_action.reset {
        ctx.data_mut(|d| {
            d.remove::<[f32; 4]>(resize_anchor_id);
            d.insert_temp(reset_pass_id, true);
        });
        w = placement.default_width.clamp(min_w, max_w);
        manual_h = None;
        pos = clamp_pos(pos.x, pos.y, w, max_h.min(280.0));
        ctx.request_repaint();
    } else if resize_action.dragging
        && (resize_action.left || resize_action.right || resize_action.bottom)
    {
        let base_h = manual_h.unwrap_or_else(|| card_rect.height().max(min_h));
        let start_rect = if resize_action.drag_started {
            let sr = [pos.x, pos.y, w, base_h];
            ctx.data_mut(|d| d.insert_temp(resize_anchor_id, sr));
            sr
        } else {
            ctx.data(|d| d.get_temp::<[f32; 4]>(resize_anchor_id))
                .unwrap_or_else(|| {
                    let sr = [pos.x, pos.y, w, base_h];
                    ctx.data_mut(|d| d.insert_temp(resize_anchor_id, sr));
                    sr
                })
        };
        let d = resize_action.total_delta;
        if d.length_sq() > 0.0 {
            if resize_action.left {
                let anchor_right = start_rect[0] + start_rect[2];
                let min_left = (anchor_right - max_w).max(constrain.left());
                let max_left = (anchor_right - min_w).max(min_left);
                let next_x = (start_rect[0] + d.x).clamp(min_left, max_left);
                pos.x = next_x;
                w = (anchor_right - next_x).clamp(min_w, max_w);
            } else if resize_action.right {
                let max_right_w = (constrain.right() - start_rect[0]).max(min_w).min(max_w);
                w = (start_rect[2] + d.x).clamp(min_w, max_right_w);
            }
            if resize_action.bottom {
                let max_bot_h = (constrain.bottom() - start_rect[1]).max(min_h).min(max_h);
                let next_h = (start_rect[3] + d.y).clamp(min_h, max_bot_h);
                manual_h = Some(next_h);
            }
            let target_h = manual_h.unwrap_or_else(|| card_rect.height());
            pos = clamp_pos(pos.x, pos.y, w, target_h);
            ctx.request_repaint();
        }
    } else {
        ctx.data_mut(|d| d.remove::<[f32; 4]>(resize_anchor_id));
        if outcome.header_dragging && outcome.header_drag_delta.length_sq() > 0.0 {
            pos = clamp_pos(
                pos.x + outcome.header_drag_delta.x,
                pos.y + outcome.header_drag_delta.y,
                w,
                card_rect.height(),
            );
            ctx.request_repaint();
        } else {
            // Keep clamped after window resize too
            pos = clamp_pos(pos.x, pos.y, w, card_rect.height());
        }
    }

    let user_repositioned = (resize_action.dragging
        && (resize_action.left || resize_action.right || resize_action.bottom))
        || (outcome.header_dragging && outcome.header_drag_delta.length_sq() > 0.0)
        || resize_action.reset;
    let mut next_anchor = *anchor_state;
    next_anchor.last_constrain = constrain;
    if user_repositioned {
        let (rx, ry) = compute_rel(pos, w, card_rect.height(), constrain);
        next_anchor.rel_x = rx;
        next_anchor.rel_y = ry;
    }
    ctx.data_mut(|d| d.insert_temp(anchor_id, next_anchor));

    let next_arr = [pos.x, pos.y, w, manual_h.unwrap_or(0.0)];
    ctx.data_mut(|d| d.insert_temp(temp_id, next_arr));
    if let Some(slot) = saved_rect {
        *slot = next_arr;
    }

    outcome
}

#[allow(clippy::too_many_arguments)]
fn render_panel_card(
    ui: &mut Ui,
    spec: SidebarPanelSpec<'_>,
    active_tab: &mut usize,
    collapsed: &mut bool,
    can_move_up: bool,
    can_move_down: bool,
    with_shadow: bool,
    add_body: impl FnOnce(&mut Ui, usize),
) -> SidebarPanelOutcome {
    let pal = active_palette(ui.ctx());
    let mut close_clicked = false;
    let pin_clicked = false;
    let mut float_toggle_clicked = false;
    let mut options_clicked = false;
    let mut options_anchor: Option<Pos2> = None;
    let mut options_rect: Option<Rect> = None;
    let mut move_delta: isize = 0;
    let mut header_rect = Rect::NOTHING;
    let mut header_drag_started = false;
    let mut header_dragging = false;
    let mut header_drag_stopped = false;
    let mut header_drag_delta = Vec2::ZERO;
    let mut natural_body_h = 0.0_f32;
    let mut header_h = MIN_SIDEBAR_PANEL_HEIGHT;
    let mut tab_rects: Vec<Rect> = Vec::new();
    let mut tab_bar_right = 0.0;
    let mut tab_secondary_clicked: Option<usize> = None;
    let mut tab_secondary_pos: Option<Pos2> = None;
    let mut tab_drop: Option<SidebarTabDrop> = None;
    if !spec.tabs.is_empty() {
        *active_tab = (*active_tab).min(spec.tabs.len() - 1);
    } else {
        *active_tab = 0;
    }
    let active_tab_idx = *active_tab;
    let effective_chrome = if spec.floating {
        PanelChrome::Card
    } else {
        spec.chrome
    };

    let card_frame = match effective_chrome {
        PanelChrome::Card => {
            let mut f = Frame::NONE
                .fill(pal.bg_surface)
                .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
                .stroke(Stroke::new(
                    1.0,
                    if spec.pinned || spec.floating {
                        pal.border_strong
                    } else {
                        pal.border
                    },
                ));
            if with_shadow {
                f = f.shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(96),
                });
            }
            f
        }
        PanelChrome::Seamless => Frame::NONE
            .fill(pal.bg_surface)
            .corner_radius(CornerRadius::ZERO)
            .stroke(Stroke::NONE),
    };

    let frame_margin_y = card_frame.total_margin().sum().y;
    let card_resp = card_frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if !*collapsed && let Some(min_card_h) = spec.min_height_pt {
            // Set min_height before laying out the header so egui counts from card_top,
            // not from below the header cursor.
            ui.set_min_height((min_card_h - frame_margin_y).max(MIN_SIDEBAR_PANEL_HEIGHT));
        }
        let card_top = ui.cursor().top();

        // Title bar strip
        let hdr_radius = match effective_chrome {
            PanelChrome::Card => CornerRadius {
                nw: DesignTokens::RADIUS_MD,
                ne: DesignTokens::RADIUS_MD,
                sw: if *collapsed {
                    DesignTokens::RADIUS_MD
                } else {
                    0
                },
                se: if *collapsed {
                    DesignTokens::RADIUS_MD
                } else {
                    0
                },
            },
            PanelChrome::Seamless => CornerRadius::ZERO,
        };
        let hdr_frame = Frame::NONE
            .fill(pal.bg_elevated)
            .inner_margin(Margin::symmetric(8, 5))
            .corner_radius(hdr_radius);

        let hdr_out = hdr_frame.show(ui, |ui| {
            // Keep collapsed header height locked to MIN_SIDEBAR_PANEL_HEIGHT (20 + 2*5 = 30pt)
            // even when ThemeController sets interact_size.y = CONTROL_HEIGHT (24pt).
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                // Right-side controls first (`right_to_left`) so L->R reads:
                // `[Up] [Down] [Float/Dock] ([Options]) [Close]` (Up/Down hidden when floating).
                let mut right_edge_x = ui.max_rect().right();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    let close_btn = header_micro_btn(ui, Icon::Close, false, true, "Close panel");
                    if close_btn.clicked() {
                        close_clicked = true;
                    }

                    // Conditional Options / Header Action button: ONLY shown when `spec.has_options == true`!
                    if spec.has_options {
                        let tip = spec.options_tooltip.unwrap_or("Panel options");
                        let opt_btn = if let Some(txt) = spec.options_text {
                            header_micro_text_btn(ui, txt, spec.options_active, true, tip)
                        } else {
                            header_micro_btn(
                                ui,
                                Icon::MoreHorizontal,
                                spec.options_active,
                                true,
                                tip,
                            )
                        };
                        options_rect = Some(opt_btn.rect);
                        if opt_btn.clicked() {
                            options_clicked = true;
                            options_anchor =
                                Some(Pos2::new(opt_btn.rect.left(), opt_btn.rect.bottom() + 4.0));
                        }
                    }

                    // Float / Dock toggle button (after Move Up/Down on the right side of header)
                    if spec.allow_floating {
                        let (ic, tip) = if spec.floating {
                            (Icon::DockPanel, "Dock panel back to sidebar")
                        } else {
                            (Icon::FloatPanel, "Float panel")
                        };
                        if header_micro_btn(ui, ic, spec.floating, true, tip).clicked() {
                            float_toggle_clicked = true;
                        }
                    }

                    // Move Up / Down buttons: strictly hidden when panel is floating
                    if !spec.floating {
                        if header_micro_btn(
                            ui,
                            Icon::ChevronDown,
                            false,
                            can_move_down,
                            "Move panel down",
                        )
                        .clicked()
                        {
                            move_delta = 1;
                        }
                        if header_micro_btn(
                            ui,
                            Icon::ChevronUp,
                            false,
                            can_move_up,
                            "Move panel up",
                        )
                        .clicked()
                        {
                            move_delta = -1;
                        }
                    }

                    // Left side: Collapse chevron + Title (draggable to reorder or move floating!)
                    let title_zone_w = (ui.available_width()).max(36.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.set_max_width(title_zone_w);
                        let toggle_ic = if *collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        };
                        if header_micro_btn(
                            ui,
                            toggle_ic,
                            false,
                            true,
                            if *collapsed { "Expand" } else { "Collapse" },
                        )
                        .clicked()
                        {
                            *collapsed = !*collapsed;
                        }
                        let mut drag_union: Option<egui::Response> = None;
                        if spec.floating {
                            let (grip_rect, grip_resp) = ui.allocate_exact_size(
                                Vec2::new(10.0, 20.0),
                                Sense::click_and_drag(),
                            );
                            let grip_col = if grip_resp.dragged() || grip_resp.hovered() {
                                pal.text_primary
                            } else {
                                pal.text_muted
                            };
                            let cx = grip_rect.center().x;
                            let cy = grip_rect.center().y;
                            for dx in [-2.0_f32, 2.0_f32] {
                                for dy in [-3.5_f32, 0.0_f32, 3.5_f32] {
                                    ui.painter().circle_filled(
                                        Pos2::new(cx + dx, cy + dy),
                                        1.1,
                                        grip_col,
                                    );
                                }
                            }
                            let grip_cursor = if grip_resp.dragged() {
                                CursorIcon::Grabbing
                            } else {
                                CursorIcon::Grab
                            };
                            let grip_resp = grip_resp
                                .on_hover_cursor(grip_cursor)
                                .on_hover_text("Drag to move");
                            drag_union = Some(grip_resp);
                        }
                        let lbl_text = if spec.tabs.is_empty() || *collapsed {
                            if spec.tabs.is_empty() {
                                spec.title
                            } else {
                                spec.tabs[active_tab_idx].label
                            }
                        } else {
                            ""
                        };
                        if spec.tabs.is_empty() || *collapsed {
                            let drag_lbl = ui.add(
                                egui::Label::new(
                                    RichText::new(lbl_text).strong().color(pal.text_primary),
                                )
                                .truncate()
                                .sense(Sense::click_and_drag()),
                            );
                            drag_union = Some(match drag_union {
                                Some(prev) => prev.union(drag_lbl),
                                None => drag_lbl,
                            });
                        } else {
                            let pad_x = 6.0;
                            let tab_font = egui::FontId::proportional(DesignTokens::TEXT_CONTROL);
                            let tab_budget = ui.available_width().max(36.0);
                            let natural_widths: Vec<f32> = spec
                                .tabs
                                .iter()
                                .map(|t| {
                                    ui.painter()
                                        .layout_no_wrap(
                                            t.label.to_owned(),
                                            tab_font.clone(),
                                            pal.text_primary,
                                        )
                                        .size()
                                        .x
                                        + pad_x * 2.0
                                })
                                .collect();
                            let natural_total: f32 = natural_widths.iter().sum();
                            let fit_scale = if natural_total > tab_budget && natural_total > 0.0 {
                                tab_budget / natural_total
                            } else {
                                1.0
                            };
                            let tab_widths: Vec<f32> = natural_widths
                                .iter()
                                .map(|w| (w * fit_scale).max(24.0))
                                .collect();
                            for (i, tab) in spec.tabs.iter().enumerate() {
                                let is_active = i == active_tab_idx;
                                let mut job = egui::text::LayoutJob::single_section(
                                    tab.label.to_owned(),
                                    egui::TextFormat::simple(tab_font.clone(), pal.text_primary),
                                );
                                job.wrap = egui::text::TextWrapping {
                                    max_width: (tab_widths[i] - pad_x * 2.0).max(8.0),
                                    max_rows: 1,
                                    break_anywhere: false,
                                    overflow_character: Some('…'),
                                };
                                let galley = ui.painter().layout_job(job);
                                let size = Vec2::new(tab_widths[i], 20.0);
                                let (rect, resp) =
                                    ui.allocate_exact_size(size, Sense::click_and_drag());
                                tab_rects.push(rect);
                                if resp.hovered() && !is_active {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(4),
                                        pal.bg_hover,
                                    );
                                }
                                let fg = if is_active || resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                };
                                ui.painter().galley(
                                    egui::pos2(
                                        rect.center().x - galley.size().x / 2.0,
                                        rect.center().y - galley.size().y / 2.0,
                                    ),
                                    galley,
                                    fg,
                                );
                                if is_active {
                                    ui.painter().rect_filled(
                                        Rect::from_min_max(
                                            egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                                            egui::pos2(rect.right() - 4.0, rect.bottom()),
                                        ),
                                        CornerRadius::same(1),
                                        pal.accent,
                                    );
                                }
                                if resp.clicked() {
                                    *active_tab = i;
                                }
                                if resp.secondary_clicked() {
                                    tab_secondary_clicked = Some(i);
                                    tab_secondary_pos =
                                        ui.input(|input| input.pointer.latest_pos());
                                }
                                if resp.drag_started() {
                                    egui::DragAndDrop::set_payload(
                                        ui.ctx(),
                                        TabDragPayload {
                                            tab_id: tab.id.to_owned(),
                                            group_id: spec.id.to_owned(),
                                            tab_label: tab.label.to_owned(),
                                        },
                                    );
                                }
                                drag_union = Some(match drag_union {
                                    Some(prev) => prev.union(resp),
                                    None => resp,
                                });
                            }
                        }
                        tab_bar_right = ui.max_rect().right();
                        let trail_w = ui.available_width().max(0.0);
                        let drag_resp = if trail_w > 1.0 {
                            let (_, trail_resp) = ui.allocate_exact_size(
                                Vec2::new(trail_w, 20.0),
                                Sense::click_and_drag(),
                            );
                            match drag_union {
                                Some(prev) => prev.union(trail_resp),
                                None => trail_resp,
                            }
                        } else {
                            drag_union
                                .unwrap_or_else(|| ui.allocate_response(Vec2::ZERO, Sense::hover()))
                        };
                        let drag_resp = if spec.floating {
                            let drag_cursor = if drag_resp.dragged() {
                                CursorIcon::Grabbing
                            } else {
                                CursorIcon::Grab
                            };
                            drag_resp.on_hover_cursor(drag_cursor)
                        } else {
                            drag_resp
                        };
                        if drag_resp.double_clicked() {
                            *collapsed = !*collapsed;
                        }
                        header_drag_started = drag_resp.drag_started();
                        header_dragging = drag_resp.dragged();
                        header_drag_stopped = drag_resp.drag_stopped();
                        if header_dragging {
                            header_drag_delta = drag_resp.drag_delta();
                        }
                        let _ = drag_resp.on_hover_cursor(CursorIcon::Grab).on_hover_text(
                            if spec.floating {
                                "Drag to move floating panel or double-click to collapse"
                            } else {
                                "Drag to reorder or double-click to collapse"
                            },
                        );
                    });
                    right_edge_x = close_btn.rect.right();
                });
                let _ = (right_edge_x, spec.id, spec.icon);
            });
        });
        header_rect = hdr_out.response.rect;
        header_h = header_rect.height().max(MIN_SIDEBAR_PANEL_HEIGHT);

        if !*collapsed {
            let used_above_body = (ui.cursor().top() - card_top).max(header_h);
            let min_body_h = spec
                .min_height_pt
                .map(|min_card_h| (min_card_h - frame_margin_y - used_above_body).max(0.0));
            let max_body_h = spec
                .max_height_pt
                .map(|max_card_h| (max_card_h - frame_margin_y - used_above_body).max(0.0));
            if max_body_h.is_none_or(|h| h > 2.0) {
                ui.painter().line_segment(
                    [
                        Pos2::new(card_outer_left(header_rect), header_rect.bottom()),
                        Pos2::new(header_rect.right(), header_rect.bottom()),
                    ],
                    Stroke::new(1.0, pal.border),
                );
                let mut scroll = ScrollArea::vertical()
                    .id_salt(("photon_panel_body", spec.id, *active_tab))
                    .auto_shrink([false, min_body_h.is_none()]);
                if let Some(min_bh) = min_body_h {
                    scroll = scroll.min_scrolled_height(min_bh);
                }
                if let Some(mh) = max_body_h {
                    scroll = scroll.max_height(mh);
                }
                let scroll_out = scroll.show(ui, |ui| {
                    let body_resp =
                        Frame::NONE
                            .inner_margin(Margin::symmetric(8, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y =
                                    ui.ctx().style_of(ui.ctx().theme()).spacing.item_spacing.y;
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(
                                        spring_fill_id(),
                                        spec.min_height_pt.is_some()
                                            && spec.max_height_pt.is_some(),
                                    );
                                });
                                add_body(ui, *active_tab);
                            });
                    natural_body_h = body_resp.response.rect.height();
                });
                if natural_body_h <= 0.0 {
                    natural_body_h = scroll_out.content_size.y;
                }
            }
        }
    });

    if header_dragging && !spec.floating {
        let drag_radius = match effective_chrome {
            PanelChrome::Card => CornerRadius::same(DesignTokens::RADIUS_MD),
            PanelChrome::Seamless => CornerRadius::ZERO,
        };
        ui.painter().rect_stroke(
            card_resp.response.rect,
            drag_radius,
            Stroke::new(1.5, pal.accent),
            StrokeKind::Inside,
        );
    }

    // Tab drag-and-drop: insertion slot in the tab bar, split edges between groups, and a
    // ghost badge that follows the pointer while a tab is held.
    let ctx = ui.ctx().clone();
    if let Some(payload) = egui::DragAndDrop::payload::<TabDragPayload>(&ctx)
        && let Some(pointer) = ctx.pointer_latest_pos()
    {
        let card_rect = card_resp.response.rect;
        let top_split_strip = 5.0;
        let bottom_split_strip = if *collapsed { 5.0 } else { 12.0 };
        let top_zone = Rect::from_min_max(
            card_rect.left_top(),
            Pos2::new(card_rect.right(), card_rect.top() + top_split_strip),
        );
        let bottom_zone = Rect::from_min_max(
            Pos2::new(card_rect.left(), card_rect.bottom() - bottom_split_strip),
            card_rect.right_bottom(),
        );
        let over_top_split = !spec.floating && top_zone.contains(pointer);
        let over_bottom_split = !spec.floating && !can_move_down && bottom_zone.contains(pointer);
        let bar_rect = if !*collapsed && !tab_rects.is_empty() {
            Rect::from_min_max(
                Pos2::new(header_rect.left() + 2.0, header_rect.top() + 2.0),
                Pos2::new(
                    tab_bar_right.max(tab_rects[tab_rects.len() - 1].right()),
                    header_rect.bottom() - 2.0,
                ),
            )
        } else if !spec.tabs.is_empty() {
            // Collapsed row: still accept tab drops across the header strip.
            Rect::from_min_max(
                Pos2::new(header_rect.left() + 2.0, header_rect.top() + 2.0),
                Pos2::new(header_rect.right() - 2.0, header_rect.bottom() - 2.0),
            )
        } else {
            Rect::NOTHING
        };
        let over_bar = bar_rect.contains(pointer) && !over_top_split && !over_bottom_split;

        if over_bar {
            if payload.group_id != spec.id {
                ui.painter().rect_filled(
                    header_rect,
                    CornerRadius::ZERO,
                    pal.accent.gamma_multiply(0.14),
                );
            }
            let (idx, line_x) = if tab_rects.is_empty() {
                (spec.tabs.len(), header_rect.right() - 6.0)
            } else {
                let idx = tab_rects
                    .iter()
                    .position(|r| pointer.x < r.center().x)
                    .unwrap_or(tab_rects.len());
                let line_x = if idx < tab_rects.len() {
                    tab_rects[idx].left()
                } else {
                    tab_rects[tab_rects.len() - 1].right()
                };
                (idx, line_x)
            };
            ui.painter().line_segment(
                [
                    Pos2::new(line_x, header_rect.top() + 1.0),
                    Pos2::new(line_x, header_rect.bottom() - 1.0),
                ],
                Stroke::new(2.0, pal.accent),
            );
            let resp = ui.interact(
                bar_rect,
                egui::Id::unique(("photon_tab_bar_drop", spec.id)),
                Sense::hover(),
            );
            if let Some(dropped) = resp.dnd_release_payload::<TabDragPayload>() {
                tab_drop = Some(SidebarTabDrop::Insert {
                    tab_id: dropped.tab_id.clone(),
                    group_id: spec.id.to_owned(),
                    index: idx,
                });
            }
        }

        if !spec.floating {
            if over_top_split {
                ui.painter().line_segment(
                    [
                        Pos2::new(card_rect.left() + 2.0, card_rect.top()),
                        Pos2::new(card_rect.right() - 2.0, card_rect.top()),
                    ],
                    Stroke::new(3.0, pal.accent),
                );
            }
            let top_resp = ui.interact(
                top_zone,
                egui::Id::unique(("photon_tab_split_before", spec.id)),
                Sense::hover(),
            );
            if let Some(dropped) = top_resp.dnd_release_payload::<TabDragPayload>() {
                tab_drop = Some(SidebarTabDrop::SplitBefore {
                    tab_id: dropped.tab_id.clone(),
                    group_id: spec.id.to_owned(),
                });
            }

            if !can_move_down {
                if over_bottom_split {
                    ui.painter().line_segment(
                        [
                            Pos2::new(card_rect.left() + 2.0, card_rect.bottom()),
                            Pos2::new(card_rect.right() - 2.0, card_rect.bottom()),
                        ],
                        Stroke::new(3.0, pal.accent),
                    );
                }
                let bottom_resp = ui.interact(
                    bottom_zone,
                    egui::Id::unique(("photon_tab_split_after", spec.id)),
                    Sense::hover(),
                );
                if let Some(dropped) = bottom_resp.dnd_release_payload::<TabDragPayload>() {
                    tab_drop = Some(SidebarTabDrop::SplitAfter {
                        tab_id: dropped.tab_id.clone(),
                        group_id: spec.id.to_owned(),
                    });
                }
            }
        }

        if payload.group_id == spec.id {
            paint_tab_drag_ghost(&ctx, pointer, &payload.tab_label);
        }
    }

    let natural_height_pt = if *collapsed {
        header_h
    } else {
        let stroke_pad = match effective_chrome {
            PanelChrome::Card => 1.0,
            PanelChrome::Seamless => 0.0,
        };
        header_h + natural_body_h.max(1.0) + stroke_pad
    };

    SidebarPanelOutcome {
        response: card_resp.response,
        close_clicked,
        pin_clicked,
        float_toggle_clicked,
        options_clicked,
        options_anchor,
        options_rect,
        move_delta,
        header_rect,
        header_drag_started,
        header_dragging,
        header_drag_stopped,
        header_drag_delta,
        natural_height_pt,
        active_tab: *active_tab,
        tab_rects,
        tab_secondary_clicked,
        tab_secondary_pos,
        tab_drop,
    }
}

fn card_outer_left(rect: Rect) -> f32 {
    rect.left()
}

/// Paint the floating badge that follows the pointer while a dock tab is dragged.
fn paint_tab_drag_ghost(ctx: &egui::Context, pointer: Pos2, label: &str) {
    let pal = active_palette(ctx);
    let layer = egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("photon.sidebar.tab_drag_ghost"),
    );
    let painter = ctx.layer_painter(layer);
    let font = egui::FontId::proportional(DesignTokens::TEXT_CONTROL);
    let galley = painter.layout_no_wrap(label.to_owned(), font, pal.text_primary);
    let pad = Vec2::new(8.0, 5.0);
    let rect = Rect::from_min_size(pointer + Vec2::new(12.0, 12.0), galley.size() + pad * 2.0);
    painter.rect_filled(
        rect,
        CornerRadius::same(DesignTokens::RADIUS_SM),
        pal.bg_elevated,
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(DesignTokens::RADIUS_SM),
        Stroke::new(1.0, pal.accent),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, galley, pal.text_primary);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabbed_dock_state_moves_splits_and_closes_tabs() {
        let mut dock =
            TabbedSidebarDockState::new(&[&["tool_options", "properties", "history"], &["layers"]]);
        assert_eq!(dock.groups.len(), 2);
        assert!(dock.is_open("layers"));
        assert!(
            dock.closed_tabs(&["tool_options", "properties", "history", "layers"])
                .is_empty()
        );

        assert!(dock.move_tab_to_group("history", "grp_1", Some(0)));
        assert_eq!(dock.groups[0].tabs, vec!["tool_options", "properties"]);
        assert_eq!(dock.groups[1].tabs, vec!["history", "layers"]);
        assert_eq!(dock.groups[1].active_tab, 0);

        assert!(dock.split_tab_to_new_group("layers", 1));
        assert_eq!(dock.groups.len(), 3);
        assert!(dock.groups.iter().any(|g| g.tabs == vec!["layers"]));

        assert!(dock.reorder_tab_in_group("grp_0", 1, 0));
        assert_eq!(dock.groups[0].tabs, vec!["properties", "tool_options"]);

        assert!(dock.close_tab("history"));
        assert!(!dock.is_open("history"));
        assert_eq!(
            dock.closed_tabs(&["tool_options", "properties", "history", "layers"]),
            vec!["history"]
        );
        assert!(dock.open_tab("history", Some("grp_0")));
        assert_eq!(
            dock.groups[0].tabs.last().map(String::as_str),
            Some("history")
        );
    }

    #[test]
    fn tabbed_dock_move_slot_respects_visual_insertion_index() {
        let mut dock = TabbedSidebarDockState::new(&[&["a", "b", "c"], &["d"]]);
        assert!(dock.move_tab_to_group("a", "grp_0", Some(2)));
        assert_eq!(dock.groups[0].tabs, vec!["b", "a", "c"]);

        assert!(!dock.move_tab_to_group("a", "grp_0", Some(1)));
        assert_eq!(dock.groups[0].tabs, vec!["b", "a", "c"]);

        assert!(dock.move_tab_to_group("a", "grp_1", Some(1)));
        assert_eq!(dock.groups[1].tabs, vec!["d", "a"]);
        assert!(dock.groups[0].tabs == vec!["b", "c"]);
    }

    #[test]
    fn dropping_single_tab_in_its_own_row_preserves_the_group() {
        let mut dock = TabbedSidebarDockState::new(&[&["upper"], &["lower"]]);
        assert!(!dock.move_tab_to_group("upper", "grp_0", Some(1)));
        assert_eq!(dock.groups[0].tabs, ["upper"]);
        assert_eq!(dock.groups[1].tabs, ["lower"]);

        assert!(dock.move_tab_to_group("upper", "grp_1", Some(0)));
        assert_eq!(dock.groups[0].tabs, ["upper", "lower"]);
        assert!(dock.split_tab_to_new_group("upper", 0));
        assert_eq!(dock.groups[0].tabs, ["upper"]);
        assert_eq!(dock.groups[1].tabs, ["lower"]);
    }

    #[test]
    fn tabbed_dock_split_uses_pre_removal_group_indices() {
        let mut dock = TabbedSidebarDockState::new(&[&["a"], &["b", "c", "e"], &["d"]]);
        assert!(dock.split_tab_to_new_group("b", 2));
        assert_eq!(dock.group_of("b"), Some(2));
        assert_eq!(dock.groups[2].tabs, vec!["b"]);
        assert_eq!(dock.groups[3].tabs, vec!["d"]);

        // Source group stays alive (2 tabs left), so the pre-removal target index still
        // lands the new group directly before the group that used to sit at index 2.
        assert!(dock.split_tab_to_new_group("e", 2));
        assert_eq!(dock.groups[2].tabs, vec!["e"]);
        assert_eq!(dock.groups[3].tabs, vec!["b"]);
    }

    #[test]
    fn tabbed_dock_split_single_tab_only_when_slot_changes() {
        let mut dock = TabbedSidebarDockState::new(&[&["a"], &["b"], &["c"]]);
        assert!(!dock.split_tab_to_new_group("a", 0));
        assert!(!dock.split_tab_to_new_group("a", 1));
        assert!(dock.split_tab_to_new_group("a", 2));
        assert_eq!(
            dock.groups
                .iter()
                .map(|g| g.tabs.as_slice())
                .collect::<Vec<_>>(),
            vec![
                &["b".to_owned()][..],
                &["a".to_owned()][..],
                &["c".to_owned()][..]
            ]
        );
        assert!(dock.split_tab_to_new_group("c", 0));
        assert_eq!(
            dock.groups.first().map(|g| g.tabs.as_slice()),
            Some(&["c".to_owned()][..])
        );
    }

    #[test]
    fn tab_drag_reports_insert_and_split_drop_zones() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        let tabs0 = [
            SidebarPanelTab {
                id: "a",
                label: "Alpha",
            },
            SidebarPanelTab {
                id: "b",
                label: "Beta",
            },
        ];
        let tabs1 = [SidebarPanelTab {
            id: "c",
            label: "Gamma",
        }];
        let mut active0 = 0usize;
        let mut active1 = 0usize;
        let mut collapsed0 = false;
        let mut collapsed1 = false;

        struct FrameResult {
            drop_grp0: Option<SidebarTabDrop>,
            drop_grp1: Option<SidebarTabDrop>,
            rects0: Vec<Rect>,
            rects1: Vec<Rect>,
        }

        let mut run = |events: Vec<egui::Event>| -> FrameResult {
            let mut result = FrameResult {
                drop_grp0: None,
                drop_grp1: None,
                rects0: Vec::new(),
                rects1: Vec::new(),
            };
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let o0 = sidebar_panel_tabbed(
                        ui,
                        SidebarPanelSpec {
                            id: "grp0",
                            title: "grp0",
                            tabs: &tabs0,
                            chrome: PanelChrome::Seamless,
                            ..Default::default()
                        },
                        &mut active0,
                        &mut collapsed0,
                        false,
                        true,
                        |_, _| {},
                    );
                    result.rects0 = o0.tab_rects.clone();
                    result.drop_grp0 = o0.tab_drop;
                    let o1 = sidebar_panel_tabbed(
                        ui,
                        SidebarPanelSpec {
                            id: "grp1",
                            title: "grp1",
                            tabs: &tabs1,
                            chrome: PanelChrome::Seamless,
                            ..Default::default()
                        },
                        &mut active1,
                        &mut collapsed1,
                        true,
                        false,
                        |_, _| {},
                    );
                    result.rects1 = o1.tab_rects.clone();
                    result.drop_grp1 = o1.tab_drop;
                },
            );
            out.textures_delta.clear();
            result
        };

        let first = run(Vec::new());
        assert_eq!(first.rects0.len(), 2);
        assert_eq!(first.rects1.len(), 1);
        let press = first.rects0[1].center();
        let insert_target = Pos2::new(first.rects1[0].left() + 1.0, first.rects1[0].center().y);
        let press_ev = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let release_ev = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };

        run(vec![egui::Event::PointerMoved(press), press_ev(press)]);
        run(vec![egui::Event::PointerMoved(insert_target)]);
        let dropped = run(vec![release_ev(insert_target)]);
        assert_eq!(
            dropped.drop_grp1,
            Some(SidebarTabDrop::Insert {
                tab_id: "b".to_owned(),
                group_id: "grp1".to_owned(),
                index: 0,
            })
        );

        let split_target = Pos2::new(first.rects1[0].center().x, first.rects1[0].top() - 2.0);
        run(vec![egui::Event::PointerMoved(press), press_ev(press)]);
        run(vec![egui::Event::PointerMoved(split_target)]);
        let dropped = run(vec![release_ev(split_target)]);
        assert_eq!(
            dropped.drop_grp1,
            Some(SidebarTabDrop::SplitBefore {
                tab_id: "b".to_owned(),
                group_id: "grp1".to_owned(),
            })
        );
    }

    #[test]
    fn sidebar_tab_drag_drops_into_collapsed_row() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 500.0));
        let tabs0 = [
            SidebarPanelTab {
                id: "a",
                label: "Alpha",
            },
            SidebarPanelTab {
                id: "b",
                label: "Beta",
            },
        ];
        let tabs1 = [SidebarPanelTab {
            id: "c",
            label: "Gamma",
        }];
        let mut active0 = 0usize;
        let mut active1 = 0usize;
        let mut collapsed0 = false;
        let mut collapsed1 = true;

        let mut run = |events: Vec<egui::Event>| -> (Vec<Rect>, Rect, Option<SidebarTabDrop>) {
            let mut rects0 = Vec::new();
            let mut hdr1 = Rect::NOTHING;
            let mut drop1 = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let o0 = sidebar_panel_tabbed(
                        ui,
                        SidebarPanelSpec {
                            id: "grp0",
                            title: "grp0",
                            tabs: &tabs0,
                            chrome: PanelChrome::Seamless,
                            ..Default::default()
                        },
                        &mut active0,
                        &mut collapsed0,
                        false,
                        true,
                        |_, _| {},
                    );
                    rects0 = o0.tab_rects;
                    let o1 = sidebar_panel_tabbed(
                        ui,
                        SidebarPanelSpec {
                            id: "grp1",
                            title: "grp1",
                            tabs: &tabs1,
                            chrome: PanelChrome::Seamless,
                            ..Default::default()
                        },
                        &mut active1,
                        &mut collapsed1,
                        true,
                        false,
                        |_, _| {},
                    );
                    hdr1 = o1.header_rect;
                    drop1 = o1.tab_drop;
                },
            );
            out.textures_delta.clear();
            (rects0, hdr1, drop1)
        };

        let (rects0, hdr1, _) = run(Vec::new());
        let press = rects0[1].center();
        let target = Pos2::new(hdr1.center().x, hdr1.center().y + 3.0);
        let press_ev = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let release_ev = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };
        run(vec![egui::Event::PointerMoved(press), press_ev(press)]);
        run(vec![egui::Event::PointerMoved(target)]);
        let (_, _, drop1) = run(vec![release_ev(target)]);
        assert_eq!(
            drop1,
            Some(SidebarTabDrop::Insert {
                tab_id: "b".to_owned(),
                group_id: "grp1".to_owned(),
                index: 1,
            })
        );
    }

    #[test]
    fn tabbed_dock_state_sanitizes_stale_group_metadata() {
        let mut dock = TabbedSidebarDockState::new(&[&["a", "b"], &["c"]]);
        dock.collapsed.insert("grp_0".to_owned());
        dock.pinned.insert("grp_1".to_owned());
        dock.split_heights.insert("grp_0".to_owned(), 140.0);
        dock.groups[0].tabs.clear();
        dock.groups[1].active_tab = 99;
        dock.sanitize();
        assert_eq!(dock.groups.len(), 1);
        assert_eq!(dock.groups[0].active_tab, 0);
        assert!(!dock.collapsed.contains("grp_0"));
        assert!(!dock.split_heights.contains_key("grp_0"));
        assert!(dock.pinned.contains("grp_1"));
    }

    #[test]
    fn sidebar_dock_pins_reorders_and_tracks_split_heights() {
        let mut dock = SidebarDockState::new(&["inspector", "color_adjust"]);
        let vis = dock.ordered_visible_ids(&["inspector", "color_adjust"]);
        assert_eq!(vis, vec!["inspector", "color_adjust"]);

        assert!(dock.move_step("color_adjust", &vis, -1));
        assert_eq!(
            dock.ordered_visible_ids(&["inspector", "color_adjust"]),
            vec!["color_adjust", "inspector"]
        );

        // Pinning `inspector` promotes it ahead of unpinned `color_adjust` & locks pin boundary
        dock.set_pinned("inspector", true);
        let after_pin = dock.ordered_visible_ids(&["inspector", "color_adjust"]);
        assert_eq!(after_pin, vec!["inspector", "color_adjust"]);
        assert!(!dock.can_move_step(&after_pin, 1, -1));
        assert!(!dock.move_step("color_adjust", &after_pin, -1));

        dock.set_split_height("inspector", 140.0);
        assert_eq!(dock.split_height("inspector"), Some(140.0));
        dock.clear_split_height("inspector");
        assert_eq!(dock.split_height("inspector"), None);

        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut collapsed = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            sidebar_container(ui, "test-sidebar", 36.0, 24.0, 265.0, |ui| {
                let r1 = sidebar_panel(
                    ui,
                    SidebarPanelSpec {
                        id: "no-opt",
                        title: "Inspector",
                        icon: Some(Icon::Info),
                        has_options: false,
                        pinned: true,
                        max_height_pt: Some(120.0),
                        ..Default::default()
                    },
                    &mut collapsed,
                    false,
                    false,
                    |ui| {
                        ui.label("Metadata");
                    },
                );
                assert!(!r1.options_clicked && r1.options_anchor.is_none());

                let (dy, reset) = sidebar_splitter(ui, "no-opt__with-opt");
                assert_eq!(dy, 0.0);
                assert!(!reset);

                let r2 = sidebar_panel(
                    ui,
                    SidebarPanelSpec {
                        id: "with-opt",
                        title: "Color & Light",
                        icon: Some(Icon::ColorTune),
                        has_options: true,
                        pinned: false,
                        max_height_pt: None,
                        ..Default::default()
                    },
                    &mut collapsed,
                    false,
                    false,
                    |ui| {
                        ui.label("Sliders");
                    },
                );
                assert!(!r2.close_clicked);
                assert!(!r2.pin_clicked);
                assert!(!r2.float_toggle_clicked);
            });
        });
        out.textures_delta.clear();
    }

    #[test]
    fn tabbed_panel_renders_tabs_and_clamps_active_index() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut collapsed = false;
        let mut active_tab = 7usize;
        let mut seen = Vec::new();
        let mut tab_rects = 0usize;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let tabs = [
                SidebarPanelTab {
                    id: "tool",
                    label: "Move Options",
                },
                SidebarPanelTab {
                    id: "history",
                    label: "History",
                },
            ];
            let r = sidebar_panel_tabbed(
                ui,
                SidebarPanelSpec {
                    id: "utility",
                    title: "History",
                    icon: Some(Icon::History),
                    tabs: &tabs,
                    ..Default::default()
                },
                &mut active_tab,
                &mut collapsed,
                false,
                false,
                |ui, tab| {
                    seen.push(tab);
                    ui.label(format!("tab {tab}"));
                },
            );
            tab_rects = r.tab_rects.len();
            assert_eq!(r.active_tab, 1);
        });
        out.textures_delta.clear();
        assert_eq!(active_tab, 1);
        assert_eq!(seen, vec![1]);
        assert_eq!(tab_rects, 2);
    }

    #[test]
    fn spring_fills_docked_body_and_collapses_for_auto_height() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut collapsed = false;
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 700.0))),
            ..Default::default()
        };

        let mut docked_spring_h = 0.0;
        let mut out = ctx.run_ui(input(), |ui| {
            let _ = sidebar_panel(
                ui,
                SidebarPanelSpec {
                    id: "spring-docked",
                    title: "Docked",
                    min_height_pt: Some(280.0),
                    max_height_pt: Some(280.0),
                    ..Default::default()
                },
                &mut collapsed,
                false,
                false,
                |ui| {
                    ui.label("Content");
                    docked_spring_h = sidebar_spring(ui).rect.height();
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            docked_spring_h > 120.0,
            "docked spring should absorb the leftover body height, got {docked_spring_h}"
        );

        let mut auto_spring_h = 0.0;
        let mut out = ctx.run_ui(input(), |ui| {
            let _ = sidebar_panel(
                ui,
                SidebarPanelSpec {
                    id: "spring-auto",
                    title: "Auto",
                    max_height_pt: Some(320.0),
                    ..Default::default()
                },
                &mut collapsed,
                false,
                false,
                |ui| {
                    ui.label("Content");
                    auto_spring_h = sidebar_spring(ui).rect.height();
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            auto_spring_h < 0.5,
            "auto-height spring must collapse to zero, got {auto_spring_h}"
        );

        let mut reserved_spring_h = 0.0;
        let mut out = ctx.run_ui(input(), |ui| {
            let _ = sidebar_panel(
                ui,
                SidebarPanelSpec {
                    id: "spring-reserve",
                    title: "Reserve",
                    min_height_pt: Some(280.0),
                    max_height_pt: Some(280.0),
                    ..Default::default()
                },
                &mut collapsed,
                false,
                false,
                |ui| {
                    ui.label("Content");
                    reserved_spring_h = sidebar_spring_reserving(ui, 60.0).rect.height();
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            reserved_spring_h > 40.0 && reserved_spring_h < docked_spring_h - 40.0,
            "reserving spring must leave room for trailing widgets: full={docked_spring_h}, \
             reserved={reserved_spring_h}"
        );
    }

    #[test]
    fn spring_expands_after_floating_panel_is_resized_taller_than_content() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let constrain = Rect::from_min_max(Pos2::new(8.0, 40.0), Pos2::new(900.0, 700.0));
        let placement = FloatingPanelPlacement {
            default_pos: Pos2::new(constrain.right() - 276.0, constrain.top()),
            default_width: 276.0,
            min_width: 240.0,
            max_height: constrain.height(),
            constrain_rect: constrain,
        };

        fn run_floating(
            ctx: &egui::Context,
            placement: FloatingPanelPlacement,
            saved: &mut [f32; 4],
            collapsed: &mut bool,
        ) -> f32 {
            let mut spring_h = 0.0;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0))),
                    ..Default::default()
                },
                |_ui| {
                    let _ = floating_panel(
                        ctx,
                        SidebarPanelSpec {
                            id: "spring-floating",
                            title: "Floating",
                            allow_floating: true,
                            floating: true,
                            ..Default::default()
                        },
                        placement,
                        Some(saved),
                        collapsed,
                        |ui| {
                            ui.label("Short body");
                            spring_h = sidebar_spring(ui).rect.height();
                        },
                    );
                },
            );
            out.textures_delta.clear();
            spring_h
        }

        let mut collapsed = false;
        let mut auto_saved = [constrain.right() - 276.0, constrain.top(), 276.0, 0.0];
        let mut auto_spring = 0.0;
        for _ in 0..3 {
            auto_spring = run_floating(&ctx, placement, &mut auto_saved, &mut collapsed);
        }
        assert!(
            auto_spring < 0.5,
            "auto-height floating spring must collapse to zero, got {auto_spring}"
        );

        let mut tall_saved = [constrain.right() - 276.0, constrain.top(), 276.0, 300.0];
        let mut tall_spring = 0.0;
        for _ in 0..3 {
            tall_spring = run_floating(&ctx, placement, &mut tall_saved, &mut collapsed);
        }
        assert!(
            tall_spring > 120.0,
            "manually resized floating spring should absorb the extra height, got {tall_spring}"
        );
    }

    #[test]
    fn floating_panel_defaults_header_toggle_and_hides_move_arrows() {
        let mut dock = SidebarDockState::new_with_floating(
            &["inspector", "color_adjust"],
            &["inspector", "color_adjust"],
        );
        assert!(dock.is_floating("inspector"));
        assert!(dock.is_floating("color_adjust"));
        assert!(
            dock.docked_visible_ids(&["inspector", "color_adjust"])
                .is_empty()
        );
        assert_eq!(
            dock.floating_visible_ids(&["inspector", "color_adjust"]),
            vec!["inspector", "color_adjust"]
        );

        dock.set_floating("inspector", false);
        assert_eq!(
            dock.docked_visible_ids(&["inspector", "color_adjust"]),
            vec!["inspector"]
        );

        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut collapsed = false;
        let mut saved_rect = [400.0, 48.0, 276.0, 0.0];
        let mut out = ctx.run_ui(egui::RawInput::default(), |_ui| {
            let f_out = floating_panel(
                &ctx,
                SidebarPanelSpec {
                    id: "inspector",
                    title: "Image Inspector",
                    icon: Some(Icon::Info),
                    has_options: false,
                    allow_floating: true,
                    floating: true,
                    ..Default::default()
                },
                FloatingPanelPlacement {
                    default_pos: Pos2::new(400.0, 48.0),
                    default_width: 276.0,
                    min_width: 240.0,
                    max_height: 420.0,
                    constrain_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)),
                },
                Some(&mut saved_rect),
                &mut collapsed,
                |ui| {
                    ui.label("Metadata");
                },
            );
            assert!(!f_out.float_toggle_clicked);
            assert_eq!(f_out.move_delta, 0);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn floating_panel_stretches_past_half_viewport_width_and_height_from_any_side() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let constrain = Rect::from_min_max(Pos2::new(8.0, 40.0), Pos2::new(1190.0, 760.0));
        let mut collapsed = false;
        let mut saved_rect = [constrain.right() - 276.0, constrain.top(), 276.0, 0.0];
        let mut last_rect = Rect::NOTHING;

        let run_step = |ctx: &egui::Context,
                        events: Vec<egui::Event>,
                        saved_rect: &mut [f32; 4],
                        collapsed: &mut bool,
                        last_rect: &mut Rect| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |_ui| {
                let f_out = floating_panel(
                    ctx,
                    SidebarPanelSpec {
                        id: "stretch-test",
                        title: "Inspector",
                        icon: Some(Icon::Info),
                        allow_floating: true,
                        floating: true,
                        ..Default::default()
                    },
                    FloatingPanelPlacement {
                        default_pos: Pos2::new(constrain.right() - 276.0, constrain.top()),
                        default_width: 276.0,
                        min_width: 240.0,
                        max_height: constrain.height(),
                        constrain_rect: constrain,
                    },
                    Some(saved_rect),
                    collapsed,
                    |ui| {
                        ui.label("Short body");
                    },
                );
                *last_rect = f_out.response.rect;
            });
            out.textures_delta.clear();
        };

        // 1. Two initial frames to settle Area sizing pass
        run_step(
            &ctx,
            vec![],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        run_step(
            &ctx,
            vec![],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        assert!(last_rect.width() >= 275.0 && last_rect.height() < 120.0);

        // 2. Drag bottom-left corner far left & down across > 80% of constrain width & height
        let bl_start = Pos2::new(last_rect.left() + 4.0, last_rect.bottom() - 4.0);
        let bl_end = Pos2::new(constrain.left() + 24.0, constrain.bottom() - 40.0);
        run_step(
            &ctx,
            vec![
                egui::Event::PointerMoved(bl_start),
                egui::Event::PointerButton {
                    pos: bl_start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        for step in 1..=6 {
            let t = step as f32 / 6.0;
            let p = bl_start.lerp(bl_end, t);
            run_step(
                &ctx,
                vec![egui::Event::PointerMoved(p)],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
        }
        run_step(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: bl_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        // Run one extra settled frame to verify height & width hold cleanly
        run_step(
            &ctx,
            vec![],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );

        assert!(
            last_rect.width() > constrain.width() * 0.85,
            "expected floating panel width > 85% of constrain width ({}), got {} (saved {:?})",
            constrain.width() * 0.85,
            last_rect.width(),
            saved_rect
        );
        assert!(
            last_rect.height() > constrain.height() * 0.80,
            "expected floating panel height > 80% of constrain height ({}), got {} (saved {:?})",
            constrain.height() * 0.80,
            last_rect.height(),
            saved_rect
        );
    }

    #[test]
    fn floating_panel_click_does_not_expand_and_drag_resize_tracks_exact_delta() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let constrain = Rect::from_min_max(Pos2::new(8.0, 40.0), Pos2::new(1190.0, 760.0));
        let mut collapsed = false;
        let mut saved_rect = [constrain.right() - 376.0, constrain.top(), 276.0, 0.0];
        let mut last_rect = Rect::NOTHING;

        let run_step = |ctx: &egui::Context,
                        events: Vec<egui::Event>,
                        saved_rect: &mut [f32; 4],
                        collapsed: &mut bool,
                        last_rect: &mut Rect| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |_ui| {
                let f_out = floating_panel(
                    ctx,
                    SidebarPanelSpec {
                        id: "resize-exact-test",
                        title: "Inspector",
                        icon: Some(Icon::Info),
                        allow_floating: true,
                        floating: true,
                        ..Default::default()
                    },
                    FloatingPanelPlacement {
                        default_pos: Pos2::new(constrain.right() - 376.0, constrain.top()),
                        default_width: 276.0,
                        min_width: 240.0,
                        max_height: constrain.height(),
                        constrain_rect: constrain,
                    },
                    Some(saved_rect),
                    collapsed,
                    |ui| {
                        for i in 0..25 {
                            ui.label(format!("Row {i}: some value here"));
                        }
                    },
                );
                *last_rect = f_out.response.rect;
            });
            out.textures_delta.clear();
        };

        for _ in 0..3 {
            run_step(
                &ctx,
                vec![],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
        }
        let init_rect = last_rect;
        assert!((init_rect.width() - 276.0).abs() < 1.0);
        assert!((init_rect.height() - 280.0).abs() < 1.0);

        // 1. Clicking resize corner / edges without dragging must keep exact size
        for click_pos in [
            Pos2::new(last_rect.right() - 4.0, last_rect.bottom() - 4.0),
            Pos2::new(last_rect.center().x, last_rect.bottom() - 2.0),
            Pos2::new(last_rect.right() - 2.0, last_rect.center().y),
        ] {
            run_step(
                &ctx,
                vec![
                    egui::Event::PointerMoved(click_pos),
                    egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
            run_step(
                &ctx,
                vec![egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
            run_step(
                &ctx,
                vec![],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
            assert!(
                (last_rect.width() - init_rect.width()).abs() < 0.5
                    && (last_rect.height() - init_rect.height()).abs() < 0.5,
                "clicking {click_pos:?} must not resize panel: got {last_rect:?}"
            );
        }

        // 2. Small multi-frame drag on bottom-right (+10, +24) must track 1:1 without runaway
        let br_start = Pos2::new(last_rect.right() - 4.0, last_rect.bottom() - 4.0);
        run_step(
            &ctx,
            vec![
                egui::Event::PointerMoved(br_start),
                egui::Event::PointerButton {
                    pos: br_start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        for step in 1..=12 {
            let t = step as f32 / 12.0;
            let p = br_start + Vec2::new(10.0 * t, 24.0 * t);
            run_step(
                &ctx,
                vec![egui::Event::PointerMoved(p)],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
        }
        run_step(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: br_start + Vec2::new(10.0, 24.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        run_step(
            &ctx,
            vec![],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        assert!(
            (last_rect.width() - (init_rect.width() + 10.0)).abs() <= 1.0,
            "expected width ~{}, got {} (saved {:?})",
            init_rect.width() + 10.0,
            last_rect.width(),
            saved_rect
        );
        assert!(
            (last_rect.height() - (init_rect.height() + 24.0)).abs() <= 1.0,
            "expected height ~{}, got {} (saved {:?})",
            init_rect.height() + 24.0,
            last_rect.height(),
            saved_rect
        );

        // 3. Dragging bottom edge upward (-80) must shrink cleanly below initial height
        let b_start = Pos2::new(last_rect.center().x, last_rect.bottom() - 2.0);
        run_step(
            &ctx,
            vec![
                egui::Event::PointerMoved(b_start),
                egui::Event::PointerButton {
                    pos: b_start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        for step in 1..=8 {
            let p = b_start - Vec2::new(0.0, 10.0 * step as f32);
            run_step(
                &ctx,
                vec![egui::Event::PointerMoved(p)],
                &mut saved_rect,
                &mut collapsed,
                &mut last_rect,
            );
        }
        run_step(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: b_start - Vec2::new(0.0, 80.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        run_step(
            &ctx,
            vec![],
            &mut saved_rect,
            &mut collapsed,
            &mut last_rect,
        );
        let expected_shrunk_h = init_rect.height() + 24.0 - 80.0;
        assert!(
            (last_rect.height() - expected_shrunk_h).abs() <= 1.0,
            "expected shrunk height ~{expected_shrunk_h}, got {} (saved {:?})",
            last_rect.height(),
            saved_rect
        );
    }

    #[test]
    fn card_dock_preserves_space_sm_gutter_between_panels() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut upper_rect = Rect::NOTHING;
        let mut lower_rect = Rect::NOTHING;
        let mut c1 = false;
        let mut c2 = false;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0))),
                ..Default::default()
            },
            |ui| {
                sidebar_container_side(
                    ui,
                    "test_card_dock",
                    SidebarSide::Right,
                    0.0,
                    0.0,
                    260.0,
                    220.0..=400.0,
                    |ui| {
                        upper_rect = sidebar_panel(
                            ui,
                            SidebarPanelSpec {
                                id: "card_u",
                                title: "Upper",
                                min_height_pt: Some(200.0),
                                max_height_pt: Some(200.0),
                                ..Default::default()
                            },
                            &mut c1,
                            false,
                            true,
                            |ui| {
                                ui.label("Upper body");
                                sidebar_spring(ui);
                            },
                        )
                        .response
                        .rect;
                        let _ = sidebar_splitter(ui, "card_u__card_l");
                        lower_rect = sidebar_panel(
                            ui,
                            SidebarPanelSpec {
                                id: "card_l",
                                title: "Lower",
                                min_height_pt: Some(200.0),
                                max_height_pt: Some(200.0),
                                ..Default::default()
                            },
                            &mut c2,
                            true,
                            false,
                            |ui| {
                                ui.label("Lower body");
                                sidebar_spring(ui);
                            },
                        )
                        .response
                        .rect;
                    },
                );
            },
        );
        out.textures_delta.clear();
        assert!(
            lower_rect.top() >= upper_rect.bottom() + DesignTokens::SPACE_SM - 0.1,
            "Card panels must keep >= SPACE_SM gutter: upper={upper_rect:?}, lower={lower_rect:?}"
        );
    }

    #[test]
    fn seamless_dock_tiles_zero_gap_and_splitter_overlay_tracks_drag() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);

        fn render_frame(ctx: &egui::Context, events: Vec<egui::Event>) -> (f32, bool, Rect, Rect) {
            let mut upper_rect = Rect::NOTHING;
            let mut lower_rect = Rect::NOTHING;
            let mut split_dy = 0.0_f32;
            let mut split_reset = false;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    sidebar_container_side_styled(
                        ui,
                        "test_seamless_dock",
                        SidebarSide::Right,
                        SidebarDockStyle::Seamless,
                        0.0,
                        0.0,
                        260.0,
                        220.0..=400.0,
                        |ui| {
                            let mut c1 = false;
                            let mut c2 = false;
                            upper_rect = sidebar_panel(
                                ui,
                                SidebarPanelSpec {
                                    id: "seam_u",
                                    title: "Layers",
                                    chrome: PanelChrome::Seamless,
                                    min_height_pt: Some(300.0),
                                    max_height_pt: Some(300.0),
                                    ..Default::default()
                                },
                                &mut c1,
                                false,
                                true,
                                |ui| {
                                    ui.label("Layer row");
                                    sidebar_spring(ui);
                                },
                            )
                            .response
                            .rect;
                            lower_rect = sidebar_panel(
                                ui,
                                SidebarPanelSpec {
                                    id: "seam_l",
                                    title: "History",
                                    chrome: PanelChrome::Seamless,
                                    min_height_pt: Some(300.0),
                                    max_height_pt: Some(300.0),
                                    ..Default::default()
                                },
                                &mut c2,
                                true,
                                false,
                                |ui| {
                                    ui.label("History row");
                                    sidebar_spring(ui);
                                },
                            )
                            .response
                            .rect;
                            let (dy, reset) = sidebar_seamless_splitter(
                                ui,
                                "seam_u__seam_l",
                                upper_rect.bottom(),
                                upper_rect.x_range(),
                            );
                            split_dy = dy;
                            split_reset = reset;
                        },
                    );
                },
            );
            out.textures_delta.clear();
            (split_dy, split_reset, upper_rect, lower_rect)
        }

        let mut upper_rect = Rect::NOTHING;
        let mut lower_rect = Rect::NOTHING;
        for _ in 0..2 {
            (_, _, upper_rect, lower_rect) = render_frame(&ctx, vec![]);
        }
        assert!(
            (upper_rect.bottom() - lower_rect.top()).abs() <= 0.5,
            "Seamless panels must tile with 0 gap: upper={upper_rect:?}, lower={lower_rect:?}"
        );

        let seam_y = upper_rect.bottom();
        let x_range = upper_rect.x_range();
        let mid = Pos2::new((x_range.min + x_range.max) * 0.5, seam_y);
        let _ = render_frame(
            &ctx,
            vec![
                egui::Event::PointerMoved(mid),
                egui::Event::PointerButton {
                    pos: mid,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (dy, _, _, _) = render_frame(
            &ctx,
            vec![egui::Event::PointerMoved(mid + Vec2::new(0.0, 20.0))],
        );
        assert!(
            dy > 5.0,
            "Seamless splitter overlay must receive downward pointer drag delta, got dy={dy}"
        );
        let _ = render_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos: mid + Vec2::new(0.0, 20.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }

    #[test]
    fn seamless_expanded_panel_with_collapsed_sibling_fits_dock_without_overflow() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        crate::ThemeController::new().sync(
            &ctx,
            crate::ThemeMode::Dark,
            1.0,
            &egui::FontFamily::Proportional,
        );
        let mut dock_rect = Rect::NOTHING;
        let mut expanded_rect = Rect::NOTHING;
        let mut collapsed_rect = Rect::NOTHING;

        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0))),
                    ..Default::default()
                },
                |ui| {
                    dock_rect = sidebar_container_side_styled(
                        ui,
                        "test_seamless_collapsed_fit",
                        SidebarSide::Right,
                        SidebarDockStyle::Seamless,
                        0.0,
                        0.0,
                        260.0,
                        220.0..=400.0,
                        |ui| {
                            let dock_h = ui.available_height();
                            let exp_h = (dock_h - MIN_SIDEBAR_PANEL_HEIGHT).max(60.0);
                            let mut c_exp = false;
                            let mut c_col = true;
                            expanded_rect = sidebar_panel(
                                ui,
                                SidebarPanelSpec {
                                    id: "seam_exp",
                                    title: "Layers",
                                    chrome: PanelChrome::Seamless,
                                    min_height_pt: Some(exp_h),
                                    max_height_pt: Some(exp_h),
                                    ..Default::default()
                                },
                                &mut c_exp,
                                false,
                                true,
                                |ui| {
                                    ui.label("Layer 1");
                                    sidebar_spring_reserving(ui, 40.0);
                                    ui.label("Bottom controls");
                                },
                            )
                            .response
                            .rect;
                            collapsed_rect = sidebar_panel(
                                ui,
                                SidebarPanelSpec {
                                    id: "seam_col",
                                    title: "History",
                                    chrome: PanelChrome::Seamless,
                                    ..Default::default()
                                },
                                &mut c_col,
                                true,
                                false,
                                |_ui| {},
                            )
                            .response
                            .rect;
                        },
                    )
                    .rect;
                },
            );
            out.textures_delta.clear();
        }
        assert!(
            (collapsed_rect.height() - MIN_SIDEBAR_PANEL_HEIGHT).abs() <= 0.5,
            "collapsed Seamless header must equal MIN_SIDEBAR_PANEL_HEIGHT (30pt), got {:?}",
            collapsed_rect.height()
        );
        assert!(
            collapsed_rect.bottom() <= dock_rect.bottom() + 0.5,
            "expanded spring panel + collapsed sibling must fit within dock without overflow: dock={dock_rect:?}, expanded={expanded_rect:?}, collapsed={collapsed_rect:?}"
        );
    }

    #[test]
    fn card_transparent_dock_preserves_space_sm_gutter_between_panels() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut upper_rect = Rect::NOTHING;
        let mut lower_rect = Rect::NOTHING;
        let mut c1 = false;
        let mut c2 = false;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0))),
                ..Default::default()
            },
            |ui| {
                sidebar_container_side_styled(
                    ui,
                    "test_card_transparent_dock",
                    SidebarSide::Left,
                    SidebarDockStyle::CardTransparent,
                    0.0,
                    0.0,
                    240.0,
                    180.0..=400.0,
                    |ui| {
                        upper_rect = sidebar_panel(
                            ui,
                            SidebarPanelSpec {
                                id: "ct_u",
                                title: "Quick Access",
                                ..Default::default()
                            },
                            &mut c1,
                            false,
                            true,
                            |ui| {
                                ui.label("Item");
                            },
                        )
                        .response
                        .rect;
                        let _ = sidebar_splitter_styled(
                            ui,
                            "ct_u__ct_l",
                            SidebarDockStyle::CardTransparent,
                        );
                        lower_rect = sidebar_panel(
                            ui,
                            SidebarPanelSpec {
                                id: "ct_l",
                                title: "Explorer",
                                ..Default::default()
                            },
                            &mut c2,
                            true,
                            false,
                            |ui| {
                                ui.label("Folder");
                            },
                        )
                        .response
                        .rect;
                    },
                );
            },
        );
        out.textures_delta.clear();
        assert!(
            lower_rect.top() >= upper_rect.bottom() + DesignTokens::SPACE_SM - 0.1,
            "CardTransparent must keep >= SPACE_SM gutter: upper={upper_rect:?}, lower={lower_rect:?}"
        );
    }

    #[test]
    fn floating_panel_on_right_returns_to_right_after_shrink_and_expand() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let c_large = Rect::from_min_max(Pos2::new(8.0, 40.0), Pos2::new(1592.0, 920.0));
        let c_small = Rect::from_min_max(Pos2::new(8.0, 40.0), Pos2::new(452.0, 320.0));
        let mut collapsed = false;
        let mut saved_rect = [c_large.right() - 280.0, c_large.top(), 280.0, 0.0];

        let mut render = |constrain: Rect, saved: &mut [f32; 4]| -> Rect {
            let mut rect = Rect::NOTHING;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        Vec2::new(constrain.right() + 8.0, constrain.bottom() + 40.0),
                    )),
                    ..Default::default()
                },
                |_ui| {
                    let f_out = floating_panel(
                        &ctx,
                        SidebarPanelSpec {
                            id: "float-right-anchor-test",
                            title: "Info",
                            icon: Some(Icon::Info),
                            allow_floating: true,
                            floating: true,
                            ..Default::default()
                        },
                        FloatingPanelPlacement {
                            default_pos: Pos2::new(constrain.right() - 280.0, constrain.top()),
                            default_width: 280.0,
                            min_width: 220.0,
                            max_height: 400.0,
                            constrain_rect: constrain,
                        },
                        Some(saved),
                        &mut collapsed,
                        |ui| {
                            ui.label("Info body");
                        },
                    );
                    rect = f_out.response.rect;
                },
            );
            out.textures_delta.clear();
            rect
        };

        let _ = render(c_large, &mut saved_rect);
        let r_large = render(c_large, &mut saved_rect);
        assert!(r_large.right() > 1400.0, "initially on right: {r_large:?}");

        let _ = render(c_small, &mut saved_rect);
        let r_small = render(c_small, &mut saved_rect);
        assert!(
            r_small.right() <= c_small.right() + 1.0,
            "clamped in small: {r_small:?}"
        );

        let _ = render(c_large, &mut saved_rect);
        let r_back = render(c_large, &mut saved_rect);
        assert!(
            r_back.right() > 1400.0,
            "must return to right side after re-expanding: {r_back:?}"
        );
    }
}
