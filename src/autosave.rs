//! Autosave of a message as a Gmail draft: when to save, and the order of the
//! requests of a save, a send and a discard.
//!
//! - A save starts 3 s after the last change, or 30 s after the first change that
//!   is not saved, also while the user types without a pause. Gmail web saves
//!   after a pause of a few seconds too.
//! - The first save creates the draft (`drafts.create`, 10 units). Each later save
//!   reads the list of drafts (`drafts.list`, 5 units) and then replaces the
//!   message (`drafts.update`, 15 units). The list tells if the draft changed or
//!   went away in another app since the last save of Fax. Then Fax does not
//!   overwrite it, and asks the user.
//! - A failed save tries again after 5, 15, 30 and then each 60 s.
//! - A create that Gmail may have done (the connection broke, or a server error)
//!   is not sent again blindly. The next save first looks for the draft with the
//!   token of its `X-Fax-Draft` header, and updates it when it is there.
//! - A send waits until a save that runs is done. Then it goes through
//!   `drafts.send` with the last content, one request that replaces the message of
//!   the draft and sends it. So no save can come after the send, and no copy of
//!   the draft stays.

use std::time::{Duration, Instant};

use anyhow::Result;

use crate::gmail::drafts::{DraftRef, Opened};
use crate::gmail::{Draft, Gmail};
use crate::net;

/// The pause after the last change before a save.
pub const DELAY: Duration = Duration::from_secs(3);
/// The longest time that a change stays unsaved while the user types.
pub const LONGEST: Duration = Duration::from_secs(30);
/// The waits before the next try after a failed save, in seconds.
const RETRIES: [u64; 4] = [5, 15, 30, 60];

/// The requests of drafts. `Gmail` sends them. Demo mode and the tests keep the
/// drafts in memory.
pub trait Store {
    /// Each draft with its message id, and whether the list is complete.
    fn list(&self, background: bool) -> Result<(Vec<DraftRef>, bool)>;
    /// One draft, or `None` when it is gone.
    fn get(&self, id: &str, background: bool) -> Result<Option<DraftRef>>;
    fn create(&self, draft: &Draft, thread: Option<&str>, background: bool) -> Result<DraftRef>;
    fn update(&self, id: &str, draft: &Draft, thread: Option<&str>, background: bool) -> Result<DraftRef>;
    /// The draft with the marker token `token`, after a create that Gmail may have done.
    fn find(&self, token: &str, background: bool) -> Result<Option<DraftRef>>;
    /// `drafts.send` of the draft `id` with this content, or `messages.send` without one.
    fn send(&self, id: Option<&str>, draft: &Draft, thread: Option<&str>) -> Result<()>;
    /// Deletes the draft permanently.
    fn delete(&self, id: &str) -> Result<()>;
    /// The draft with its message, for the composer.
    fn open(&self, id: &str) -> Result<Opened>;
    /// The draft with its raw message, for a scheduled send, or `None` when it is gone.
    fn raw(&self, id: &str) -> Result<Option<(DraftRef, String)>>;
    /// `drafts.send` of the draft `id` with the raw message `raw`.
    fn send_raw(&self, id: &str, raw: &str, thread: Option<&str>) -> Result<()>;
}

impl Store for Gmail {
    fn list(&self, background: bool) -> Result<(Vec<DraftRef>, bool)> {
        self.draft_refs(background)
    }
    fn get(&self, id: &str, background: bool) -> Result<Option<DraftRef>> {
        self.draft_ref(id, background)
    }
    fn create(&self, draft: &Draft, thread: Option<&str>, background: bool) -> Result<DraftRef> {
        self.create_draft(draft, thread, background)
    }
    fn update(&self, id: &str, draft: &Draft, thread: Option<&str>, background: bool) -> Result<DraftRef> {
        self.update_draft(id, draft, thread, background)
    }
    fn find(&self, token: &str, background: bool) -> Result<Option<DraftRef>> {
        self.find_draft(token, background)
    }
    fn send(&self, id: Option<&str>, draft: &Draft, thread: Option<&str>) -> Result<()> {
        match id {
            Some(id) => self.send_draft(id, draft, thread),
            None => Gmail::send(self, draft, thread),
        }
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.delete_draft(id)
    }
    fn open(&self, id: &str) -> Result<Opened> {
        self.open_draft(id)
    }
    fn raw(&self, id: &str) -> Result<Option<(DraftRef, String)>> {
        self.raw_draft(id)
    }
    fn send_raw(&self, id: &str, raw: &str, thread: Option<&str>) -> Result<()> {
        self.send_raw_draft(id, raw, thread)
    }
}

/// What Fax knows of the draft of one message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub draft: Option<DraftRef>,
    /// The message id that the draft had after the last save of Fax. `None` after an
    /// update that Gmail may have done: then the next save takes any message id.
    pub expect: Option<String>,
    /// A create may have made a draft whose id Fax does not know.
    pub unsure: bool,
}

impl Known {
    pub fn of(draft: DraftRef) -> Self {
        Self {
            expect: Some(draft.message_id.clone()),
            draft: Some(draft),
            unsure: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done(Option<DraftRef>),
    /// The draft changed in another app since the last save of Fax.
    Changed,
    /// The draft was sent or discarded in another app.
    Gone,
}

fn not_found(error: &anyhow::Error) -> bool {
    error.to_string().starts_with("HTTP 404")
}

/// The draft as Gmail has it now. The list is complete for up to 500 drafts.
fn current(store: &dyn Store, id: &str, background: bool) -> Result<Option<DraftRef>> {
    let (list, complete) = store.list(background)?;
    match list.into_iter().find(|draft| draft.id == id) {
        Some(found) => Ok(Some(found)),
        None if complete => Ok(None),
        None => store.get(id, background),
    }
}

/// The draft that the next request is for, and whether Fax knew it before. After an
/// unsure create, it looks for the draft first.
fn target(store: &dyn Store, known: &Known, token: &str, background: bool) -> Result<(Option<DraftRef>, bool)> {
    match &known.draft {
        Some(draft) => Ok((Some(draft.clone()), true)),
        None if known.unsure => Ok((store.find(token, background)?, false)),
        None => Ok((None, false)),
    }
}

/// `Changed` or `Gone` when the draft is not as the last save of Fax left it.
fn conflict(store: &dyn Store, known: &Known, id: &str, background: bool) -> Result<Option<Outcome>> {
    Ok(match current(store, id, background)? {
        None => Some(Outcome::Gone),
        Some(now) if known.expect.as_ref().is_some_and(|expect| *expect != now.message_id) => {
            Some(Outcome::Changed)
        }
        Some(_) => None,
    })
}

/// Save `draft`: create the draft, or update it when no other app changed it.
pub fn save(
    store: &dyn Store,
    known: &Known,
    token: &str,
    draft: &Draft,
    thread: Option<&str>,
    background: bool,
) -> Result<Outcome> {
    let (target, checked) = target(store, known, token, background)?;
    let Some(target) = target else {
        return Ok(Outcome::Done(Some(store.create(draft, thread, background)?)));
    };
    if checked && let Some(outcome) = conflict(store, known, &target.id, background)? {
        return Ok(outcome);
    }
    match store.update(&target.id, draft, thread, background) {
        Ok(saved) => Ok(Outcome::Done(Some(saved))),
        Err(error) if not_found(&error) => Ok(Outcome::Gone),
        Err(error) => Err(error),
    }
}

/// Send `draft`: through its draft when Fax saved one, else as a new message.
pub fn send(store: &dyn Store, known: &Known, token: &str, draft: &Draft, thread: Option<&str>) -> Result<Outcome> {
    let (target, checked) = target(store, known, token, false)?;
    if let (Some(target), true) = (&target, checked)
        && let Some(outcome) = conflict(store, known, &target.id, false)?
    {
        return Ok(outcome);
    }
    store.send(target.as_ref().map(|t| t.id.as_str()), draft, thread)?;
    Ok(Outcome::Done(None))
}

/// Delete the draft of a message that the user discards, if it has one.
pub fn discard(store: &dyn Store, known: &Known, token: &str) -> Result<()> {
    match target(store, known, token, false)?.0 {
        Some(draft) => store.delete(&draft.id),
        None => Ok(()),
    }
}

/// The save state that the composer and the reply box show.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Nothing,
    Saving,
    Saved,
    /// The last save failed. The next try is at this time.
    Retry(Instant, String),
    /// Saves stop until the user decides, such as after a change in another app.
    Stopped(String),
}

impl Shown {
    /// The quiet text of the state at `now`.
    pub fn text(&self, now: Instant) -> Option<String> {
        match self {
            Shown::Nothing => None,
            Shown::Saving => Some("Saving…".into()),
            Shown::Saved => Some("Saved".into()),
            Shown::Retry(at, _) => {
                let seconds = at.saturating_duration_since(now).as_secs_f64().ceil().max(1.) as u64;
                Some(format!("Not saved. Retry in {seconds} s"))
            }
            Shown::Stopped(text) => Some(text.clone()),
        }
    }
}

/// When the message of one composer or reply box saves.
#[derive(Debug)]
pub struct Autosave {
    pub known: Known,
    /// The first and the last change that no save has taken yet.
    first: Option<Instant>,
    last: Option<Instant>,
    /// A snapshot or a save runs.
    busy: bool,
    /// The next save is due now, such as on close.
    force: bool,
    failures: usize,
    pub shown: Shown,
}

impl Autosave {
    pub fn new(known: Known) -> Self {
        Self {
            known,
            first: None,
            last: None,
            busy: false,
            force: false,
            failures: 0,
            shown: Shown::Nothing,
        }
    }

    pub fn edit(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// A change waits for a save.
    pub fn dirty(&self) -> bool {
        self.first.is_some()
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// The time until the next save, or `None` when no save waits.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        if self.busy || matches!(self.shown, Shown::Stopped(_)) {
            return None;
        }
        if self.force {
            return Some(Duration::ZERO);
        }
        if let Shown::Retry(at, _) = self.shown {
            return Some(at.saturating_duration_since(now));
        }
        let (first, last) = (self.first?, self.last?);
        let at = (last + DELAY).min(first + LONGEST);
        Some(at.saturating_duration_since(now))
    }

    pub fn due(&self, now: Instant) -> bool {
        self.wait(now) == Some(Duration::ZERO)
    }

    /// A save begins. The changes until now are in it.
    pub fn start(&mut self) {
        self.busy = true;
        self.force = false;
        self.first = None;
        self.last = None;
    }

    /// The content had no change since the last save. No request went out.
    pub fn unchanged(&mut self) {
        self.busy = false;
        if matches!(self.shown, Shown::Retry(..)) {
            self.shown = Shown::Saved;
        }
    }

    /// The save cannot start yet, such as while files load. It tries again after
    /// the delay.
    pub fn later(&mut self, now: Instant) {
        self.busy = false;
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// The result of a save at `now`. A conflict stops the saves until the user
    /// decides. A failure tries again later.
    pub fn finish(&mut self, result: &Result<Outcome>, now: Instant) {
        self.busy = false;
        match result {
            Ok(Outcome::Done(saved)) => {
                if let Some(saved) = saved {
                    self.known = Known::of(saved.clone());
                }
                self.failures = 0;
                self.shown = Shown::Saved;
            }
            Ok(Outcome::Changed) => {
                self.shown = Shown::Stopped("Changed in another app".into());
            }
            Ok(Outcome::Gone) => {
                self.shown = Shown::Stopped("Sent or discarded in another app".into());
            }
            Err(error) => {
                if error.is::<net::Unsure>() {
                    match self.known.draft {
                        None => self.known.unsure = true,
                        Some(_) => self.known.expect = None,
                    }
                }
                let wait = RETRIES[self.failures.min(RETRIES.len() - 1)];
                self.failures += 1;
                self.shown = Shown::Retry(now + Duration::from_secs(wait), error.to_string());
                // The content is not saved, so it saves again.
                self.first.get_or_insert(now);
                self.last.get_or_insert(now);
            }
        }
    }

    /// The user decided after a conflict: save again, as a new draft with `known`
    /// empty, or over the draft of the other app with `expect` cleared.
    pub fn resume(&mut self, known: Known, now: Instant) {
        self.known = known;
        self.shown = Shown::Nothing;
        self.edit(now);
        self.force = true;
    }

    /// Save at once, such as when the message closes. A stopped state stays.
    pub fn now(&mut self, now: Instant) {
        self.edit(now);
        if !matches!(self.shown, Shown::Stopped(_)) {
            self.force = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Mutex;

    use super::*;

    /// Drafts in memory, with a log of the requests.
    #[derive(Default)]
    pub struct Fake {
        drafts: Mutex<Vec<(DraftRef, String)>>,
        log: Mutex<Vec<String>>,
        /// The next create or update fails with this error after Gmail did it.
        unsure: Mutex<bool>,
        /// The next request fails before Gmail did it.
        fail: Mutex<bool>,
        next: Mutex<u32>,
    }

    impl Fake {
        fn log(&self, entry: String) -> Result<()> {
            self.log.lock().unwrap().push(entry);
            if std::mem::take(&mut *self.fail.lock().unwrap()) {
                anyhow::bail!("HTTP 503: down");
            }
            Ok(())
        }
        fn message(&self) -> String {
            let mut next = self.next.lock().unwrap();
            *next += 1;
            format!("m{next}")
        }
        fn after(&self, saved: DraftRef) -> Result<DraftRef> {
            if std::mem::take(&mut *self.unsure.lock().unwrap()) {
                return Err(net::Unsure("connection reset".into()).into());
            }
            Ok(saved)
        }
        fn requests(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
        fn ids(&self) -> Vec<String> {
            self.drafts.lock().unwrap().iter().map(|(d, _)| d.id.clone()).collect()
        }
        /// Another app saves the draft `id`.
        fn change(&self, id: &str) {
            let message = self.message();
            let mut drafts = self.drafts.lock().unwrap();
            let draft = drafts.iter_mut().find(|(d, _)| d.id == id).unwrap();
            draft.0.message_id = message;
        }
    }

    impl Store for Fake {
        fn list(&self, _: bool) -> Result<(Vec<DraftRef>, bool)> {
            self.log("list".into())?;
            Ok((self.drafts.lock().unwrap().iter().map(|(d, _)| d.clone()).collect(), true))
        }
        fn get(&self, id: &str, _: bool) -> Result<Option<DraftRef>> {
            self.log(format!("get {id}"))?;
            Ok(self.drafts.lock().unwrap().iter().find(|(d, _)| d.id == id).map(|(d, _)| d.clone()))
        }
        fn create(&self, draft: &Draft, thread: Option<&str>, _: bool) -> Result<DraftRef> {
            self.log("create".into())?;
            let id = format!("r{}", self.drafts.lock().unwrap().len() + 1);
            let saved = DraftRef {
                id,
                message_id: self.message(),
                thread_id: thread.unwrap_or("t-new").into(),
            };
            self.drafts.lock().unwrap().push((saved.clone(), draft.marker.unwrap_or_default().into()));
            self.after(saved)
        }
        fn update(&self, id: &str, _: &Draft, _: Option<&str>, _: bool) -> Result<DraftRef> {
            self.log(format!("update {id}"))?;
            let message = self.message();
            let mut drafts = self.drafts.lock().unwrap();
            let Some(found) = drafts.iter_mut().find(|(d, _)| d.id == id) else {
                anyhow::bail!("HTTP 404: not found");
            };
            found.0.message_id = message;
            let saved = found.0.clone();
            drop(drafts);
            self.after(saved)
        }
        fn find(&self, token: &str, _: bool) -> Result<Option<DraftRef>> {
            self.log("find".into())?;
            Ok(self
                .drafts
                .lock()
                .unwrap()
                .iter()
                .find(|(_, marker)| crate::drafts::Marker::token_of(marker) == Some(token))
                .map(|(d, _)| d.clone()))
        }
        fn send(&self, id: Option<&str>, _: &Draft, _: Option<&str>) -> Result<()> {
            self.log(format!("send {}", id.unwrap_or("new")))?;
            self.drafts.lock().unwrap().retain(|(d, _)| Some(d.id.as_str()) != id);
            Ok(())
        }
        fn delete(&self, id: &str) -> Result<()> {
            self.log(format!("delete {id}"))?;
            self.drafts.lock().unwrap().retain(|(d, _)| d.id != id);
            Ok(())
        }
        fn open(&self, _: &str) -> Result<Opened> {
            unreachable!("the tests of autosave open no draft")
        }
        fn raw(&self, _: &str) -> Result<Option<(DraftRef, String)>> {
            unreachable!("the tests of autosave send no scheduled message")
        }
        fn send_raw(&self, _: &str, _: &str, _: Option<&str>) -> Result<()> {
            unreachable!("the tests of autosave send no scheduled message")
        }
    }

    const TOKEN: &str = "feed";

    fn with_draft<R>(f: impl FnOnce(&Draft) -> R) -> R {
        let marker = crate::drafts::Marker {
            token: TOKEN.into(),
            kind: None,
            quote: None,
        }
        .header();
        let to = ["ann@example.com".to_string()];
        f(&Draft {
            from: None,
            reply_address: None,
            marker: Some(&marker),
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Plan",
            body: "Hi",
            html: None,
            reply_to: None,
            inline: &[],
            files: &[],
        })
    }

    /// One save as the app does it: start, the requests, the result.
    fn run(autosave: &mut Autosave, store: &Fake, now: Instant) -> Result<Outcome> {
        autosave.start();
        let result = with_draft(|draft| save(store, &autosave.known, TOKEN, draft, None, true));
        autosave.finish(&result, now);
        result
    }

    #[test]
    fn saves_after_a_pause_or_after_a_long_run_of_typing() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_millis(s);
        let mut autosave = Autosave::new(Known::default());
        // Nothing changed: no save.
        assert_eq!(autosave.wait(t0), None);
        // A key resets the pause.
        autosave.edit(at(0));
        assert_eq!(autosave.wait(at(1_000)), Some(Duration::from_secs(2)));
        autosave.edit(at(2_500));
        assert!(!autosave.due(at(5_000)));
        assert!(autosave.due(at(5_500)));
        // Typing without a pause still saves after 30 s.
        let mut typing = Autosave::new(Known::default());
        for ms in (0..40_000).step_by(500) {
            typing.edit(at(ms));
            if typing.due(at(ms)) {
                assert_eq!(ms, 30_000);
                typing.start();
                break;
            }
        }
        assert!(typing.busy());
        // A save that runs is never due again, and the keys meanwhile wait for the next one.
        typing.edit(at(30_200));
        assert_eq!(typing.wait(at(40_000)), None);
        typing.finish(&Ok(Outcome::Done(None)), at(30_400));
        assert_eq!(typing.wait(at(30_400)), Some(Duration::from_millis(2_800)));
        assert_eq!(typing.shown, Shown::Saved);
    }

    #[test]
    fn the_first_save_creates_and_the_next_ones_update_after_a_check() {
        let (store, now) = (Fake::default(), Instant::now());
        let mut autosave = Autosave::new(Known::default());
        run(&mut autosave, &store, now).unwrap();
        run(&mut autosave, &store, now).unwrap();
        run(&mut autosave, &store, now).unwrap();
        assert_eq!(store.requests(), ["create", "list", "update r1", "list", "update r1"]);
        assert_eq!(store.ids(), ["r1"]);
        assert_eq!(autosave.known.expect.as_deref(), Some("m3"));
    }

    #[test]
    fn a_failed_save_tries_again_and_makes_no_second_draft() {
        let (store, t0) = (Fake::default(), Instant::now());
        let mut autosave = Autosave::new(Known::default());
        autosave.edit(t0);
        // Gmail did not take it: a plain retry.
        *store.fail.lock().unwrap() = true;
        assert!(run(&mut autosave, &store, t0).is_err());
        let retry = t0 + Duration::from_secs(5);
        assert!(matches!(autosave.shown, Shown::Retry(at, _) if at == retry));
        assert_eq!(autosave.shown.text(t0).as_deref(), Some("Not saved. Retry in 5 s"));
        assert!(!autosave.due(retry - Duration::from_millis(1)));
        assert!(autosave.due(retry));
        // Gmail made the draft, and the answer was lost.
        *store.unsure.lock().unwrap() = true;
        assert!(run(&mut autosave, &store, retry).is_err());
        assert!(autosave.known.unsure);
        assert!(matches!(autosave.shown, Shown::Retry(at, _) if at == retry + Duration::from_secs(15)));
        // The next save finds that draft and updates it.
        run(&mut autosave, &store, retry).unwrap();
        assert_eq!(store.ids(), ["r1"]);
        assert_eq!(store.requests(), ["create", "create", "find", "update r1"]);
        assert_eq!(autosave.known.draft.as_ref().map(|d| d.id.as_str()), Some("r1"));
        assert!(!autosave.known.unsure);
        assert_eq!(autosave.shown, Shown::Saved);
    }

    #[test]
    fn an_unsure_update_takes_the_next_message_id() {
        let (store, now) = (Fake::default(), Instant::now());
        let mut autosave = Autosave::new(Known::default());
        run(&mut autosave, &store, now).unwrap();
        *store.unsure.lock().unwrap() = true;
        assert!(run(&mut autosave, &store, now).is_err());
        assert_eq!(autosave.known.expect, None);
        // Gmail did the update, so the id differs, and that is no conflict.
        assert_eq!(run(&mut autosave, &store, now).unwrap(), Outcome::Done(Some(DraftRef {
            id: "r1".into(),
            message_id: "m3".into(),
            thread_id: "t-new".into(),
        })));
    }

    #[test]
    fn a_change_in_another_app_is_not_overwritten() {
        let (store, now) = (Fake::default(), Instant::now());
        let mut autosave = Autosave::new(Known::default());
        run(&mut autosave, &store, now).unwrap();
        store.change("r1");
        assert_eq!(run(&mut autosave, &store, now).unwrap(), Outcome::Changed);
        assert_eq!(autosave.shown, Shown::Stopped("Changed in another app".into()));
        autosave.edit(now);
        assert_eq!(autosave.wait(now), None, "no save until the user decides");
        // A send asks too.
        let known = autosave.known.clone();
        let sent = with_draft(|draft| send(&store, &known, TOKEN, draft, None)).unwrap();
        assert_eq!(sent, Outcome::Changed);
        assert!(!store.requests().iter().any(|r| r.starts_with("send")));
        // The user keeps the version of Fax.
        let mut known = autosave.known.clone();
        known.expect = None;
        autosave.resume(known, now);
        assert!(autosave.due(now));
        run(&mut autosave, &store, now).unwrap();
        assert_eq!(store.requests().last().map(String::as_str), Some("update r1"));
    }

    #[test]
    fn a_draft_sent_or_discarded_elsewhere_is_gone() {
        let (store, now) = (Fake::default(), Instant::now());
        let mut autosave = Autosave::new(Known::default());
        run(&mut autosave, &store, now).unwrap();
        store.drafts.lock().unwrap().clear();
        assert_eq!(run(&mut autosave, &store, now).unwrap(), Outcome::Gone);
        // Keep the text as a new draft.
        autosave.resume(Known::default(), now);
        run(&mut autosave, &store, now).unwrap();
        assert_eq!(store.ids(), ["r1"]);
        assert_eq!(store.requests().last().map(String::as_str), Some("create"));
    }

    #[test]
    fn a_send_goes_through_the_saved_draft() {
        let store = Fake::default();
        let mut autosave = Autosave::new(Known::default());
        // Without a draft: a new message.
        let sent = with_draft(|draft| send(&store, &autosave.known, TOKEN, draft, None)).unwrap();
        assert_eq!(sent, Outcome::Done(None));
        assert_eq!(store.requests(), ["send new"]);
        // With a draft: its id, after the check, and the draft is gone after it.
        run(&mut autosave, &store, Instant::now()).unwrap();
        with_draft(|draft| send(&store, &autosave.known, TOKEN, draft, None)).unwrap();
        assert_eq!(store.requests()[1..], ["create", "list", "send r1"]);
        assert!(store.ids().is_empty());
    }

    #[test]
    fn a_send_after_an_unsure_create_uses_that_draft() {
        let store = Fake::default();
        let mut autosave = Autosave::new(Known::default());
        *store.unsure.lock().unwrap() = true;
        assert!(run(&mut autosave, &store, Instant::now()).is_err());
        with_draft(|draft| send(&store, &autosave.known, TOKEN, draft, None)).unwrap();
        assert_eq!(store.requests(), ["create", "find", "send r1"]);
        assert!(store.ids().is_empty(), "no draft stays behind");
    }

    /// The order of the app: a send waits for the save that runs.
    #[test]
    fn a_send_waits_for_the_save_that_runs() {
        let store = Fake::default();
        let order = RefCell::new(Vec::new());
        let mut autosave = Autosave::new(Known::default());
        autosave.edit(Instant::now());
        autosave.start();
        // The user sends while the create runs: the app keeps the send.
        let pending = autosave.busy();
        assert!(pending);
        let result = with_draft(|draft| save(&store, &autosave.known, TOKEN, draft, None, true));
        order.borrow_mut().push("save done");
        autosave.finish(&result, Instant::now());
        if pending && !autosave.busy() {
            with_draft(|draft| send(&store, &autosave.known, TOKEN, draft, None)).unwrap();
            order.borrow_mut().push("sent");
        }
        assert_eq!(*order.borrow(), ["save done", "sent"]);
        assert_eq!(store.requests(), ["create", "list", "send r1"]);
        assert!(store.ids().is_empty());
    }

    #[test]
    fn a_discard_deletes_the_draft_it_knows_or_finds() {
        let store = Fake::default();
        discard(&store, &Known::default(), TOKEN).unwrap();
        assert!(store.requests().is_empty());
        let mut autosave = Autosave::new(Known::default());
        *store.unsure.lock().unwrap() = true;
        let _ = run(&mut autosave, &store, Instant::now());
        discard(&store, &autosave.known, TOKEN).unwrap();
        assert_eq!(store.requests(), ["create", "find", "delete r1"]);
        assert!(store.ids().is_empty());
    }
}
