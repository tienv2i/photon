//! Bounded, atomic MRU store (`recent.json`) for tracking recently opened files/folders
//! per application & profile (`L1` — domain-agnostic).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::journal::now_ms;
use crate::store::{load_json_or_recover, write_json_atomically};

pub const DEFAULT_MAX_RECENT_ITEMS: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentItem {
    pub path: String,
    pub opened_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentItemsFile {
    #[serde(default)]
    pub items: Vec<RecentItem>,
}

impl RecentItemsFile {
    pub fn load(path: &Path) -> Self {
        let (loaded, _) = load_json_or_recover(
            path,
            "recent_items",
            |mut data: Self| {
                let before = data.items.len();
                data.items.retain(|i| !i.path.trim().is_empty());
                if data.items.len() > DEFAULT_MAX_RECENT_ITEMS {
                    data.items.truncate(DEFAULT_MAX_RECENT_ITEMS);
                }
                let changed = data.items.len() != before;
                (data, changed)
            },
            Self::default,
        );
        loaded
    }

    pub fn record_opened(&mut self, target_path: &str, max_items: usize) {
        let trimmed = target_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let cap = max_items.clamp(1, 200);
        self.items.retain(|i| i.path != trimmed);
        self.items.insert(
            0,
            RecentItem {
                path: trimmed.to_owned(),
                opened_at_ms: now_ms(),
            },
        );
        if self.items.len() > cap {
            self.items.truncate(cap);
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_json_atomically(self, path)
    }
}
