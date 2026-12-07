//! Fax signatures and the default signature of each send-as address.
//!
//! A Gmail signature is the signature of a send-as address from
//! `settings.sendAs.list`. Fax cannot change it. A Fax signature is a signature
//! that the user makes in Fax. The Gmail API has no place for it, so it is on this
//! Mac only, in `signatures.json` next to the configuration, as `templates.json`.
//! The file also keeps the default signature of each address for new messages and
//! for answers, and the place of the signature in an answer.
//!
//! A signature is HTML. It goes into the editor through the clean step of a paste,
//! so a signature runs no script.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use gpui_kit::Global;
use serde::{Deserialize, Serialize};

use crate::gmail::Alias;
use crate::signature::Signature;

/// The longest name, in characters.
const MAX_NAME: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaxSignature {
    /// A random id. The defaults use it, so a rename keeps them.
    pub id: String,
    pub name: String,
    /// The HTML part of the mail form of the editor.
    pub html: String,
}

/// A signature of the menu and of the defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Choice {
    None,
    /// The Gmail signature of this address. An empty address is the signature of
    /// the account while Fax has no send-as addresses.
    Gmail(String),
    /// The Fax signature with this id.
    Fax(String),
}

impl Choice {
    /// The key in the file and in the editor: `none`, `gmail:<address>` or
    /// `fax:<id>`.
    pub fn key(&self) -> String {
        match self {
            Choice::None => "none".into(),
            Choice::Gmail(email) => format!("gmail:{email}"),
            Choice::Fax(id) => format!("fax:{id}"),
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        match key.split_once(':') {
            None if key == "none" => Some(Choice::None),
            Some(("gmail", email)) => Some(Choice::Gmail(email.to_string())),
            Some(("fax", id)) if !id.is_empty() => Some(Choice::Fax(id.to_string())),
            _ => None,
        }
    }
}

impl From<Choice> for String {
    fn from(choice: Choice) -> Self {
        choice.key()
    }
}

impl TryFrom<String> for Choice {
    type Error = String;

    fn try_from(key: String) -> Result<Self, String> {
        Choice::parse(&key).ok_or_else(|| format!("not a signature: {key}"))
    }
}

/// The kind of message that a default is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    New,
    /// A reply, a reply all and a forward.
    Reply,
}

/// The defaults of one address. A missing value is the Gmail signature of the
/// address.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new: Option<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<Choice>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    #[serde(default)]
    signatures: Vec<FaxSignature>,
    /// The defaults of each address, in lower case.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    defaults: BTreeMap<String, Defaults>,
    /// The signature goes below the quote of an answer.
    #[serde(default)]
    below_quote: bool,
}

/// The Fax signatures in the order of their names, the defaults and the place of
/// the signature. Without a path, as in demo mode, in a capture and in tests,
/// nothing goes to disk.
#[derive(Default)]
pub struct Signatures {
    data: Data,
    path: Option<PathBuf>,
    /// The file did not parse. Fax does not write over it.
    broken: bool,
}

impl Global for Signatures {}

impl Signatures {
    /// The signatures of the user. A test build and a capture get a store without
    /// a path, so that they cannot read or write the file of the user.
    pub fn load() -> Self {
        if cfg!(test) || crate::focus_guard::in_capture() {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("signatures.json"))
    }

    fn load_from(path: PathBuf) -> Self {
        let mut store = Self {
            path: Some(path.clone()),
            ..Self::default()
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Data>(&bytes) {
                Ok(data) => store.data = data,
                Err(_) => {
                    eprintln!("fax: signatures.json does not parse. Fax does not change it.");
                    store.broken = true;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => store.broken = true,
        }
        store.sort();
        store
    }

    /// A store in memory with these signatures, for demo mode and scenes.
    pub fn with(signatures: Vec<FaxSignature>) -> Self {
        let mut store = Self::default();
        store.data.signatures = signatures;
        store.sort();
        store
    }

    pub fn list(&self) -> &[FaxSignature] {
        &self.data.signatures
    }

    pub fn get(&self, id: &str) -> Option<&FaxSignature> {
        self.data.signatures.iter().find(|item| item.id == id)
    }

    /// Add a signature. It gives its id, or the reason when it cannot.
    pub fn add(&mut self, name: &str, html: &str) -> Result<String, String> {
        let name = self.check(name, html, None)?;
        let id = format!("{:016x}", rand::random::<u64>());
        self.data.signatures.push(FaxSignature {
            id: id.clone(),
            name,
            html: html.to_string(),
        });
        self.changed()?;
        Ok(id)
    }

    pub fn update(&mut self, id: &str, name: &str, html: &str) -> Result<(), String> {
        let name = self.check(name, html, Some(id))?;
        let Some(item) = self.data.signatures.iter_mut().find(|item| item.id == id) else {
            return Ok(());
        };
        item.name = name;
        item.html = html.to_string();
        self.changed()
    }

    /// Delete a signature. A default that used it is the Gmail signature again.
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.data.signatures.retain(|item| item.id != id);
        let gone = Some(Choice::Fax(id.to_string()));
        for defaults in self.data.defaults.values_mut() {
            for choice in [&mut defaults.new, &mut defaults.reply] {
                if *choice == gone {
                    *choice = None;
                }
            }
        }
        self.data.defaults.retain(|_, defaults| *defaults != Defaults::default());
        self.changed()
    }

    /// The default of `email` for `kind`: the choice of the user, or else the
    /// Gmail signature of the address. A deleted Fax signature counts as no choice.
    pub fn default_choice(&self, email: &str, kind: Use) -> Choice {
        let chosen = self.data.defaults.get(&email.to_lowercase()).and_then(|defaults| match kind {
            Use::New => defaults.new.clone(),
            Use::Reply => defaults.reply.clone(),
        });
        match chosen {
            Some(Choice::Fax(id)) if self.get(&id).is_none() => Choice::Gmail(email.to_string()),
            Some(choice) => choice,
            None => Choice::Gmail(email.to_string()),
        }
    }

    pub fn set_default(&mut self, email: &str, kind: Use, choice: Choice) -> Result<(), String> {
        let email = email.to_lowercase();
        // The Gmail signature of the address is the default, so the file does not keep it.
        let value = (choice != Choice::Gmail(email.clone())).then_some(choice);
        let defaults = self.data.defaults.entry(email.clone()).or_default();
        match kind {
            Use::New => defaults.new = value,
            Use::Reply => defaults.reply = value,
        }
        if *defaults == Defaults::default() {
            self.data.defaults.remove(&email);
        }
        self.save()
    }

    pub fn below_quote(&self) -> bool {
        self.data.below_quote
    }

    pub fn set_below_quote(&mut self, on: bool) -> Result<(), String> {
        self.data.below_quote = on;
        self.save()
    }

    /// The signature of `choice`, with its key. `gmail` gives the HTML of the Gmail
    /// signature of an address.
    pub fn signature(&self, choice: &Choice, gmail: impl Fn(&str) -> Option<String>) -> Option<Signature> {
        let html = match choice {
            Choice::None => return None,
            Choice::Gmail(email) => gmail(email)?,
            Choice::Fax(id) => self.get(id)?.html.clone(),
        };
        Some(Signature::new(html).keyed(choice.key()))
    }

    /// The trimmed name, when no other signature has it, and a body that can go into
    /// a mail.
    fn check(&self, name: &str, html: &str, except: Option<&str>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name".into());
        }
        if name.chars().count() > MAX_NAME {
            return Err(format!("The name is longer than {MAX_NAME} characters"));
        }
        let taken = self
            .data
            .signatures
            .iter()
            .any(|item| Some(item.id.as_str()) != except && item.name.eq_ignore_ascii_case(name));
        if taken {
            return Err("A signature has this name".into());
        }
        if html.trim().is_empty() {
            return Err("The signature has no text".into());
        }
        // Fax does not upload images. An image of a signature is a link that each
        // mail client loads.
        if html.to_ascii_lowercase().contains("src=\"data:") {
            return Err("An image in a signature must be an https: link".into());
        }
        Ok(name.to_string())
    }

    fn sort(&mut self) {
        self.data.signatures.sort_by_key(|item| item.name.to_lowercase());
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
            return Err("signatures.json is not readable, so Fax keeps the change in memory only".into());
        }
        let not_saved = |error: std::io::Error| format!("The signatures were not saved: {error}");
        let bytes = serde_json::to_vec_pretty(&self.data).map_err(|error| error.to_string())?;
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

/// The Gmail signature of `email`: the signature of its send-as address. Without
/// send-as addresses, `account` is the signature of each address.
pub fn gmail_html(aliases: &[Alias], account: Option<&Signature>, email: &str) -> Option<String> {
    if aliases.is_empty() {
        return account.map(|signature| signature.html.clone());
    }
    crate::ui::from::find(aliases, email).and_then(|alias| alias.signature.clone())
}

/// The default signature of a message from `email` (`None` while Fax has no
/// send-as addresses), with its key.
pub fn default_for(
    store: Option<&Signatures>,
    aliases: &[Alias],
    account: Option<&Signature>,
    email: Option<&str>,
    kind: Use,
) -> Option<Signature> {
    let gmail = |email: &str| gmail_html(aliases, account, email);
    let email = email.filter(|_| !aliases.is_empty()).unwrap_or_default();
    match store {
        Some(store) => store.signature(&store.default_choice(email, kind), gmail),
        None => Signatures::default().signature(&Choice::Gmail(email.to_string()), gmail),
    }
}

/// A row of the signature menu.
#[derive(Clone)]
pub struct Item {
    pub key: String,
    pub name: String,
    /// "Gmail" with the address, or "Fax".
    pub detail: String,
    pub signature: Option<Signature>,
}

/// The rows of the menu: "No signature", the Gmail signatures and the Fax
/// signatures.
pub fn items(store: Option<&Signatures>, aliases: &[Alias], account: Option<&Signature>) -> Vec<Item> {
    let mut items = vec![Item {
        key: Choice::None.key(),
        name: "No signature".into(),
        detail: String::new(),
        signature: None,
    }];
    let gmail = |email: &str, name: String, detail: String| {
        let choice = Choice::Gmail(email.to_string());
        let signature = gmail_html(aliases, account, email).map(|html| Signature::new(html).keyed(choice.key()))?;
        Some(Item {
            key: choice.key(),
            name,
            detail,
            signature: Some(signature),
        })
    };
    if aliases.is_empty() {
        items.extend(gmail("", "Gmail signature".into(), "Gmail".into()));
    }
    for alias in aliases {
        let name = if alias.name.is_empty() { alias.email.clone() } else { alias.name.clone() };
        items.extend(gmail(&alias.email, name, format!("Gmail · {}", alias.email)));
    }
    for item in store.map(Signatures::list).unwrap_or_default() {
        let choice = Choice::Fax(item.id.clone());
        items.push(Item {
            key: choice.key(),
            name: item.name.clone(),
            detail: "Fax".into(),
            signature: Some(Signature::new(item.html.clone()).keyed(choice.key())),
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// An empty directory of its own for each test.
    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-signatures-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(store: &Signatures) -> Vec<&str> {
        store.list().iter().map(|item| item.name.as_str()).collect()
    }

    fn alias(email: &str, signature: Option<&str>) -> Alias {
        Alias {
            email: email.into(),
            name: String::new(),
            reply_to: None,
            signature: signature.map(Into::into),
            default: false,
            primary: false,
        }
    }

    #[test]
    fn a_test_build_has_no_file() {
        assert!(Signatures::load().path.is_none());
    }

    #[test]
    fn the_key_of_a_choice_goes_back_to_the_choice() {
        for choice in [Choice::None, Choice::Gmail("a@example.com".into()), Choice::Gmail(String::new()), Choice::Fax("00ff".into())] {
            assert_eq!(Choice::parse(&choice.key()), Some(choice));
        }
        for bad in ["", "fax:", "other:x", "gmail"] {
            assert_eq!(Choice::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn saves_with_mode_0600_and_loads_in_the_order_of_the_names() {
        let file = directory("save").join("data/signatures.json");
        let mut store = Signatures::load_from(file.clone());
        assert!(store.list().is_empty());
        let long = store.add("Long", "<p>Ann Lee<br>Example Ltd.</p>").unwrap();
        let short = store.add("  short  ", "<p>Ann</p>").unwrap();
        assert_eq!(names(&store), ["Long", "short"]);
        store.set_default("Ann@example.com", Use::Reply, Choice::Fax(short.clone())).unwrap();
        store.set_below_quote(true).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!file.with_extension("json.new").exists());

        let mut loaded = Signatures::load_from(file.clone());
        assert_eq!(loaded.get(&long).unwrap().html, "<p>Ann Lee<br>Example Ltd.</p>");
        assert!(loaded.below_quote());
        assert_eq!(loaded.default_choice("ann@example.com", Use::Reply), Choice::Fax(short.clone()));
        loaded.update(&long, "Zebra", "<p>Ann Lee</p>").unwrap();
        let loaded = Signatures::load_from(file);
        assert_eq!(names(&loaded), ["short", "Zebra"]);
        assert_eq!(loaded.get(&long).unwrap().html, "<p>Ann Lee</p>");
    }

    #[test]
    fn a_broken_file_stays_as_it_is() {
        let file = directory("broken").join("signatures.json");
        std::fs::write(&file, b"{ not json").unwrap();
        let mut store = Signatures::load_from(file.clone());
        assert!(store.list().is_empty());
        assert!(store.add("Short", "<p>Ann</p>").is_err());
        assert!(store.set_below_quote(true).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ not json");
        // The change stays in memory.
        assert_eq!(names(&store), ["Short"]);
        assert!(store.below_quote());
    }

    #[test]
    fn refuses_empty_and_taken_names_an_empty_body_and_data_images() {
        let mut store = Signatures::default();
        store.add("Short", "<p>Ann</p>").unwrap();
        assert_eq!(store.add(" ", "<p>x</p>"), Err("Type a name".into()));
        assert_eq!(store.add("short", "<p>x</p>"), Err("A signature has this name".into()));
        assert!(store.add(&"n".repeat(101), "<p>x</p>").is_err());
        assert_eq!(store.add("Empty", " "), Err("The signature has no text".into()));
        assert!(store.add("Logo", "<p><img src=\"data:image/png;base64,AAAA\" alt=\"\"></p>").is_err());
        assert!(store.add("Logo", "<p><img src=\"https://example.com/logo.png\" alt=\"\"></p>").is_ok());
    }

    #[test]
    fn the_defaults_of_each_address_and_each_kind() {
        let mut store = Signatures::default();
        let long = store.add("Long", "<p>Long</p>").unwrap();
        let short = store.add("Short", "<p>Short</p>").unwrap();
        // Nothing chosen: the Gmail signature of the address, for both kinds.
        for kind in [Use::New, Use::Reply] {
            assert_eq!(store.default_choice("ann@example.com", kind), Choice::Gmail("ann@example.com".into()));
        }
        store.set_default("ann@example.com", Use::New, Choice::Fax(long.clone())).unwrap();
        store.set_default("ann@example.com", Use::Reply, Choice::Fax(short.clone())).unwrap();
        store.set_default("team@example.com", Use::Reply, Choice::None).unwrap();
        assert_eq!(store.default_choice("ANN@example.com", Use::New), Choice::Fax(long.clone()));
        assert_eq!(store.default_choice("ann@example.com", Use::Reply), Choice::Fax(short.clone()));
        assert_eq!(store.default_choice("team@example.com", Use::New), Choice::Gmail("team@example.com".into()));
        assert_eq!(store.default_choice("team@example.com", Use::Reply), Choice::None);
        // A delete makes the default the Gmail signature again.
        store.remove(&short).unwrap();
        assert_eq!(store.default_choice("ann@example.com", Use::Reply), Choice::Gmail("ann@example.com".into()));
        // The Gmail signature of the address is not kept as a choice.
        store.set_default("ann@example.com", Use::New, Choice::Gmail("ann@example.com".into())).unwrap();
        assert_eq!(store.data.defaults.keys().collect::<Vec<_>>(), ["team@example.com"]);
    }

    #[test]
    fn resolves_the_default_signature_with_its_key() {
        let mut store = Signatures::default();
        let short = store.add("Short", "<p>Short</p>").unwrap();
        store.set_default("billing@example.com", Use::Reply, Choice::Fax(short.clone())).unwrap();
        let aliases = [alias("me@example.com", Some("<p>Me</p>")), alias("billing@example.com", Some("<p>Billing</p>"))];
        let resolve = |email: Option<&str>, kind| default_for(Some(&store), &aliases, None, email, kind);
        let new = resolve(Some("billing@example.com"), Use::New).unwrap();
        assert_eq!((new.html.as_str(), new.key.as_str()), ("<p>Billing</p>", "gmail:billing@example.com"));
        let reply = resolve(Some("billing@example.com"), Use::Reply).unwrap();
        assert_eq!((reply.html.as_str(), reply.text.as_str()), ("<p>Short</p>", "Short"));
        assert_eq!(reply.key, format!("fax:{short}"));
        // Without send-as addresses: the signature of the account.
        let account = Signature::new("<p>Account</p>".into());
        let fallback = default_for(Some(&store), &[], Some(&account), Some("billing@example.com"), Use::Reply).unwrap();
        assert_eq!((fallback.html.as_str(), fallback.key.as_str()), ("<p>Account</p>", "gmail:"));
        assert!(default_for(None, &[], None, None, Use::New).is_none());
    }

    #[test]
    fn the_menu_has_no_signature_the_gmail_and_the_fax_signatures() {
        let store = Signatures::with(vec![FaxSignature {
            id: "1".into(),
            name: "Short".into(),
            html: "<p>Short</p>".into(),
        }]);
        let aliases = [alias("me@example.com", Some("<p>Me</p>")), alias("team@example.com", None)];
        let keys = |items: Vec<Item>| items.into_iter().map(|item| item.key).collect::<Vec<_>>();
        assert_eq!(keys(items(Some(&store), &aliases, None)), ["none", "gmail:me@example.com", "fax:1"]);
        let account = Signature::new("<p>Account</p>".into());
        assert_eq!(keys(items(None, &[], Some(&account))), ["none", "gmail:"]);
    }
}
