//! Triage results on disk, so that Fax asks Jev about each message once. They are
//! data of the account, not a cache, so they live next to the configuration.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::jev::Triage;
use crate::smart::Answer;

#[derive(Serialize, Deserialize)]
struct Entry {
    /// Newest message of the thread at triage time. A newer message voids the entry.
    message_id: String,
    triage: Triage,
    /// The answers of the smart filters, by filter id.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    smart: HashMap<u32, Answer>,
}

/// The triage results. Without a path, as in demo mode and in tests, nothing goes to disk.
#[derive(Default)]
pub struct TriageStore {
    entries: HashMap<String, Entry>,
    path: Option<PathBuf>,
}

fn path() -> PathBuf {
    crate::config::dir().join("triage.json")
}

/// Where versions before this one kept the results. macOS can delete this directory.
fn old_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_default()
        .join("fax/triage.json")
}

/// Move a file. A rename fails across file systems, so then copy it and delete it.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::rename(from, to).is_err() {
        std::fs::copy(from, to)?;
        std::fs::remove_file(from)?;
    }
    Ok(())
}

impl TriageStore {
    /// The results of the user. A test build gets a store without a path, so that no
    /// test can read, move, write or delete the files of the user.
    pub fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        Self::load_from(path(), &old_path())
    }

    /// Load the results from `path`. When it does not exist and `old` does, the file
    /// moves to `path` first, once. A failed move or a broken file gives no results.
    fn load_from(path: PathBuf, old: &Path) -> Self {
        if !path.exists()
            && old.exists()
            && let Err(error) = move_file(old, &path)
        {
            eprintln!("fax: triage results not moved: {error}");
        }
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            entries,
            path: Some(path),
        }
    }

    pub fn get(&self, thread_id: &str, message_id: &str) -> Option<Triage> {
        self.entries
            .get(thread_id)
            .filter(|entry| entry.message_id == message_id)
            .map(|entry| entry.triage)
    }

    /// A new message drops the answers of the smart filters.
    pub fn insert(&mut self, thread_id: &str, message_id: &str, triage: Triage) {
        let smart = self
            .entries
            .remove(thread_id)
            .filter(|entry| entry.message_id == message_id)
            .map(|entry| entry.smart)
            .unwrap_or_default();
        self.entries.insert(
            thread_id.to_string(),
            Entry {
                message_id: message_id.to_string(),
                triage,
                smart,
            },
        );
    }

    /// The answers of the smart filters for the newest message `message_id`.
    pub fn answers(&self, thread_id: &str, message_id: &str) -> Option<&HashMap<u32, Answer>> {
        self.entries
            .get(thread_id)
            .filter(|entry| entry.message_id == message_id)
            .map(|entry| &entry.smart)
    }

    /// Keep the answer of a smart filter. A thread needs its triage entry first.
    pub fn set_answer(&mut self, thread_id: &str, message_id: &str, filter: u32, answer: Answer) {
        if let Some(entry) = self.entries.get_mut(thread_id)
            && entry.message_id == message_id
        {
            entry.smart.insert(filter, answer);
        }
    }

    /// Forget the answers of a deleted filter.
    pub fn forget(&mut self, filter: u32) {
        for entry in self.entries.values_mut() {
            entry.smart.remove(&filter);
        }
    }

    /// Drop threads that left the inbox.
    pub fn prune(&mut self, inbox: &[&str]) {
        self.entries.retain(|id, _| inbox.contains(&id.as_str()));
    }

    /// Write to a temporary file, then rename it, so that a crash during the write
    /// leaves the last complete file.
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

    /// Delete the file. The results belong to the account that signs out.
    pub fn delete(&self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jev::Category;

    /// An empty directory of its own for each test.
    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-triage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const TRIAGE: Triage = Triage {
        action: 0.8,
        category: Category::Update,
    };

    #[test]
    fn saves_and_loads_in_the_data_directory() {
        let dir = directory("save");
        let file = dir.join("data/triage.json");
        let mut store = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        assert!(store.get("t1", "m1").is_none());
        store.insert("t1", "m1", TRIAGE);
        store.save();
        let loaded = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        assert_eq!(loaded.get("t1", "m1"), Some(TRIAGE));
        // A newer message voids the entry.
        assert_eq!(loaded.get("t1", "m2"), None);
        // The write went through a temporary file, which is gone now.
        assert!(!file.with_extension("json.tmp").exists());
        loaded.delete();
        assert!(!file.exists());
    }

    #[test]
    fn moves_the_old_file_once() {
        let dir = directory("move");
        let (old, file) = (dir.join("cache/triage.json"), dir.join("data/triage.json"));
        let mut store = TriageStore::load_from(old.clone(), &dir.join("none.json"));
        store.insert("t1", "m1", TRIAGE);
        store.save();
        let moved = TriageStore::load_from(file.clone(), &old);
        assert_eq!(moved.get("t1", "m1"), Some(TRIAGE));
        assert!(file.exists() && !old.exists());
        // When the new file exists, an old file is not read.
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();
        let again = TriageStore::load_from(file, &old);
        assert_eq!(again.get("t1", "m1"), Some(TRIAGE));
        assert!(old.exists());
    }

    #[test]
    fn a_broken_file_gives_an_empty_store() {
        let dir = directory("broken");
        let file = dir.join("triage.json");
        std::fs::write(&file, "{\"t1\": {\"message_id\"").unwrap();
        let mut store = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        assert!(store.get("t1", "m1").is_none());
        // The next save replaces the broken file.
        store.insert("t2", "m2", TRIAGE);
        store.save();
        let loaded = TriageStore::load_from(file, &dir.join("none.json"));
        assert_eq!(loaded.get("t2", "m2"), Some(TRIAGE));
    }

    #[test]
    fn a_failed_write_keeps_the_last_file() {
        let dir = directory("write");
        let file = dir.join("triage.json");
        let mut store = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        store.insert("t1", "m1", TRIAGE);
        store.save();
        // A directory in the place of the temporary file makes the write fail.
        std::fs::create_dir_all(file.with_extension("json.tmp")).unwrap();
        store.insert("t2", "m2", TRIAGE);
        store.save();
        let loaded = TriageStore::load_from(file, &dir.join("none.json"));
        assert_eq!(loaded.get("t1", "m1"), Some(TRIAGE));
        assert_eq!(loaded.get("t2", "m2"), None);
    }

    #[test]
    fn keeps_the_answers_of_smart_filters_until_a_new_message() {
        let dir = directory("smart");
        let file = dir.join("triage.json");
        let mut store = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        let answer = Answer {
            revision: 2,
            probability: 0.8,
            acted: true,
        };
        // Without a triage entry, there is no place for the answer.
        store.set_answer("t1", "m1", 7, answer);
        assert!(store.answers("t1", "m1").is_none());
        store.insert("t1", "m1", TRIAGE);
        store.set_answer("t1", "m1", 7, answer);
        store.set_answer("t1", "m0", 8, answer);
        store.save();
        let mut loaded = TriageStore::load_from(file.clone(), &dir.join("none.json"));
        assert_eq!(loaded.answers("t1", "m1"), Some(&HashMap::from([(7, answer)])));
        // The same message keeps the answers. A new one drops them.
        loaded.insert("t1", "m1", TRIAGE);
        assert_eq!(loaded.answers("t1", "m1").unwrap().len(), 1);
        loaded.forget(7);
        assert!(loaded.answers("t1", "m1").unwrap().is_empty());
        loaded.set_answer("t1", "m1", 7, answer);
        loaded.insert("t1", "m2", TRIAGE);
        assert!(loaded.answers("t1", "m2").unwrap().is_empty());
        // A file of an older version, without answers, loads.
        std::fs::write(&file, r#"{"t1": {"message_id": "m1", "triage": {"action": 0.8, "category": "update"}}}"#).unwrap();
        let old = TriageStore::load_from(file, &dir.join("none.json"));
        assert_eq!(old.get("t1", "m1"), Some(TRIAGE));
    }

    #[test]
    fn a_store_without_a_path_writes_nothing() {
        let mut store = TriageStore::default();
        store.insert("t1", "m1", TRIAGE);
        store.save();
        store.delete();
        assert_eq!(store.get("t1", "m1"), Some(TRIAGE));
    }
}
