//! Domain-agnostic persistence, `(app_id, profile, instance_id)` identity & paths,
//! atomic file/JSON storage, recent-items MRU store, and append-only command journal.
//!
//! Intentionally free of async runtimes, logging subscribers, and GUI dependencies.

pub mod config;
pub mod identity;
pub mod journal;
pub mod paths;
pub mod recent;
pub mod store;

pub use config::{
    load_sanitized_config, resolve_app_config_path, resolve_app_identity, save_sanitized_config,
};

pub use identity::{AppBranding, AppIdentity, DEFAULT_INSTANCE_ID, Profile, sanitize_instance_id};
pub use journal::{
    JOURNAL_SCHEMA_VERSION, Journal, JournalRecord, JournalStage, now_ms, sanitize_path,
};
pub use paths::{AppPaths, data_home, home_dir, runtime_home};
pub use recent::{DEFAULT_MAX_RECENT_ITEMS, RecentItem, RecentItemsFile};
pub use store::{
    backup_existing_file, load_json_or_recover, write_bytes_atomically, write_json_atomically,
};
