//! Shared Open-File & Format Registry component (`L2` — zero GUI, zero image decoder,
//! zero `fw-*` or app-specific dependencies).
//!
//! Reusable across `photon-image-viewer`, `photon-image-manager`, and `photon-image-editor`
//! so every application shares one source of truth for supported image formats, magic-byte
//! sniffing, `file://` URI decoding, folder expansion, and OS dialog/MIME metadata.

pub mod formats;
pub mod resolver;
pub mod virtual_path;

pub use comp_dir_scan::natural_cmp_ignore_ascii_case;
pub use formats::{
    ContainerFormatKind, ContainerFormatSpec, FormatFamily, ImageFormatSpec,
    OPENRASTER_FORMAT_SPEC, SUPPORTED_CONTAINER_SPECS, SUPPORTED_IMAGE_SPECS,
    all_supported_extensions, all_supported_viewer_extensions, container_kind_from_extension,
    editor_desktop_mime_string, editor_dialog_filter_groups, editor_export_extensions,
    editor_open_extensions, editor_save_extensions, format_id_from_extension,
    is_openraster_extension, is_openraster_magic, is_supported_container_extension,
    is_supported_container_filename, is_supported_container_path, is_supported_image_extension,
    is_supported_image_filename, sniff_container_from_magic, sniff_format_from_magic,
    viewer_desktop_mime_string, viewer_dialog_filter_groups,
};
pub use resolver::{ResolvedOpenPlan, decode_uri_or_path, resolve_open_inputs, resolve_open_paths};
pub use virtual_path::VirtualEntryRef;
