//! Undo Send. After `⌘↵`, Fax holds the message for some seconds before it sends
//! it, as Gmail web does. The Gmail API has no method to take back a sent message,
//! so the hold is in Fax only.
//!
//! - While the hold runs, the message is a Gmail draft: Fax saves it at once. The
//!   send at the end of the hold is `drafts.send` with that draft.
//! - Fax never sends a held message after the app closed. A record of the held
//!   drafts (`held.json`) tells the next start that a message was not sent. The
//!   record has draft ids and times only: no subject, no address and no body.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The hold times that the settings offer, in seconds. 0 is off.
pub const CHOICES: [u64; 5] = [0, 5, 10, 20, 30];
/// The hold time when `config.json` has no valid value.
pub const DEFAULT: u64 = 10;
/// The largest number of entries in `held.json`.
const MAX_ENTRIES: usize = 100;
/// The longest draft id that the record accepts.
const MAX_ID: usize = 64;

/// The hold time for a value of `config.json`. A value that the settings do not
/// offer gives the default.
pub fn seconds(value: Option<u64>) -> u64 {
    match value {
        Some(value) if CHOICES.contains(&value) => value,
        _ => DEFAULT,
    }
}

/// The state of one held message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Fax sends the message at this time.
    Holding(Instant),
    /// The send request runs. Undo is not possible now.
    Sending,
    /// The user stopped the send.
    Undone,
    /// The send failed. The message is still a draft.
    Failed,
}

impl State {
    pub fn start(now: Instant, seconds: u64) -> Self {
        State::Holding(now + Duration::from_secs(seconds))
    }

    /// The timer of the hold ended: the send starts. It gives `true` when it does.
    /// The end time of the hold identifies it, so a timer of an earlier hold of the
    /// same message does nothing.
    pub fn release(&mut self) -> bool {
        if !matches!(self, State::Holding(_)) {
            return false;
        }
        *self = State::Sending;
        true
    }

    /// The user stops the send, or opens a message whose send failed. It gives
    /// `true` when the message comes back to the user.
    pub fn undo(&mut self) -> bool {
        match self {
            State::Holding(_) | State::Failed => {
                *self = State::Undone;
                true
            }
            State::Sending | State::Undone => false,
        }
    }

    pub fn fail(&mut self) {
        if *self == State::Sending {
            *self = State::Failed;
        }
    }
}

/// One held draft in `held.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The Gmail draft id.
    pub draft: String,
    /// The start of the hold, in Unix seconds.
    pub at: u64,
}

/// A Gmail draft id has letters, digits, `-` and `_` only.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The held drafts on disk. Without a path, as in demo mode, in a capture and in
/// tests, nothing goes to disk.
#[derive(Default)]
pub struct Records {
    entries: Vec<Entry>,
    path: Option<PathBuf>,
}

impl Records {
    /// The record of the user. A test build and a capture get a record without a
    /// path, so that they cannot read, write or delete the file of the user.
    pub fn load() -> Self {
        if cfg!(test) || crate::focus_guard::in_capture() {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("held.json"))
    }

    /// A file that does not parse, that has an unknown field or a bad id, gives no
    /// entries. The next save replaces it.
    fn load_from(path: PathBuf) -> Self {
        let entries: Vec<Entry> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(|entries: &Vec<Entry>| entries.len() <= MAX_ENTRIES && entries.iter().all(|e| valid_id(&e.draft)))
            .unwrap_or_default();
        Self {
            entries,
            path: Some(path),
        }
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Record a held draft. The oldest entry goes when the record is full.
    pub fn add(&mut self, draft: &str, at: u64) {
        if !valid_id(draft) || self.entries.iter().any(|e| e.draft == draft) {
            return;
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push(Entry {
            draft: draft.to_string(),
            at,
        });
        self.save();
    }

    /// The hold of this draft ended: sent, undone, or the user knows that it failed.
    pub fn remove(&mut self, draft: &str) {
        let before = self.entries.len();
        self.entries.retain(|e| e.draft != draft);
        if self.entries.len() != before {
            self.save();
        }
    }

    /// The entries of a run that ended in a hold. The record is empty after this.
    pub fn take(&mut self) -> Vec<Entry> {
        let entries = std::mem::take(&mut self.entries);
        if !entries.is_empty() {
            self.save();
        }
        entries
    }

    /// Write to a new file with mode 0600, then rename it. An empty record removes
    /// the file.
    fn save(&self) {
        use std::os::unix::fs::OpenOptionsExt;

        let Some(path) = &self.path else {
            return;
        };
        if self.entries.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&self.entries) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let temporary = path.with_extension("json.new");
        let _ = std::fs::remove_file(&temporary);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()));
        if written.is_ok() {
            let _ = std::fs::rename(&temporary, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn the_hold_time_is_one_of_the_choices() {
        assert_eq!(seconds(None), 10);
        for value in CHOICES {
            assert_eq!(seconds(Some(value)), value);
        }
        assert_eq!(seconds(Some(7)), 10);
        assert_eq!(seconds(Some(3600)), 10);
    }

    #[test]
    fn a_hold_sends_at_its_end_and_undo_stops_it() {
        let now = Instant::now();
        let mut state = State::start(now, 10);
        assert_eq!(state, State::Holding(now + Duration::from_secs(10)));
        assert_ne!(state, State::start(now + Duration::from_secs(1), 10));
        assert!(state.release());
        assert_eq!(state, State::Sending);
        // A send that runs cannot be undone, and does not start again.
        assert!(!state.undo());
        assert!(!state.release());

        let mut state = State::start(now, 10);
        assert!(state.undo());
        assert_eq!(state, State::Undone);
        // The timer of an undone hold sends nothing.
        assert!(!state.release());
        assert!(!state.undo());
    }

    #[test]
    fn a_failed_send_comes_back_to_the_user() {
        let now = Instant::now();
        let mut state = State::start(now, 5);
        // Before the send, a failure changes nothing.
        state.fail();
        assert!(matches!(state, State::Holding(_)));
        assert!(state.release());
        state.fail();
        assert_eq!(state, State::Failed);
        assert!(state.undo());
        assert_eq!(state, State::Undone);
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-held-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_test_build_has_no_file() {
        let mut records = Records::load();
        assert!(records.path.is_none());
        records.add("r-1", 1);
        assert_eq!(records.take(), vec![Entry { draft: "r-1".into(), at: 1 }]);
    }

    #[test]
    fn saves_ids_and_times_only_with_mode_0600() {
        let file = directory("save").join("data/held.json");
        let mut records = Records::load_from(file.clone());
        assert!(records.entries().is_empty());
        records.add("r-123_A", 1_700_000_000);
        records.add("r-123_A", 1_700_000_001);
        records.add("r-9", 1_700_000_002);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, r#"[{"draft":"r-123_A","at":1700000000},{"draft":"r-9","at":1700000002}]"#);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!file.with_extension("json.new").exists());

        let mut loaded = Records::load_from(file.clone());
        assert_eq!(loaded.entries(), records.entries());
        loaded.remove("r-9");
        assert_eq!(Records::load_from(file.clone()).entries().len(), 1);
        assert_eq!(loaded.take().len(), 1);
        assert!(!file.exists());
    }

    #[test]
    fn a_bad_file_gives_no_entries() {
        let dir = directory("bad");
        for text in [
            "[{\"draft\": \"r-1\"",
            "[{\"draft\": \"r-1\", \"at\": 1, \"subject\": \"Hi\"}]",
            "[{\"draft\": \"../x\", \"at\": 1}]",
            "[{\"draft\": \"\", \"at\": 1}]",
            "{\"draft\": \"r-1\", \"at\": 1}",
        ] {
            let file = dir.join("held.json");
            std::fs::write(&file, text).unwrap();
            assert!(Records::load_from(file).entries().is_empty(), "{text}");
        }
        let many: Vec<Entry> = (0..=MAX_ENTRIES as u64).map(|n| Entry { draft: format!("r-{n}"), at: n }).collect();
        let file = dir.join("held.json");
        std::fs::write(&file, serde_json::to_vec(&many).unwrap()).unwrap();
        assert!(Records::load_from(file).entries().is_empty());
    }

    #[test]
    fn the_record_keeps_the_newest_entries() {
        let mut records = Records::default();
        for n in 0..MAX_ENTRIES as u64 + 5 {
            records.add(&format!("r-{n}"), n);
        }
        assert_eq!(records.entries().len(), MAX_ENTRIES);
        assert_eq!(records.entries()[0].draft, "r-5");
        records.add("bad id", 1);
        assert!(!records.entries().iter().any(|e| e.draft == "bad id"));
    }
}
