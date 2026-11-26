//! Triage results on disk, so that Fax asks Jev about each message once.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::jev::Triage;

#[derive(Serialize, Deserialize)]
struct Entry {
    /// Newest message of the thread at triage time. A newer message voids the entry.
    message_id: String,
    triage: Triage,
}

#[derive(Default)]
pub struct TriageCache {
    entries: HashMap<String, Entry>,
}

fn path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_default()
        .join("fax/triage.json")
}

impl TriageCache {
    pub fn load() -> Self {
        let entries = std::fs::read(path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { entries }
    }

    pub fn get(&self, thread_id: &str, message_id: &str) -> Option<Triage> {
        self.entries
            .get(thread_id)
            .filter(|entry| entry.message_id == message_id)
            .map(|entry| entry.triage)
    }

    pub fn insert(&mut self, thread_id: &str, message_id: &str, triage: Triage) {
        self.entries.insert(
            thread_id.to_string(),
            Entry {
                message_id: message_id.to_string(),
                triage,
            },
        );
    }

    /// Drop threads that left the inbox.
    pub fn prune(&mut self, inbox: &[&str]) {
        self.entries.retain(|id, _| inbox.contains(&id.as_str()));
    }

    pub fn save(&self) {
        let path = path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.entries) {
            let _ = std::fs::write(path, bytes);
        }
    }
}
