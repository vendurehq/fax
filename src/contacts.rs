//! Address book built from the recipients of sent mail, for autocomplete.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gmail::parse_address;

/// A contact is not asked for again sooner than this.
pub const REFRESH_SECONDS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Contact {
    pub name: String,
    pub email: String,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    email: String,
    /// How often the address occurs in the headers.
    count: usize,
}

/// The entries are behind a `RefCell`, so that a refresh can add to the book that
/// the composer already holds.
#[derive(Default)]
pub struct Contacts {
    entries: RefCell<Vec<Entry>>,
    /// Unix seconds that the book reaches. Mail sent later is not in it.
    refreshed: Cell<Option<u64>>,
    /// Unix seconds when the last refresh ran. A refresh that has more to read
    /// leaves `refreshed` behind this, but it still waits for the next day.
    checked: Cell<Option<u64>>,
}

#[derive(Deserialize)]
struct Saved {
    refreshed: Option<u64>,
    #[serde(default)]
    checked: Option<u64>,
    entries: Vec<Entry>,
}

/// The file of the address book. A test build has none, so that no test can read,
/// write or delete the file of the user.
fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(
        dirs::cache_dir()
            .unwrap_or_default()
            .join("fax/contacts.json"),
    )
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Split an address list at the commas that are outside quotes and angle brackets.
fn split_list(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut escaped, mut angle) = (0, false, false, false);
    for (i, c) in list.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' if !quoted && !angle => {
                parts.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    parts
}

impl Contacts {
    /// Each header is the raw value of one To, Cc or Bcc header. The address `me` is dropped.
    pub fn from_headers(headers: impl IntoIterator<Item = String>, me: &str) -> Contacts {
        let me = me.trim().to_lowercase();
        let mut by_email: HashMap<String, Entry> = HashMap::new();
        for header in headers {
            for part in split_list(&header) {
                let (name, email) = parse_address(part);
                let key = email.to_lowercase();
                if !email.contains('@') || key == me {
                    continue;
                }
                let entry = by_email.entry(key).or_insert_with(|| Entry {
                    name: String::new(),
                    email,
                    count: 0,
                });
                if entry.name.is_empty() {
                    entry.name = name;
                }
                entry.count += 1;
            }
        }
        Contacts {
            entries: RefCell::new(by_email.into_values().collect()),
            refreshed: Cell::new(None),
            checked: Cell::new(None),
        }
    }

    pub fn refreshed(&self) -> Option<u64> {
        self.refreshed.get()
    }

    /// The book reaches `refreshed` now, and a refresh ran at `checked`.
    pub fn set_refreshed(&self, refreshed: u64, checked: u64) {
        self.refreshed.set(Some(refreshed));
        self.checked.set(Some(checked));
    }

    /// The first build, or a refresh, is due once a day.
    pub fn due(&self, now: u64) -> bool {
        self.checked
            .get()
            .or(self.refreshed.get())
            .is_none_or(|at| now.saturating_sub(at) >= REFRESH_SECONDS)
    }

    /// Add the contacts of newer mail. Counts add up, and a name fills a gap.
    pub fn merge(&self, newer: Contacts) {
        let mut entries = self.entries.borrow_mut();
        for new in newer.entries.into_inner() {
            match entries
                .iter_mut()
                .find(|entry| entry.email.eq_ignore_ascii_case(&new.email))
            {
                Some(entry) => {
                    entry.count += new.count;
                    if entry.name.is_empty() {
                        entry.name = new.name;
                    }
                }
                None => entries.push(new),
            }
        }
    }

    pub fn load() -> Option<Contacts> {
        Self::load_from(&path()?)
    }

    fn load_from(path: &Path) -> Option<Contacts> {
        let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        Some(Contacts {
            entries: RefCell::new(saved.entries),
            refreshed: Cell::new(saved.refreshed),
            checked: Cell::new(saved.checked),
        })
    }

    pub fn save(&self) {
        if let Some(path) = path() {
            self.save_to(&path);
        }
    }

    fn save_to(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let saved = serde_json::json!({
            "refreshed": self.refreshed.get(),
            "checked": self.checked.get(),
            "entries": &*self.entries.borrow(),
        });
        if let Ok(bytes) = serde_json::to_vec(&saved) {
            let _ = std::fs::write(path, bytes);
        }
    }

    pub fn delete() {
        if let Some(path) = path() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Contacts whose email, email domain or a word of the name starts with `query`.
    /// A match on the start of the email or the name comes first, then the more frequent
    /// address, then the email.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Contact> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let entries = self.entries.borrow();
        let mut hits: Vec<(bool, &Entry, String)> = Vec::new();
        for entry in entries.iter() {
            let email = entry.email.to_lowercase();
            let name = entry.name.to_lowercase();
            let domain = email.split_once('@').map_or("", |(_, domain)| domain);
            let best = email.starts_with(&query) || name.starts_with(&query);
            let other = domain.starts_with(&query)
                || name
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word.starts_with(&query));
            if best || other {
                hits.push((best, entry, email));
            }
        }
        hits.sort_by(|a, b| {
            (!a.0, std::cmp::Reverse(a.1.count), &a.2).cmp(&(
                !b.0,
                std::cmp::Reverse(b.1.count),
                &b.2,
            ))
        });
        hits.into_iter()
            .take(limit)
            .map(|(_, entry, _)| Contact {
                name: entry.name.clone(),
                email: entry.email.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contacts(headers: &[&str], me: &str) -> Contacts {
        Contacts::from_headers(headers.iter().map(|h| h.to_string()), me)
    }

    fn emails(found: Vec<Contact>) -> Vec<String> {
        found.into_iter().map(|c| c.email).collect()
    }

    #[test]
    fn parses_quoted_commas_and_bare_addresses() {
        let book = contacts(
            &["\"Lee, Ann\" <ann@example.com>, bob@example.com, Cy <cy@example.com>"],
            "me@example.com",
        );
        assert_eq!(
            book.search("ann", 10),
            [Contact {
                name: "Lee, Ann".into(),
                email: "ann@example.com".into()
            }]
        );
        assert_eq!(book.search("bob", 10)[0].name, "");
        assert_eq!(emails(book.search("c", 10)), ["cy@example.com"]);
        assert_eq!(book.entries.borrow().len(), 3);
    }

    #[test]
    fn merges_duplicates_by_lowercase_email() {
        let book = contacts(
            &[
                "ann@example.com",
                "Ann Lee <ANN@example.com>",
                "\"Other Name\" <ann@example.com>",
            ],
            "me@example.com",
        );
        assert_eq!(book.entries.borrow().len(), 1);
        assert_eq!(book.entries.borrow()[0].count, 3);
        assert_eq!(book.entries.borrow()[0].name, "Ann Lee");
        assert_eq!(book.entries.borrow()[0].email, "ann@example.com");
    }

    #[test]
    fn drops_the_own_address() {
        let book = contacts(&["Me <Me@Example.com>, ann@example.com"], "me@example.com");
        assert_eq!(emails(book.search("me", 10)), Vec::<String>::new());
        assert_eq!(emails(book.search("ann", 10)), ["ann@example.com"]);
    }

    #[test]
    fn ranks_prefix_matches_then_frequency_then_email() {
        let book = contacts(
            &[
                "Zed Mark <zed@mark.example.org>",
                "Marta Kay <zz@example.com>",
                "mark@example.com",
                "Bo <mark2@example.com>",
                "Bo <mark2@example.com>",
                "Al Smark <al@smark.example.net>",
                "Al Smark <al@smark.example.net>",
                "Al Smark <al@smark.example.net>",
            ],
            "me@example.com",
        );
        // The first three start with the query in the email or the first name. They sort by
        // count, then by email. Zed matches on the second name word and comes last.
        assert_eq!(
            emails(book.search("MAR", 10)),
            [
                "mark2@example.com",
                "mark@example.com",
                "zz@example.com",
                "zed@mark.example.org",
            ]
        );
        assert_eq!(emails(book.search("mar", 2)).len(), 2);
        assert!(book.search("", 10).is_empty());
        // Domain prefix.
        assert_eq!(emails(book.search("smark", 10)), ["al@smark.example.net"]);
    }

    #[test]
    fn saves_and_loads_the_book() {
        let dir = std::env::temp_dir().join(format!("fax-contacts-{}", now()));
        let file = dir.join("contacts.json");
        let book = contacts(
            &["Ann Lee <ann@example.com>, bob@example.com"],
            "me@example.com",
        );
        book.set_refreshed(1_700_000_000, 1_700_000_500);
        book.save_to(&file);
        let loaded = Contacts::load_from(&file).expect("a saved book");
        assert_eq!(loaded.refreshed(), Some(1_700_000_000));
        assert!(!loaded.due(1_700_000_500 + REFRESH_SECONDS - 1));
        assert_eq!(emails(loaded.search("ann", 10)), ["ann@example.com"]);
        assert_eq!(loaded.search("ann", 10)[0].name, "Ann Lee");
        assert_eq!(emails(loaded.search("bob", 10)), ["bob@example.com"]);
        // A file that is not a book is no book.
        std::fs::write(&file, "{").unwrap();
        assert!(Contacts::load_from(&file).is_none());
        assert!(Contacts::load_from(&dir.join("missing.json")).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn merges_newer_mail_into_the_book() {
        let book = contacts(&["bob@example.com", "ann@example.com"], "me@example.com");
        book.merge(contacts(
            &[
                "Bob Ray <BOB@example.com>",
                "cy@example.com",
                "me@example.com",
            ],
            "me@example.com",
        ));
        let entries = book.entries.borrow();
        let bob = entries
            .iter()
            .find(|e| e.email == "bob@example.com")
            .unwrap();
        assert_eq!((bob.count, bob.name.as_str()), (2, "Bob Ray"));
        assert_eq!(entries.len(), 3);
        drop(entries);
        assert_eq!(emails(book.search("cy", 10)), ["cy@example.com"]);
        // The new mail ranks the address higher.
        assert_eq!(emails(book.search("b", 10)), ["bob@example.com"]);
    }

    #[test]
    fn refreshes_at_most_once_a_day() {
        let book = contacts(&["ann@example.com"], "me@example.com");
        assert!(book.due(5_000_000), "a book that never refreshed is due");
        book.set_refreshed(1_000_000, 1_000_000);
        assert!(!book.due(1_000_000));
        assert!(!book.due(1_000_000 + REFRESH_SECONDS - 1));
        assert!(book.due(1_000_000 + REFRESH_SECONDS));
        // A clock that went back does not make it due.
        assert!(!book.due(10));
    }

    #[test]
    fn a_refresh_that_is_behind_still_waits_for_the_next_day() {
        let book = contacts(&["ann@example.com"], "me@example.com");
        // The refresh ran now, but it read only the mail up to an older time.
        book.set_refreshed(1_000_000, 5_000_000);
        assert_eq!(book.refreshed(), Some(1_000_000));
        assert!(!book.due(5_000_000 + REFRESH_SECONDS - 1));
        assert!(book.due(5_000_000 + REFRESH_SECONDS));
    }
}
