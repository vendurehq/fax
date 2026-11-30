//! The action log of smart filters: each change that a filter made in Gmail, so
//! that the user can see it and undo it. A change that hides mail is always in
//! the log. Only ids go to disk, no mail text.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::smart::Act;

/// The log keeps the newest entries only.
const MAX_ENTRIES: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub time: i64,
    pub filter: u32,
    pub thread: String,
    /// The acts that changed the thread. Never `Show`.
    pub acts: Vec<Act>,
    #[serde(default)]
    pub undone: bool,
}

/// The entries, newest first. Without a path, as in demo mode and in tests,
/// nothing goes to disk.
#[derive(Default)]
pub struct Log {
    pub entries: Vec<Entry>,
    path: Option<PathBuf>,
}

impl Log {
    /// A test build gets a log without a path, so that no test can read, write or
    /// delete the file of the user.
    pub fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("smart_log.json"))
    }

    /// A broken file gives an empty log. The next save replaces it.
    fn load_from(path: PathBuf) -> Self {
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            entries,
            path: Some(path),
        }
    }

    pub fn add(&mut self, entry: Entry) {
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_ENTRIES);
    }

    /// Write to a temporary file, then rename it.
    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(bytes) = serde_json::to_vec(&self.entries) else {
            return;
        };
        let temporary = path.with_extension("json.tmp");
        if std::fs::write(&temporary, bytes).is_ok() {
            let _ = std::fs::rename(&temporary, path);
        }
    }

    /// Delete the file at sign-out. The log belongs to the account.
    pub fn delete(&self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(thread: &str) -> Entry {
        Entry {
            time: 1_764_000_000,
            filter: 1,
            thread: thread.into(),
            acts: vec![Act::Label("L-travel".into()), Act::SkipInbox],
            undone: false,
        }
    }

    #[test]
    fn a_test_build_has_no_file() {
        let log = Log::load();
        assert!(log.path.is_none());
        log.save();
        log.delete();
    }

    #[test]
    fn saves_loads_and_deletes_the_log_with_ids_only() {
        let dir = std::env::temp_dir().join(format!("fax-smart-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("data/smart_log.json");
        let mut log = Log::load_from(file.clone());
        assert!(log.entries.is_empty());
        log.add(entry("t1"));
        log.add(entry("t2"));
        log.save();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"skip_inbox\"") && text.contains("\"t2\""));
        let loaded = Log::load_from(file.clone());
        assert_eq!(loaded.entries, log.entries);
        assert_eq!(loaded.entries[0].thread, "t2");
        loaded.delete();
        assert!(!file.exists());
        std::fs::write(file.with_extension("bad"), "x").unwrap();
        assert!(Log::load_from(file.with_extension("bad")).entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_the_newest_entries() {
        let mut log = Log::default();
        for index in 0..MAX_ENTRIES + 5 {
            log.add(entry(&format!("t{index}")));
        }
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert_eq!(log.entries[0].thread, format!("t{}", MAX_ENTRIES + 4));
    }
}
