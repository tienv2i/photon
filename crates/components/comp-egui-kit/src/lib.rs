//! Shared `egui` 0.37 component kit (`L2` — zero `fw-*` or app domain dependencies).
//!
//! Provides reusable cross-desktop primitives for GNOME (Wayland/X11), KDE Plasma, and Windows:
//! - [`dpi`]: DPI, `UI Scale`, `Font Scale`, and GNOME Wayland/X11 anti-double-scaling resolver
//! - [`fonts`]: Single built-in `Noto Sans` (`0` OS font cache scan) + extensible [`FontSourcePolicy`]
//! - [`theme`]: Studio Dark/Light/System theme controller and design tokens
//! - [`icons`]: Crisp DPI-independent vector icons painted directly on `egui::Painter`
//! - [`dialogs`]: Non-blocking native OS file/folder/save dialogs (`rfd` Portal / Win32)
//! - [`drop_target`]: Shared OS file/folder drag-and-drop receiver and visual overlay
//! - [`widgets`]: Thin idiomatic `egui` controls returning native `egui::Response`

pub mod dialogs;
pub mod dpi;
pub mod drop_target;
pub mod fonts;
pub mod icons;
pub mod plugin_ui;
pub mod settings_shared;
pub mod sidebar;
pub mod size_binding;
pub mod size_presets;
pub mod theme;
pub mod toolbar_layout;
pub mod widgets;
pub mod window_focus;

pub use comp_dir_scan::browser::format_bytes;
pub use dialogs::{
    ClipboardService, ColorPickerOutcome, CompanionAppLaunchSpec, CompanionLaunchMode,
    DialogAction, DialogFooterButton, DialogFooterOutcome, DialogFooterSpec, FileFilterSpec,
    MenubarItemSpec, MenubarOutcome, ModalDialogOptions, ModalFooterOutcome, OwnedPopupMenuEntry,
    OwnedPopupMenuItem, OwnedSegmentOption, PendingDialog, PopupMenuEntry, PopupMenuItem,
    PopupMenuOptions, PopupMenuOutcome, SettingsDialogResponse, color_picker_dialog,
    compute_context_menu_pos, confirm_dialog, copy_file_to_dir, create_folder_safely,
    delete_file_permanently, dialog_footer, duplicate_file_safely, launch_companion_app,
    launch_companion_app_with_activation, menubar_row, modal_dialog, modal_dialog_with_footer,
    modal_dialog_with_footer_opts, move_file_to_dir, move_to_trash, open_externally_system,
    open_with_system_app_picker, owned_popup_menu, owned_popup_menu_with_options,
    owned_popup_menu_with_rects, popover_window, popup_menu, popup_menu_with_options,
    popup_menu_with_rects, rename_path_safely, reveal_in_file_manager, settings_dialog,
};
pub use dpi::{
    DesktopEnvironment, DpiController, FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, PlatformDpiProbe,
    ScaleState, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN, WindowBackend, resolve_scale_state,
};
pub use drop_target::{FileDropPoll, paint_drop_overlay, poll_file_drop};
pub use fonts::{
    ActiveFontInfo, BUILTIN_NOTO_FONT_KEY, FontChoice, FontManager, FontSourcePolicy,
    NOTO_SANS_REGULAR_BYTES, builtin_noto_font_definitions, install_builtin_noto,
};
pub use icons::{Icon, paint_icon, set_use_svg_icons, use_svg_icons};
pub use plugin_ui::{
    PluginAvailabilityBadge, PluginCatalogEntry, PluginCatalogRowOutcome,
    PluginContextMenuEntryView, PluginContextMenuPlacement, PluginContextMenuSections,
    PluginJobProgress, PluginJobProgressOutcome, PluginKvSectionView, PluginManagementEntry,
    PluginModelDownloadState, PluginModelUiItem, PluginPanelActionView, PluginPanelOutcome,
    PluginPanelRegionToolView, PluginPanelSemanticItem, PluginPanelViewModel, PluginParamField,
    PluginParamKind, PluginParamRule, PluginPythonEnvUi, PluginPythonTaskLogUi,
    PluginRegionItemView, PluginResultCardOutcome, PluginResultLine, PluginSettingsModalOutcome,
    PluginTextBlockView, PluginsTabControllerOutcome, PluginsTabOutcome, PythonTaskLogAction,
    build_plugin_context_menu_sections, param_control, param_widget_id, plugin_catalog_row,
    plugin_job_progress_row, plugin_result_card, plugin_settings_dialog,
    plugin_settings_dialog_with_log, plugins_management_section, plugins_python_env_section,
    refresh_param_field_conditions, render_plugin_detail_modal_step,
    render_plugin_detail_modal_step_with_log, render_plugin_panel_body, render_plugins_tab_step,
    render_python_task_log_panel, request_open_plugin_settings_modal,
};
pub use settings_shared::{
    AppearanceSectionOptions, AppearanceSectionOutcome, CommonUiPrefs, CompanionAppField,
    DEFAULT_SETTINGS_WIDTH, MinWindowFields, SettingsSemanticItem, appearance_settings_section,
    collect_settings_semantic_items, companion_apps_section,
};
pub use sidebar::{
    DockTabGroup, FloatingPanelPlacement, PanelChrome, SidebarDockState, SidebarDockStyle,
    SidebarPanelOutcome, SidebarPanelSpec, SidebarPanelTab, SidebarSide, SidebarTabDrop,
    TabDragPayload, TabbedSidebarDockState, floating_panel, floating_panel_tabbed,
    sidebar_container, sidebar_container_side, sidebar_container_side_styled, sidebar_panel,
    sidebar_panel_tabbed, sidebar_seamless_splitter, sidebar_splitter, sidebar_splitter_styled,
    sidebar_spring, sidebar_spring_reserving,
};
pub use size_binding::{
    SizeBinding, SizeField, SizeLocks, SizeUnit, format_ratio, parse_ratio, size_summary,
    width_height_ratio,
};
pub use size_presets::{
    LORA_768, LORA_1024, PAPER_PRESETS, PIXEL_PRESETS, PRESET_ANCHORS, PRESET_GRID, RATIO_PRESETS,
    STANDARD_SIZE_PRESETS, SizePreset, anchor_factor, anchor_for, fit_ratio_to_grid,
    lora_presets_for, lora_tier, lora_tier_for, pixel_presets_for, snap_down_to_grid, snap_to_grid,
};
pub use theme::{
    AntiAliasingMode, DesignTokens, PaletteTokens, ThemeController, ThemeMode, active_palette,
    apply_anti_aliasing,
};
pub use toolbar_layout::{
    IndexedToolbarEntries, ToolbarEntry, ToolbarSlot, build_toolbar_slots, distribute_spring_width,
    distribute_spring_width_with_gap, index_toolbar_entries, measure_fixed_slots_width,
    resolve_overflow_indexed_with_priority, resolve_overflow_with_priority,
};
pub use widgets::{
    BannerKind, BreadcrumbOutcome, ButtonVariant, ColorDropdownOutcome, ColorPresetOption,
    DetailsTableColumn, EmptyStateOutcome, EmptyStateSpec, FilterBarOutcome, InlineNoticeTone,
    InputActionRowResponse, InputActionSizing, ListRowSpec, OrganizerHeight, OrganizerItem,
    ScrubberSpec, SegmentOption, SegmentedControlOutcome, ThumbnailCardSpec, breadcrumbs_bar,
    button, details_table_header, details_table_row, dual_list_organizer,
    dual_list_organizer_with_priority, edge_nav_button, empty_state, filter_search_bar,
    icon_button, inline_notice_banner, key_value_row, labeled_scrubber, list_row,
    paint_alpha_checkerboard, paint_modal_lock_scrim, preset_color_dropdown,
    render_modal_lock_scrim_with_rect, section_heading, segmented_control, segmented_control_sized,
    setting_companion_app_row, setting_dimensions_row, setting_input_action_row, setting_row,
    setting_toggle_row, sized_button, status_banner, thumbnail_card, toggle_switch,
    toolbar_icon_button, toolbar_separator, toolbar_separator_sized, truncated_label,
};
pub use window_focus::{PendingActivationTokenSlot, WindowFocusHelper};
