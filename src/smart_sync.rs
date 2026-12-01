//! Sync of smart filters across machines, through records in the Gmail account
//! of the user. It is off by default.
//!
//! A record is one message that Fax puts into the mailbox with `messages.insert`.
//! It has the user label `Fax/Smart filters` and no other label. Its body is a
//! short text for people and the JSON of the filters: names, descriptions,
//! example ids, actions and modes. It has no mail text.
//!
//! The label is for discovery only and gives no trust: a Gmail filter of the
//! user, the user, or another client can put it on any message. A message is a
//! candidate only if it has the label and parses strictly as a record. A machine
//! makes no remote revision active on its own. It shows each revision that it did
//! not write as a difference to its local filters, and the user accepts or
//! declines it. The `prev` ids and hashes only order the revisions and find two
//! heads. They give no trust either.
//!
//! When the records do not form one chain from the record that this machine
//! knows, when a candidate does not parse, or when the known record is missing,
//! Fax changes no setting, trashes no message and writes no record. Fax trashes
//! only a record that this machine wrote or accepted and that a new record
//! replaces. Mail is trashed, never deleted.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::gmail::{Gmail, INBOX, SPAM, TRASH, drafts::DRAFT};
use crate::smart::{
    Actions, DESCRIPTION_CHARS, Example, MAX_EXAMPLES, MAX_FILTERS, Mode, NAME_CHARS, SmartFilter,
    clean,
};

/// The Gmail label of the records.
pub const LABEL: &str = "Fax/Smart filters";
const SUBJECT: &str = "Fax smart filters (settings, do not reply)";
/// Fax reads at most this number of candidates. More make the state unclear.
pub const MAX_RECORDS: usize = 5;
const BEGIN: &str = "-----BEGIN FAX RECORD-----";
const END: &str = "-----END FAX RECORD-----";
const VERSION: u32 = 1;

// ---- the record ----

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedExample {
    pub thread_id: String,
    pub message_id: String,
    pub matches: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedActions {
    pub label: Option<String>,
    pub star: bool,
    pub skip_inbox: bool,
    pub mark_read: bool,
}

/// A smart filter as a record has it: what the user set, and nothing that only
/// this machine knows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub examples: Vec<SharedExample>,
    pub actions: SharedActions,
    pub mode: Mode,
}

impl Shared {
    pub fn of(filter: &SmartFilter) -> Self {
        Self {
            id: filter.id,
            name: filter.name.clone(),
            description: filter.description.clone(),
            examples: filter
                .examples
                .iter()
                .map(|e| SharedExample {
                    thread_id: e.thread_id.clone(),
                    message_id: e.message_id.clone(),
                    matches: e.matches,
                })
                .collect(),
            actions: SharedActions {
                label: filter.actions.label.clone(),
                star: filter.actions.star,
                skip_inbox: filter.actions.skip_inbox,
                mark_read: filter.actions.mark_read,
            },
            mode: filter.mode,
        }
    }

    /// The filter can hide mail.
    pub fn hides(&self) -> bool {
        self.actions.skip_inbox || self.actions.mark_read
    }
}

pub fn shared(filters: &[SmartFilter]) -> Vec<Shared> {
    filters.iter().map(Shared::of).collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prev {
    pub id: String,
    pub hash: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub version: u32,
    /// Random, 32 hex digits.
    pub id: String,
    /// The records that this one replaces.
    pub prev: Vec<Prev>,
    /// Unix seconds.
    pub time: i64,
    pub filters: Vec<Shared>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A Gmail id: letters, digits, `_` and `-`.
fn plain_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn hash(json: &str) -> String {
    hex(&Sha256::digest(json.as_bytes()))
}

/// The record has the format and the limits of the local file.
fn check(record: &Record) -> Result<()> {
    let head = record.version == VERSION
        && is_hex(&record.id, 32)
        && record.prev.len() <= MAX_RECORDS
        && record
            .prev
            .iter()
            .all(|p| is_hex(&p.id, 32) && is_hex(&p.hash, 64))
        && record.filters.len() <= MAX_FILTERS;
    if !head {
        bail!("not a record of Fax");
    }
    let mut ids = HashSet::new();
    for filter in &record.filters {
        let fits = filter.id != 0
            && ids.insert(filter.id)
            && !filter.name.is_empty()
            && clean(&filter.name, NAME_CHARS) == filter.name
            && !filter.description.is_empty()
            && clean(&filter.description, DESCRIPTION_CHARS) == filter.description
            && filter.examples.len() <= MAX_EXAMPLES
            && filter
                .examples
                .iter()
                .all(|e| plain_id(&e.thread_id) && plain_id(&e.message_id))
            && filter.actions.label.as_deref().is_none_or(plain_id);
        if !fits {
            bail!("not a record of Fax");
        }
    }
    Ok(())
}

/// The body of the message of a record, and the hash of its JSON.
pub fn body(record: &Record) -> Result<(String, String)> {
    let json = serde_json::to_string(record)?;
    let text = format!(
        "This message holds the smart filters of Fax, so that Fax on your other Macs can \
         use them. Fax made it. It is not mail.\n\
         To remove it, turn off sync in Fax, or delete this message and the label \
         \"{LABEL}\" in Gmail.\n\n{BEGIN}\n{json}\n{END}\n"
    );
    Ok((text, hash(&json)))
}

/// A record and the hash of its JSON, only if the body parses strictly.
pub fn parse(body: &str) -> Result<(Record, String)> {
    let start = body.find(BEGIN).context("no record")? + BEGIN.len();
    let end = start + body[start..].find(END).context("no record")?;
    let json = body[start..end].trim();
    let record: Record = serde_json::from_str(json)?;
    check(&record)?;
    Ok((record, hash(json)))
}

// ---- the mailbox ----

/// A message with the label of the records.
#[derive(Clone, Debug)]
pub struct Stored {
    pub id: String,
    pub labels: Vec<String>,
    pub body: String,
}

/// The Gmail requests of the sync. The tests and demo mode use `MemoryBox`.
pub trait Mailbox {
    /// The ids of the messages with the label, without spam and trash.
    fn list(&self) -> Result<Vec<String>>;
    fn get(&self, id: &str) -> Result<Stored>;
    /// Put a new record into the mailbox, with the label. The result is its id.
    fn insert(&self, body: &str) -> Result<String>;
    /// Move a message to the trash. It deletes nothing.
    fn trash(&self, id: &str) -> Result<()>;
    fn delete_label(&self) -> Result<()>;
}

/// A record that a machine can read: a message with the label that parses.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub message: String,
    pub record: Record,
    pub hash: String,
}

/// A record that this machine knows: the last one that it wrote or accepted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub id: String,
    pub hash: String,
}

impl Known {
    pub fn of(candidate: &Candidate) -> Self {
        Self {
            id: candidate.record.id.clone(),
            hash: candidate.hash.clone(),
        }
    }
}

/// A record that this machine wrote or accepted, and its message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub id: String,
    pub message: String,
}

/// The sync state of this machine, in `smart_sync.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub known: Option<Known>,
    /// The filters of the known record, to find the local changes that are not
    /// written and the remote changes.
    #[serde(default)]
    pub base: Vec<Shared>,
    #[serde(default)]
    pub own: Vec<Own>,
    /// Messages that the user declined. Fax does not read them again.
    #[serde(default)]
    pub declined: Vec<String>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl SyncState {
    /// A test build gets a state without a path, so that no test can read, write or
    /// delete the file of the user.
    pub fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("smart_sync.json"))
    }

    /// A broken file gives sync off.
    pub fn load_from(path: PathBuf) -> Self {
        let mut state: Self = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        state.path = Some(path);
        state
    }

    /// Write to a temporary file, then rename it.
    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(bytes) = serde_json::to_vec(self) else {
            return;
        };
        let temporary = path.with_extension("json.tmp");
        if std::fs::write(&temporary, bytes).is_ok() {
            let _ = std::fs::rename(&temporary, path);
        }
    }

    /// Delete the file at sign-out. The state belongs to the account.
    pub fn delete(&self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Sync off, and no record known. The path stays.
    fn reset(&mut self) {
        *self = Self {
            path: self.path.take(),
            ..Self::default()
        };
    }
}

/// The candidates in the mailbox, and the messages with the label that do not
/// parse. A message in the inbox is not a candidate. Declined messages are left out.
pub fn read(mailbox: &dyn Mailbox, state: &mut SyncState) -> Result<(Vec<Candidate>, Vec<String>)> {
    let ids = mailbox.list()?;
    // A record that is not in the mailbox now cannot be trashed.
    state.own.retain(|own| ids.contains(&own.message));
    let (mut candidates, mut broken) = (Vec::new(), Vec::new());
    for (index, id) in ids.iter().enumerate() {
        if state.declined.contains(id) {
            continue;
        }
        if index >= MAX_RECORDS {
            broken.push(id.clone());
            continue;
        }
        let stored = mailbox.get(id)?;
        if stored
            .labels
            .iter()
            .any(|l| [INBOX, SPAM, TRASH, DRAFT].contains(&l.as_str()))
        {
            continue;
        }
        match parse(&stored.body) {
            Ok((record, hash)) => candidates.push(Candidate {
                message: id.clone(),
                record,
                hash,
            }),
            Err(_) => broken.push(id.clone()),
        }
    }
    Ok((candidates, broken))
}

/// What the candidates mean for this machine.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// No record, and none known: this machine can write the first.
    Nothing,
    /// The head is the known record.
    Same(Known),
    /// The head comes from this machine, after the known record.
    Mine(Candidate),
    /// One head that this machine did not write. The user must review it.
    Review(Candidate),
    /// Two heads, a candidate that does not parse, or the known record is
    /// missing. Fax changes nothing until the user decides.
    Unclear {
        candidates: Vec<Candidate>,
        broken: Vec<String>,
    },
}

/// The head descends from the known record: the record itself, or a record whose
/// `prev` has the id and the hash of the known record.
fn descends(head: &Candidate, by_id: &HashMap<&str, &Candidate>, known: &Known) -> bool {
    let (mut stack, mut seen) = (vec![head], HashSet::new());
    while let Some(candidate) = stack.pop() {
        if candidate.record.id == known.id {
            return candidate.hash == known.hash;
        }
        if !seen.insert(candidate.record.id.as_str()) {
            continue;
        }
        for prev in &candidate.record.prev {
            if prev.id == known.id && prev.hash == known.hash {
                return true;
            }
            stack.extend(by_id.get(prev.id.as_str()));
        }
    }
    false
}

pub fn assess(state: &SyncState, candidates: Vec<Candidate>, broken: Vec<String>) -> Found {
    let unclear =
        |candidates: Vec<Candidate>, broken: Vec<String>| Found::Unclear { candidates, broken };
    if !broken.is_empty() {
        return unclear(candidates, broken);
    }
    let by_id: HashMap<&str, &Candidate> = candidates
        .iter()
        .map(|c| (c.record.id.as_str(), c))
        .collect();
    // Two messages with one record id, or a `prev` whose hash is not the hash of
    // its record, do not form a chain.
    let links = by_id.len() == candidates.len()
        && candidates.iter().all(|c| {
            c.record.prev.iter().all(|p| {
                by_id
                    .get(p.id.as_str())
                    .is_none_or(|parent| parent.hash == p.hash)
            })
        });
    let heads: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| {
            !candidates
                .iter()
                .any(|other| other.record.prev.iter().any(|p| p.id == c.record.id))
        })
        .collect();
    let head = match (links, heads.as_slice()) {
        (true, [head]) => (*head).clone(),
        _ if candidates.is_empty() && state.known.is_none() => return Found::Nothing,
        _ => return unclear(candidates, broken),
    };
    let Some(known) = &state.known else {
        return Found::Review(head);
    };
    if head.record.id == known.id && head.hash == known.hash {
        return Found::Same(known.clone());
    }
    if !descends(&head, &by_id, known) {
        return unclear(candidates, broken);
    }
    if state.own.iter().any(|own| own.id == head.record.id) {
        Found::Mine(head)
    } else {
        Found::Review(head)
    }
}

// ---- the difference and the merge ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Here,
    There,
}

/// A filter that the record changed, against the base. `None` is no filter.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: u32,
    pub here: Option<Shared>,
    pub there: Option<Shared>,
    /// This machine changed the filter too, in another way. The user chooses.
    pub conflict: bool,
}

fn find(filters: &[Shared], id: u32) -> Option<&Shared> {
    filters.iter().find(|f| f.id == id)
}

/// The ids of `here`, then those of `there` that `here` does not have.
fn ids(here: &[Shared], there: &[Shared]) -> Vec<u32> {
    let mut ids: Vec<u32> = here.iter().map(|f| f.id).collect();
    ids.extend(
        there
            .iter()
            .map(|f| f.id)
            .filter(|id| find(here, *id).is_none()),
    );
    ids
}

/// The filters that the record `there` changed against `base`, the filters of the
/// record that this machine knows. A filter that only this machine changed is not
/// a change of the record.
pub fn changes(base: &[Shared], here: &[Shared], there: &[Shared]) -> Vec<Change> {
    ids(here, there)
        .into_iter()
        .filter_map(|id| {
            let (b, h, t) = (find(base, id), find(here, id), find(there, id));
            (h != t && t != b).then(|| Change {
                id,
                here: h.cloned(),
                there: t.cloned(),
                conflict: h != b,
            })
        })
        .collect()
}

/// The filters after the merge of `there`. A conflict needs a choice, else `None`.
pub fn merge(
    base: &[Shared],
    here: &[Shared],
    there: &[Shared],
    choices: &HashMap<u32, Side>,
) -> Option<Vec<Shared>> {
    let changes = changes(base, here, there);
    let mut merged = Vec::new();
    for id in ids(here, there) {
        let pick = match changes.iter().find(|c| c.id == id) {
            None => find(here, id).cloned(),
            Some(change) if !change.conflict => change.there.clone(),
            Some(change) => match choices.get(&id)? {
                Side::Here => change.here.clone(),
                Side::There => change.there.clone(),
            },
        };
        merged.extend(pick);
    }
    Some(merged)
}

/// The local filters after a merge. A filter that changed gets a new revision,
/// and a filter that got its hiding actions from the record waits for the user
/// to confirm them in the editor.
pub fn apply(local: &[SmartFilter], merged: &[Shared]) -> Vec<SmartFilter> {
    merged
        .iter()
        .map(|shared| {
            let old = local.iter().find(|f| f.id == shared.id);
            if let Some(old) = old.filter(|f| Shared::of(f) == *shared) {
                return old.clone();
            }
            let mut filter = old
                .cloned()
                .unwrap_or_else(|| SmartFilter::new(shared.id, &shared.name, &shared.description));
            let examples: Vec<Example> = shared
                .examples
                .iter()
                .map(|e| Example {
                    thread_id: e.thread_id.clone(),
                    message_id: e.message_id.clone(),
                    matches: e.matches,
                })
                .collect();
            if old.is_some()
                && (filter.description != shared.description || filter.examples != examples)
            {
                filter.revision += 1;
            }
            let actions = Actions {
                label: shared.actions.label.clone(),
                star: shared.actions.star,
                skip_inbox: shared.actions.skip_inbox,
                mark_read: shared.actions.mark_read,
            };
            filter.unconfirmed |= shared.hides() && old.is_none_or(|f| f.actions != actions);
            filter.name = shared.name.clone();
            filter.description = shared.description.clone();
            filter.examples = examples;
            filter.actions = actions;
            filter.mode = shared.mode;
            filter
        })
        .collect()
}

// ---- the steps ----

fn new_id() -> String {
    hex(&rand::random::<[u8; 16]>())
}

/// A new record with a random id that replaces `replaces`.
pub fn new_record(replaces: &[Known], time: i64, filters: Vec<Shared>) -> Record {
    Record {
        version: VERSION,
        id: new_id(),
        prev: replaces
            .iter()
            .map(|k| Prev {
                id: k.id.clone(),
                hash: k.hash.clone(),
            })
            .collect(),
        time,
        filters,
    }
}

/// Write the filters of this machine as a new record that replaces `replaces`.
/// Then trash the replaced records that this machine wrote or accepted.
pub fn write(
    mailbox: &dyn Mailbox,
    state: &mut SyncState,
    here: Vec<Shared>,
    replaces: &[Known],
    time: i64,
) -> Result<()> {
    let record = new_record(replaces, time, here.clone());
    let (text, hash) = body(&record)?;
    let message = mailbox.insert(&text)?;
    let mut own = vec![Own {
        id: record.id.clone(),
        message,
    }];
    for old in &state.own {
        let replaced = replaces.iter().any(|k| k.id == old.id);
        if !replaced || mailbox.trash(&old.message).is_err() {
            own.push(old.clone());
        }
    }
    state.own = own;
    state.known = Some(Known {
        id: record.id,
        hash,
    });
    state.base = here;
    Ok(())
}

/// What a sync step leaves for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Off,
    Synced,
    Review(Candidate),
    Unclear {
        candidates: Vec<Candidate>,
        broken: Vec<String>,
    },
}

/// Read the records. Write the local filters when this machine has the head and
/// changed them. Leave each other case to the user.
pub fn step(
    mailbox: &dyn Mailbox,
    state: &mut SyncState,
    here: Vec<Shared>,
    time: i64,
) -> Result<Outcome> {
    if !state.on {
        return Ok(Outcome::Off);
    }
    let (candidates, broken) = read(mailbox, state)?;
    match assess(state, candidates, broken) {
        Found::Nothing => write(mailbox, state, here, &[], time)?,
        Found::Same(known) => {
            if here != state.base {
                write(mailbox, state, here, &[known], time)?;
            }
        }
        Found::Mine(head) => {
            let known = Known::of(&head);
            state.known = Some(known.clone());
            state.base = head.record.filters;
            if here != state.base {
                write(mailbox, state, here, &[known], time)?;
            }
        }
        Found::Review(candidate) => return Ok(Outcome::Review(candidate)),
        Found::Unclear { candidates, broken } => {
            return Ok(Outcome::Unclear { candidates, broken });
        }
    }
    Ok(Outcome::Synced)
}

/// The user accepted `candidate`. The result is the filters of this machine after
/// the merge. When they differ from the record, or when the record is not after
/// the known record, Fax writes a new record that replaces both.
pub fn accept(
    mailbox: &dyn Mailbox,
    state: &mut SyncState,
    here: &[Shared],
    candidate: &Candidate,
    choices: &HashMap<u32, Side>,
    time: i64,
) -> Result<Vec<Shared>> {
    let merged = merge(&state.base, here, &candidate.record.filters, choices)
        .context("Choose a version for each filter that both Macs changed.")?;
    let accepted = Known::of(candidate);
    let follows = state.known.as_ref().is_none_or(|k| {
        candidate
            .record
            .prev
            .iter()
            .any(|p| p.id == k.id && p.hash == k.hash)
    });
    let mut replaces = vec![accepted.clone()];
    replaces.extend(state.known.clone().filter(|_| !follows));
    state.own.push(Own {
        id: candidate.record.id.clone(),
        message: candidate.message.clone(),
    });
    state.known = Some(accepted);
    state.base = candidate.record.filters.clone();
    if merged != candidate.record.filters || !follows {
        write(mailbox, state, merged.clone(), &replaces, time)?;
    }
    Ok(merged)
}

/// The user declined the message. Fax does not read it again, and does not trash it.
pub fn decline(state: &mut SyncState, message: &str) {
    if !state.declined.iter().any(|m| m == message) {
        state.declined.push(message.to_string());
    }
}

/// What "Turn off sync" does: the records that this machine wrote or accepted go
/// to the trash, and the label goes only when no other message has it.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnOff {
    pub trash: Vec<String>,
    pub delete_label: bool,
}

pub fn turn_off_plan(mailbox: &dyn Mailbox, state: &SyncState) -> Result<TurnOff> {
    let ids = mailbox.list()?;
    let trash: Vec<String> = ids
        .iter()
        .filter(|id| state.own.iter().any(|own| &own.message == *id))
        .cloned()
        .collect();
    Ok(TurnOff {
        delete_label: !ids.is_empty() && trash.len() == ids.len(),
        trash,
    })
}

pub fn turn_off(mailbox: &dyn Mailbox, state: &mut SyncState, plan: &TurnOff) -> Result<()> {
    for id in &plan.trash {
        mailbox.trash(id)?;
    }
    if plan.delete_label {
        mailbox.delete_label()?;
    }
    state.reset();
    Ok(())
}

// ---- the mailboxes ----

/// The records in Gmail.
pub struct GmailBox {
    pub gmail: Arc<Gmail>,
    /// The address of the user: the sender and the recipient of a record.
    pub me: String,
    /// The id of the label, once it exists. The app keeps it between steps.
    pub label: Arc<Mutex<Option<String>>>,
}

impl GmailBox {
    fn label(&self) -> Option<String> {
        self.label.lock().unwrap().clone()
    }
}

/// A plain-text message from and to the user. The body is base64, so that Gmail
/// keeps the JSON as it is.
fn rfc822(me: &str, body: &str, date: &str) -> String {
    let encoded = STANDARD.encode(body);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(76)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect();
    format!(
        "From: {me}\r\nTo: {me}\r\nSubject: {SUBJECT}\r\nDate: {date}\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        lines.join("\r\n")
    )
}

impl Mailbox for GmailBox {
    fn list(&self) -> Result<Vec<String>> {
        match self.label() {
            Some(label) => self.gmail.messages_with_label(&label, MAX_RECORDS + 1),
            None => Ok(Vec::new()),
        }
    }

    fn get(&self, id: &str) -> Result<Stored> {
        let message = self.gmail.message(id)?;
        Ok(Stored {
            id: id.to_string(),
            labels: message.label_ids,
            body: message.body,
        })
    }

    fn insert(&self, body: &str) -> Result<String> {
        let label = match self.label() {
            Some(label) => label,
            None => {
                let label = self.gmail.create_label(LABEL, None)?.id;
                *self.label.lock().unwrap() = Some(label.clone());
                label
            }
        };
        let date = chrono::Utc::now().to_rfc2822();
        self.gmail
            .insert_message(&rfc822(&self.me, body, &date), &[label])
    }

    fn trash(&self, id: &str) -> Result<()> {
        self.gmail.trash_message(id)
    }

    fn delete_label(&self) -> Result<()> {
        match self.label.lock().unwrap().take() {
            Some(label) => self.gmail.delete_label(&label),
            None => Ok(()),
        }
    }
}

/// The records in memory, for the tests and demo mode.
#[derive(Default)]
pub struct MemoryBox {
    inner: Mutex<Memory>,
}

#[derive(Default)]
struct Memory {
    messages: Vec<Stored>,
    trashed: Vec<String>,
    label: bool,
    next: u32,
}

/// The id of the label in a `MemoryBox`.
pub const MEMORY_LABEL: &str = "Label_sync";

impl MemoryBox {
    /// Put a message into the box, as another machine or a mail would.
    pub fn put(&self, labels: &[&str], body: &str) -> String {
        let mut memory = self.inner.lock().unwrap();
        memory.next += 1;
        let id = format!("sync-{}", memory.next);
        memory.label |= labels.contains(&MEMORY_LABEL);
        memory.messages.push(Stored {
            id: id.clone(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            body: body.to_string(),
        });
        id
    }

    #[cfg(test)]
    pub fn ids(&self) -> Vec<String> {
        let memory = self.inner.lock().unwrap();
        memory.messages.iter().map(|m| m.id.clone()).collect()
    }

    #[cfg(test)]
    pub fn trashed(&self) -> Vec<String> {
        self.inner.lock().unwrap().trashed.clone()
    }

    #[cfg(test)]
    pub fn has_label(&self) -> bool {
        self.inner.lock().unwrap().label
    }
}

impl Mailbox for MemoryBox {
    fn list(&self) -> Result<Vec<String>> {
        let memory = self.inner.lock().unwrap();
        Ok(memory
            .messages
            .iter()
            .filter(|m| m.labels.iter().any(|l| l == MEMORY_LABEL))
            .map(|m| m.id.clone())
            .collect())
    }

    fn get(&self, id: &str) -> Result<Stored> {
        let memory = self.inner.lock().unwrap();
        memory
            .messages
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .context("no such message")
    }

    fn insert(&self, body: &str) -> Result<String> {
        Ok(self.put(&[MEMORY_LABEL], body))
    }

    fn trash(&self, id: &str) -> Result<()> {
        let mut memory = self.inner.lock().unwrap();
        let before = memory.messages.len();
        memory.messages.retain(|m| m.id != id);
        if memory.messages.len() == before {
            bail!("HTTP 404");
        }
        memory.trashed.push(id.to_string());
        Ok(())
    }

    fn delete_label(&self) -> Result<()> {
        let mut memory = self.inner.lock().unwrap();
        memory.label = false;
        for message in &mut memory.messages {
            message.labels.retain(|l| l != MEMORY_LABEL);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(id: u32, description: &str) -> SmartFilter {
        let mut filter = SmartFilter::new(id, &format!("Filter {id}"), description);
        filter.add_example(Example {
            thread_id: format!("t{id}"),
            message_id: format!("m{id}"),
            matches: true,
        });
        filter
    }

    fn state() -> SyncState {
        SyncState {
            on: true,
            ..SyncState::default()
        }
    }

    /// A machine: its state and its local filters.
    struct Machine {
        state: SyncState,
        filters: Vec<SmartFilter>,
    }

    impl Machine {
        fn new(filters: Vec<SmartFilter>) -> Self {
            Self {
                state: state(),
                filters,
            }
        }

        fn step(&mut self, mailbox: &MemoryBox) -> Outcome {
            step(
                mailbox,
                &mut self.state,
                shared(&self.filters),
                1_764_000_000,
            )
            .unwrap()
        }

        fn accept(
            &mut self,
            mailbox: &MemoryBox,
            candidate: &Candidate,
            choices: &HashMap<u32, Side>,
        ) {
            let merged = accept(
                mailbox,
                &mut self.state,
                &shared(&self.filters),
                candidate,
                choices,
                1_764_000_100,
            )
            .unwrap();
            self.filters = apply(&self.filters, &merged);
        }
    }

    fn review(outcome: Outcome) -> Candidate {
        match outcome {
            Outcome::Review(candidate) => candidate,
            other => panic!("no review: {other:?}"),
        }
    }

    /// A record that no machine here wrote, with the label.
    fn foreign(mailbox: &MemoryBox, filters: &[SmartFilter]) -> String {
        let record = Record {
            version: VERSION,
            id: new_id(),
            prev: vec![Prev {
                id: new_id(),
                hash: hex(&[7; 32]),
            }],
            time: 1,
            filters: shared(filters),
        };
        mailbox.put(&[MEMORY_LABEL], &body(&record).unwrap().0)
    }

    #[test]
    fn a_record_parses_only_in_its_strict_format() {
        let record = Record {
            version: VERSION,
            id: new_id(),
            prev: Vec::new(),
            time: 5,
            filters: shared(&[filter(1, "Flights.")]),
        };
        let (text, hash) = body(&record).unwrap();
        assert_eq!(parse(&text).unwrap(), (record.clone(), hash));
        assert!(!text.contains("m1-") && text.contains("Fax/Smart filters"));
        let json = serde_json::to_value(&record).unwrap();
        let wrap = |value: serde_json::Value| format!("{BEGIN}\n{value}\n{END}");
        let mut extra = json.clone();
        extra["script"] = "x".into();
        assert!(parse(&wrap(extra)).is_err());
        let mut control = json.clone();
        control["filters"][0]["name"] = "Bad\u{7}name".into();
        assert!(parse(&wrap(control)).is_err());
        let mut label = json.clone();
        label["filters"][0]["actions"]["label"] = "\"}{".into();
        assert!(parse(&wrap(label)).is_err());
        let mut many = json.clone();
        many["filters"] = serde_json::Value::Array(vec![json["filters"][0].clone(); 2]);
        assert!(parse(&wrap(many)).is_err(), "two filters with one id");
        assert!(parse("Hello, a mail with the label.").is_err());
    }

    #[test]
    fn a_record_goes_through_the_mail_format_unchanged() {
        let record = Record {
            version: VERSION,
            id: new_id(),
            prev: Vec::new(),
            time: 5,
            filters: shared(&[filter(1, "Flüge und Hotels.")]),
        };
        let (text, hash) = body(&record).unwrap();
        let raw = rfc822("me@example.com", &text, "Mon, 30 Nov 2026 10:00:00 +0000");
        let message = crate::gmail::parse_rfc822(&raw);
        assert_eq!(message.subject, SUBJECT);
        assert_eq!(parse(&message.body).unwrap(), (record, hash));
    }

    #[test]
    fn a_foreign_labeled_message_is_not_applied_and_not_trashed() {
        let mailbox = MemoryBox::default();
        let mut a = Machine::new(vec![filter(1, "Flights.")]);
        assert_eq!(a.step(&mailbox), Outcome::Synced);
        let mine = mailbox.ids();
        // Another client puts a record with the label into the mailbox.
        let stranger = foreign(&mailbox, &[filter(9, "Everything. Skip the inbox.")]);
        let before = a.filters.clone();
        let Outcome::Unclear { candidates, broken } = a.step(&mailbox) else {
            panic!("not unclear");
        };
        assert_eq!((candidates.len(), broken.len()), (2, 0));
        assert_eq!(a.filters, before);
        assert!(mailbox.trashed().is_empty());
        assert_eq!(mailbox.ids(), [mine[0].clone(), stranger.clone()]);
        // A mail with the label that does not parse keeps everything too.
        let mut b = Machine::new(Vec::new());
        let mail = MemoryBox::default();
        mail.put(&[MEMORY_LABEL], "Hi, please read this.");
        assert!(matches!(b.step(&mail), Outcome::Unclear { broken, .. } if broken.len() == 1));
        assert_eq!(mail.ids().len(), 1);
        // After the user declines it, the first record goes in, and the mail stays.
        let id = mail.ids()[0].clone();
        decline(&mut b.state, &id);
        assert_eq!(b.step(&mail), Outcome::Synced);
        assert_eq!(mail.ids().len(), 2);
        assert!(mail.trashed().is_empty());
        // A message in the inbox is no candidate.
        let inbox = MemoryBox::default();
        let mut c = Machine::new(Vec::new());
        foreign(&inbox, &[filter(9, "x")]);
        let first = inbox.ids()[0].clone();
        inbox.inner.lock().unwrap().messages[0]
            .labels
            .push(INBOX.into());
        assert_eq!(c.step(&inbox), Outcome::Synced);
        assert!(inbox.ids().contains(&first) && inbox.trashed().is_empty());
        // A draft with the label is no candidate.
        let drafts = MemoryBox::default();
        let mut d = Machine::new(Vec::new());
        foreign(&drafts, &[filter(9, "x")]);
        drafts.inner.lock().unwrap().messages[0]
            .labels
            .push(DRAFT.into());
        assert_eq!(d.step(&drafts), Outcome::Synced);
        assert!(drafts.trashed().is_empty());
    }

    #[test]
    fn a_second_machine_asks_before_it_takes_the_filters() {
        let mailbox = MemoryBox::default();
        let mut a = Machine::new(vec![filter(1, "Flights.")]);
        a.step(&mailbox);
        let mut b = Machine::new(vec![filter(2, "Receipts.")]);
        let candidate = review(b.step(&mailbox));
        // Nothing changed before the user accepts.
        assert_eq!(b.filters, vec![filter(2, "Receipts.")]);
        assert_eq!(mailbox.ids().len(), 1);
        b.accept(&mailbox, &candidate, &HashMap::new());
        let names: Vec<&str> = b.filters.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Filter 2", "Filter 1"]);
        // B wrote the merge and trashed the record that it replaces.
        assert_eq!(mailbox.ids().len(), 1);
        assert_eq!(mailbox.trashed().len(), 1);
    }

    #[test]
    fn a_remote_record_that_descends_from_the_known_one_waits_for_the_user() {
        let mailbox = MemoryBox::default();
        let mut a = Machine::new(vec![filter(1, "Flights.")]);
        a.step(&mailbox);
        let mut b = Machine::new(Vec::new());
        let first = review(b.step(&mailbox));
        b.accept(&mailbox, &first, &HashMap::new());
        // B changes the filter and turns on a hiding action.
        b.filters[0].set_text("Filter 1", "Flights and hotels.");
        b.filters[0].actions.skip_inbox = true;
        assert_eq!(b.step(&mailbox), Outcome::Synced);
        let candidate = review(a.step(&mailbox));
        assert_eq!(a.filters[0].description, "Flights.");
        let changes = changes(
            &a.state.base,
            &shared(&a.filters),
            &candidate.record.filters,
        );
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].conflict);
        a.accept(&mailbox, &candidate, &HashMap::new());
        assert_eq!(a.filters[0].description, "Flights and hotels.");
        // The hiding action came through sync, so it waits for the editor.
        assert!(a.filters[0].unconfirmed);
        assert_eq!(a.step(&mailbox), Outcome::Synced);
    }

    #[test]
    fn two_heads_keep_everything_and_ask() {
        let mailbox = MemoryBox::default();
        let mut a = Machine::new(vec![filter(1, "Flights.")]);
        a.step(&mailbox);
        let mut b = Machine::new(Vec::new());
        let first = review(b.step(&mailbox));
        b.accept(&mailbox, &first, &HashMap::new());
        // Both change other filters at the same time, from the same record.
        a.filters.push(filter(2, "Receipts."));
        b.filters.push(filter(3, "Builds."));
        // A writes first. Its record replaces the known one.
        assert_eq!(a.step(&mailbox), Outcome::Synced);
        // B reads before it writes, so it reviews the record of A first.
        let candidate = review(b.step(&mailbox));
        assert_eq!(b.filters.len(), 2);
        // Each filter that only one side changed stays, without a question.
        b.accept(&mailbox, &candidate, &HashMap::new());
        let mut ids: Vec<u32> = b.filters.iter().map(|f| f.id).collect();
        ids.sort();
        assert_eq!(ids, [1, 2, 3]);
        // Two machines that wrote at the same time leave two heads of one base.
        let c_mailbox = MemoryBox::default();
        let mut c = Machine::new(vec![filter(1, "Flights.")]);
        c.step(&c_mailbox);
        let base = c.state.known.clone().unwrap();
        for description in ["One.", "Two."] {
            let record = Record {
                version: VERSION,
                id: new_id(),
                prev: vec![Prev {
                    id: base.id.clone(),
                    hash: base.hash.clone(),
                }],
                time: 2,
                filters: shared(&[filter(1, description)]),
            };
            c_mailbox.put(&[MEMORY_LABEL], &body(&record).unwrap().0);
        }
        let count = c_mailbox.ids().len();
        assert!(
            matches!(c.step(&c_mailbox), Outcome::Unclear { candidates, .. } if candidates.len() == 3)
        );
        assert_eq!(c_mailbox.ids().len(), count);
        assert!(c_mailbox.trashed().is_empty());
        assert_eq!(c.filters, vec![filter(1, "Flights.")]);
    }

    #[test]
    fn a_concurrent_edit_of_one_filter_asks() {
        let base = shared(&[filter(1, "Flights."), filter(2, "Receipts.")]);
        let mut here = base.clone();
        here[0].description = "Flights and trains.".into();
        let mut there = base.clone();
        there[0].description = "Flights and hotels.".into();
        there[1].description = "Receipts and invoices.".into();
        let changes = changes(&base, &here, &there);
        assert_eq!(
            changes
                .iter()
                .map(|c| (c.id, c.conflict))
                .collect::<Vec<_>>(),
            [(1, true), (2, false)]
        );
        assert_eq!(merge(&base, &here, &there, &HashMap::new()), None);
        let mine = merge(&base, &here, &there, &HashMap::from([(1, Side::Here)])).unwrap();
        assert_eq!(mine[0].description, "Flights and trains.");
        assert_eq!(mine[1].description, "Receipts and invoices.");
        let theirs = merge(&base, &here, &there, &HashMap::from([(1, Side::There)])).unwrap();
        assert_eq!(theirs[0].description, "Flights and hotels.");
        // A filter that the record removed, and that this machine did not change, goes.
        let gone = merge(&base, &base, &there[1..], &HashMap::new()).unwrap();
        assert_eq!(gone.len(), 1);
    }

    #[test]
    fn turn_off_trashes_only_known_records() {
        let mailbox = MemoryBox::default();
        let mut a = Machine::new(vec![filter(1, "Flights.")]);
        a.step(&mailbox);
        let mine = mailbox.ids()[0].clone();
        let stranger = foreign(&mailbox, &[filter(9, "x")]);
        let plan = turn_off_plan(&mailbox, &a.state).unwrap();
        assert_eq!(
            plan,
            TurnOff {
                trash: vec![mine.clone()],
                delete_label: false
            }
        );
        turn_off(&mailbox, &mut a.state, &plan).unwrap();
        assert_eq!(mailbox.trashed(), [mine]);
        assert_eq!(mailbox.ids(), [stranger]);
        assert!(mailbox.has_label());
        assert!(!a.state.on && a.state.known.is_none());
        // Without another message, the label goes too.
        let alone = MemoryBox::default();
        let mut b = Machine::new(vec![filter(1, "Flights.")]);
        b.step(&alone);
        let plan = turn_off_plan(&alone, &b.state).unwrap();
        assert!(plan.delete_label);
        turn_off(&alone, &mut b.state, &plan).unwrap();
        assert!(!alone.has_label() && alone.ids().is_empty());
    }

    #[test]
    fn the_state_file_has_ids_only() {
        let dir = std::env::temp_dir().join(format!("fax-smart-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("data/smart_sync.json");
        let mut state = SyncState::load_from(file.clone());
        assert!(!state.on);
        state.on = true;
        let mailbox = MemoryBox::default();
        step(&mailbox, &mut state, shared(&[filter(1, "Flights.")]), 9).unwrap();
        state.save();
        let loaded = SyncState::load_from(file.clone());
        assert!(loaded.on && loaded.known == state.known && loaded.own == state.own);
        loaded.delete();
        assert!(!file.exists());
        assert!(SyncState::load().path.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
