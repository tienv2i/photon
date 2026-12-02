//! Dialog subsystems for `comp-egui-kit` split cleanly into two complementary branches:
//! - [`system`]: Non-blocking native OS file/folder/save dialogs (`rfd` Portal / Win32),
//!   designed to pair with [`crate::paint_modal_lock_scrim`] so the parent window stays locked.
//! - [`custom`]: In-app `egui` modal & popover dialog shells (`modal_dialog`, `confirm_dialog`,
//!   `popover_window`) styled with [`crate::PaletteTokens`] & [`crate::DesignTokens`] for
//!   Settings, confirmations, and interactive tool sheets.

pub mod color_picker;
pub mod custom;
pub mod system;

pub use color_picker::{ColorPickerOutcome, color_picker_dialog};
pub use custom::{
    DialogAction, DialogFooterButton, DialogFooterOutcome, DialogFooterSpec, MenubarItemSpec,
    MenubarOutcome, ModalDialogOptions, ModalFooterOutcome, OwnedPopupMenuEntry,
    OwnedPopupMenuItem, OwnedSegmentOption, PopupMenuEntry, PopupMenuItem, PopupMenuOptions,
    PopupMenuOutcome, SettingsDialogResponse, compute_context_menu_pos,
    compute_dialog_transition_rect, confirm_dialog, dialog_footer, menubar_row, modal_dialog,
    modal_dialog_with_footer, modal_dialog_with_footer_opts, owned_popup_menu,
    owned_popup_menu_with_options, owned_popup_menu_with_rects, popover_window, popup_menu,
    popup_menu_with_options, popup_menu_with_rects, settings_dialog,
};
pub use system::{
    ClipboardService, CompanionAppLaunchSpec, CompanionLaunchMode, FileFilterSpec, PendingDialog,
    copy_file_to_dir, create_folder_safely, delete_file_permanently, duplicate_file_safely,
    launch_companion_app, launch_companion_app_with_activation, move_file_to_dir, move_to_trash,
    open_externally_system, open_with_system_app_picker, rename_path_safely,
    reveal_in_file_manager,
};
