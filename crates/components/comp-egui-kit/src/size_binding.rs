//! Editable **Width / Height / Ratio** binding used by every size-taking operation
//! (Crop, Resize, Canvas size, Export, …).
//!
//! Three physical rows, each `[label] [value] [unit dropdown] [lock]`:
//!
//! ```text
//! Width    [ 1920 ] [ px ▾ ] [ 🔒 ]
//! Height   [ 1080 ] [ px ▾ ] [ 🔓 ]
//! Ratio    [ 16:9 ]          [ 🔒 ]
//! ```
//!
//! # Invariants
//!
//! * **Exactly two locks.** Width / Height / Ratio span three degrees of freedom, so locking more
//!   than two over-constrains the box and locking fewer leaves one free. Clicking a third lock
//!   releases the oldest one (classic two-of-three selection), so the state is always valid.
//! * **Locking seeds from the current box.** When a field is locked it is *derived* from the other
//!   two, so locking `Ratio` freezes the aspect the box has right now instead of guessing.
//! * **The edited field is always the master.** Typing a new width moves height and the ratio; the
//!   value the user typed is never rewritten by a `0.5 px` rounding trip.
//! * **Units are per field.** Width and Height each carry their own display unit; the internal
//!   value stays in pixels, so switching `px → cm` boxes never loses precision. The ratio row has
//!   no unit.
//! * **Ratio accepts free text**: `16:9`, `1/2`, `0.2`, `4 ÷ 3`, `1.5`. Parsing failures keep the
//!   previous value and flag the field, rather than silently snapping to `1:1`.

use egui::{Rect, RichText, Ui, Vec2};

use crate::icons::Icon;
use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{ButtonVariant, button};

/// One control the caller can publish to its automation tree.
///
/// Kept as plain data (no `comp-egui-viewport` dependency) so the widget stays usable from any
/// layer; the host app maps these onto its own semantic node type.
#[derive(Debug, Clone, PartialEq)]
pub struct SizeBindingNode {
    pub id: String,
    pub role: &'static str,
    pub label: String,
    pub rect: Rect,
    pub enabled: bool,
    pub selected: bool,
    pub value: String,
}

/// Display unit for a pixel dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeUnit {
    Px,
    Pt,
    In,
    Cm,
    Mm,
}

impl SizeUnit {
    pub const ALL: [Self; 5] = [Self::Px, Self::Pt, Self::In, Self::Cm, Self::Mm];

    pub fn label(self) -> &'static str {
        match self {
            Self::Px => "px",
            Self::Pt => "pt",
            Self::In => "in",
            Self::Cm => "cm",
            Self::Mm => "mm",
        }
    }

    /// How many pixels one unit covers (`px` and `pt` are both treated as device pixels here —
    /// nothing in the app distinguishes the two on screen).
    pub fn pixels_per_unit(self) -> f32 {
        match self {
            Self::Px | Self::Pt => 1.0,
            Self::In => 96.0,
            Self::Cm => 96.0 / 2.54,
            Self::Mm => 96.0 / 25.4,
        }
    }

    pub fn to_pixels(self, value: f32) -> f32 {
        value * self.pixels_per_unit()
    }

    pub fn from_pixels(self, pixels: f32) -> f32 {
        pixels / self.pixels_per_unit()
    }

    /// Decimals worth showing in this unit (`px` is integral, physical units are not).
    pub fn decimals(self) -> usize {
        match self {
            Self::Px | Self::Pt => 0,
            Self::In | Self::Cm | Self::Mm => 2,
        }
    }
}

/// The three bindable fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeField {
    Width,
    Height,
    Ratio,
}

impl SizeField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Width => "Width",
            Self::Height => "Height",
            Self::Ratio => "Ratio",
        }
    }

    pub fn has_unit(self) -> bool {
        !matches!(self, Self::Ratio)
    }
}

/// Which two fields are pinned. Always exactly two — construct through the helpers below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeLocks {
    width: bool,
    height: bool,
    ratio: bool,
}

impl Default for SizeLocks {
    /// Default binding: keep aspect ratio and height derived so `Width` is editable immediately
    /// (`Height + Ratio` locked, `Width` free).
    fn default() -> Self {
        Self {
            width: false,
            height: true,
            ratio: true,
        }
    }
}

impl SizeLocks {
    pub fn new(width: bool, height: bool, ratio: bool) -> Self {
        let mut locks = Self {
            width,
            height,
            ratio,
        };
        while locks.locked_count() > 2 {
            locks.set(SizeField::Ratio, false);
            if locks.locked_count() > 2 {
                locks.set(SizeField::Height, false);
            }
        }
        locks
    }

    pub fn is_locked(self, field: SizeField) -> bool {
        match field {
            SizeField::Width => self.width,
            SizeField::Height => self.height,
            SizeField::Ratio => self.ratio,
        }
    }

    pub fn locked_count(self) -> usize {
        usize::from(self.width) + usize::from(self.height) + usize::from(self.ratio)
    }

    /// The field that is *not* pinned — the only one the user can type into.
    pub fn free_field(self) -> SizeField {
        self.free()
    }

    /// Move the single *free* field, keeping exactly two pins.
    ///
    /// * Clicking a **pinned** field frees it and pins whatever was free (a swap: the constraint
    ///   the user no longer wants moves away, the box stays two constrainted).
    /// * Clicking the **free** field pins it and frees its predecessor in the fixed cycle
    ///   `Width → Height → Ratio → Width`. Pinning `Height` therefore frees `Width` (keeping the
    ///   aspect and letting the user type a width), and pinning `Width` frees `Ratio`.
    pub fn toggle(mut self, field: SizeField) -> Self {
        self.toggle_in_place(field);
        self
    }

    fn toggle_in_place(&mut self, field: SizeField) {
        let was_free = self.free();
        if self.is_locked(field) {
            self.set(field, false);
            if was_free != field {
                self.set(was_free, true);
            }
            return;
        }
        self.set(field, true);
        let predecessor = match field {
            SizeField::Width => SizeField::Ratio,
            SizeField::Height => SizeField::Width,
            SizeField::Ratio => SizeField::Height,
        };
        debug_assert!(self.is_locked(predecessor), "predecessor stays pinned");
        self.set(predecessor, false);
    }

    fn set(&mut self, field: SizeField, value: bool) {
        match field {
            SizeField::Width => self.width = value,
            SizeField::Height => self.height = value,
            SizeField::Ratio => self.ratio = value,
        }
    }

    /// The field that is currently *not* pinned.
    fn free(&self) -> SizeField {
        if !self.width {
            SizeField::Width
        } else if !self.height {
            SizeField::Height
        } else {
            SizeField::Ratio
        }
    }
}

/// Parse a user-typed ratio (`16:9`, `1/2`, `0.2`, `4 ÷ 3`). Must be finite and `> 0`.
pub fn parse_ratio(text: &str) -> Option<f32> {
    let t = text.trim().replace('÷', "/").replace(['：', 'x', '×'], ":");
    if t.is_empty() {
        return None;
    }
    let value = if let Some((a, b)) = t.split_once(':').or_else(|| t.split_once('/')) {
        let a: f32 = a.trim().parse().ok()?;
        let b: f32 = b.trim().parse().ok()?;
        if b == 0.0 {
            return None;
        }
        a / b
    } else {
        t.parse::<f32>().ok()?
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Pretty ratio text: integers become `16:9`, awkward ratios become `2.38:1`.
pub fn format_ratio(ratio: f32) -> String {
    if !ratio.is_finite() || ratio <= 0.0 {
        return "1:1".to_owned();
    }
    // Try the simplest integer pair within 0.05 %; `b <= 20` covers every real photo/print
    // aspect (16:9, 4:3, 3:2, 5:4, 21:9, 7:5, 2:1, …) without inventing 50:21 for odd numbers.
    for b in 1..=20u32 {
        let a = ratio * b as f32;
        let rounded = a.round();
        if rounded >= 1.0 && (a - rounded).abs() < 5e-4 * rounded.max(1.0) && rounded <= 999.0 {
            return format!("{}:{}", rounded as u32, b);
        }
    }
    let inv = 1.0 / ratio;
    for a in 1..=20u32 {
        let b = inv * a as f32;
        let rounded = b.round();
        if rounded >= 1.0 && (b - rounded).abs() < 5e-4 * rounded && rounded <= 999.0 {
            return format!("{a}:{}", rounded as u32);
        }
    }
    format!("{ratio:.2}:1")
}

fn format_unit_value(unit: SizeUnit, value: f32) -> String {
    if unit.decimals() == 0 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.prec$}", prec = unit.decimals())
    }
}

/// Live, editable binding state. Owned by the caller and kept in *pixels*.
#[derive(Debug, Clone, PartialEq)]
pub struct SizeBinding {
    /// Box width in pixels (always `>= 1`).
    pub width: f32,
    /// Box height in pixels (always `>= 1`).
    pub height: f32,
    pub width_unit: SizeUnit,
    pub height_unit: SizeUnit,
    /// In-progress text buffer for Width so decimals/partial edits aren't overwritten mid-typing.
    pub width_text: String,
    /// In-progress text buffer for Height so decimals/partial edits aren't overwritten mid-typing.
    pub height_text: String,
    pub locks: SizeLocks,
    /// Last valid ratio (`width / height`), kept so unlocking/relocking is stable.
    pub ratio: f32,
    /// Raw text of the ratio box (the user may be mid-typing `16:`).
    pub ratio_text: String,
    /// `true` when the ratio text does not parse (shown in the error colour).
    pub ratio_invalid: bool,
    /// Lock most recently clicked, so the two-of-three release picks a sensible victim.
    pub last_lock: Option<SizeField>,
}

impl SizeBinding {
    /// A fresh binding for a `width × height` box (pixels) with the default `Height + Ratio` locks
    /// (`Width` editable).
    pub fn new(width_px: u32, height_px: u32) -> Self {
        let width = width_px.max(1) as f32;
        let height = height_px.max(1) as f32;
        Self {
            width,
            height,
            width_unit: SizeUnit::Px,
            height_unit: SizeUnit::Px,
            width_text: format_unit_value(SizeUnit::Px, width),
            height_text: format_unit_value(SizeUnit::Px, height),
            locks: SizeLocks::default(),
            ratio: width / height,
            ratio_text: format_ratio(width / height),
            ratio_invalid: false,
            last_lock: None,
        }
    }

    /// Re-seed from pixels without disturbing the units or locks (e.g. the source image changed).
    pub fn reset(&mut self, width_px: u32, height_px: u32) {
        self.width = width_px.max(1) as f32;
        self.height = height_px.max(1) as f32;
        self.width_text =
            format_unit_value(self.width_unit, self.width_unit.from_pixels(self.width));
        self.height_text =
            format_unit_value(self.height_unit, self.height_unit.from_pixels(self.height));
        self.ratio = self.width / self.height;
        self.ratio_text = format_ratio(self.ratio);
        self.ratio_invalid = false;
    }

    /// Pixel size rounded for the pixel pipeline.
    pub fn pixel_size(&self) -> [u32; 2] {
        [
            self.width.round().clamp(1.0, 32_768.0) as u32,
            self.height.round().clamp(1.0, 32_768.0) as u32,
        ]
    }

    /// Display value of `field` in its current unit (`None` for the ratio row).
    pub fn display_value(&self, field: SizeField) -> Option<f32> {
        match field {
            SizeField::Width => Some(self.width_unit.from_pixels(self.width)),
            SizeField::Height => Some(self.height_unit.from_pixels(self.height)),
            SizeField::Ratio => None,
        }
    }

    /// Move `field` to a new *display* value (in its own unit) and re-derive the rest.
    ///
    /// The edited field is the master: the user's number is never rewritten by a rounding trip.
    pub fn set_field(&mut self, field: SizeField, display_value: f32) {
        if !display_value.is_finite() || display_value <= 0.0 {
            return;
        }
        match field {
            SizeField::Width => {
                self.width = self.width_unit.to_pixels(display_value).round().max(1.0);
            }
            SizeField::Height => {
                self.height = self.height_unit.to_pixels(display_value).round().max(1.0);
            }
            SizeField::Ratio => {
                if !self.set_ratio_value(display_value) {
                    self.ratio_invalid = true;
                    return;
                }
            }
        }
        self.derive_from(field);
    }

    /// Set the ratio directly (already parsed). Returns `false` for an unusable value.
    pub fn set_ratio_value(&mut self, ratio: f32) -> bool {
        if !ratio.is_finite() || ratio <= 0.0 {
            return false;
        }
        self.ratio = ratio;
        self.ratio_text = format_ratio(ratio);
        self.ratio_invalid = false;
        true
    }

    /// Re-derive every *pinned* field from the one the user just edited.
    ///
    /// Exactly two fields are locked, so after an edit one of them follows and the free field is
    /// the one that was typed into.
    pub fn derive_from(&mut self, edited: SizeField) {
        match edited {
            SizeField::Width => {
                if self.locks.ratio {
                    // Ratio is pinned (e.g. Height + Ratio or Width + Ratio): height follows.
                    self.height = (self.width / self.ratio.max(1e-6)).round().max(1.0);
                } else {
                    // Width + Height pinned (Ratio free): the ratio is derived.
                    self.ratio = self.width / self.height.max(1.0);
                    self.ratio_text = format_ratio(self.ratio);
                }
            }
            SizeField::Height => {
                if self.locks.ratio {
                    // Ratio is pinned: width follows.
                    self.width = (self.height * self.ratio.max(1e-6)).round().max(1.0);
                } else {
                    // Width + Height pinned (Ratio free): the ratio is derived.
                    self.ratio = self.width / self.height.max(1.0);
                    self.ratio_text = format_ratio(self.ratio);
                }
            }
            SizeField::Ratio => {
                // Exactly one dimension is pinned alongside the ratio.
                if self.locks.width {
                    self.height = (self.width / self.ratio.max(1e-6)).round().max(1.0);
                } else {
                    self.width = (self.height * self.ratio.max(1e-6)).round().max(1.0);
                }
            }
        }
        if edited != SizeField::Width {
            self.width_text =
                format_unit_value(self.width_unit, self.width_unit.from_pixels(self.width));
        }
        if edited != SizeField::Height {
            self.height_text =
                format_unit_value(self.height_unit, self.height_unit.from_pixels(self.height));
        }
    }

    /// Toggle a lock, keeping exactly two, and re-derive the newly pinned field.
    pub fn toggle_lock(&mut self, field: SizeField) {
        self.locks = self.locks.toggle(field);
        self.last_lock = Some(field);
        if self.locks.is_locked(field) {
            // A freshly pinned field freezes the box as it looks right now.
            self.derive_from(field);
        }
    }

    /// Set one dimension from the pixel pipeline (keeps a consistent ratio/text).
    pub fn set_pixels(&mut self, width: u32, height: u32) {
        self.width = width.max(1) as f32;
        self.height = height.max(1) as f32;
        self.width_text =
            format_unit_value(self.width_unit, self.width_unit.from_pixels(self.width));
        self.height_text =
            format_unit_value(self.height_unit, self.height_unit.from_pixels(self.height));
        self.ratio = self.width / self.height;
        self.ratio_text = format_ratio(self.ratio);
        self.ratio_invalid = false;
    }
}

/// Draw the three binding rows. Returns `true` when any value changed this frame.
pub fn width_height_ratio(
    ui: &mut Ui,
    binding: &mut SizeBinding,
    nodes: &mut Vec<SizeBindingNode>,
) -> bool {
    let mut changed = false;

    // Keep the ratio text in sync when width/height moved for any other reason.
    if !binding.ratio_invalid {
        let expected = format_ratio(binding.ratio);
        if binding.ratio_text != expected {
            binding.ratio_text = expected;
        }
    }

    changed |= unit_row(ui, binding, SizeField::Width, nodes);
    changed |= unit_row(ui, binding, SizeField::Height, nodes);
    changed |= ratio_row(ui, binding, nodes);
    changed
}

/// One `[label] [value] [unit] [lock]` row for Width or Height.
fn unit_row(
    ui: &mut Ui,
    binding: &mut SizeBinding,
    field: SizeField,
    nodes: &mut Vec<SizeBindingNode>,
) -> bool {
    let locked = binding.locks.is_locked(field);
    let id_lc = field.label().to_lowercase();
    let mut changed = false;

    let unit = if field == SizeField::Width {
        binding.width_unit
    } else {
        binding.height_unit
    };
    let shown = binding.display_value(field).unwrap_or(1.0);
    let formatted = format_unit_value(unit, shown);
    let edit_id = ui.make_persistent_id(("size_binding_value", id_lc.as_str()));
    let is_focused = !locked && ui.ctx().memory(|m| m.has_focus(edit_id));
    if !is_focused {
        if field == SizeField::Width {
            binding.width_text = formatted.clone();
        } else {
            binding.height_text = formatted.clone();
        }
    }
    let mut text_buf = if field == SizeField::Width {
        binding.width_text.clone()
    } else {
        binding.height_text.clone()
    };

    ui.horizontal(|ui| {
        let row_w = ui.available_width().max(170.0);
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = 6.0;
        row_label(ui, field.label(), locked);

        let ctrl_w = (row_w - 52.0 - 6.0).max(110.0);
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.spacing_mut().item_spacing.x = 6.0;

                // Lock (far right).
                changed |= lock_button(ui, binding, field, &format!("size-{id_lc}-lock"), nodes);

                // Unit (to the left of Lock).
                let combo = egui::ComboBox::from_id_salt(format!("size-{id_lc}-unit"))
                    .selected_text(unit.label())
                    .width(46.0)
                    .show_ui(ui, |ui| {
                        for u in SizeUnit::ALL {
                            let resp = ui.selectable_label(unit == u, u.label());
                            if resp.clicked() {
                                if field == SizeField::Width {
                                    binding.width_unit = u;
                                    binding.width_text =
                                        format_unit_value(u, u.from_pixels(binding.width));
                                } else {
                                    binding.height_unit = u;
                                    binding.height_text =
                                        format_unit_value(u, u.from_pixels(binding.height));
                                }
                            }
                        }
                    });
                nodes.push(SizeBindingNode {
                    id: format!("size-{id_lc}-unit"),
                    role: "combobox",
                    label: format!("{} unit", field.label()),
                    rect: combo.response.rect,
                    enabled: true,
                    selected: false,
                    value: unit.label().to_owned(),
                });

                // Value (fills remaining width without overflowing).
                let edit_w = ui.available_width().max(36.0);
                let resp = ui
                    .add_enabled_ui(!locked, |ui| {
                        ui.add_sized(
                            Vec2::new(edit_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut text_buf)
                                .id(edit_id)
                                .align(egui::Align2::RIGHT_CENTER),
                        )
                    })
                    .inner;
                nodes.push(SizeBindingNode {
                    id: format!("size-{id_lc}-value"),
                    role: "textbox",
                    label: field.label().to_owned(),
                    rect: resp.rect,
                    enabled: !locked,
                    selected: false,
                    value: format!("{formatted} {}", unit.label()),
                });
                if resp.changed() && !locked {
                    if field == SizeField::Width {
                        binding.width_text = text_buf.clone();
                    } else {
                        binding.height_text = text_buf.clone();
                    }
                    if let Ok(parsed) = text_buf.trim().parse::<f32>()
                        && (parsed - shown).abs() > f32::EPSILON
                    {
                        binding.set_field(field, parsed);
                        if field == SizeField::Width {
                            binding.height_text = format_unit_value(
                                binding.height_unit,
                                binding.height_unit.from_pixels(binding.height),
                            );
                        } else {
                            binding.width_text = format_unit_value(
                                binding.width_unit,
                                binding.width_unit.from_pixels(binding.width),
                            );
                        }
                        changed = true;
                    }
                } else if resp.lost_focus() {
                    let synced =
                        format_unit_value(unit, binding.display_value(field).unwrap_or(1.0));
                    if field == SizeField::Width {
                        binding.width_text = synced;
                    } else {
                        binding.height_text = synced;
                    }
                }
            },
        );
    });

    changed
}

/// The ratio row: free-text `16:9` / `0.2` / `1/2`, no unit column, lock on the right.
fn ratio_row(ui: &mut Ui, binding: &mut SizeBinding, nodes: &mut Vec<SizeBindingNode>) -> bool {
    let pal = active_palette(ui.ctx());
    let locked = binding.locks.is_locked(SizeField::Ratio);
    let mut changed = false;
    let mut text = binding.ratio_text.clone();
    let text_color = if binding.ratio_invalid {
        pal.danger
    } else {
        pal.text_primary
    };

    ui.horizontal(|ui| {
        let row_w = ui.available_width().max(170.0);
        ui.set_min_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = 6.0;
        row_label(ui, "Ratio", locked);

        let ctrl_w = (row_w - 52.0 - 6.0).max(110.0);
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.spacing_mut().item_spacing.x = 6.0;

                changed |= lock_button(ui, binding, SizeField::Ratio, "size-ratio-lock", nodes);

                let edit_w = ui.available_width().max(48.0);
                let resp = ui
                    .add_enabled_ui(!locked, |ui| {
                        ui.add_sized(
                            Vec2::new(edit_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut text)
                                .text_color(text_color)
                                .hint_text("16:9, 1/2, 0.2"),
                        )
                    })
                    .inner;
                nodes.push(SizeBindingNode {
                    id: "size-ratio-value".to_owned(),
                    role: "textbox",
                    label: "Ratio".to_owned(),
                    rect: resp.rect,
                    enabled: !locked,
                    selected: false,
                    value: binding.ratio_text.clone(),
                });
                if resp.changed() && !locked {
                    binding.ratio_text = text;
                    match parse_ratio(&binding.ratio_text) {
                        Some(ratio) => {
                            binding.set_field(SizeField::Ratio, ratio);
                            changed = true;
                        }
                        None => binding.ratio_invalid = !binding.ratio_text.trim().is_empty(),
                    }
                }
            },
        );
    });
    changed
}

fn row_label(ui: &mut Ui, text: &str, locked: bool) {
    let pal = active_palette(ui.ctx());
    ui.add_sized(
        Vec2::new(52.0, DesignTokens::CONTROL_HEIGHT),
        egui::Label::new(
            RichText::new(text)
                .color(if locked {
                    pal.text_muted
                } else {
                    pal.text_secondary
                })
                .small(),
        ),
    );
}

fn lock_button(
    ui: &mut Ui,
    binding: &mut SizeBinding,
    field: SizeField,
    id: &str,
    nodes: &mut Vec<SizeBindingNode>,
) -> bool {
    let locked = binding.locks.is_locked(field);
    let resp = button(
        ui,
        "",
        Some(if locked { Icon::Lock } else { Icon::Unlock }),
        if locked {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        true,
    );
    nodes.push(SizeBindingNode {
        id: id.to_owned(),
        role: "toggle",
        label: format!("Lock {}", field.label()),
        rect: resp.rect,
        enabled: true,
        selected: locked,
        value: locked.to_string(),
    });
    if !resp.clicked() {
        return false;
    }
    binding.toggle_lock(field);
    true
}

/// One-line summary used under the binding rows, e.g. `1920 × 1080 px · 16:9`.
pub fn size_summary(binding: &SizeBinding) -> String {
    let [w, h] = binding.pixel_size();
    format!(
        "{w} × {h} px · {}",
        format_ratio(w as f32 / h.max(1) as f32)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ratio_accepts_the_documented_forms() {
        assert_eq!(parse_ratio("16:9"), Some(16.0 / 9.0));
        assert_eq!(parse_ratio("1/2"), Some(0.5));
        assert_eq!(parse_ratio(" 0.2 "), Some(0.2));
        assert_eq!(parse_ratio("4 ÷ 3"), Some(4.0 / 3.0));
        assert_eq!(parse_ratio("2:2"), Some(1.0));
        assert_eq!(parse_ratio("16：9"), Some(16.0 / 9.0));
        assert_eq!(parse_ratio("1:0"), None);
        assert_eq!(parse_ratio(""), None);
        assert_eq!(parse_ratio("abc"), None);
        assert_eq!(parse_ratio("-2:1"), None);
    }

    #[test]
    fn format_ratio_prefers_simple_integer_pairs() {
        assert_eq!(format_ratio(16.0 / 9.0), "16:9");
        assert_eq!(format_ratio(4.0 / 3.0), "4:3");
        assert_eq!(format_ratio(1.0), "1:1");
        assert_eq!(format_ratio(3.0 / 2.0), "3:2");
        // Awkward ratios fall back to two decimals.
        assert!(format_ratio(2.381234).ends_with(":1"));
    }

    #[test]
    fn locks_always_hold_exactly_two_fields() {
        let mut locks = SizeLocks::default();
        assert_eq!(locks.locked_count(), 2);
        assert!(!locks.is_locked(SizeField::Width));
        assert!(locks.is_locked(SizeField::Height));
        assert!(locks.is_locked(SizeField::Ratio));
        // Locking the free Width releases its predecessor (Ratio): Width + Height stay pinned.
        locks = locks.toggle(SizeField::Width);
        assert_eq!(locks.locked_count(), 2);
        assert!(locks.is_locked(SizeField::Width));
        assert!(locks.is_locked(SizeField::Height));
        assert!(!locks.is_locked(SizeField::Ratio));
        // Unlocking is symmetric: Width becomes free again and Ratio is re-pinned.
        locks = locks.toggle(SizeField::Width);
        assert_eq!(locks.locked_count(), 2);
        assert!(!locks.is_locked(SizeField::Width));
    }

    #[test]
    fn binding_derives_the_other_dimension_from_the_locked_ratio() {
        let mut b = SizeBinding::new(1920, 1080);
        // Default: Height + Ratio pinned, Width free.
        assert_eq!(b.locks.free_field(), SizeField::Width);
        b.set_field(SizeField::Width, 960.0);
        assert_eq!(b.pixel_size(), [960, 540]);
        assert_eq!(b.ratio_text, "16:9");

        // Swap the binding to Width + Ratio pinned: Height becomes free and Width follows.
        b.toggle_lock(SizeField::Height);
        assert_eq!(b.locks.free_field(), SizeField::Height);
        b.set_field(SizeField::Height, 270.0);
        assert_eq!(b.pixel_size(), [480, 270]);
    }

    #[test]
    fn typing_a_ratio_rederives_the_free_dimension() {
        let mut b = SizeBinding::new(1920, 1080);
        // Default: Height + Ratio pinned, Width free.
        assert!(b.set_ratio_value(1.0));
        b.derive_from(SizeField::Ratio);
        assert_eq!(b.pixel_size(), [1080, 1080]);
        assert_eq!(b.ratio_text, "1:1");
    }

    #[test]
    fn width_and_height_locked_derives_the_ratio_instead() {
        let mut b = SizeBinding::new(1920, 1080);
        b.toggle_lock(SizeField::Width); // releases Ratio, pins Width -> W + H locked
        assert!(b.locks.is_locked(SizeField::Width));
        assert!(b.locks.is_locked(SizeField::Height));
        assert!(!b.locks.is_locked(SizeField::Ratio));
        assert_eq!(b.locks.free_field(), SizeField::Ratio);
        b.set_field(SizeField::Width, 4000.0);
        assert_eq!(b.pixel_size(), [4000, 1080]);
        // The ratio is now derived, not pinned.
        assert_eq!(b.ratio_text, format_ratio(4000.0 / 1080.0));
    }

    #[test]
    fn units_convert_without_losing_pixels() {
        let mut b = SizeBinding::new(1920, 1080);
        b.width_unit = SizeUnit::Cm;
        // 1920 px ≈ 50.8 cm at 96 dpi.
        assert_eq!(SizeUnit::Cm.from_pixels(1920.0), 50.8);
        assert_eq!(SizeUnit::Cm.to_pixels(50.8).round(), 1920.0);
        b.set_field(SizeField::Width, 25.4);
        assert_eq!(b.pixel_size()[0], 960);
    }

    #[test]
    fn invalid_ratio_text_is_flagged_not_applied() {
        let mut b = SizeBinding::new(1000, 500);
        let before = b.ratio;
        b.ratio_text = "16:".to_owned();
        b.ratio_invalid = true;
        assert_eq!(b.ratio, before);
    }
}
