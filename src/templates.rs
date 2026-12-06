//! Templates: texts that the user saves and inserts into a message. The Gmail API
//! has no method for templates, so they are on this Mac only, in
//! `templates.json` next to the configuration. They are not mail of the account,
//! so a sign-out keeps them.
//!
//! The body is Markdown, as the editor reads it. It goes into the editor through
//! the clean step of a paste, so a template runs no script.
//!
//! A template can also keep the subject of a new message. A template without a
//! subject has no "subject" key in the file, as before the subject was added.

use std::io::Write;
use std::path::PathBuf;

use gpui_kit::Global;
use serde::{Deserialize, Serialize};

/// The longest name, in characters.
const MAX_NAME: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub name: String,
    /// The subject for a new message. It is empty when the template has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    /// Markdown.
    pub body: String,
}

/// The templates, in the order of their names. Without a path, as in demo mode, in a
/// capture and in tests, nothing goes to disk.
#[derive(Default)]
pub struct Templates {
    items: Vec<Template>,
    path: Option<PathBuf>,
    /// The file did not parse. Fax does not write over it.
    broken: bool,
}

impl Global for Templates {}

impl Templates {
    /// The templates of the user. A test build and a capture get a store without a
    /// path, so that they cannot read or write the file of the user.
    pub fn load() -> Self {
        if cfg!(test) || crate::focus_guard::in_capture() {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("templates.json"))
    }

    fn load_from(path: PathBuf) -> Self {
        let mut store = Self {
            path: Some(path.clone()),
            ..Self::default()
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<Template>>(&bytes) {
                Ok(items) => store.items = items,
                Err(_) => {
                    eprintln!("fax: templates.json does not parse. Fax does not change it.");
                    store.broken = true;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => store.broken = true,
        }
        store.sort();
        store
    }

    /// A store in memory with these templates, for demo mode.
    pub fn with(items: Vec<Template>) -> Self {
        let mut store = Self {
            items,
            ..Self::default()
        };
        store.sort();
        store
    }

    pub fn get(&self, index: usize) -> Option<&Template> {
        self.items.get(index)
    }

    /// The indexes of the templates whose name contains `filter`, in any case.
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        let filter = filter.trim().to_lowercase();
        (0..self.items.len())
            .filter(|&index| self.items[index].name.to_lowercase().contains(&filter))
            .collect()
    }

    /// Add a template. It gives the reason when it cannot.
    pub fn add(&mut self, name: &str, subject: &str, body: &str) -> Result<(), String> {
        let name = self.check_name(name, None)?;
        if body.trim().is_empty() {
            return Err("The message has no text to save".into());
        }
        self.items.push(Template {
            name,
            subject: subject.trim().to_string(),
            body: body.to_string(),
        });
        self.changed()
    }

    pub fn rename(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = self.check_name(name, Some(index))?;
        let Some(item) = self.items.get_mut(index) else {
            return Ok(());
        };
        item.name = name;
        self.changed()
    }

    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        if index >= self.items.len() {
            return Ok(());
        }
        self.items.remove(index);
        self.changed()
    }

    /// The trimmed name, when no other template has it.
    fn check_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name".into());
        }
        if name.chars().count() > MAX_NAME {
            return Err(format!("The name is longer than {MAX_NAME} characters"));
        }
        let taken = self
            .items
            .iter()
            .enumerate()
            .any(|(index, item)| Some(index) != except && item.name.eq_ignore_ascii_case(name));
        if taken {
            return Err("A template has this name".into());
        }
        Ok(name.to_string())
    }

    fn sort(&mut self) {
        self.items.sort_by_key(|item| item.name.to_lowercase());
    }

    fn changed(&mut self) -> Result<(), String> {
        self.sort();
        self.save()
    }

    /// Write to a new file with mode 0600, then rename it, so that a crash during the
    /// write keeps the last complete file.
    fn save(&self) -> Result<(), String> {
        use std::os::unix::fs::OpenOptionsExt;

        let Some(path) = &self.path else {
            return Ok(());
        };
        if self.broken {
            return Err("templates.json is not readable, so Fax keeps the change in memory only".into());
        }
        let not_saved = |error: std::io::Error| format!("The templates were not saved: {error}");
        let bytes = serde_json::to_vec_pretty(&self.items).map_err(|error| error.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(not_saved)?;
        }
        let temporary = path.with_extension("json.new");
        let _ = std::fs::remove_file(&temporary);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(not_saved)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// An empty directory of its own for each test.
    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-templates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(store: &Templates) -> Vec<&str> {
        store.items.iter().map(|item| item.name.as_str()).collect()
    }

    #[test]
    fn a_test_build_has_no_file() {
        let store = Templates::load();
        assert!(store.path.is_none());
    }

    #[test]
    fn saves_with_mode_0600_and_loads_in_the_order_of_the_names() {
        let file = directory("save").join("data/templates.json");
        let mut store = Templates::load_from(file.clone());
        assert!(store.items.is_empty());
        store.add("Thanks", "", "Thanks, **Ann**.").unwrap();
        store.add("  away  ", "", "I am away until Monday.").unwrap();
        assert_eq!(names(&store), ["away", "Thanks"]);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!file.with_extension("json.new").exists());

        let mut loaded = Templates::load_from(file.clone());
        assert_eq!(loaded.get(1).unwrap().body, "Thanks, **Ann**.");
        loaded.rename(1, "Zebra").unwrap();
        loaded.remove(0).unwrap();
        let loaded = Templates::load_from(file);
        assert_eq!(names(&loaded), ["Zebra"]);
    }

    #[test]
    fn loads_a_file_without_subjects_and_keeps_its_format() {
        let file = directory("subject").join("templates.json");
        std::fs::write(&file, br#"[{ "name": "Thanks", "body": "Thanks." }]"#).unwrap();
        let mut store = Templates::load_from(file.clone());
        assert_eq!(
            store.get(0),
            Some(&Template {
                name: "Thanks".into(),
                subject: String::new(),
                body: "Thanks.".into(),
            })
        );
        store.add("Invoice", "  Invoice 2318 is due  ", "Due on Friday.").unwrap();
        store.add("Away", " ", "I am away.").unwrap();
        // A template without a subject has no "subject" key, as in the old format.
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(json[0], serde_json::json!({ "name": "Away", "body": "I am away." }));
        assert_eq!(json[2], serde_json::json!({ "name": "Thanks", "body": "Thanks." }));
        let loaded = Templates::load_from(file);
        assert_eq!(loaded.get(1).unwrap().subject, "Invoice 2318 is due");
        assert_eq!(loaded.get(2).unwrap().subject, "");
    }

    #[test]
    fn refuses_empty_and_taken_names_and_an_empty_body() {
        let mut store = Templates::with(vec![Template {
            name: "Thanks".into(),
            subject: String::new(),
            body: "Thanks.".into(),
        }]);
        assert_eq!(store.add(" ", "", "x"), Err("Type a name".into()));
        assert_eq!(store.add("thanks", "", "x"), Err("A template has this name".into()));
        assert!(store.add(&"n".repeat(101), "", "x").is_err());
        assert_eq!(store.add("Empty", "Subject", " \n "), Err("The message has no text to save".into()));
        // A template can keep its own name in another case.
        store.rename(0, "THANKS").unwrap();
        assert_eq!(names(&store), ["THANKS"]);
    }

    #[test]
    fn a_broken_file_stays_as_it_is() {
        let file = directory("broken").join("templates.json");
        std::fs::write(&file, b"{ not json").unwrap();
        let mut store = Templates::load_from(file.clone());
        assert!(store.items.is_empty());
        assert!(store.add("Thanks", "", "Thanks.").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ not json");
        // The change stays in memory.
        assert_eq!(names(&store), ["Thanks"]);
    }

    #[test]
    fn the_filter_matches_names_in_any_case() {
        let store = Templates::with(
            ["Out of office", "Invoice reminder", "Thanks"]
                .map(|name| Template {
                    name: name.into(),
                    subject: String::new(),
                    body: "x".into(),
                })
                .to_vec(),
        );
        let found = |filter: &str| -> Vec<&str> {
            store.matching(filter).into_iter().map(|i| store.items[i].name.as_str()).collect()
        };
        assert_eq!(found(""), ["Invoice reminder", "Out of office", "Thanks"]);
        assert_eq!(found(" OF"), ["Out of office"]);
        assert_eq!(found("in"), ["Invoice reminder"]);
        assert!(found("zz").is_empty());
    }
}
