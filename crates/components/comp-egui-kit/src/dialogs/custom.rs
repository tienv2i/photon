//! Custom in-app `egui` modal & popover dialog shells styled with [`PaletteTokens`] and
//! [`DesignTokens`] for Settings, confirmations, export options, and tool popovers across
//! all Photon applications (`Viewer`, `Browser`, `Editor`).

use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Frame, Id, Margin, Order, Pos2, Rect,
    ScrollArea, Sense, Stroke, TextStyle, Ui, Vec2, Window,
};

use crate::icons::{Icon, paint_icon};
use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{ButtonVariant, SegmentOption, button, segmented_control_sized};

/// Semantic button action inside [`dialog_footer`], [`modal_dialog_with_footer`], and [`settings_dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DialogAction {
    RestoreDefault,
    Ok,
    Cancel,
    Apply,
    Extra(u8),
}

/// Single footer button descriptor for [`DialogFooterSpec`].
#[derive(Debug, Clone, Copy)]
pub struct DialogFooterButton<'a> {
    pub action: DialogAction,
    pub label: &'a str,
    pub icon: Option<Icon>,
    pub variant: ButtonVariant,
    pub enabled: bool,
    /// Whether this button represents an active/selected state (e.g. a Live Preview toggle).
    pub selected: bool,
}

impl<'a> DialogFooterButton<'a> {
    pub const fn new(action: DialogAction, label: &'a str, variant: ButtonVariant) -> Self {
        Self {
            action,
            label,
            icon: None,
            variant,
            enabled: true,
            selected: false,
        }
    }

    pub const fn with_icon(mut self, icon: Option<Icon>) -> Self {
        self.icon = icon;
        self
    }

    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub const fn with_selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
}

/// Flexible two-sided dialog footer configuration (`[left...] ------- [right...]`).
///
/// Use [`DialogFooterSpec::restore_ok_cancel_apply`] (also [`Default::default`]) for Settings and
/// similar configuration dialogs, or customize per dialog kind via [`DialogFooterSpec::ok_cancel`],
/// [`DialogFooterSpec::close_only`], or [`DialogFooterSpec::custom`].
#[derive(Debug, Clone)]
pub struct DialogFooterSpec<'a> {
    /// Left-aligned button(s), e.g. `Restore Default`.
    pub left_buttons: Vec<DialogFooterButton<'a>>,
    /// Right-aligned buttons listed in visual left-to-right order, e.g. `[OK, Cancel, Apply]`.
    pub right_buttons: Vec<DialogFooterButton<'a>>,
}

impl<'a> DialogFooterSpec<'a> {
    /// Standard configuration dialog footer: `Restore Default` on the left, `OK | Cancel | Apply` on the right.
    pub fn restore_ok_cancel_apply(apply_enabled: bool) -> Self {
        Self {
            left_buttons: vec![DialogFooterButton::new(
                DialogAction::RestoreDefault,
                "Restore Default",
                ButtonVariant::Secondary,
            )],
            right_buttons: vec![
                DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary),
                DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary),
                DialogFooterButton::new(DialogAction::Apply, "Apply", ButtonVariant::Secondary)
                    .with_enabled(apply_enabled),
            ],
        }
    }

    /// Standard two-button confirmation / action dialog footer: `[ok_label] | [cancel_label]` on the right.
    pub fn ok_cancel(ok_label: &'a str, cancel_label: &'a str) -> Self {
        Self {
            left_buttons: Vec::new(),
            right_buttons: vec![
                DialogFooterButton::new(DialogAction::Ok, ok_label, ButtonVariant::Primary),
                DialogFooterButton::new(
                    DialogAction::Cancel,
                    cancel_label,
                    ButtonVariant::Secondary,
                ),
            ],
        }
    }

    /// Single-button informational modal footer on the right.
    pub fn close_only(label: &'a str) -> Self {
        Self {
            left_buttons: Vec::new(),
            right_buttons: vec![DialogFooterButton::new(
                DialogAction::Ok,
                label,
                ButtonVariant::Primary,
            )],
        }
    }

    /// Fully custom left/right button lists for specialized dialogs.
    pub fn custom(
        left_buttons: Vec<DialogFooterButton<'a>>,
        right_buttons: Vec<DialogFooterButton<'a>>,
    ) -> Self {
        Self {
            left_buttons,
            right_buttons,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.left_buttons.is_empty() && self.right_buttons.is_empty()
    }
}

impl Default for DialogFooterSpec<'_> {
    fn default() -> Self {
        Self::restore_ok_cancel_apply(true)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DialogFooterOutcome {
    pub clicked: Option<DialogAction>,
    pub button_rects: Vec<(DialogAction, Rect)>,
}

fn render_footer_button(ui: &mut Ui, btn: &DialogFooterButton<'_>, out: &mut DialogFooterOutcome) {
    let variant = if btn.selected && matches!(btn.variant, ButtonVariant::Secondary) {
        ButtonVariant::Toggle { active: true }
    } else {
        btn.variant
    };
    let r = button(ui, btn.label, btn.icon, variant, btn.enabled);
    out.button_rects.push((btn.action, r.rect));
    if btn.enabled && r.clicked() {
        out.clicked = Some(btn.action);
    }
}

/// Render a horizontal divider and flexible two-sided dialog button bar (`left ------- right`).
/// Right-side buttons are rendered in `spec.right_buttons` left-to-right visual order.
pub fn dialog_footer(
    ui: &mut Ui,
    inner_w: f32,
    spec: &DialogFooterSpec<'_>,
) -> DialogFooterOutcome {
    let mut out = DialogFooterOutcome::default();
    if spec.is_empty() {
        return out;
    }

    let pal = active_palette(ui.ctx());
    let w = inner_w.min(ui.available_width()).max(120.0);
    ui.add_space(10.0);
    let (bot_sep_r, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(bot_sep_r.left(), bot_sep_r.center().y),
            Pos2::new(bot_sep_r.right(), bot_sep_r.center().y),
        ],
        Stroke::new(1.0, pal.border),
    );
    ui.add_space(8.0);

    ScrollArea::horizontal()
        .id_salt("photon_dialog_footer_scroll")
        .auto_shrink([false, true])
        .max_width(w)
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(w, DesignTokens::CONTROL_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for btn in &spec.left_buttons {
                        render_footer_button(ui, btn, &mut out);
                    }
                    if !spec.right_buttons.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            // Iterate reversed in right_to_left so `right_buttons` displays left-to-right.
                            for btn in spec.right_buttons.iter().rev() {
                                render_footer_button(ui, btn, &mut out);
                            }
                        });
                    }
                },
            );
        });
    out
}

#[derive(Clone, Debug, Default)]
struct DialogLayoutState {
    prev_rect: Option<Rect>,
    pos: Option<Pos2>,
    size: Option<Vec2>,
    /// User-dragged or initial preferred size, preserved separately from temporary viewport
    /// clamping so expanding the OS window restores the dialog size instead of getting stuck.
    preferred_size: Option<Vec2>,
    centered_once: bool,
    fit_settled: bool,
    last_tab: Option<usize>,
    manual_resized: bool,
    last_viewport: Option<Rect>,
}

/// Compute the target outer rectangle when dialog content or active tab changes from `prev_rect`
/// to `target_size` inside `viewport`:
/// - Width: expands and shrinks symmetrically around `prev_rect.center().x`.
/// - Height: shrinks upward keeping `prev_rect.top()` pinned when `target_size.y <= prev_rect.height()`;
///   expands symmetrically around `prev_rect.center().y` when `target_size.y > prev_rect.height()`.
/// - Always clamped inside `viewport.shrink(margin_pt)`.
pub fn compute_dialog_transition_rect(
    prev_rect: Rect,
    target_size: Vec2,
    viewport: Rect,
    margin_pt: f32,
) -> Rect {
    let m = margin_pt.max(0.0);
    let max_w = (viewport.width() - 2.0 * m).max(200.0);
    let max_h = (viewport.height() - 2.0 * m).max(120.0);
    let w = target_size.x.clamp(200.0, max_w);
    let h = target_size.y.clamp(110.0, max_h);

    let min_x = viewport.left() + m;
    let max_x = (viewport.right() - m - w).max(min_x);
    let x = (prev_rect.center().x - w * 0.5).clamp(min_x, max_x);

    let min_y = viewport.top() + m;
    let max_y = (viewport.bottom() - m - h).max(min_y);
    let raw_y = if h <= prev_rect.height() + 0.5 {
        prev_rect.top()
    } else {
        prev_rect.center().y - h * 0.5
    };
    let y = raw_y.clamp(min_y, max_y);
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
}

/// Clamp a dialog rect so it always sits fully inside `viewport.shrink(margin)`.
///
/// Unlike [`compute_dialog_transition_rect`] this never re-centres and never enforces a minimum
/// that is larger than the available space — it only shrinks/shifts, which is what a shrinking
/// window needs.
fn clamp_dialog_rect(rect: Rect, viewport: Rect, margin_pt: f32) -> Rect {
    let m = margin_pt.max(0.0);
    let max_w = (viewport.width() - 2.0 * m).max(1.0);
    let max_h = (viewport.height() - 2.0 * m).max(1.0);
    let w = rect.width().min(max_w);
    let h = rect.height().min(max_h);
    let min_x = viewport.left() + m;
    let max_x = (viewport.right() - m - w).max(min_x);
    let min_y = viewport.top() + m;
    let max_y = (viewport.bottom() - m - h).max(min_y);
    let x = rect.left().clamp(min_x, max_x);
    let y = rect.top().clamp(min_y, max_y);
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
}

fn paint_modal_backdrop(ctx: &Context, id_salt: &str) {
    paint_modal_backdrop_with_alpha(ctx, id_salt, 128);
}

fn paint_modal_backdrop_with_alpha(ctx: &Context, id_salt: &str, alpha: u8) {
    let rect = ctx.content_rect();
    // Place the backdrop strictly on `Order::Middle` (and on top of other Middle layers such as
    // overlays/toolbars) so clicking outside the dialog can NEVER raise the backdrop into
    // `Order::Foreground` above the dialog `Window` itself.
    let area_resp = egui::Area::new(egui::Id::unique(("photon_custom_modal_backdrop", id_salt)))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            let (bg, _) = ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
            let fill = if alpha == 0 {
                Color32::TRANSPARENT
            } else {
                Color32::from_rgba_unmultiplied(0, 0, 0, alpha)
            };
            ui.painter().rect_filled(bg, 0.0, fill);
        });
    ctx.move_to_top(area_resp.response.layer_id);
}

struct ManagedDialogResult<R> {
    inner: Option<R>,
    dialog_rect: Option<Rect>,
}

struct ManagedDialogSpec<'a> {
    win_id: Id,
    title: &'a str,
    default_width: f32,
    fixed_height: Option<f32>,
    auto_fit_height: bool,
    min_size: Vec2,
    active_tab_key: Option<usize>,
    center_on_open: bool,
    frame: Frame,
}

fn show_managed_dialog_window<R>(
    ctx: &Context,
    spec: ManagedDialogSpec<'_>,
    open: &mut bool,
    add_contents: impl FnOnce(&mut Ui, bool) -> (R, f32),
) -> ManagedDialogResult<R> {
    let ManagedDialogSpec {
        win_id,
        title,
        default_width,
        fixed_height,
        auto_fit_height,
        min_size,
        active_tab_key,
        center_on_open,
        frame,
    } = spec;
    let viewport = ctx.content_rect();
    let margin_pt = 8.0;
    // The dialog frame must never be forced wider/taller than the space between its margins, or
    // it would paint outside `viewport.shrink(margin_pt)` while the window keeps shrinking.
    let inner_min = Vec2::new(
        (viewport.width() - margin_pt * 2.0).max(1.0),
        (viewport.height() - margin_pt * 2.0).max(1.0),
    );
    let eff_min_size = Vec2::new(
        min_size.x.clamp(60.0, 320.0).min(inner_min.x),
        min_size.y.clamp(40.0, 180.0).min(inner_min.y),
    );
    let max_vp_size = Vec2::new(
        (viewport.width() - margin_pt * 2.0 - frame.inner_margin.sum().x).max(eff_min_size.x),
        (viewport.height() - margin_pt * 2.0 - frame.inner_margin.sum().y).max(eff_min_size.y),
    );
    let state_id = win_id.with("photon_managed_dialog_state");
    let mut dstate: DialogLayoutState = ctx
        .data_mut(|d| d.get_temp::<DialogLayoutState>(state_id))
        .unwrap_or_default();
    // What the dialog looked like *before* this frame's content ran, so a tab switch can be
    // re-anchored against the real previous rect instead of scrolling the window.
    let previous_rect = dstate.prev_rect;

    let tab_key = active_tab_key.unwrap_or(0);
    let opening = dstate.prev_rect.is_none();
    let mut force_reposition = false;
    if opening {
        dstate.last_tab = active_tab_key;
        dstate.manual_resized = false;
        dstate.centered_once = false;
        dstate.fit_settled = false;
        dstate.last_viewport = Some(viewport);
        dstate.size = fixed_height.map(|fh| {
            Vec2::new(
                default_width.clamp(eff_min_size.x, max_vp_size.x),
                fh.clamp(eff_min_size.y, max_vp_size.y),
            )
        });
        dstate.preferred_size = dstate.size;
    } else if dstate.last_viewport != Some(viewport) {
        dstate.last_viewport = Some(viewport);
        if dstate.manual_resized {
            if let Some(pref) = dstate.preferred_size {
                dstate.size = Some(Vec2::new(
                    pref.x.clamp(eff_min_size.x, max_vp_size.x),
                    pref.y.clamp(eff_min_size.y, max_vp_size.y),
                ));
            }
        } else {
            // When the OS window is resized (e.g. unmaximized -> maximized), restore the dialog's
            // target size and re-center it immediately instead of leaving it pinned to the old
            // clamped corner or stretching gradually across frames.
            let target_sz = fixed_height
                .map(|fh| {
                    Vec2::new(
                        default_width.clamp(eff_min_size.x, max_vp_size.x),
                        fh.clamp(eff_min_size.y, max_vp_size.y),
                    )
                })
                .or_else(|| {
                    dstate.preferred_size.map(|pref| {
                        Vec2::new(
                            pref.x.clamp(eff_min_size.x, max_vp_size.x),
                            pref.y.clamp(eff_min_size.y, max_vp_size.y),
                        )
                    })
                });
            if let Some(sz) = target_sz {
                dstate.size = Some(sz);
            }
            if center_on_open {
                let sz = target_sz
                    .or(dstate.size)
                    .unwrap_or_else(|| Vec2::new(default_width.min(max_vp_size.x), 360.0));
                let outer_est = sz + frame.inner_margin.sum();
                let centered = Pos2::new(
                    (viewport.center().x - outer_est.x * 0.5).clamp(
                        viewport.left() + margin_pt,
                        (viewport.right() - margin_pt - outer_est.x)
                            .max(viewport.left() + margin_pt),
                    ),
                    (viewport.center().y - outer_est.y * 0.5).clamp(
                        viewport.top() + margin_pt,
                        (viewport.bottom() - margin_pt - outer_est.y)
                            .max(viewport.top() + margin_pt),
                    ),
                );
                dstate.pos = Some(centered);
                force_reposition = true;
            }
        }
    } else if active_tab_key.is_some() && dstate.last_tab != Some(tab_key) {
        // Switching tabs must not translate the dialog. `top` and `left` are the anchors the user
        // perceives when a body grows or shrinks, so pin them and let only the far edges move:
        // a taller tab extends downward, a shorter tab lifts `bottom`, a wider tab extends right.
        // Anchor the top-left corner: the dialog may visibly grow or shrink to the right and
        // downward, but its origin must never jump when the body changes height.
        if let Some(pos) = dstate.pos.or_else(|| previous_rect.map(|r| r.min)) {
            dstate.pos = Some(Pos2::new(
                pos.x.clamp(
                    viewport.left() + margin_pt,
                    (viewport.right() - margin_pt - eff_min_size.x)
                        .max(viewport.left() + margin_pt),
                ),
                pos.y.clamp(
                    viewport.top() + margin_pt,
                    (viewport.bottom() - margin_pt - eff_min_size.y)
                        .max(viewport.top() + margin_pt),
                ),
            ));
        }
        dstate.last_tab = Some(tab_key);
    }

    let mut is_open = *open;
    let mut win = Window::new(title)
        .id(win_id)
        .order(egui::Order::Foreground)
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .constrain_to(viewport.shrink(margin_pt))
        .movable(true)
        .min_size(eff_min_size)
        .max_size(max_vp_size)
        .frame(frame);

    let est_w = default_width.clamp(eff_min_size.x, max_vp_size.x);
    let est_h = fixed_height
        .unwrap_or(360.0)
        .clamp(eff_min_size.y, max_vp_size.y);

    if let Some(pos) = dstate.pos {
        let clamped_x = pos.x.clamp(
            viewport.left() + margin_pt,
            (viewport.right() - margin_pt - eff_min_size.x).max(viewport.left() + margin_pt),
        );
        let clamped_y = pos.y.clamp(
            viewport.top() + margin_pt,
            (viewport.bottom() - margin_pt - eff_min_size.y).max(viewport.top() + margin_pt),
        );
        let clamped_pos = Pos2::new(clamped_x, clamped_y);
        // `egui::Window` (under `WindowDrag::TitleBar`) snapshots `AreaState::pivot_pos` before
        // `Area::begin` and restores it after `begin`, which clobbers `current_pos`. Using
        // `fixed_pos` for the single frame of programmatic reposition disables title-drag restore
        // on that frame so `AreaState::pivot_pos` updates immediately.
        win = if force_reposition {
            win.fixed_pos(clamped_pos)
        } else {
            win.current_pos(clamped_pos)
        };
    } else if center_on_open {
        let init_pos = Pos2::new(
            (viewport.center().x - est_w * 0.5).max(viewport.left() + margin_pt),
            (viewport.center().y - est_h * 0.5).max(viewport.top() + margin_pt),
        );
        win = win.default_pos(init_pos);
    }

    let eff_max_content_w = if let Some(sz) = dstate.size {
        let clamped_sz = Vec2::new(
            sz.x.clamp(eff_min_size.x, max_vp_size.x),
            sz.y.clamp(eff_min_size.y, max_vp_size.y),
        );
        win = win.fixed_size(clamped_sz);
        clamped_sz.x
    } else {
        win = win.auto_sized();
        max_vp_size.x
    };

    let mut br_drag_delta = Vec2::ZERO;
    let pal = active_palette(ctx);
    let margin_outset = frame.inner_margin.right as f32;
    let manual_resized = dstate.manual_resized;
    let resp = win.show(ctx, |ui| {
        let bounded_w = ui.available_width().min(eff_max_content_w);
        ui.set_max_width(bounded_w);
        let bounded =
            Rect::from_min_size(ui.cursor().min, Vec2::new(bounded_w, ui.available_height()));
        let out = ui
            .scope_builder(egui::UiBuilder::new().max_rect(bounded), |ui| {
                add_contents(ui, manual_resized)
            })
            .inner;

        // Bottom-right corner resize handle (ONLY resize affordance on managed dialogs).
        let content_br = ui.max_rect().max;
        let corner = Pos2::new(content_br.x + margin_outset, content_br.y + margin_outset);
        let grip_rect = Rect::from_min_max(corner - Vec2::splat(16.0), corner);
        let grip_resp = ui.interact(
            grip_rect,
            win_id.with("photon_dialog_br_resize"),
            Sense::drag(),
        );
        if grip_resp.hovered() || grip_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        if grip_resp.dragged() {
            br_drag_delta = grip_resp.drag_delta();
        }
        let grip_col = if grip_resp.hovered() || grip_resp.dragged() {
            pal.text_primary
        } else {
            pal.text_muted.gamma_multiply(0.75)
        };
        let p = ui.painter();
        p.line_segment(
            [
                corner + Vec2::new(-11.0, -3.0),
                corner + Vec2::new(-3.0, -11.0),
            ],
            Stroke::new(1.2, grip_col),
        );
        p.line_segment(
            [
                corner + Vec2::new(-7.0, -3.0),
                corner + Vec2::new(-3.0, -7.0),
            ],
            Stroke::new(1.2, grip_col),
        );
        out
    });

    let inner = if let Some(ir) = resp {
        let actual_rect = ir.response.rect;
        let (user_inner, overflow_y) = match ir.inner {
            Some((r, o)) => (Some(r), o),
            None => (None, 0.0),
        };
        if opening && center_on_open && !dstate.centered_once {
            let sz = dstate.size.unwrap_or(actual_rect.size());
            let centered = Pos2::new(
                (viewport.center().x - sz.x * 0.5).clamp(
                    viewport.left() + margin_pt,
                    (viewport.right() - margin_pt - sz.x).max(viewport.left() + margin_pt),
                ),
                (viewport.center().y - sz.y * 0.5).clamp(
                    viewport.top() + margin_pt,
                    (viewport.bottom() - margin_pt - sz.y).max(viewport.top() + margin_pt),
                ),
            );
            dstate.pos = Some(centered);
            dstate.size.get_or_insert(sz);
            dstate.preferred_size.get_or_insert(sz);
            dstate.centered_once = true;
            ctx.request_repaint();
        } else {
            dstate.pos = Some(actual_rect.min);
            if dstate.size.is_none() {
                dstate.size = Some(actual_rect.size());
                dstate.preferred_size.get_or_insert(actual_rect.size());
            }
        }

        if br_drag_delta != Vec2::ZERO {
            let base_sz = dstate.size.unwrap_or(actual_rect.size());
            let pinned_min = dstate.pos.unwrap_or(actual_rect.min);
            let max_w_from_pos = (viewport.right() - margin_pt - pinned_min.x).max(eff_min_size.x);
            let max_h_from_pos = (viewport.bottom() - margin_pt - pinned_min.y).max(eff_min_size.y);
            let new_w = (base_sz.x + br_drag_delta.x)
                .clamp(eff_min_size.x, max_vp_size.x.min(max_w_from_pos));
            let new_h = (base_sz.y + br_drag_delta.y)
                .clamp(eff_min_size.y, max_vp_size.y.min(max_h_from_pos));
            let new_sz = Vec2::new(new_w, new_h);
            dstate.size = Some(new_sz);
            dstate.preferred_size = Some(new_sz);
            dstate.manual_resized = true;
        } else if auto_fit_height && !dstate.manual_resized {
            if overflow_y > 0.5 {
                let base_sz = dstate.size.unwrap_or(actual_rect.size());
                let cur_w = base_sz.x.clamp(eff_min_size.x, max_vp_size.x);
                let target_h = (base_sz.y + overflow_y + 2.0).clamp(eff_min_size.y, max_vp_size.y);
                if target_h > base_sz.y + 0.5 {
                    let new_sz = Vec2::new(cur_w, target_h);
                    dstate.size = Some(new_sz);
                    dstate.preferred_size = Some(new_sz);
                    if center_on_open && !dstate.fit_settled {
                        let outer_est = new_sz + frame.inner_margin.sum();
                        let centered = Pos2::new(
                            (viewport.center().x - outer_est.x * 0.5).clamp(
                                viewport.left() + margin_pt,
                                (viewport.right() - margin_pt - outer_est.x)
                                    .max(viewport.left() + margin_pt),
                            ),
                            (viewport.center().y - outer_est.y * 0.5).clamp(
                                viewport.top() + margin_pt,
                                (viewport.bottom() - margin_pt - outer_est.y)
                                    .max(viewport.top() + margin_pt),
                            ),
                        );
                        dstate.pos = Some(centered);
                    }
                    ctx.request_repaint();
                } else {
                    dstate.fit_settled = true;
                }
            } else {
                dstate.fit_settled = true;
            }
        }
        // Keep the real frame inside the safe box even when the window shrank after the layout
        // state was pinned: a dialog that keeps a stale `pos`/`size` would otherwise drift off the
        // title bar's frame while only the outer window continues to shrink.
        let safe = clamp_dialog_rect(actual_rect, viewport, margin_pt);
        if (safe.min - actual_rect.min).length_sq() > 0.01
            || (safe.size() - actual_rect.size()).length_sq() > 0.01
        {
            dstate.pos = Some(safe.min);
            dstate.size = Some(safe.size());
            ctx.request_repaint();
        }
        dstate.prev_rect = Some(safe);
        dstate.last_viewport = Some(viewport);
        (user_inner, Some(safe))
    } else {
        (None, None)
    };

    *open = is_open;
    if !*open {
        dstate = DialogLayoutState::default();
    }
    ctx.data_mut(|d| d.insert_temp(state_id, dstate));
    ManagedDialogResult {
        inner: inner.0,
        dialog_rect: inner.1,
    }
}

/// Options for [`modal_dialog_with_footer_opts`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ModalDialogOptions<'a> {
    /// Stable identifier salt independent of `title` (prevents position/resize reset on mode switch).
    pub id_salt: Option<&'a str>,
    /// Optional fixed/minimum height (clamped to viewport) so multi-mode dialogs keep a stable
    /// height and pin the footer at the bottom.
    pub fixed_height: Option<f32>,
    /// Grow initial height automatically (up to viewport bounds) if body content overflows
    /// before any manual resize. Defaults to `false` (automatically enabled when `fixed_height` is `None`).
    pub auto_fit_height: bool,
    /// Render an undimmed (`alpha = 0`) backdrop that still blocks pointer input to background UI.
    pub transparent_backdrop: bool,
}

/// Render a movable, resizable blocking in-app modal dialog with dimmed backdrop scrim and
/// automatic initial fit-to-content sizing. Returns `Some(R)` when open.
pub fn modal_dialog<R>(
    ctx: &Context,
    title: &str,
    default_width: f32,
    open: &mut bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let win_id = Id::unique(("photon_custom_modal_win", title));
    let state_id = win_id.with("photon_managed_dialog_state");
    if !*open {
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return None;
    }

    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return None;
    }

    paint_modal_backdrop(ctx, title);
    let rect = ctx.content_rect();
    let pal = active_palette(ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(16))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let max_body_h = (rect.height() - 96.0).max(48.0);
    let avail_w = (rect.width() - 16.0 - frame.inner_margin.sum().x).max(120.0);
    let body_w = (default_width - frame.inner_margin.sum().x).clamp(120.0, avail_w);
    show_managed_dialog_window(
        ctx,
        ManagedDialogSpec {
            win_id,
            title,
            default_width,
            fixed_height: None,
            auto_fit_height: true,
            min_size: Vec2::new(260.0, 110.0),
            active_tab_key: None,
            center_on_open: true,
            frame,
        },
        open,
        |ui, manual_resized| {
            let target_w = if manual_resized {
                ui.available_width().max(120.0)
            } else {
                body_w.min(ui.available_width())
            };
            ui.set_width(target_w);
            let cap = ui.available_height().max(48.0).min(max_body_h);
            let scroll_out = ScrollArea::vertical()
                .id_salt(("photon_modal_body_scroll", title))
                .auto_shrink([!manual_resized, !manual_resized])
                .min_scrolled_height(cap.min(36.0))
                .max_height(cap)
                .show(ui, |ui| add_contents(ui));
            let overflow_y = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
            (scroll_out.inner, overflow_y)
        },
    )
    .inner
}

/// Outcome returned by [`modal_dialog_with_footer`] when the dialog is open.
#[derive(Debug, Clone)]
pub struct ModalFooterOutcome<R> {
    pub body: R,
    pub action: Option<DialogAction>,
    pub button_rects: Vec<(DialogAction, Rect)>,
    pub dialog_rect: Option<Rect>,
}

/// Render a movable, resizable blocking in-app modal dialog with dimmed backdrop scrim,
/// scrollable body, and a configurable [`DialogFooterSpec`] button bar anchored at the bottom.
pub fn modal_dialog_with_footer<R>(
    ctx: &Context,
    title: &str,
    default_width: f32,
    open: &mut bool,
    footer: &DialogFooterSpec<'_>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<ModalFooterOutcome<R>> {
    modal_dialog_with_footer_opts(
        ctx,
        title,
        default_width,
        open,
        footer,
        ModalDialogOptions::default(),
        add_contents,
    )
}

/// Extended version of [`modal_dialog_with_footer`] supporting a stable `id_salt` and optional
/// `fixed_height` so multi-mode dialogs keep a stable window rect and bottom-pinned footer.
pub fn modal_dialog_with_footer_opts<R>(
    ctx: &Context,
    title: &str,
    default_width: f32,
    open: &mut bool,
    footer: &DialogFooterSpec<'_>,
    options: ModalDialogOptions<'_>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<ModalFooterOutcome<R>> {
    let salt = options.id_salt.unwrap_or(title);
    let win_id = Id::unique(("photon_custom_modal_win", salt));
    let state_id = win_id.with("photon_managed_dialog_state");
    if !*open {
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return None;
    }

    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return None;
    }

    let backdrop_alpha = if options.transparent_backdrop { 0 } else { 128 };
    paint_modal_backdrop_with_alpha(ctx, salt, backdrop_alpha);
    let rect = ctx.content_rect();
    let pal = active_palette(ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(16))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let footer_reserved_h = if footer.is_empty() {
        0.0
    } else {
        10.0 + 1.0 + 8.0 + DesignTokens::CONTROL_HEIGHT + 12.0
    };
    let fixed_h = options
        .fixed_height
        .map(|fh| fh.clamp(160.0, (rect.height() - 48.0).max(160.0)));
    let auto_fit_height = fixed_h.is_none() || options.auto_fit_height;
    let max_body_h = (rect.height() - 96.0 - footer_reserved_h).max(48.0);
    let avail_w = (rect.width() - 16.0 - frame.inner_margin.sum().x).max(120.0);
    let body_w = (default_width - frame.inner_margin.sum().x).clamp(120.0, avail_w);
    let res = show_managed_dialog_window(
        ctx,
        ManagedDialogSpec {
            win_id,
            title,
            default_width,
            fixed_height: fixed_h,
            auto_fit_height,
            min_size: Vec2::new(260.0, 110.0),
            active_tab_key: None,
            center_on_open: true,
            frame,
        },
        open,
        |ui, manual_resized| {
            let stretch = manual_resized || fixed_h.is_some();
            let target_w = if manual_resized {
                ui.available_width().max(120.0)
            } else {
                body_w.min(ui.available_width())
            };
            ui.set_width(target_w);
            let inner_w = ui.available_width().max(120.0);
            let cap = (ui.available_height() - footer_reserved_h)
                .max(48.0)
                .min(max_body_h);
            let scroll_out = ScrollArea::vertical()
                .id_salt(("photon_modal_body_scroll", salt))
                .auto_shrink([!stretch, !stretch])
                .min_scrolled_height(if stretch { cap } else { cap.min(36.0) })
                .max_height(cap)
                .show(ui, |ui| add_contents(ui));
            let overflow_y = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
            let foot = dialog_footer(ui, inner_w, footer);
            (
                (scroll_out.inner, foot.clicked, foot.button_rects),
                overflow_y,
            )
        },
    );
    let dialog_rect = res.dialog_rect;
    res.inner
        .map(|(body, action, button_rects)| ModalFooterOutcome {
            body,
            action,
            button_rects,
            dialog_rect,
        })
}

#[derive(Debug, Clone, Default)]
pub struct SettingsDialogResponse {
    pub is_open: bool,
    pub action: Option<DialogAction>,
    pub restore_default_clicked: bool,
    pub ok_clicked: bool,
    pub cancel_clicked: bool,
    pub apply_clicked: bool,
    pub dialog_rect: Option<Rect>,
    pub tab_rects: Vec<Rect>,
    pub footer_button_rects: Vec<(DialogAction, Rect)>,
}

/// Reusable movable & resizable tabbed modal Settings / configuration dialog shell:
/// - Drag title bar to reposition, resize strictly from bottom-right grip
/// - Tab switching preserves dialog bounds without expand/shrink animations
/// - Configurable two-sided footer (`Restore Default ------- OK | Cancel | Apply` by default)
///   handling staged `Apply` (keep open), `OK` (commit & close), `Cancel`/`Esc`/`X` (discard & close).
#[allow(clippy::too_many_arguments)]
pub fn settings_dialog(
    ctx: &Context,
    title: &str,
    default_width: f32,
    tabs: &[(&str, &str)],
    active_tab: &mut usize,
    open: &mut bool,
    footer: &DialogFooterSpec<'_>,
    add_tab_body: impl FnOnce(&mut Ui, usize),
) -> SettingsDialogResponse {
    let win_id = Id::unique(("photon_custom_modal_win", title));
    let state_id = win_id.with("photon_managed_dialog_state");
    if !*open {
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return SettingsDialogResponse::default();
    }

    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
        return SettingsDialogResponse {
            is_open: false,
            action: Some(DialogAction::Cancel),
            cancel_clicked: true,
            ..SettingsDialogResponse::default()
        };
    }

    paint_modal_backdrop(ctx, title);
    let rect = ctx.content_rect();
    let pal = active_palette(ctx);

    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(16))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let mut footer_outcome = DialogFooterOutcome::default();
    let mut tab_rects = Vec::with_capacity(tabs.len());
    let cur_tab = if tabs.is_empty() {
        0
    } else {
        (*active_tab).min(tabs.len() - 1)
    };
    let mut next_tab = cur_tab;
    let fixed_dlg_h = (rect.height() - 64.0).clamp(180.0, 520.0);
    let footer_reserved_h = if footer.is_empty() {
        0.0
    } else {
        10.0 + 1.0 + 8.0 + DesignTokens::CONTROL_HEIGHT + 4.0
    };

    let win_res = show_managed_dialog_window(
        ctx,
        ManagedDialogSpec {
            win_id,
            title,
            default_width,
            fixed_height: Some(fixed_dlg_h),
            auto_fit_height: false,
            min_size: Vec2::new(320.0, 180.0),
            active_tab_key: Some(cur_tab),
            center_on_open: true,
            frame,
        },
        open,
        |ui, _manual_resized| {
            let inner_w = ui.available_width().max(120.0);
            if !tabs.is_empty() {
                ScrollArea::horizontal()
                    .id_salt(("photon_settings_tabs", title))
                    .auto_shrink([false, true])
                    .max_width(inner_w)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (idx, (_, label)) in tabs.iter().enumerate() {
                                let r = button(
                                    ui,
                                    label,
                                    None,
                                    ButtonVariant::Toggle {
                                        active: idx == cur_tab,
                                    },
                                    true,
                                );
                                tab_rects.push(r.rect);
                                if r.clicked() {
                                    next_tab = idx;
                                }
                            }
                        });
                    });
                ui.add_space(6.0);
                let (sep_r, _) = ui.allocate_exact_size(Vec2::new(inner_w, 1.0), Sense::hover());
                ui.painter().line_segment(
                    [
                        Pos2::new(sep_r.left(), sep_r.center().y),
                        Pos2::new(sep_r.right(), sep_r.center().y),
                    ],
                    Stroke::new(1.0, pal.border),
                );
                ui.add_space(8.0);
            }

            let scroll_cap = (ui.available_height() - footer_reserved_h).max(28.0);
            ScrollArea::both()
                .id_salt(("photon_settings_body", title))
                .auto_shrink([false, false])
                .min_scrolled_height(scroll_cap)
                .max_height(scroll_cap)
                .max_width(inner_w)
                .show(ui, |ui| {
                    ui.set_width((inner_w - 8.0).max(112.0));
                    add_tab_body(ui, cur_tab);
                });

            footer_outcome = dialog_footer(ui, inner_w, footer);
            ((), 0.0)
        },
    );

    *active_tab = next_tab;
    if next_tab != cur_tab {
        ctx.request_repaint();
    }

    let mut action = footer_outcome.clicked;
    let mut restore_default_clicked = false;
    let mut ok_clicked = false;
    let mut cancel_clicked = false;
    let mut apply_clicked = false;

    if !*open {
        // Closed via Window title-bar `X` button -> treat as Cancel.
        cancel_clicked = true;
        action.get_or_insert(DialogAction::Cancel);
    } else if let Some(act) = footer_outcome.clicked {
        match act {
            DialogAction::RestoreDefault => {
                restore_default_clicked = true;
            }
            DialogAction::Apply => {
                apply_clicked = true;
            }
            DialogAction::Ok => {
                ok_clicked = true;
                *open = false;
            }
            DialogAction::Cancel => {
                cancel_clicked = true;
                *open = false;
            }
            DialogAction::Extra(_) => {}
        }
    }

    if !*open {
        ctx.data_mut(|d| {
            d.insert_temp(state_id, DialogLayoutState::default());
        });
    }

    SettingsDialogResponse {
        is_open: *open,
        action,
        restore_default_clicked,
        ok_clicked,
        cancel_clicked,
        apply_clicked,
        dialog_rect: win_res.dialog_rect,
        tab_rects,
        footer_button_rects: footer_outcome.button_rects,
    }
}

/// Ready-to-use confirmation modal returning `Some(true)` on confirm, `Some(false)` on cancel,
/// or `None` while still awaiting user decision.
pub fn confirm_dialog(
    ctx: &Context,
    title: &str,
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
    open: &mut bool,
) -> Option<bool> {
    let footer = DialogFooterSpec::ok_cancel(confirm_label, cancel_label);
    let out = modal_dialog_with_footer(ctx, title, 360.0, open, &footer, |ui| {
        ui.label(message);
    })?;
    let choice = match out.action {
        Some(DialogAction::Ok) => Some(true),
        Some(DialogAction::Cancel) => Some(false),
        _ if !*open => Some(false),
        _ => None,
    };
    if choice.is_some() {
        *open = false;
    }
    choice
}

/// Non-blocking movable, resizable floating popover window with fit-to-content initialization.
pub fn popover_window<R>(
    ctx: &Context,
    title: &str,
    default_width: f32,
    open: &mut bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    if !*open {
        return None;
    }
    let pal = active_palette(ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(12))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let win_id = Id::unique(("photon_popover_win", title));
    show_managed_dialog_window(
        ctx,
        ManagedDialogSpec {
            win_id,
            title,
            default_width,
            fixed_height: None,
            auto_fit_height: false,
            min_size: Vec2::new(200.0, 96.0),
            active_tab_key: None,
            center_on_open: false,
            frame,
        },
        open,
        |ui, _| (add_contents(ui), 0.0),
    )
    .inner
}

/// Item descriptor rendered inside [`popup_menu`].
#[derive(Debug, Clone, Copy)]
pub struct PopupMenuItem<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub shortcut: &'a str,
    pub icon: Option<Icon>,
    pub enabled: bool,
    pub danger: bool,
    pub active: bool,
}

/// Entry in a [`popup_menu`] list (clickable command item, nested submenu, horizontal divider,
/// or inline segmented control).
#[derive(Debug, Clone, Copy)]
pub enum PopupMenuEntry<'a> {
    Item(PopupMenuItem<'a>),
    Submenu {
        id: &'a str,
        label: &'a str,
        icon: Option<Icon>,
        enabled: bool,
        items: &'a [PopupMenuEntry<'a>],
    },
    Segmented {
        items: &'a [SegmentOption<'a>],
        selected: usize,
    },
    Separator,
}

/// Owned item descriptor rendered inside [`owned_popup_menu_with_options`], allowing apps to
/// dynamically merge built-in items and plugin-contributed items without lifetime constraints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedPopupMenuItem {
    pub id: String,
    pub label: String,
    pub shortcut: String,
    pub icon: Option<Icon>,
    pub enabled: bool,
    pub danger: bool,
    pub active: bool,
}

impl OwnedPopupMenuItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: String::new(),
            icon: None,
            enabled: true,
            danger: false,
            active: false,
        }
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = shortcut.into();
        self
    }

    pub fn with_icon(mut self, icon: Option<Icon>) -> Self {
        self.icon = icon;
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn with_danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn with_active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn as_borrowed(&self) -> PopupMenuItem<'_> {
        PopupMenuItem {
            id: &self.id,
            label: &self.label,
            shortcut: &self.shortcut,
            icon: self.icon,
            enabled: self.enabled,
            danger: self.danger,
            active: self.active,
        }
    }
}

impl From<PopupMenuItem<'_>> for OwnedPopupMenuItem {
    fn from(item: PopupMenuItem<'_>) -> Self {
        Self {
            id: item.id.to_owned(),
            label: item.label.to_owned(),
            shortcut: item.shortcut.to_owned(),
            icon: item.icon,
            enabled: item.enabled,
            danger: item.danger,
            active: item.active,
        }
    }
}

/// Owned segment option for [`OwnedPopupMenuEntry::Segmented`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSegmentOption {
    pub id: String,
    pub label: String,
    pub icon: Option<Icon>,
    pub tooltip: String,
}

impl From<SegmentOption<'_>> for OwnedSegmentOption {
    fn from(opt: SegmentOption<'_>) -> Self {
        Self {
            id: opt.id.to_owned(),
            label: opt.label.to_owned(),
            icon: opt.icon,
            tooltip: opt.tooltip.to_owned(),
        }
    }
}

/// Owned entry in an [`owned_popup_menu_with_options`] list (supports dynamic merging of
/// built-in entries and plugin-contributed items/submenus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedPopupMenuEntry {
    Item(OwnedPopupMenuItem),
    Submenu {
        id: String,
        label: String,
        icon: Option<Icon>,
        enabled: bool,
        items: Vec<OwnedPopupMenuEntry>,
    },
    Segmented {
        items: Vec<OwnedSegmentOption>,
        selected: usize,
    },
    Separator,
}

impl OwnedPopupMenuEntry {
    pub fn item(item: OwnedPopupMenuItem) -> Self {
        Self::Item(item)
    }

    pub fn submenu(
        id: impl Into<String>,
        label: impl Into<String>,
        icon: Option<Icon>,
        enabled: bool,
        items: Vec<OwnedPopupMenuEntry>,
    ) -> Self {
        Self::Submenu {
            id: id.into(),
            label: label.into(),
            icon,
            enabled,
            items,
        }
    }

    pub fn segmented(items: Vec<OwnedSegmentOption>, selected: usize) -> Self {
        Self::Segmented { items, selected }
    }

    pub fn separator() -> Self {
        Self::Separator
    }
}

impl From<&PopupMenuEntry<'_>> for OwnedPopupMenuEntry {
    fn from(entry: &PopupMenuEntry<'_>) -> Self {
        match entry {
            PopupMenuEntry::Item(it) => Self::Item((*it).into()),
            PopupMenuEntry::Submenu {
                id,
                label,
                icon,
                enabled,
                items,
            } => Self::Submenu {
                id: (*id).to_owned(),
                label: (*label).to_owned(),
                icon: *icon,
                enabled: *enabled,
                items: items.iter().map(Self::from).collect(),
            },
            PopupMenuEntry::Segmented { items, selected } => Self::Segmented {
                items: items
                    .iter()
                    .copied()
                    .map(OwnedSegmentOption::from)
                    .collect(),
                selected: *selected,
            },
            PopupMenuEntry::Separator => Self::Separator,
        }
    }
}

impl From<PopupMenuEntry<'_>> for OwnedPopupMenuEntry {
    fn from(entry: PopupMenuEntry<'_>) -> Self {
        Self::from(&entry)
    }
}

/// Compute edge-aware popup top-left coordinates within `viewport_rect` so menus invoked
/// near right/bottom window edges flip cleanly inward without clipping off-screen.
pub fn compute_context_menu_pos(
    anchor_pos: Pos2,
    menu_size: Vec2,
    viewport_rect: Rect,
    margin_pt: f32,
) -> Pos2 {
    let m = margin_pt.max(0.0);
    let max_w = (viewport_rect.width() - 2.0 * m).max(60.0);
    let max_h = (viewport_rect.height() - 2.0 * m).max(48.0);
    let eff_w = menu_size.x.min(max_w);
    let eff_h = menu_size.y.min(max_h);

    let min_x = viewport_rect.left() + m;
    let max_x = (viewport_rect.right() - m - eff_w).max(min_x);
    let raw_x = if anchor_pos.x + eff_w <= viewport_rect.right() - m {
        anchor_pos.x
    } else {
        anchor_pos.x - eff_w
    };

    let min_y = viewport_rect.top() + m;
    let max_y = (viewport_rect.bottom() - m - eff_h).max(min_y);
    let raw_y = if anchor_pos.y + eff_h <= viewport_rect.bottom() - m {
        anchor_pos.y
    } else {
        anchor_pos.y - eff_h
    };

    Pos2::new(raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

/// Configuration options for [`popup_menu_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PopupMenuOptions<'a> {
    /// Toggle trigger button rectangle: outside-presses inside `trigger_rect` are ignored by
    /// click-outside dismissal so clicking a toggle button a second time closes the popover
    /// cleanly instead of dismissing-on-press + reopening-on-release.
    pub trigger_rect: Option<Rect>,
    /// Render active toggle items with a trailing `Icon::Check` on the right instead of filling
    /// the row background with `bg_selected`.
    pub trailing_check: bool,
    /// Item or segmented option IDs that keep the popover open when clicked (e.g. panel/theme
    /// toggles inside `Appearance & Settings`).
    pub stay_open_ids: &'a [&'a str],
}

/// Result of [`popup_menu_with_rects`] and [`popup_menu_with_options`], exposing both any
/// clicked item ID and the exact screen-space rectangles of each menu item for semantic tracking.
#[derive(Debug, Clone, Default)]
pub struct PopupMenuOutcome {
    pub clicked_id: Option<String>,
    pub item_rects: Vec<(String, Rect)>,
}

/// Render a shared styled vertical popup/context menu with edge-aware coordinate flipping,
/// scrollable fallback on small windows, and reserved right padding so scrollbars never cover
/// shortcuts or labels. Returns the clicked item's `id` (`Some(String)`) when activated.
pub fn popup_menu(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[PopupMenuEntry<'_>],
    open: &mut bool,
) -> Option<String> {
    popup_menu_with_rects(ctx, id_salt, anchor_pos, entries, open).clicked_id
}

/// Variant of [`popup_menu`] that also returns each item row's rendered screen [`Rect`]
/// (`item_rects`) alongside any clicked item ID so callers can register semantic nodes.
pub fn popup_menu_with_rects(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[PopupMenuEntry<'_>],
    open: &mut bool,
) -> PopupMenuOutcome {
    popup_menu_with_options(
        ctx,
        id_salt,
        anchor_pos,
        entries,
        open,
        PopupMenuOptions::default(),
    )
}

/// Full variant of [`popup_menu`] supporting toggle-button `trigger_rect` exclusion, trailing
/// `Icon::Check` toggle indicators without background tinting, and `stay_open_ids` for toggles.
pub fn popup_menu_with_options(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[PopupMenuEntry<'_>],
    open: &mut bool,
    options: PopupMenuOptions<'_>,
) -> PopupMenuOutcome {
    popup_menu_with_options_impl(
        ctx,
        id_salt,
        anchor_pos,
        AnyMenuEntries::Borrowed(entries),
        open,
        options,
    )
}

/// Render an owned popup/context menu built from [`OwnedPopupMenuEntry`] items.
pub fn owned_popup_menu(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[OwnedPopupMenuEntry],
    open: &mut bool,
) -> Option<String> {
    owned_popup_menu_with_rects(ctx, id_salt, anchor_pos, entries, open).clicked_id
}

/// Variant of [`owned_popup_menu`] returning `item_rects` for semantic `ui-tree` tracking.
pub fn owned_popup_menu_with_rects(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[OwnedPopupMenuEntry],
    open: &mut bool,
) -> PopupMenuOutcome {
    owned_popup_menu_with_options(
        ctx,
        id_salt,
        anchor_pos,
        entries,
        open,
        PopupMenuOptions::default(),
    )
}

/// Full variant of [`owned_popup_menu`] supporting dynamic merging of built-in and plugin
/// items/submenus while preserving `trigger_rect`, `trailing_check`, `stay_open_ids`, and `item_rects`.
pub fn owned_popup_menu_with_options(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: &[OwnedPopupMenuEntry],
    open: &mut bool,
    options: PopupMenuOptions<'_>,
) -> PopupMenuOutcome {
    popup_menu_with_options_impl(
        ctx,
        id_salt,
        anchor_pos,
        AnyMenuEntries::Owned(entries),
        open,
        options,
    )
}

#[derive(Clone, Copy)]
enum AnyMenuEntries<'a> {
    Borrowed(&'a [PopupMenuEntry<'a>]),
    Owned(&'a [OwnedPopupMenuEntry]),
}

#[derive(Clone, Copy)]
enum SegmentSource<'a> {
    Borrowed(&'a [SegmentOption<'a>]),
    Owned(&'a [OwnedSegmentOption]),
}

impl SegmentSource<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Borrowed(s) => s.len(),
            Self::Owned(s) => s.len(),
        }
    }
}

#[derive(Clone, Copy)]
enum AnyMenuEntry<'a> {
    Item(PopupMenuItem<'a>),
    Submenu {
        id: &'a str,
        label: &'a str,
        icon: Option<Icon>,
        enabled: bool,
        items: AnyMenuEntries<'a>,
    },
    Segmented {
        items: SegmentSource<'a>,
        selected: usize,
    },
    Separator,
}

impl<'a> AnyMenuEntries<'a> {
    fn iter(self) -> impl Iterator<Item = AnyMenuEntry<'a>> {
        enum Iter<'a> {
            Borrowed(std::slice::Iter<'a, PopupMenuEntry<'a>>),
            Owned(std::slice::Iter<'a, OwnedPopupMenuEntry>),
        }
        impl<'a> Iterator for Iter<'a> {
            type Item = AnyMenuEntry<'a>;
            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::Borrowed(it) => it.next().map(|entry| match entry {
                        PopupMenuEntry::Item(item) => AnyMenuEntry::Item(*item),
                        PopupMenuEntry::Submenu {
                            id,
                            label,
                            icon,
                            enabled,
                            items,
                        } => AnyMenuEntry::Submenu {
                            id,
                            label,
                            icon: *icon,
                            enabled: *enabled,
                            items: AnyMenuEntries::Borrowed(items),
                        },
                        PopupMenuEntry::Segmented { items, selected } => AnyMenuEntry::Segmented {
                            items: SegmentSource::Borrowed(items),
                            selected: *selected,
                        },
                        PopupMenuEntry::Separator => AnyMenuEntry::Separator,
                    }),
                    Self::Owned(it) => it.next().map(|entry| match entry {
                        OwnedPopupMenuEntry::Item(item) => AnyMenuEntry::Item(item.as_borrowed()),
                        OwnedPopupMenuEntry::Submenu {
                            id,
                            label,
                            icon,
                            enabled,
                            items,
                        } => AnyMenuEntry::Submenu {
                            id: id.as_str(),
                            label: label.as_str(),
                            icon: *icon,
                            enabled: *enabled,
                            items: AnyMenuEntries::Owned(items.as_slice()),
                        },
                        OwnedPopupMenuEntry::Segmented { items, selected } => {
                            AnyMenuEntry::Segmented {
                                items: SegmentSource::Owned(items.as_slice()),
                                selected: *selected,
                            }
                        }
                        OwnedPopupMenuEntry::Separator => AnyMenuEntry::Separator,
                    }),
                }
            }
        }
        match self {
            Self::Borrowed(s) => Iter::Borrowed(s.iter()),
            Self::Owned(s) => Iter::Owned(s.iter()),
        }
    }
}

fn popup_menu_with_options_impl(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: AnyMenuEntries<'_>,
    open: &mut bool,
    options: PopupMenuOptions<'_>,
) -> PopupMenuOutcome {
    if !*open {
        return PopupMenuOutcome::default();
    }

    let submenu_id_key = egui::Id::unique(("photon_popup_submenu_id", id_salt));
    let submenu_rect_key = egui::Id::unique(("photon_popup_submenu_rect", id_salt));
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<String>(submenu_id_key);
            d.remove::<Rect>(submenu_rect_key);
        });
        return PopupMenuOutcome::default();
    }

    let prev_sub_id: Option<String> = ctx.data(|d| d.get_temp(submenu_id_key));
    let prev_sub_rect: Option<Rect> = ctx.data(|d| d.get_temp(submenu_rect_key));
    let ptr_pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
    let ptr_in_prev_sub = prev_sub_rect.is_some_and(|sr| ptr_pos.is_some_and(|p| sr.contains(p)));

    let (mut outcome, menu_rect, active_sub) = render_popup_menu_panel(
        ctx,
        id_salt,
        anchor_pos,
        entries,
        options,
        prev_sub_id.as_deref(),
        ptr_in_prev_sub,
        None,
    );

    let mut sub_rect_now: Option<Rect> = None;
    if let Some((sub_id, row_rect, sub_items)) = active_sub {
        ctx.data_mut(|d| d.insert_temp(submenu_id_key, sub_id.clone()));
        let sub_salt = format!("{id_salt}__sub__{sub_id}");
        let sub_anchor = Pos2::new(row_rect.right() - 2.0, row_rect.top() - 4.0);
        let (sub_out, sub_rect, _) = render_popup_menu_panel(
            ctx,
            &sub_salt,
            sub_anchor,
            sub_items,
            PopupMenuOptions {
                trigger_rect: Some(row_rect),
                trailing_check: options.trailing_check,
                stay_open_ids: options.stay_open_ids,
            },
            None,
            false,
            Some(row_rect),
        );
        sub_rect_now = Some(sub_rect);
        ctx.data_mut(|d| d.insert_temp(submenu_rect_key, sub_rect));
        outcome.item_rects.extend(sub_out.item_rects);
        if sub_out.clicked_id.is_some() {
            outcome.clicked_id = sub_out.clicked_id;
        }
    } else {
        ctx.data_mut(|d| {
            d.remove::<String>(submenu_id_key);
            d.remove::<Rect>(submenu_rect_key);
        });
    }

    if let Some(cid) = outcome.clicked_id.as_deref() {
        if !options.stay_open_ids.contains(&cid) {
            *open = false;
            ctx.data_mut(|d| {
                d.remove::<String>(submenu_id_key);
                d.remove::<Rect>(submenu_rect_key);
            });
        }
        return outcome;
    }

    let should_close = ctx.input(|i| {
        if i.pointer.secondary_clicked() {
            return false;
        }
        let pressed =
            i.pointer.primary_pressed() || i.pointer.button_pressed(egui::PointerButton::Middle);
        if !pressed {
            return false;
        }
        i.pointer.interact_pos().is_some_and(|p| {
            !menu_rect.contains(p)
                && !sub_rect_now.is_some_and(|sr| sr.contains(p))
                && !options.trigger_rect.is_some_and(|tr| tr.contains(p))
        })
    });
    if should_close {
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<String>(submenu_id_key);
            d.remove::<Rect>(submenu_rect_key);
        });
    }

    outcome
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn render_popup_menu_panel<'a>(
    ctx: &Context,
    id_salt: &str,
    anchor_pos: Pos2,
    entries: AnyMenuEntries<'a>,
    options: PopupMenuOptions<'_>,
    prev_sub_id: Option<&str>,
    ptr_in_prev_sub: bool,
    parent_row_rect: Option<Rect>,
) -> (
    PopupMenuOutcome,
    Rect,
    Option<(String, Rect, AnyMenuEntries<'a>)>,
) {
    let pal = active_palette(ctx);
    let viewport = ctx.content_rect();
    let margin_pt = 6.0;
    let row_h = 26.0;
    let sep_h = 9.0;
    let frame_pad = 4.0;
    let style_snapshot = ctx.style_of(ctx.theme());
    let font_id: FontId = style_snapshot
        .text_styles
        .get(&TextStyle::Button)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(DesignTokens::TEXT_CONTROL));
    let shortcut_font = FontId::proportional((font_id.size - 1.0).max(9.0));

    let (max_label_w, max_shortcut_w, natural_rows_h) = ctx.fonts_mut(|fonts| {
        let mut lw = 80.0_f32;
        let mut sw = 0.0_f32;
        let mut h = 0.0_f32;
        for e in entries.iter() {
            match e {
                AnyMenuEntry::Item(it) => {
                    h += row_h;
                    let gl = fonts.layout_no_wrap(
                        it.label.to_owned(),
                        font_id.clone(),
                        pal.text_primary,
                    );
                    lw = lw.max(gl.size().x);
                    if !it.shortcut.is_empty() {
                        let gs = fonts.layout_no_wrap(
                            it.shortcut.to_owned(),
                            shortcut_font.clone(),
                            pal.text_muted,
                        );
                        sw = sw.max(gs.size().x);
                    }
                }
                AnyMenuEntry::Submenu { label, .. } => {
                    h += row_h;
                    let gl =
                        fonts.layout_no_wrap(label.to_owned(), font_id.clone(), pal.text_primary);
                    lw = lw.max(gl.size().x + 14.0);
                    sw = sw.max(12.0);
                }
                AnyMenuEntry::Separator => {
                    h += sep_h;
                }
                AnyMenuEntry::Segmented { items, .. } => {
                    h += row_h + 4.0;
                    let est_seg_w = (items.len() as f32) * 58.0;
                    lw = lw.max(est_seg_w);
                }
            }
        }
        (lw, sw, h)
    });

    let body_pad_y = 4.0;
    let natural_h = natural_rows_h + body_pad_y + frame_pad * 2.0;
    let scroll_bar_w = style_snapshot.spacing.scroll.bar_width.max(8.0);
    let preliminary_max_scroll_h =
        (viewport.height() - 2.0 * margin_pt - frame_pad * 2.0).max(48.0);
    let check_col_w = if options.trailing_check { 22.0 } else { 0.0 };
    let base_row_w =
        (10.0 + 18.0 + max_label_w + 18.0 + max_shortcut_w + check_col_w + 10.0).max(200.0);
    let max_menu_w = (viewport.width() - 2.0 * margin_pt).max(140.0);
    let est_scroll_pad = if natural_rows_h + body_pad_y > preliminary_max_scroll_h {
        scroll_bar_w + 14.0
    } else {
        4.0
    };
    let inner_content_w =
        (base_row_w + est_scroll_pad).min((max_menu_w - frame_pad * 2.0).max(120.0));
    let outer_menu_w = inner_content_w + frame_pad * 2.0;

    let mut menu_pos = compute_context_menu_pos(
        anchor_pos,
        Vec2::new(outer_menu_w, natural_h),
        viewport,
        margin_pt,
    );
    if let Some(parent_row) = parent_row_rect {
        let right_x = parent_row.right() - 2.0;
        let left_x = parent_row.left() - outer_menu_w + 2.0;
        menu_pos.x = if right_x + outer_menu_w <= viewport.right() - margin_pt {
            right_x
        } else if left_x >= viewport.left() + margin_pt {
            left_x
        } else {
            menu_pos.x
        };
    } else if let Some(tr) = options.trigger_rect {
        let min_y = viewport.top() + margin_pt;
        let max_y = (viewport.bottom() - margin_pt - 60.0).max(min_y);
        let below_y = anchor_pos.y.clamp(min_y, max_y);
        let below_avail = (viewport.bottom() - margin_pt - below_y).max(0.0);
        let above_avail = (tr.top() - margin_pt).max(0.0);
        if natural_h <= below_avail || below_avail >= above_avail {
            menu_pos.y = below_y;
        } else {
            let eff_h = natural_h.min(above_avail);
            menu_pos.y = (tr.top() - 2.0 - eff_h).max(min_y);
        }
    }
    let max_scroll_h = (viewport.bottom() - margin_pt - menu_pos.y - frame_pad * 2.0).max(48.0);
    let needs_scroll = natural_rows_h + body_pad_y > max_scroll_h;
    let scroll_right_pad = if needs_scroll {
        scroll_bar_w + 14.0
    } else {
        4.0
    };

    let frame = Frame::NONE
        .fill(pal.bg_elevated)
        .inner_margin(Margin::same(frame_pad as i8))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let mut clicked_id: Option<String> = None;
    let mut item_rects: Vec<(String, Rect)> = Vec::new();
    let mut next_sub: Option<(String, Rect, AnyMenuEntries<'a>)> = None;
    let mut hovered_other_row = false;

    let render_menu_body = |ui: &mut Ui,
                            clicked_id: &mut Option<String>,
                            item_rects: &mut Vec<(String, Rect)>,
                            next_sub: &mut Option<(String, Rect, AnyMenuEntries<'a>)>,
                            hovered_other_row: &mut bool| {
        Frame::NONE
            .inner_margin(Margin {
                left: 2,
                right: scroll_right_pad.round() as i8,
                top: 2,
                bottom: 2,
            })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let row_w = (inner_content_w - scroll_right_pad - 2.0).max(110.0);
                for entry in entries.iter() {
                    match entry {
                        AnyMenuEntry::Separator => {
                            let (sep_rect, _) =
                                ui.allocate_exact_size(Vec2::new(row_w, sep_h), Sense::hover());
                            let y = sep_rect.center().y;
                            ui.painter().line_segment(
                                [
                                    Pos2::new(sep_rect.left() + 6.0, y),
                                    Pos2::new(sep_rect.right() - 6.0, y),
                                ],
                                Stroke::new(1.0, pal.border),
                            );
                        }
                        AnyMenuEntry::Submenu {
                            id,
                            label,
                            icon,
                            enabled,
                            items,
                        } => {
                            let sense = if enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            };
                            let (row_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(row_w, row_h), sense);
                            item_rects.push((id.to_owned(), row_rect));
                            let is_open_sub = prev_sub_id == Some(id);
                            let hovered = enabled && (resp.hovered() || resp.clicked());
                            if hovered || (is_open_sub && ptr_in_prev_sub) {
                                *next_sub = Some((id.to_owned(), row_rect, items));
                            }
                            if hovered || (is_open_sub && next_sub.is_some()) {
                                ui.painter().rect_filled(
                                    row_rect,
                                    CornerRadius::same(DesignTokens::RADIUS_SM),
                                    pal.bg_hover,
                                );
                            }
                            let fg = if !enabled {
                                pal.text_muted.gamma_multiply(0.55)
                            } else if hovered || is_open_sub {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            };
                            let mut x = row_rect.left() + 8.0;
                            if let Some(ic) = icon {
                                let ic_rect = Rect::from_min_size(
                                    Pos2::new(x, row_rect.center().y - 7.0),
                                    Vec2::splat(14.0),
                                );
                                paint_icon(ui.painter(), ic_rect, ic, fg);
                            }
                            x += 20.0;
                            ui.painter().text(
                                Pos2::new(x, row_rect.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                font_id.clone(),
                                fg,
                            );
                            ui.painter().text(
                                Pos2::new(row_rect.right() - 10.0, row_rect.center().y),
                                Align2::RIGHT_CENTER,
                                "›",
                                font_id.clone(),
                                fg,
                            );
                        }
                        AnyMenuEntry::Item(it) => {
                            let sense = if it.enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            };
                            let (row_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(row_w, row_h), sense);
                            item_rects.push((it.id.to_owned(), row_rect));
                            let hovered = it.enabled && resp.hovered();
                            if resp.hovered() {
                                *hovered_other_row = true;
                            }
                            if hovered {
                                ui.painter().rect_filled(
                                    row_rect,
                                    CornerRadius::same(DesignTokens::RADIUS_SM),
                                    pal.bg_hover,
                                );
                            } else if it.active && !options.trailing_check {
                                ui.painter().rect_filled(
                                    row_rect,
                                    CornerRadius::same(DesignTokens::RADIUS_SM),
                                    pal.bg_selected,
                                );
                            }

                            let fg = if !it.enabled {
                                pal.text_muted.gamma_multiply(0.55)
                            } else if it.danger {
                                pal.danger
                            } else if hovered || (it.active && !options.trailing_check) {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            };
                            let mut x = row_rect.left() + 8.0;
                            if let Some(icon) = it.icon {
                                let ic_rect = Rect::from_min_size(
                                    Pos2::new(x, row_rect.center().y - 7.0),
                                    Vec2::splat(14.0),
                                );
                                paint_icon(ui.painter(), ic_rect, icon, fg);
                            }
                            x += 20.0;
                            ui.painter().text(
                                Pos2::new(x, row_rect.center().y),
                                Align2::LEFT_CENTER,
                                it.label,
                                font_id.clone(),
                                fg,
                            );
                            if !it.shortcut.is_empty() {
                                ui.painter().text(
                                    Pos2::new(
                                        row_rect.right() - 8.0 - check_col_w,
                                        row_rect.center().y,
                                    ),
                                    Align2::RIGHT_CENTER,
                                    it.shortcut,
                                    shortcut_font.clone(),
                                    if it.enabled {
                                        pal.text_muted
                                    } else {
                                        pal.text_muted.gamma_multiply(0.5)
                                    },
                                );
                            }
                            if options.trailing_check && it.active {
                                let chk_rect = Rect::from_center_size(
                                    Pos2::new(row_rect.right() - 14.0, row_rect.center().y),
                                    Vec2::splat(13.0),
                                );
                                paint_icon(
                                    ui.painter(),
                                    chk_rect,
                                    Icon::Check,
                                    if it.enabled {
                                        pal.text_primary
                                    } else {
                                        pal.text_muted.gamma_multiply(0.55)
                                    },
                                );
                            }
                            if it.enabled && resp.clicked() {
                                *clicked_id = Some(it.id.to_owned());
                            }
                        }
                        AnyMenuEntry::Segmented { items, selected } => {
                            let pad_x = 4.0;
                            let seg_w = (row_w - pad_x * 2.0).max(120.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(row_w, row_h + 4.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add_space(pad_x);
                                    let owned_borrowed: Vec<SegmentOption<'_>> = match items {
                                        SegmentSource::Borrowed(_) => Vec::new(),
                                        SegmentSource::Owned(slice) => slice
                                            .iter()
                                            .map(|opt| SegmentOption {
                                                id: &opt.id,
                                                label: &opt.label,
                                                icon: opt.icon,
                                                tooltip: &opt.tooltip,
                                            })
                                            .collect(),
                                    };
                                    let seg_slice: &[SegmentOption<'_>] = match items {
                                        SegmentSource::Borrowed(slice) => slice,
                                        SegmentSource::Owned(_) => &owned_borrowed,
                                    };
                                    let out = segmented_control_sized(
                                        ui, seg_slice, selected, seg_w, 24.0,
                                    );
                                    for (opt, &r) in seg_slice.iter().zip(out.item_rects.iter()) {
                                        item_rects.push((opt.id.to_owned(), r));
                                    }
                                    if let Some(c_idx) = out.clicked_index
                                        && let Some(opt) = seg_slice.get(c_idx)
                                    {
                                        *clicked_id = Some(opt.id.to_owned());
                                    }
                                },
                            );
                        }
                    }
                }
            });
    };

    let area_resp = egui::Area::new(egui::Id::unique(("photon_popup_menu", id_salt)))
        .order(Order::Tooltip)
        .fixed_pos(menu_pos)
        .constrain(false)
        .movable(false)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                if needs_scroll || base_row_w + scroll_right_pad > inner_content_w {
                    ui.style_mut().spacing.scroll = egui::style::ScrollStyle::solid();
                    ScrollArea::both()
                        .id_salt(("photon_popup_menu_scroll", id_salt))
                        .max_width(inner_content_w)
                        .max_height(max_scroll_h)
                        .min_scrolled_height(if needs_scroll { max_scroll_h } else { 0.0 })
                        .auto_shrink([!needs_scroll, !needs_scroll])
                        .show(ui, |ui| {
                            render_menu_body(
                                ui,
                                &mut clicked_id,
                                &mut item_rects,
                                &mut next_sub,
                                &mut hovered_other_row,
                            );
                        });
                } else {
                    render_menu_body(
                        ui,
                        &mut clicked_id,
                        &mut item_rects,
                        &mut next_sub,
                        &mut hovered_other_row,
                    );
                }
            });
        });

    if next_sub.is_none()
        && !hovered_other_row
        && let Some(pid) = prev_sub_id
    {
        // Keep open submenu alive while moving pointer from trigger row into submenu.
        for entry in entries.iter() {
            if let AnyMenuEntry::Submenu {
                id,
                enabled: true,
                items,
                ..
            } = entry
                && id == pid
                && let Some((_, rect)) = item_rects.iter().find(|(rid, _)| rid == id)
            {
                next_sub = Some((id.to_owned(), *rect, items));
                break;
            }
        }
    }

    (
        PopupMenuOutcome {
            clicked_id,
            item_rects,
        },
        area_resp.response.rect,
        next_sub,
    )
}

/// Specification for a top-level menu bar trigger (`File`, `Edit`, `View`, `Window`, `Help`).
#[derive(Debug, Clone, Copy)]
pub struct MenubarItemSpec<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub active: bool,
}

/// Interactive outcome returned by [`menubar_row`] including hovered trigger for desktop
/// hover-to-switch menu switching and exact item rects for anchoring [`popup_menu`].
#[derive(Debug, Clone, Default)]
pub struct MenubarOutcome {
    pub clicked_index: Option<usize>,
    pub hovered_index: Option<usize>,
    pub item_rects: Vec<Rect>,
}

/// Shared horizontal desktop menu bar (`File  Edit  View  Window  Help`) styled cleanly with
/// [`PaletteTokens`] and supporting click + hover-to-switch when any menu is already open.
pub fn menubar_row(ui: &mut Ui, items: &[MenubarItemSpec<'_>]) -> MenubarOutcome {
    let pal = active_palette(ui.ctx());
    let mut out = MenubarOutcome {
        item_rects: Vec::with_capacity(items.len()),
        ..Default::default()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (idx, item) in items.iter().enumerate() {
            let galley = ui.painter().layout_no_wrap(
                item.label.to_owned(),
                FontId::proportional(DesignTokens::TEXT_CONTROL),
                pal.text_primary,
            );
            let w = (galley.size().x + 16.0).max(32.0);
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
            out.item_rects.push(rect);
            if ui.is_rect_visible(rect) {
                let hovered = resp.hovered();
                if item.active {
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(DesignTokens::RADIUS_SM),
                        pal.bg_selected,
                    );
                } else if hovered {
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(DesignTokens::RADIUS_SM),
                        pal.bg_hover,
                    );
                }
                let fg = if item.active {
                    pal.accent
                } else {
                    pal.text_primary
                };
                ui.painter().galley(
                    Pos2::new(
                        rect.center().x - galley.size().x * 0.5,
                        rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    fg,
                );
            }
            if resp.clicked() {
                out.clicked_index = Some(idx);
            } else if resp.hovered() {
                out.hovered_index = Some(idx);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::install_builtin_noto;

    #[test]
    fn clamp_dialog_rect_keeps_the_frame_inside_a_shrinking_viewport() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        // A dialog that was laid out for a larger window must shrink and stay inside the margins.
        let huge = Rect::from_min_size(Pos2::new(-40.0, -60.0), Vec2::new(900.0, 700.0));
        let clamped = clamp_dialog_rect(huge, viewport, 8.0);
        assert_eq!(clamped.min, Pos2::new(8.0, 8.0));
        assert_eq!(clamped.size(), Vec2::new(384.0, 284.0));
        assert!(viewport.shrink(8.0).contains_rect(clamped));

        // A dialog that is already fine is returned untouched.
        let fine = Rect::from_min_size(Pos2::new(50.0, 40.0), Vec2::new(200.0, 150.0));
        assert_eq!(clamp_dialog_rect(fine, viewport, 8.0), fine);

        // Degenerate viewports must not produce negative sizes or NaN.
        let tiny = Rect::from_min_size(Pos2::ZERO, Vec2::new(10.0, 8.0));
        let clamped = clamp_dialog_rect(fine, tiny, 8.0);
        assert!(clamped.width() > 0.0 && clamped.height() > 0.0);
        assert!(clamped.width() <= 10.0 && clamped.height() <= 8.0);

        // Bottom-right overflow is pulled back inside, not just shrunk in place.
        let shifted = Rect::from_min_size(Pos2::new(390.0, 290.0), Vec2::new(120.0, 90.0));
        let clamped = clamp_dialog_rect(shifted, viewport, 8.0);
        assert!(viewport.shrink(8.0).contains_rect(clamped));
    }

    #[test]
    fn custom_modal_and_popover_render_cleanly_without_window() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open_modal = true;
        let mut open_pop = true;
        let mut open_settings = true;
        let mut tab = 0usize;

        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = confirm_dialog(
                ui.ctx(),
                "Confirm Action",
                "Apply settings changes?",
                "Apply",
                "Cancel",
                &mut open_modal,
            );
            let _ = popover_window(ui.ctx(), "Quick Tool", 240.0, &mut open_pop, |ui| {
                ui.label("Inside popover");
            });
            let _ = settings_dialog(
                ui.ctx(),
                "Settings",
                420.0,
                &[("appearance", "Appearance"), ("window", "Window")],
                &mut tab,
                &mut open_settings,
                &DialogFooterSpec::restore_ok_cancel_apply(true),
                |ui, active| {
                    ui.label(format!("Tab {active}"));
                },
            );
        });
        out.textures_delta.clear();
        assert!(open_modal);
        assert!(open_pop);
        assert!(open_settings);
    }

    #[test]
    fn context_menu_pos_flips_cleanly_at_right_and_bottom_edges_and_renders_scrollable() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 220.0));
        let menu_sz = Vec2::new(220.0, 260.0);
        // Right-bottom corner click flips leftward and stays clamped inside [top+6 .. bottom-6]
        let pos = compute_context_menu_pos(Pos2::new(790.0, 210.0), menu_sz, viewport, 6.0);
        assert!(pos.x + menu_sz.x <= viewport.right() - 6.0 + 0.1);
        assert!(pos.x >= 6.0);
        assert!(pos.y >= 6.0);

        // Smoke-render scrolled popup menu with 8 items + separators inside a short viewport
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let entries = vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "open",
                label: "Open...",
                shortcut: "Ctrl+O",
                icon: Some(Icon::ImageFile),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "trash",
                label: "Move to Trash",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: true,
                danger: false,
                active: false,
            }),
        ];
        let raw = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = popup_menu(
                ui.ctx(),
                "ctx-test",
                Pos2::new(790.0, 210.0),
                &entries,
                &mut open,
            );
        });
        out.textures_delta.clear();
        assert!(open);
    }

    #[test]
    fn popup_menu_toggle_trigger_and_stay_open_trailing_check_behavior() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let trigger_rect = Rect::from_min_size(Pos2::new(750.0, 8.0), Vec2::new(28.0, 28.0));
        let mut open = false;
        let mut panel_a = false;
        let mut settings_opened = false;
        let step = |events: Vec<egui::Event>,
                    open: &mut bool,
                    panel_a: &mut bool,
                    settings_opened: &mut bool|
         -> (Rect, Rect) {
            let mut deferred_toggle = false;
            let mut t_rect = Rect::NOTHING;
            let mut c_rect = Rect::NOTHING;
            let raw = egui::RawInput {
                screen_rect: Some(viewport),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let btn = ui.allocate_rect(trigger_rect, Sense::click());
                if btn.clicked() {
                    deferred_toggle = true;
                }
                if *open {
                    let entries = [
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "ws-panel",
                            label: "Inspector",
                            shortcut: "I",
                            icon: Some(Icon::Info),
                            enabled: true,
                            danger: false,
                            active: *panel_a,
                        }),
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "ws-settings",
                            label: "Settings...",
                            shortcut: "",
                            icon: Some(Icon::Settings),
                            enabled: true,
                            danger: false,
                            active: false,
                        }),
                    ];
                    let res = popup_menu_with_options(
                        ui.ctx(),
                        "ws-test",
                        Pos2::new(750.0, 40.0),
                        &entries,
                        open,
                        PopupMenuOptions {
                            trigger_rect: Some(trigger_rect),
                            trailing_check: true,
                            stay_open_ids: &["ws-panel"],
                        },
                    );
                    for (id, r) in &res.item_rects {
                        if id == "ws-panel" {
                            t_rect = *r;
                        } else if id == "ws-settings" {
                            c_rect = *r;
                        }
                    }
                    if let Some(cid) = res.clicked_id {
                        if cid == "ws-panel" {
                            *panel_a = !*panel_a;
                        } else if cid == "ws-settings" {
                            *settings_opened = true;
                        }
                    }
                }
            });
            out.textures_delta.clear();
            if deferred_toggle {
                *open = !*open;
            }
            (t_rect, c_rect)
        };

        // Warm up 1 frame so trigger widget exists in egui's hit-test pass
        step(vec![], &mut open, &mut panel_a, &mut settings_opened);

        // 1st click on trigger opens menu
        let trig_c = trigger_rect.center();
        step(
            vec![
                egui::Event::PointerMoved(trig_c),
                egui::Event::PointerButton {
                    pos: trig_c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        step(
            vec![egui::Event::PointerButton {
                pos: trig_c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        assert!(open, "first click on toggle trigger must open menu");
        // Settle two frames so Area finishes its sizing pass and widgets are interactable
        let _ = step(vec![], &mut open, &mut panel_a, &mut settings_opened);
        let (toggle_rect, _) = step(vec![], &mut open, &mut panel_a, &mut settings_opened);

        // Clicking toggle item ("ws-panel") turns it ON and keeps popover OPEN
        let p_c = toggle_rect.center();
        step(
            vec![
                egui::Event::PointerMoved(p_c),
                egui::Event::PointerButton {
                    pos: p_c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        step(
            vec![egui::Event::PointerButton {
                pos: p_c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        assert!(panel_a, "toggle item should switch active=true");
        assert!(
            open,
            "toggle item inside stay_open_ids must keep popover open"
        );

        // 2nd click on trigger closes menu cleanly (even with deferred intent!)
        step(
            vec![
                egui::Event::PointerMoved(trig_c),
                egui::Event::PointerButton {
                    pos: trig_c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        step(
            vec![egui::Event::PointerButton {
                pos: trig_c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        assert!(!open, "second click on toggle trigger must close menu");

        // Re-open, then click non-toggle command item -> opens Settings & closes popover
        open = true;
        let _ = step(vec![], &mut open, &mut panel_a, &mut settings_opened);
        let (_, cmd_rect) = step(vec![], &mut open, &mut panel_a, &mut settings_opened);
        let c_c = cmd_rect.center();
        step(
            vec![
                egui::Event::PointerMoved(c_c),
                egui::Event::PointerButton {
                    pos: c_c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        step(
            vec![egui::Event::PointerButton {
                pos: c_c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut open,
            &mut panel_a,
            &mut settings_opened,
        );
        assert!(settings_opened);
        assert!(!open, "non-toggle command item must close popover");
    }

    #[test]
    fn dialog_tab_transition_anchors_top_on_shrink_and_center_on_grow() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        let prev = Rect::from_min_size(Pos2::new(300.0, 200.0), Vec2::new(400.0, 320.0));
        // prev center x = 500, center y = 360, top = 200

        // 1. Shorter & narrower tab -> top stays pinned (y == 200), width centered around x = 500
        let shrunk = compute_dialog_transition_rect(prev, Vec2::new(300.0, 200.0), viewport, 8.0);
        assert!((shrunk.top() - 200.0).abs() < 0.01);
        assert!((shrunk.center().x - 500.0).abs() < 0.01);
        assert!((shrunk.width() - 300.0).abs() < 0.01);
        assert!((shrunk.height() - 200.0).abs() < 0.01);

        // 2. Taller & wider tab -> expands BOTH vertically & horizontally around center (500, 360)
        let grown = compute_dialog_transition_rect(prev, Vec2::new(500.0, 440.0), viewport, 8.0);
        assert!((grown.center().x - 500.0).abs() < 0.01);
        assert!((grown.center().y - 360.0).abs() < 0.01);
        assert!(grown.top() < prev.top());
        assert!(grown.bottom() > prev.bottom());
    }

    #[test]
    fn settings_dialog_auto_fits_and_centers_over_multi_frame_run() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 700.0));
        let mut open = true;
        let mut tab = 0usize;
        let mut last_rect = Rect::NOTHING;

        for _ in 0..5 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    settings_dialog(
                        ui.ctx(),
                        "SettingsCenterTest",
                        460.0,
                        &[("a", "Tab A"), ("b", "Tab B")],
                        &mut tab,
                        &mut open,
                        &DialogFooterSpec::restore_ok_cancel_apply(true),
                        |ui, _| {
                            ui.set_min_size(Vec2::new(300.0, 200.0));
                        },
                    );
                },
            );
            out.textures_delta.clear();
            let win_id = Id::unique(("photon_custom_modal_win", "SettingsCenterTest"));
            let state_id = win_id.with("photon_managed_dialog_state");
            last_rect = ctx
                .data(|d| d.get_temp::<DialogLayoutState>(state_id))
                .and_then(|s| s.prev_rect)
                .unwrap_or(Rect::NOTHING);
        }
        assert!(
            (last_rect.center().x - vp.center().x).abs() <= 16.0,
            "expected centered x near {}, got rect={last_rect:?}",
            vp.center().x
        );
        assert!(
            (last_rect.center().y - vp.center().y).abs() <= 16.0,
            "expected centered y near {}, got rect={last_rect:?}",
            vp.center().y
        );
        assert!(
            (last_rect.width() - 460.0).abs() <= 4.0,
            "expected stable fixed default_width (~460), got {}",
            last_rect.width()
        );
    }

    #[test]
    fn settings_dialog_tab_switch_preserves_stable_frame_without_animation() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let mut open = true;
        let mut tab = 0usize;
        let raw = egui::RawInput {
            screen_rect: Some(vp),
            ..Default::default()
        };
        let win_id = Id::unique(("photon_custom_modal_win", "TabStableSettings"));
        let state_id = win_id.with("photon_managed_dialog_state");

        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                settings_dialog(
                    ui.ctx(),
                    "TabStableSettings",
                    440.0,
                    &[("a", "Short"), ("b", "Longer Content")],
                    &mut tab,
                    &mut open,
                    &DialogFooterSpec::restore_ok_cancel_apply(true),
                    |ui, t| {
                        ui.set_min_size(Vec2::new(300.0, if t == 0 { 120.0 } else { 420.0 }));
                    },
                );
            });
            out.textures_delta.clear();
        }
        let rect_tab0 = ctx
            .data(|d| d.get_temp::<DialogLayoutState>(state_id))
            .and_then(|s| s.prev_rect)
            .unwrap();

        tab = 1;
        let mut out = ctx.run_ui(raw, |ui| {
            settings_dialog(
                ui.ctx(),
                "TabStableSettings",
                440.0,
                &[("a", "Short"), ("b", "Longer Content")],
                &mut tab,
                &mut open,
                &DialogFooterSpec::restore_ok_cancel_apply(true),
                |ui, t| {
                    ui.set_min_size(Vec2::new(300.0, if t == 0 { 120.0 } else { 420.0 }));
                },
            );
        });
        out.textures_delta.clear();
        let rect_tab1 = ctx
            .data(|d| d.get_temp::<DialogLayoutState>(state_id))
            .and_then(|s| s.prev_rect)
            .unwrap();
        assert_eq!(rect_tab0.size(), rect_tab1.size());
        assert_eq!(rect_tab0.min, rect_tab1.min);
    }

    #[test]
    fn settings_dialog_shrinks_inner_scroll_keeps_footer_visible_on_tiny_viewport() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut open = true;
        let mut tab = 0usize;
        let tiny_vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(440.0, 260.0));
        let mut last_rect = Rect::NOTHING;
        for _ in 0..5 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(tiny_vp),
                    ..Default::default()
                },
                |ui| {
                    settings_dialog(
                        ui.ctx(),
                        "TinyViewportSettings",
                        410.0,
                        &[("a", "General"), ("b", "Cache")],
                        &mut tab,
                        &mut open,
                        &DialogFooterSpec::restore_ok_cancel_apply(true),
                        |ui, _| {
                            ui.set_min_size(Vec2::new(340.0, 500.0));
                        },
                    );
                },
            );
            out.textures_delta.clear();
            let win_id = Id::unique(("photon_custom_modal_win", "TinyViewportSettings"));
            let state_id = win_id.with("photon_managed_dialog_state");
            last_rect = ctx
                .data(|d| d.get_temp::<DialogLayoutState>(state_id))
                .and_then(|s| s.prev_rect)
                .unwrap_or(Rect::NOTHING);
        }
        assert!(
            last_rect.top() >= 4.0 && last_rect.bottom() <= tiny_vp.height() - 4.0,
            "tiny viewport must keep titlebar & footer inside viewport bounds, got {last_rect:?}"
        );
    }

    #[test]
    fn settings_dialog_footer_order_and_apply_ok_cancel_semantics() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 540.0));
        let mut open = true;
        let mut tab = 0usize;
        let footer = DialogFooterSpec::restore_ok_cancel_apply(true);
        let mut resp = SettingsDialogResponse::default();
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    resp = settings_dialog(
                        ui.ctx(),
                        "FooterOrderSettings",
                        500.0,
                        &[("a", "General")],
                        &mut tab,
                        &mut open,
                        &footer,
                        |ui, _| {
                            ui.label("Option");
                        },
                    );
                },
            );
            out.textures_delta.clear();
        }
        let find_rect = |act: DialogAction| {
            resp.footer_button_rects
                .iter()
                .find(|(a, _)| *a == act)
                .map(|(_, r)| *r)
                .expect("footer button rect missing")
        };
        let r_restore = find_rect(DialogAction::RestoreDefault);
        let r_ok = find_rect(DialogAction::Ok);
        let r_cancel = find_rect(DialogAction::Cancel);
        let r_apply = find_rect(DialogAction::Apply);
        assert!(r_restore.right() < r_ok.left());
        assert!(r_ok.right() < r_cancel.left());
        assert!(r_cancel.right() < r_apply.left());

        let click_at =
            |pos: Pos2, tab_idx: &mut usize, open_flag: &mut bool| -> SettingsDialogResponse {
                let mut out_resp = SettingsDialogResponse::default();
                let mut out1 = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(vp),
                        events: vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: true,
                                modifiers: egui::Modifiers::NONE,
                            },
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: false,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        ..Default::default()
                    },
                    |ui| {
                        out_resp = settings_dialog(
                            ui.ctx(),
                            "FooterOrderSettings",
                            500.0,
                            &[("a", "General")],
                            tab_idx,
                            open_flag,
                            &footer,
                            |ui, _| {
                                ui.label("Option");
                            },
                        );
                    },
                );
                out1.textures_delta.clear();
                out_resp
            };

        let restore_click = click_at(r_restore.center(), &mut tab, &mut open);
        assert!(restore_click.restore_default_clicked);
        assert!(open);

        let apply_click = click_at(r_apply.center(), &mut tab, &mut open);
        assert!(apply_click.apply_clicked);
        assert!(open, "Apply must keep Settings dialog open");

        let ok_click = click_at(r_ok.center(), &mut tab, &mut open);
        assert!(ok_click.ok_clicked);
        assert!(!open, "OK must close Settings dialog");

        open = true;
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    resp = settings_dialog(
                        ui.ctx(),
                        "FooterOrderSettings",
                        500.0,
                        &[("a", "General")],
                        &mut tab,
                        &mut open,
                        &footer,
                        |ui, _| {
                            ui.label("Option");
                        },
                    );
                },
            );
            out.textures_delta.clear();
        }
        let r_cancel2 = resp
            .footer_button_rects
            .iter()
            .find(|(a, _)| *a == DialogAction::Cancel)
            .map(|(_, r)| *r)
            .unwrap();
        let cancel_click = click_at(r_cancel2.center(), &mut tab, &mut open);
        assert!(cancel_click.cancel_clicked);
        assert!(!open, "Cancel must close Settings dialog");
    }

    /// Regression: when the viewport is too small to honour `default_width`, the content width must
    /// clamp to the window's live available width. Otherwise the body (and the frame painted around
    /// it) keeps its pinned width while the egui title bar shrinks with the window, so the title band
    /// and the dialog border no longer line up.
    #[test]
    fn modal_body_width_never_exceeds_clamped_window_width() {
        for (vw, vh) in [(460.0f32, 360.0f32), (520.0, 400.0), (600.0, 500.0)] {
            let ctx = Context::default();
            install_builtin_noto(&ctx);
            let mut open = true;
            let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(vw, vh));
            let mut last_avail = Vec2::ZERO;
            for _ in 0..3 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(vp),
                        ..Default::default()
                    },
                    |ui| {
                        let res = modal_dialog_with_footer(
                            ui.ctx(),
                            "WidthClampModal",
                            520.0,
                            &mut open,
                            &DialogFooterSpec::ok_cancel("OK", "Cancel"),
                            |ui| {
                                let avail = ui.available_size();
                                ui.label("body");
                                avail
                            },
                        );
                        if let Some(r) = res {
                            last_avail = r.body;
                        }
                    },
                );
                out.textures_delta.clear();
            }
            let max_body_w = (520.0_f32 - 32.0).max(200.0);
            assert!(
                last_avail.x <= max_body_w + 0.5,
                "viewport {vw}x{vh}: body width {} exceeded requested {max_body_w}",
                last_avail.x
            );
            assert!(
                last_avail.x > 0.0,
                "viewport {vw}x{vh}: body collapsed to zero width"
            );
        }
    }

    #[test]
    fn settings_dialog_clamps_width_to_tiny_viewport_without_border_mismatch() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let mut tab = 0usize;
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(220.0, 260.0));
        let mut body_w = 0.0_f32;
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    settings_dialog(
                        ui.ctx(),
                        "Settings",
                        580.0,
                        &[("general", "General"), ("toolbar", "Toolbar")],
                        &mut tab,
                        &mut open,
                        &DialogFooterSpec::ok_cancel("OK", "Cancel"),
                        |ui, _| {
                            body_w = ui.available_width();
                            ui.label("content");
                        },
                    );
                },
            );
            out.textures_delta.clear();
        }
        assert!(
            body_w <= vp.width() - 16.0,
            "settings body width {body_w} exceeded tiny viewport {}",
            vp.width()
        );
        assert!(body_w >= 100.0, "settings body collapsed: {body_w}");
    }

    #[test]
    fn settings_dialog_title_bar_matches_outer_frame_width_at_460x360() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let mut tab = 0usize;
        let theme_idx = 0usize;
        let vp_large = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let vp_small = Rect::from_min_size(Pos2::ZERO, Vec2::new(460.0, 360.0));
        let tabs = [
            ("appearance", "Appearance"),
            ("window", "Window & Startup"),
            ("quick", "Quick Actions"),
            ("io", "I/O & Cache"),
        ];
        let footer = DialogFooterSpec::custom(
            vec![DialogFooterButton::new(
                DialogAction::RestoreDefault,
                "Restore Default",
                ButtonVariant::Secondary,
            )],
            vec![
                DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary),
                DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary),
                DialogFooterButton::new(DialogAction::Apply, "Apply", ButtonVariant::Secondary),
            ],
        );

        let mut render_at = |vp: Rect| -> egui::FullOutput {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    settings_dialog(
                        ui.ctx(),
                        "Settings",
                        560.0,
                        &tabs,
                        &mut tab,
                        &mut open,
                        &footer,
                        |ui, _| {
                            crate::setting_row(ui, "Theme", |ui, _| {
                                crate::segmented_control(
                                    ui,
                                    &[
                                        crate::SegmentOption {
                                            id: "dark",
                                            label: "Dark",
                                            icon: None,
                                            tooltip: "",
                                        },
                                        crate::SegmentOption {
                                            id: "light",
                                            label: "Light",
                                            icon: None,
                                            tooltip: "",
                                        },
                                        crate::SegmentOption {
                                            id: "system",
                                            label: "System",
                                            icon: None,
                                            tooltip: "",
                                        },
                                    ],
                                    theme_idx,
                                    DesignTokens::CONTROL_HEIGHT,
                                );
                            });
                        },
                    );
                },
            )
        };

        // Open on a large viewport, then shrink viewport to 460x360 (matching 529x414 @ 1.15x).
        for _ in 0..3 {
            let mut o = render_at(vp_large);
            o.textures_delta.clear();
        }
        let mut last_out = render_at(vp_small);
        for _ in 0..3 {
            last_out.textures_delta.clear();
            last_out = render_at(vp_small);
        }

        // Inspect painted window frame rect(s) and horizontal separator segments.
        let win_rects: Vec<Rect> = last_out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r)
                    if r.stroke.width > 0.5
                        && r.rect.width() > 200.0
                        && r.rect.height() > 150.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        assert!(!win_rects.is_empty(), "expected window frame rect");
        let max_w = win_rects.iter().map(|r| r.width()).fold(0.0_f32, f32::max);
        let min_w = win_rects
            .iter()
            .map(|r| r.width())
            .fold(f32::INFINITY, f32::min);
        assert!(
            (max_w - min_w).abs() <= 1.0,
            "window frame rects diverged: {win_rects:?}"
        );
        assert!(
            max_w <= vp_small.width(),
            "window frame width {max_w} exceeded viewport {}",
            vp_small.width()
        );
    }

    #[test]
    fn dropdown_popup_menu_stays_below_top_bar_and_scrolls_inside_short_viewport() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(460.0, 260.0));
        let trigger = Rect::from_min_size(Pos2::new(420.0, 6.0), Vec2::new(28.0, 28.0));
        let anchor = Pos2::new(trigger.left(), trigger.bottom() + 4.0);
        let items: Vec<PopupMenuEntry<'_>> = (0..12)
            .map(|i| {
                let label = Box::leak(format!("Item {i}").into_boxed_str());
                let id = Box::leak(format!("item-{i}").into_boxed_str());
                PopupMenuEntry::Item(PopupMenuItem {
                    id,
                    label,
                    shortcut: "",
                    icon: None,
                    enabled: true,
                    danger: false,
                    active: false,
                })
            })
            .collect();
        let mut open = true;
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out.textures_delta.clear();
            out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    popup_menu_with_options(
                        ui.ctx(),
                        "test_short_dropdown",
                        anchor,
                        &items,
                        &mut open,
                        PopupMenuOptions {
                            trigger_rect: Some(trigger),
                            trailing_check: false,
                            stay_open_ids: &[],
                        },
                    );
                },
            );
        }
        out.textures_delta.clear();
        let menu_rect = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r)
                    if r.stroke.width > 0.5 && r.rect.width() > 120.0 && r.rect.height() > 80.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .next()
            .expect("expected popup menu frame rect");
        assert!(
            menu_rect.top() >= anchor.y - 1.0,
            "dropdown should open below top bar trigger: menu={menu_rect:?}, anchor={anchor:?}"
        );
        assert!(
            menu_rect.bottom() <= vp.bottom() - 4.0,
            "dropdown overflowed bottom of short viewport: menu={menu_rect:?}, vp={vp:?}"
        );
    }

    #[test]
    fn settings_dialog_recenters_and_restores_size_when_viewport_maximizes() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let mut tab = 0usize;
        let vp_small = Rect::from_min_size(Pos2::ZERO, Vec2::new(460.0, 360.0));
        let vp_max = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 960.0));
        let tabs = [("general", "General"), ("toolbar", "Toolbar")];
        let footer = DialogFooterSpec::ok_cancel("OK", "Cancel");

        let mut render = |vp: Rect| -> egui::FullOutput {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    ..Default::default()
                },
                |ui| {
                    settings_dialog(
                        ui.ctx(),
                        "Settings",
                        560.0,
                        &tabs,
                        &mut tab,
                        &mut open,
                        &footer,
                        |ui, _| {
                            ui.label("body");
                        },
                    );
                },
            )
        };

        for _ in 0..3 {
            let mut o = render(vp_small);
            o.textures_delta.clear();
        }
        // After maximizing, the dialog must re-center and restore full size immediately.
        let mut max_out = render(vp_max);
        max_out.textures_delta.clear();
        max_out = render(vp_max);
        max_out.textures_delta.clear();
        let frame_rect = max_out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r)
                    if r.stroke.width > 0.5
                        && r.rect.width() > 300.0
                        && r.rect.height() > 200.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .next()
            .expect("expected settings dialog frame rect");
        assert!(
            (frame_rect.center().x - vp_max.center().x).abs() < 40.0,
            "expected dialog centered horizontally after maximize, got {frame_rect:?}"
        );
        assert!(
            (frame_rect.center().y - vp_max.center().y).abs() < 40.0,
            "expected dialog centered vertically after maximize, got {frame_rect:?}"
        );
        assert!(
            frame_rect.height() >= 500.0,
            "expected dialog height restored immediately after maximize, got {frame_rect:?}"
        );
    }

    #[test]
    fn modal_dialog_with_footer_opts_keeps_stable_rect_across_title_change_and_closes_on_escape() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0));
        let footer = DialogFooterSpec::ok_cancel("Export", "Cancel");

        let mut render = |title: &str, escape: bool| -> Option<ModalFooterOutcome<()>> {
            let mut events = Vec::new();
            if escape {
                events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut outcome = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    events,
                    ..Default::default()
                },
                |ui| {
                    outcome = modal_dialog_with_footer_opts(
                        ui.ctx(),
                        title,
                        480.0,
                        &mut open,
                        &footer,
                        ModalDialogOptions {
                            id_salt: Some("export_print_modal"),
                            fixed_height: Some(460.0),
                            ..Default::default()
                        },
                        |ui| {
                            ui.label("body");
                        },
                    );
                },
            );
            out.textures_delta.clear();
            outcome
        };

        let r1 = render("Export Image", false).expect("open");
        let r2 = render("Print Image", false).expect("open after title switch");
        assert!(r1.dialog_rect.is_some());
        assert_eq!(r1.dialog_rect, r2.dialog_rect);
        assert!(r2.dialog_rect.unwrap().height() >= 440.0);

        let r3 = render("Print Image", true);
        assert!(r3.is_none());
        assert!(!open);
    }

    #[test]
    fn modal_dialog_with_footer_opts_transparent_backdrop_blocks_bg_and_supports_selected_button() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let preview_btn =
            DialogFooterButton::new(DialogAction::Extra(0), "Preview", ButtonVariant::Secondary)
                .with_icon(Some(Icon::Eye))
                .with_selected(true);
        let cancel_btn =
            DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary);
        assert!(preview_btn.selected);
        assert!(!cancel_btn.selected);

        let footer = DialogFooterSpec::custom(
            vec![preview_btn],
            vec![
                DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary),
                cancel_btn,
            ],
        );

        let mut render = |events: Vec<egui::Event>| -> (
            Option<ModalFooterOutcome<()>>,
            egui::FullOutput,
            bool,
            Rect,
        ) {
            let mut outcome = None;
            let mut bg_clicked = false;
            let mut bg_btn_rect = Rect::NOTHING;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let resp = ui.button("Background Action");
                        bg_btn_rect = resp.rect;
                        if resp.clicked() {
                            bg_clicked = true;
                        }
                    });
                    outcome = modal_dialog_with_footer_opts(
                        ui.ctx(),
                        "Adjustments",
                        420.0,
                        &mut open,
                        &footer,
                        ModalDialogOptions {
                            id_salt: Some("live_preview_modal"),
                            fixed_height: None,
                            transparent_backdrop: true,
                            ..Default::default()
                        },
                        |ui| {
                            ui.label("Live preview body");
                        },
                    );
                },
            );
            out.textures_delta.clear();
            (outcome, out, bg_clicked, bg_btn_rect)
        };

        // Warm up two frames so egui registers the backdrop Area and dialog Window in hit-testing.
        let _ = render(Vec::new());
        let (r1, out1, _, bg_btn_rect) = render(Vec::new());
        let outcome = r1.expect("modal should be open");
        assert!(outcome.dialog_rect.is_some());
        assert_eq!(outcome.button_rects.len(), 3);
        let has_dimmed_backdrop = out1.shapes.iter().any(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => {
                r.rect == vp && r.fill == Color32::from_rgba_unmultiplied(0, 0, 0, 128)
            }
            _ => false,
        });
        assert!(
            !has_dimmed_backdrop,
            "transparent_backdrop must not paint a dimmed scrim"
        );

        // Clicking outside the dialog (on the background button) must be blocked by the backdrop.
        let click_pos = bg_btn_rect.center();
        let (_, _, bg_pressed, _) = render(vec![
            egui::Event::PointerMoved(click_pos),
            egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (_, _, bg_released, _) = render(vec![egui::Event::PointerButton {
            pos: click_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            !bg_pressed && !bg_released,
            "transparent backdrop must block background clicks"
        );

        // Pressing Escape closes the modal.
        let (r_esc, _, _, _) = render(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(r_esc.is_none());
        assert!(!open);
    }

    #[test]
    fn modal_dialog_with_footer_opts_auto_fits_tall_body_without_scrollbar_on_open() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));
        let footer = DialogFooterSpec::ok_cancel("Apply", "Cancel");

        for (salt, fixed_height, auto_fit_height) in [
            ("auto_fit_none", None, false),
            ("auto_fit_floor", Some(260.0), true),
        ] {
            let mut open = true;
            let mut last_row_rect = Rect::NOTHING;
            let mut body_clip_rect = Rect::NOTHING;
            let mut last_dlg_rect = Rect::NOTHING;
            for _ in 0..4 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(vp),
                        ..Default::default()
                    },
                    |ui| {
                        if let Some(res) = modal_dialog_with_footer_opts(
                            ui.ctx(),
                            "Tall Dialog",
                            420.0,
                            &mut open,
                            &footer,
                            ModalDialogOptions {
                                id_salt: Some(salt),
                                fixed_height,
                                auto_fit_height,
                                transparent_backdrop: true,
                            },
                            |ui| {
                                body_clip_rect = ui.clip_rect();
                                for i in 0..10 {
                                    crate::setting_row(ui, &format!("Row {i}"), |ui, w| {
                                        let r = ui.allocate_exact_size(
                                            Vec2::new(w, DesignTokens::CONTROL_HEIGHT),
                                            Sense::hover(),
                                        );
                                        last_row_rect = r.0;
                                    });
                                }
                            },
                        ) {
                            last_dlg_rect = res.dialog_rect.unwrap_or(Rect::NOTHING);
                        }
                    },
                );
                out.textures_delta.clear();
            }
            assert!(
                last_dlg_rect.is_positive(),
                "{salt}: expected valid dialog rect"
            );
            assert!(
                last_dlg_rect.height() >= 380.0,
                "{salt}: expected auto-expanded dialog height >= 380, got {}",
                last_dlg_rect.height()
            );
            assert!(
                last_row_rect.bottom() <= body_clip_rect.bottom() + 0.5,
                "{salt}: expected final row ({last_row_rect:?}) not clipped by ScrollArea ({body_clip_rect:?})"
            );
            assert!(
                last_row_rect.bottom() <= last_dlg_rect.bottom() - 40.0,
                "{salt}: expected final row ({last_row_rect:?}) visible above footer in {last_dlg_rect:?}"
            );
        }
    }

    #[test]
    fn owned_popup_menu_merges_builtin_and_plugin_items_with_rects() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let trigger_rect = Rect::from_min_size(Pos2::new(740.0, 8.0), Vec2::new(28.0, 28.0));
        let mut open = true;
        let plugin_id = "org.photon.ocr".to_owned();
        let mut entries = vec![
            OwnedPopupMenuEntry::from(&PopupMenuEntry::Item(PopupMenuItem {
                id: "builtin-toggle",
                label: "Built-in Option",
                shortcut: "O",
                icon: Some(Icon::Sliders),
                enabled: true,
                danger: false,
                active: true,
            })),
            OwnedPopupMenuEntry::separator(),
            OwnedPopupMenuEntry::submenu(
                format!("plugin:{plugin_id}:sub"),
                "Plugin Actions",
                Some(Icon::ColorTune),
                true,
                vec![OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new(format!("plugin:{plugin_id}:run"), "Run Plugin")
                        .with_icon(Some(Icon::Edit)),
                )],
            ),
        ];
        entries.push(OwnedPopupMenuEntry::item(
            OwnedPopupMenuItem::new(format!("plugin:{plugin_id}:opt"), "Dynamic Toggle")
                .with_active(true),
        ));

        let mut outcome = PopupMenuOutcome::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ui| {
                outcome = owned_popup_menu_with_options(
                    ui.ctx(),
                    "owned-popup-test",
                    Pos2::new(740.0, 40.0),
                    &entries,
                    &mut open,
                    PopupMenuOptions {
                        trigger_rect: Some(trigger_rect),
                        trailing_check: true,
                        stay_open_ids: &[],
                    },
                );
            },
        );
        out.textures_delta.clear();
        assert!(open);
        assert!(
            outcome
                .item_rects
                .iter()
                .any(|(id, r)| id == "builtin-toggle" && r.width() > 40.0)
        );
        assert!(
            outcome
                .item_rects
                .iter()
                .any(|(id, r)| id == "plugin:org.photon.ocr:opt" && r.width() > 40.0)
        );
    }
}
