//! App-local session-only Color & Light Adjustment panel body.
//!
//! Uses shared `comp_egui_kit::labeled_scrubber` controls hosted inside `comp_egui_kit`'s
//! reusable right `sidebar_container` + `sidebar_panel`; edits live strictly in memory for the
//! active viewing session and are never persisted to disk, config, or source image files.

use comp_egui_kit::{ButtonVariant, ScrubberSpec, active_palette, button, labeled_scrubber};
use comp_egui_viewport::SemanticCollector;
use comp_image::ColorAdjustParams;
use egui::Ui;

pub fn render_color_body(
    ui: &mut Ui,
    params: &mut ColorAdjustParams,
    color_revision: &mut u64,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Session preview only · never saved")
                .small()
                .color(pal.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let reset_btn = button(
                ui,
                "Reset",
                None,
                ButtonVariant::Secondary,
                !params.is_identity(),
            );
            semantics.record_response(
                "btn-color-reset",
                "button",
                "Reset Color Adjustments",
                &reset_btn,
                false,
                None,
            );
            if reset_btn.clicked() {
                params.reset();
                changed = true;
            }
        });
    });
    ui.add_space(4.0);

    changed |= labeled_scrubber(
        ui,
        &mut params.exposure,
        &ScrubberSpec {
            id_salt: "adj-exposure",
            label: "Exposure",
            min: -2.0,
            max: 2.0,
            default_value: 0.0,
            step: 0.05,
            decimals: 2,
            suffix: " EV",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.brightness,
        &ScrubberSpec {
            id_salt: "adj-brightness",
            label: "Brightness",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.contrast,
        &ScrubberSpec {
            id_salt: "adj-contrast",
            label: "Contrast",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.highlights,
        &ScrubberSpec {
            id_salt: "adj-highlights",
            label: "Highlights",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.shadows,
        &ScrubberSpec {
            id_salt: "adj-shadows",
            label: "Shadows",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);

    changed |= labeled_scrubber(
        ui,
        &mut params.saturation,
        &ScrubberSpec {
            id_salt: "adj-saturation",
            label: "Saturation",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.warmth,
        &ScrubberSpec {
            id_salt: "adj-warmth",
            label: "Warmth",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    changed |= labeled_scrubber(
        ui,
        &mut params.tint,
        &ScrubberSpec {
            id_salt: "adj-tint",
            label: "Tint",
            min: -100.0,
            max: 100.0,
            default_value: 0.0,
            step: 1.0,
            decimals: 0,
            suffix: "",
        },
    )
    .changed();

    if changed {
        *color_revision = color_revision.wrapping_add(1);
    }
}
