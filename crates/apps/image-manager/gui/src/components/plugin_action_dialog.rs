//! Declarative modal action dialog for Manager plugins registered in the `Actions` menu
//! (and Manager context menu), rendering the plugin's parameter table using `comp-egui-kit`
//! (`param_control` + `refresh_param_field_conditions`) and supporting single or multi-file
//! eligible raster selections.

use std::collections::BTreeMap;
use std::path::Path;

use comp_egui_kit::{
    ButtonVariant, DesignTokens, DialogAction, DialogFooterButton, DialogFooterSpec,
    ModalDialogOptions, PluginParamField, PluginParamKind, PluginParamRule,
    modal_dialog_with_footer_opts, param_control, refresh_param_field_conditions,
};
use comp_image::{detect_writable_raster_format, is_animated_webp_file};
use egui::Context;
use fw_shell::plugin::PluginParamViewRow;

/// Filter selected Manager paths down to regular, writable, non-animated raster image files.
pub fn eligible_raster_paths(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|raw| {
            let p = Path::new(raw.as_str());
            if p.is_dir() {
                return false;
            }
            match detect_writable_raster_format(p) {
                Some(comp_image::WritableRasterFormat::Webp) => !is_animated_webp_file(p),
                Some(_) => true,
                None => false,
            }
        })
        .cloned()
        .collect()
}

/// Convert `fw-shell` resolved plugin parameter rows into `comp-egui-kit` interactive fields.
pub fn fields_from_param_rows(rows: Vec<PluginParamViewRow>) -> Vec<PluginParamField> {
    let mut fields: Vec<PluginParamField> = rows
        .into_iter()
        .map(|p| {
            let kind = PluginParamKind::from_protocol(p.kind);
            PluginParamField::new(p.key, p.label, kind, p.value)
                .with_default(p.default_value)
                .with_options(p.options)
                .with_option_labels(p.option_labels)
                .with_show_in_settings(true)
                .with_enabled_rule(p.enabled_when.map(|c| PluginParamRule {
                    key: c.key,
                    equals: c.equals,
                    not_equals: c.not_equals,
                    one_of: c.one_of,
                }))
                .with_visible_rule(p.visible_when.map(|c| PluginParamRule {
                    key: c.key,
                    equals: c.equals,
                    not_equals: c.not_equals,
                    one_of: c.one_of,
                }))
        })
        .collect();
    refresh_param_field_conditions(&mut fields);
    fields
}

#[derive(Debug, Clone, Default)]
pub struct PluginActionDialogState {
    pub open: bool,
    pub plugin_id: String,
    pub action_id: String,
    pub hook: Option<String>,
    pub title: String,
    pub confirm_label: String,
    pub paths: Vec<String>,
    pub fields: Vec<PluginParamField>,
}

impl PluginActionDialogState {
    #[allow(clippy::too_many_arguments)]
    pub fn open_for(
        &mut self,
        plugin_id: String,
        action_id: String,
        hook: Option<String>,
        title: String,
        confirm_label: String,
        paths: Vec<String>,
        rows: Vec<PluginParamViewRow>,
    ) {
        self.plugin_id = plugin_id;
        self.action_id = action_id;
        self.hook = hook;
        self.title = title;
        self.confirm_label = confirm_label;
        self.paths = eligible_raster_paths(&paths);
        self.fields = fields_from_param_rows(rows);
        self.open = true;
    }
}

#[derive(Debug, Clone)]
pub struct PluginActionSubmission {
    pub plugin_id: String,
    pub action_id: String,
    pub hook: Option<String>,
    pub params: BTreeMap<String, serde_json::Value>,
    pub paths: Vec<String>,
}

#[derive(Debug, Default)]
pub struct PluginActionDialogOutcome {
    pub submission: Option<PluginActionSubmission>,
    pub dialog_rect: Option<egui::Rect>,
}

/// Render the declarative plugin action modal dialog (if open).
pub fn render_plugin_action_dialog(
    ctx: &Context,
    st: &mut PluginActionDialogState,
) -> PluginActionDialogOutcome {
    let mut outcome = PluginActionDialogOutcome::default();
    if !st.open {
        return outcome;
    }

    refresh_param_field_conditions(&mut st.fields);

    // Reserve enough vertical height for all declared parameters so switching modes
    // (e.g., Gemini <-> General or Transparent <-> Custom Color) never causes a scrollbar.
    let fixed_height = (144.0 + st.fields.len() as f32 * 38.0).clamp(240.0, 560.0);
    let can_confirm = !st.paths.is_empty();
    let confirm_label = if st.confirm_label.trim().is_empty() {
        "Run"
    } else {
        st.confirm_label.as_str()
    };
    let right_buttons = [
        DialogFooterButton::new(DialogAction::Ok, confirm_label, ButtonVariant::Primary)
            .with_enabled(can_confirm),
        DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary),
    ];
    let footer = DialogFooterSpec {
        left_buttons: Vec::new(),
        right_buttons: right_buttons.to_vec(),
    };

    let plugin_id = st.plugin_id.clone();
    let title = if st.title.trim().is_empty() {
        st.plugin_id.clone()
    } else {
        st.title.clone()
    };
    let mut open = st.open;
    let modal_out = modal_dialog_with_footer_opts(
        ctx,
        &title,
        460.0,
        &mut open,
        &footer,
        ModalDialogOptions {
            id_salt: Some("manager_plugin_action_dialog"),
            fixed_height: Some(fixed_height),
            ..Default::default()
        },
        |ui| {
            let mut any_changed = false;
            let mut first = true;
            for field in &mut st.fields {
                if !field.visible {
                    continue;
                }
                if !first {
                    ui.add_space(DesignTokens::SPACE_XS);
                }
                first = false;
                if param_control(ui, &plugin_id, field) {
                    any_changed = true;
                }
            }
            if any_changed {
                refresh_param_field_conditions(&mut st.fields);
            }
        },
    );

    if let Some(mo) = modal_out {
        outcome.dialog_rect = mo.dialog_rect;
        match mo.action {
            Some(DialogAction::Ok) if can_confirm => {
                let mut params = BTreeMap::new();
                for field in &st.fields {
                    params.insert(field.key.clone(), field.json_value());
                }
                outcome.submission = Some(PluginActionSubmission {
                    plugin_id: st.plugin_id.clone(),
                    action_id: st.action_id.clone(),
                    hook: st.hook.clone(),
                    params,
                    paths: st.paths.clone(),
                });
                open = false;
            }
            Some(DialogAction::Cancel) => {
                open = false;
            }
            _ => {}
        }
    }
    st.open = open;
    outcome
}
