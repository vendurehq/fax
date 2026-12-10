//! Drafts in the app: the autosave of the composer and of the reply box, the send
//! through the draft, the discard, and a draft from Gmail in the composer.
//!
//! Each message that the user writes has a job. The job asks its editor for the
//! content (a snapshot) when `autosave::Autosave` says that a save is due, and
//! saves it when it changed since the last save. The send of the message and the
//! discard go through the job too, so that they come after a save that runs.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use gpui_kit::*;

use super::{Fax, View, not_sent, respond};
use crate::attach::{Attached, Source};
use crate::autosave::{self, Autosave, Known, Outcome, Shown, Store};
use crate::compose::{Ask, Composer, Outgoing, Resolution};
use crate::drafts::{self as content, Marker};
use crate::gmail::drafts::{DRAFT, DraftRef, Opened, open_raw};
use crate::gmail::{Draft, Gmail, Message, Thread};
use crate::hold;
use crate::reply::{self, Quote, Respond};
use crate::theme::{self, Palette};

/// The time between two checks of the jobs. The text "Retry in N s" changes at
/// each check.
const TICK: Duration = Duration::from_secs(1);

/// The editor of the message of a job.
#[derive(Clone, PartialEq)]
enum Owner {
    Composer(Entity<Composer>),
    /// The reply box, while its thread is open.
    Reply,
    /// The editor closed. A last save runs or waits.
    Closed,
}

/// What comes after the save that runs.
#[derive(Clone, PartialEq)]
enum Then {
    Nothing,
    /// Close the editor after the save.
    Close,
    Send(Box<Outgoing>),
    Discard,
    /// Schedule the draft for this time, in Unix seconds. See `crate::schedule`.
    Schedule(i64),
}

struct Job {
    autosave: Autosave,
    marker: Marker,
    owner: Owner,
    /// The thread of an answer, and the message that it answers.
    thread: Option<String>,
    original: Option<Message>,
    /// The content of the last save, or of the draft that the composer opened.
    saved: Option<Outgoing>,
    /// The next snapshot is the draft that the composer opened. It saves nothing.
    baseline: bool,
    /// A request of a save runs.
    saving: bool,
    /// A snapshot that came while a save ran, and whether it was empty.
    pending: Option<(Outgoing, bool)>,
    /// The files and the quote of a reply box that closed.
    files: Vec<Attached>,
    quote: Option<Quote>,
    then: Then,
    /// The message in the Undo Send hold, or whose send after the hold failed.
    held: Option<Held>,
    /// The reply box sent the message. Undo opens it again in the reply box.
    reply: bool,
}

/// A message that Fax holds before it sends it. See `crate::hold`.
struct Held {
    state: hold::State,
    /// The message to send. Undo opens it again in the composer.
    message: Outgoing,
}

/// Demo mode: the drafts in memory, as raw RFC 5322 text, as Gmail keeps them.
#[derive(Default)]
pub(crate) struct DemoStore {
    drafts: Mutex<(Vec<(DraftRef, String)>, u64)>,
    /// A scene makes the saves fail with this error.
    fail: Mutex<Option<String>>,
    /// A test or a scene makes the sends fail as without a network.
    lost: Mutex<bool>,
}

impl DemoStore {
    fn new(drafts: Vec<(DraftRef, String)>) -> Self {
        Self {
            drafts: Mutex::new((drafts, 0)),
            fail: Mutex::default(),
            lost: Mutex::default(),
        }
    }

    fn failed(&self) -> Result<()> {
        match self.fail.lock().unwrap().clone() {
            Some(error) => Err(anyhow!(error)),
            None => Ok(()),
        }
    }

    fn count(&self) -> usize {
        self.drafts.lock().unwrap().0.len()
    }

    /// The error of a send. With `lost`, the error of a request that did not leave the
    /// Mac, as `net::call` gives it.
    fn send_error(&self) -> anyhow::Error {
        if *self.lost.lock().unwrap() {
            anyhow::Error::from(ureq::Error::HostNotFound).context(crate::net::Unsure("host not found".into()))
        } else {
            anyhow!("Demo mode has no network")
        }
    }
}

impl Store for DemoStore {
    fn list(&self, _: bool) -> Result<(Vec<DraftRef>, bool)> {
        let drafts = self.drafts.lock().unwrap();
        Ok((drafts.0.iter().map(|(r, _)| r.clone()).collect(), true))
    }
    fn get(&self, id: &str, _: bool) -> Result<Option<DraftRef>> {
        let drafts = self.drafts.lock().unwrap();
        Ok(drafts.0.iter().find(|(r, _)| r.id == id).map(|(r, _)| r.clone()))
    }
    fn create(&self, draft: &Draft, thread: Option<&str>, _: bool) -> Result<DraftRef> {
        self.failed()?;
        let mut drafts = self.drafts.lock().unwrap();
        drafts.1 += 1;
        let n = drafts.1;
        let reference = DraftRef {
            id: format!("r-new-{n}"),
            message_id: format!("r-new-{n}-m{n}"),
            thread_id: thread.map_or_else(|| format!("draft-new-{n}"), str::to_string),
        };
        drafts.0.push((reference.clone(), draft.rfc822()));
        Ok(reference)
    }
    fn update(&self, id: &str, draft: &Draft, _: Option<&str>, _: bool) -> Result<DraftRef> {
        self.failed()?;
        let mut drafts = self.drafts.lock().unwrap();
        drafts.1 += 1;
        let n = drafts.1;
        let (reference, raw) = drafts
            .0
            .iter_mut()
            .find(|(r, _)| r.id == id)
            .ok_or_else(|| anyhow!("HTTP 404: Demo mode has no such draft"))?;
        reference.message_id = format!("{id}-m{n}");
        *raw = draft.rfc822();
        Ok(reference.clone())
    }
    fn find(&self, token: &str, _: bool) -> Result<Option<DraftRef>> {
        let drafts = self.drafts.lock().unwrap();
        Ok(drafts.0.iter().find(|(_, raw)| raw.contains(&format!("token={token}"))).map(|(r, _)| r.clone()))
    }
    fn send(&self, _: Option<&str>, _: &Draft, _: Option<&str>) -> Result<()> {
        Err(self.send_error())
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.drafts.lock().unwrap().0.retain(|(r, _)| r.id != id);
        Ok(())
    }
    fn open(&self, id: &str) -> Result<Opened> {
        let drafts = self.drafts.lock().unwrap();
        let (reference, raw) = drafts
            .0
            .iter()
            .find(|(r, _)| r.id == id)
            .ok_or_else(|| anyhow!("HTTP 404: Demo mode has no such draft"))?;
        Ok(open_raw(reference.clone(), raw))
    }
    fn raw(&self, id: &str) -> Result<Option<(DraftRef, String)>> {
        let drafts = self.drafts.lock().unwrap();
        Ok(drafts.0.iter().find(|(r, _)| r.id == id).cloned())
    }
    fn send_raw(&self, _: &str, _: &str, _: Option<&str>) -> Result<()> {
        Err(self.send_error())
    }
}

/// The drafts of the app.
#[derive(Default)]
pub(super) struct Drafts {
    demo: Option<Arc<DemoStore>>,
    jobs: HashMap<u64, Job>,
    next: u64,
    /// The job of the reply box, for the open thread.
    reply: Option<u64>,
    /// The jobs whose snapshots the reply box gives next, in order.
    reply_asks: VecDeque<u64>,
    ticking: bool,
    /// The number of drafts in Gmail, for the sidebar.
    pub(super) count: usize,
    /// The threads whose drafts a discard in the list deletes, after the user says yes.
    confirm: Option<Vec<String>>,
    /// The Undo Send hold in seconds. 0 is off. Demo mode starts with 0.
    pub(super) undo_send: u64,
    /// The drafts in the hold, on disk. See `crate::hold`.
    pub(super) held: hold::Records,
}

/// The view of the drafts in the sidebar.
pub(super) fn view() -> View {
    View::Label(DRAFT.into())
}

/// The recipients of a draft for its row: the names, or else the addresses.
pub(super) fn recipients(message: &Message) -> String {
    let names: Vec<String> = reply::addresses(&message.to)
        .into_iter()
        .map(|r| if r.name.is_empty() { r.email } else { r.name })
        .collect();
    if names.is_empty() {
        "No recipients".into()
    } else {
        names.join(", ")
    }
}

/// A local file or bytes that are there. A file that loads or did not load stops
/// the save, so that no save drops it.
fn files_ready(files: &[Attached]) -> bool {
    !files
        .iter()
        .any(|file| matches!(file.source, Source::Loading { .. } | Source::Failed(_)))
}

/// The original of a draft that answers a message: the headers that the answer
/// needs. The thread of the original can be closed, so the draft gives them.
fn original_of(opened: &Opened) -> Message {
    let mut original = opened.message.clone();
    original.id = String::new();
    original.attachments.clear();
    original.rfc_id = opened.in_reply_to.clone();
    original.references = opened
        .message
        .references
        .trim()
        .trim_end_matches(opened.in_reply_to.as_str())
        .trim()
        .to_string();
    original
}

impl Fax {
    /// The requests of drafts: Gmail, or the drafts in memory of demo mode.
    pub(super) fn draft_store(&self) -> Option<Arc<dyn Store + Send + Sync>> {
        match &self.drafts.demo {
            Some(demo) => Some(demo.clone()),
            None => self.gmail.clone().map(|gmail| gmail as Arc<dyn Store + Send + Sync>),
        }
    }

    pub(super) fn is_current_draft_store(&self, store: &Arc<dyn Store + Send + Sync>) -> bool {
        self.draft_store().is_some_and(|current| Arc::ptr_eq(&current, store))
    }

    /// Demo mode: the drafts of `demo::drafts` in Gmail and in their threads.
    pub(super) fn demo_drafts(&mut self, with_fixture: bool, cx: &mut Context<Self>) {
        let drafts = if with_fixture { crate::demo::drafts() } else { Vec::new() };
        let now = chrono::Local::now().timestamp_millis();
        let fixture = self.fixture.get_or_insert_with(Vec::new);
        for (reference, raw) in &drafts {
            let mut message = open_raw(reference.clone(), raw).message;
            message.date = now;
            match fixture.iter_mut().find(|t| t.id == reference.thread_id) {
                Some(thread) => thread.messages.push(message),
                None => fixture.push(Thread {
                    id: reference.thread_id.clone(),
                    messages: vec![message],
                }),
            }
        }
        // The open view shows the threads with their drafts.
        for thread in &mut self.threads {
            if let Some(fixed) = fixture.iter().find(|t| t.id == thread.id) {
                *thread = fixed.clone();
            }
        }
        let demo = Arc::new(DemoStore::new(drafts));
        self.drafts.count = demo.count();
        self.drafts.demo = Some(demo);
        cx.notify();
    }

    /// Load the number of drafts for the sidebar (1 unit).
    pub(super) fn load_draft_count(&mut self, cx: &mut Context<Self>) {
        if let Some(demo) = &self.drafts.demo {
            self.drafts.count = demo.count();
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let session = gmail.clone();
        let request = cx.background_spawn(async move { gmail.draft_count() });
        self.finish_draft_count(session, request, cx);
    }

    fn finish_draft_count(&mut self, session: Arc<Gmail>, request: Task<Result<usize>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Ok(count) = request.await {
                this.update(cx, |this, cx| {
                    if !this.gmail.as_ref().is_some_and(|gmail| Arc::ptr_eq(gmail, &session)) {
                        return;
                    }
                    this.drafts.count = count;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Forget the drafts of the account at a sign-out.
    pub(super) fn clear_drafts(&mut self) {
        // The record belongs to the account.
        self.drafts.held.take();
        self.drafts = Drafts::default();
    }

    fn new_job(&mut self, owner: Owner, kind: Option<Respond>, thread: Option<String>, original: Option<Message>) -> u64 {
        let id = self.drafts.next;
        self.drafts.next += 1;
        self.drafts.jobs.insert(
            id,
            Job {
                autosave: Autosave::new(Known::default()),
                marker: Marker::new(kind),
                owner,
                thread,
                original,
                saved: None,
                baseline: false,
                saving: false,
                pending: None,
                files: Vec::new(),
                quote: None,
                then: Then::Nothing,
                held: None,
                reply: false,
            },
        );
        id
    }

    /// The job of a new composer.
    pub(super) fn composer_job(&mut self, view: Entity<Composer>) -> u64 {
        self.new_job(Owner::Composer(view), None, None, None)
    }

    fn compose_job(&self) -> Option<u64> {
        self.compose.as_ref().map(|compose| compose.job)
    }

    /// The user changed the message of a job.
    fn edited(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        job.autosave.edit(Instant::now());
        self.start_ticks(cx);
    }

    pub(super) fn composer_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.compose_job() {
            self.edited(id, cx);
        }
    }

    /// The user changed the reply box. Its job starts at the first change.
    pub(super) fn reply_changed(&mut self, cx: &mut Context<Self>) {
        let id = match self.drafts.reply {
            Some(id) => id,
            None => {
                let Some(thread) = self.selected_thread() else {
                    return;
                };
                let (thread_id, original) = (thread.id.clone(), thread.last().clone());
                let id = self.new_job(Owner::Reply, Some(Respond::Reply), Some(thread_id), Some(original));
                self.drafts.reply = Some(id);
                id
            }
        };
        self.edited(id, cx);
    }

    fn start_ticks(&mut self, cx: &mut Context<Self>) {
        if self.drafts.ticking {
            return;
        }
        let Some(session) = self.draft_store() else {
            return;
        };
        self.drafts.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = this
                    .update(cx, |this, cx| this.is_current_draft_store(&session) && this.tick(cx))
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// Start the saves that are due, and show the state of each job. False when no
    /// job is left.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let due: Vec<u64> = self
            .drafts
            .jobs
            .iter()
            .filter(|(_, job)| !job.saving && job.autosave.due(now))
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.ask_snapshot(id, cx);
        }
        self.show_draft_state(cx);
        self.drafts.ticking = !self.drafts.jobs.is_empty();
        self.drafts.ticking
    }

    /// Ask the editor of a job for its content. It comes as a snapshot.
    fn ask_snapshot(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        job.autosave.start();
        match job.owner.clone() {
            Owner::Composer(view) => view.update(cx, |composer, cx| composer.snapshot(cx)),
            Owner::Reply => {
                self.drafts.reply_asks.push_back(id);
                self.reply.update(cx, |reply, cx| reply.snapshot(cx));
            }
            Owner::Closed => {
                if let Some((message, empty)) = job.pending.take() {
                    self.snapshot(id, message, empty, cx);
                }
            }
        }
    }

    /// The composer gave its content.
    pub(super) fn composer_snapshot(&mut self, view: &Entity<Composer>, message: Outgoing, cx: &mut Context<Self>) {
        let Some(compose) = self.compose.as_ref().filter(|compose| compose.view == *view) else {
            return;
        };
        let id = compose.job;
        let answer = compose
            .answer
            .as_ref()
            .map(|answer| (answer.thread_id.clone(), answer.message.clone(), answer.kind));
        let empty = !view.read(cx).has_content(cx);
        if let Some(job) = self.drafts.jobs.get_mut(&id)
            && let Some((thread, original, kind)) = answer
        {
            job.thread = Some(thread);
            job.original = Some(original);
            job.marker.kind = Some(kind);
        }
        self.snapshot(id, message, empty, cx);
    }

    /// The reply box gave its content: for the job that asked first.
    pub(super) fn reply_snapshot(&mut self, parts: crate::editor::Parts, cx: &mut Context<Self>) {
        let Some(id) = self.drafts.reply_asks.pop_front() else {
            return;
        };
        let Some(job) = self.drafts.jobs.get(&id) else {
            return;
        };
        let (files, quote) = match job.owner {
            Owner::Reply => (self.reply_files.files().to_vec(), self.reply.read(cx).quote().cloned()),
            _ => (job.files.clone(), job.quote.clone()),
        };
        let Some(original) = job.original.clone() else {
            return;
        };
        let empty = parts.empty;
        let from = self.reply_alias(&original);
        let message = reply_message(&original, &self.my_addresses(), from, parts, quote.as_ref(), files);
        self.snapshot(id, message, empty, cx);
    }

    /// The content of a job is here. Save it when it changed.
    fn snapshot(&mut self, id: u64, message: Outgoing, empty: bool, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if job.saving {
            job.pending = Some((message, empty));
            return;
        }
        if job.baseline {
            job.baseline = false;
            job.saved = Some(message);
            job.autosave.unchanged();
            return self.show_draft_state(cx);
        }
        let nothing = empty && job.autosave.known == Known::default();
        if nothing || job.saved.as_ref() == Some(&message) {
            job.autosave.unchanged();
            return self.settled(id, None, cx);
        }
        if !files_ready(&message.files) {
            job.autosave.later(Instant::now());
            if job.then == Then::Close {
                job.then = Then::Nothing;
                if let Owner::Composer(view) = job.owner.clone() {
                    let problem = "a file did not load".to_string();
                    view.update(cx, |composer, cx| composer.ask_soon(Ask::NotSaved(problem), cx));
                }
            }
            return self.show_draft_state(cx);
        }
        self.save(id, message, cx);
    }

    fn save(&mut self, id: u64, message: Outgoing, cx: &mut Context<Self>) {
        let Some(store) = self.draft_store() else {
            return;
        };
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        job.saving = true;
        job.autosave.shown = Shown::Saving;
        job.marker.quote = message.quote;
        let known = job.autosave.known.clone();
        let (marker, token) = (job.marker.header(), job.marker.token.clone());
        let (thread, original) = (job.thread.clone(), job.original.clone());
        // A save on close goes now. An autosave waits for the quota and for a view load.
        let background = job.then == Then::Nothing && job.held.is_none();
        self.show_draft_state(cx);
        cx.spawn(async move |this, cx| {
            let session = store.clone();
            let saved = message.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let files = crate::attach::load(&message.files, &message.inline)?;
                    let mut draft = respond::draft(&message, original.as_ref(), &files);
                    draft.marker = Some(&marker);
                    autosave::save(store.as_ref(), &known, &token, &draft, thread.as_deref(), background)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.is_current_draft_store(&session) {
                    this.saved(id, saved, result, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn saved(&mut self, id: u64, message: Outgoing, result: Result<Outcome>, cx: &mut Context<Self>) {
        // A token without the scopes of Fax, or a revoked token, ends the session.
        // Then no autosave tries again. A held message and a message to schedule are
        // only in their job, so they keep the job and its usual error path.
        if let Err(error) = &result
            && let Some(end) = super::session_end(&format!("{error:#}"))
            && self
                .drafts
                .jobs
                .get(&id)
                .is_none_or(|job| job.held.is_none() && !matches!(job.then, Then::Schedule(_)))
        {
            self.end_session(end, cx);
            return self.set_status(error.to_string(), cx);
        }
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let created = job.autosave.known.draft.is_none();
        job.saving = false;
        job.autosave.finish(&result, Instant::now());
        if result.is_err() && matches!(job.then, Then::Schedule(_)) && job.pending.is_none() {
            // A closed editor gives no new snapshot: the next try saves this content.
            job.pending = Some((message.clone(), false));
        }
        if let Ok(Outcome::Done(_)) = result {
            job.saved = Some(message);
            if let (Some(Held { state: hold::State::Holding(_), .. }), Some(draft)) = (&job.held, &job.autosave.known.draft) {
                self.drafts.held.add(&draft.id, unix_now());
            }
            if created {
                self.load_draft_count(cx);
            }
            // A message of the outbox is safe in Drafts now.
            self.edit_done(id);
        }
        // The content that came while the save ran saves next.
        let job = self.drafts.jobs.get_mut(&id).expect("the job is there");
        if let Some((message, empty)) = job.pending.take()
            && matches!(job.then, Then::Close | Then::Nothing | Then::Schedule(_))
            && matches!(result, Ok(Outcome::Done(_)))
        {
            return self.snapshot(id, message, empty, cx);
        }
        self.settled(id, Some(&result), cx);
    }

    /// No save runs for the job now. Do what waits for it.
    fn settled(&mut self, id: u64, result: Option<&Result<Outcome>>, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let then = std::mem::replace(&mut job.then, Then::Nothing);
        let owner = job.owner.clone();
        let conflict = match result {
            Some(Ok(Outcome::Changed)) => Some(Ask::Changed),
            Some(Ok(Outcome::Gone)) => Some(Ask::Gone),
            _ => None,
        };
        match then {
            Then::Send(message) => return self.deliver(id, *message, cx),
            Then::Discard => return self.discard_job(id, cx),
            Then::Schedule(at) => return self.schedule_saved(id, at, result, cx),
            Then::Close => match (result, &owner) {
                (None | Some(Ok(Outcome::Done(_))), _) => {
                    self.drafts.jobs.remove(&id);
                    if let Owner::Composer(view) = &owner
                        && self.compose.as_ref().is_some_and(|compose| compose.view == *view)
                    {
                        self.compose = None;
                        cx.notify();
                    }
                }
                (Some(Err(error)), Owner::Composer(view)) => {
                    let error = error.to_string();
                    view.update(cx, |composer, cx| composer.ask_soon(Ask::NotSaved(error), cx));
                }
                (Some(Err(_)), _) => {
                    // A reply box that closed tries again later.
                    job.then = Then::Close;
                    if let Some((message, empty)) = job.pending.take() {
                        job.pending = Some((message, empty));
                    }
                }
                (Some(Ok(_)), Owner::Composer(_)) => {}
                (Some(Ok(_)), _) => {
                    self.drafts.jobs.remove(&id);
                    self.set_status("A reply draft changed in another app. Fax did not save over it.", cx);
                }
            },
            Then::Nothing => {}
        }
        if let (Some(ask), Owner::Composer(view)) = (conflict, owner) {
            view.update(cx, |composer, cx| composer.ask_soon(ask, cx));
        }
        self.show_draft_state(cx);
    }

    /// Show the save state in the composer. The reply box reads it in its render.
    fn show_draft_state(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if let Some(compose) = &self.compose
            && let Some(job) = self.drafts.jobs.get(&compose.job)
        {
            let text = job.autosave.shown.text(now);
            let has_draft = job.autosave.known != Known::default();
            compose
                .view
                .update(cx, |composer, cx| composer.set_saved(text, has_draft, cx));
        }
        cx.notify();
    }

    /// The save state of the reply box.
    pub(super) fn reply_saved(&self) -> Option<String> {
        let job = self.drafts.jobs.get(&self.drafts.reply?)?;
        job.autosave.shown.text(Instant::now())
    }

    /// The user closes the composer: save it, then close it.
    pub(super) fn close_composer(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.compose_job() else {
            return;
        };
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if let Shown::Stopped(_) = job.autosave.shown {
            // A conflict waits for the user.
            let ask = match job.autosave.shown.text(Instant::now()).as_deref() {
                Some("Changed in another app") => Ask::Changed,
                _ => Ask::Gone,
            };
            if let Owner::Composer(view) = job.owner.clone() {
                view.update(cx, |composer, cx| composer.ask_soon(ask, cx));
            }
            return;
        }
        job.then = Then::Close;
        job.autosave.now(Instant::now());
        // While a save runs, the snapshot waits for it.
        self.ask_snapshot(id, cx);
    }

    /// The thread of the reply box closes: save its text as a draft first.
    pub(super) fn close_reply(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.drafts.reply.take() else {
            return;
        };
        let files = self.reply_files.files().to_vec();
        let quote = self.reply.read(cx).quote().cloned();
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if !job.autosave.dirty() && job.autosave.known == Known::default() && !job.saving {
            self.drafts.jobs.remove(&id);
            return;
        }
        // The snapshot comes after the reset of the reply box, with the old text.
        job.files = files;
        job.quote = quote;
        job.then = Then::Close;
        self.drafts.reply_asks.push_back(id);
        job.autosave.start();
        self.reply.update(cx, |reply, cx| reply.snapshot(cx));
        if let Some(job) = self.drafts.jobs.get_mut(&id) {
            job.owner = Owner::Closed;
        }
    }

    /// Send the message of the composer through its job, now or at the time `at`.
    pub(super) fn send_composer(&mut self, message: Outgoing, at: Option<i64>, cx: &mut Context<Self>) {
        let Some(id) = self.compose_job() else {
            return;
        };
        if let Some(compose) = &self.compose
            && let Some(job) = self.drafts.jobs.get_mut(&id)
            && let Some(answer) = &compose.answer
        {
            job.thread = Some(answer.thread_id.clone());
            job.original = Some(answer.message.clone());
            job.marker.kind = Some(answer.kind);
        }
        match at {
            Some(at) => self.schedule_job(id, message, at, cx),
            None => self.send_job(id, message, cx),
        }
    }

    /// Send the reply box, now or at the time `at`. Its job ends, and the next text
    /// starts a new one.
    pub(super) fn send_reply_box(&mut self, message: Outgoing, thread: Thread, at: Option<i64>, cx: &mut Context<Self>) {
        let id = match self.drafts.reply.take() {
            Some(id) => id,
            None => self.new_job(Owner::Closed, Some(Respond::Reply), None, None),
        };
        if let Some(job) = self.drafts.jobs.get_mut(&id) {
            job.owner = Owner::Closed;
            job.thread = Some(thread.id.clone());
            job.original.get_or_insert_with(|| thread.last().clone());
            job.reply = true;
        }
        match at {
            Some(at) => self.schedule_job(id, message, at, cx),
            None => self.send_job(id, message, cx),
        }
    }

    /// Send later: close the editor, save the message as a draft now, and schedule
    /// that draft after the save.
    fn schedule_job(&mut self, id: u64, message: Outgoing, at: i64, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if let Owner::Composer(view) = &job.owner
            && self.compose.as_ref().is_some_and(|compose| compose.view == *view)
        {
            self.compose = None;
        }
        job.owner = Owner::Closed;
        job.baseline = false;
        job.then = Then::Schedule(at);
        if job.saving {
            // The content saves after the save that runs.
            job.pending = Some((message, false));
            return self.set_status("Scheduling…", cx);
        }
        self.set_status("Scheduling…", cx);
        self.snapshot(id, message, false, cx);
    }

    /// The save before a schedule ended. A failed save tries again later.
    fn schedule_saved(&mut self, id: u64, at: i64, result: Option<&Result<Outcome>>, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        match result {
            Some(Err(error)) => {
                job.then = Then::Schedule(at);
                return self.set_status(format!("Not scheduled yet: {error}. Fax tries again"), cx);
            }
            Some(Ok(Outcome::Changed | Outcome::Gone)) => {
                self.drafts.jobs.remove(&id);
                return self.set_status("Not scheduled: the draft changed in another app", cx);
            }
            _ => {}
        }
        let job = self.drafts.jobs.remove(&id).expect("the job is there");
        let (Some(draft), Some(message)) = (job.autosave.known.draft, job.saved) else {
            return self.set_status("Not scheduled: the message is empty", cx);
        };
        self.load_draft_count(cx);
        self.add_scheduled(draft, at, &message, cx);
    }

    fn send_job(&mut self, id: u64, message: Outgoing, cx: &mut Context<Self>) {
        if self.drafts.undo_send > 0 {
            return self.hold(id, message, cx);
        }
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if job.saving {
            // The send comes after the save that runs.
            job.then = Then::Send(Box::new(message));
            job.pending = None;
            return self.set_status("Sending…", cx);
        }
        self.deliver(id, message, cx);
    }

    /// Send a message: through its draft when Fax saved one, else as a new message.
    /// It is the one send function of the app. A later version can delay it.
    fn deliver(&mut self, id: u64, message: Outgoing, cx: &mut Context<Self>) {
        let (Some(store), Some(job)) = (self.draft_store(), self.drafts.jobs.get_mut(&id)) else {
            return;
        };
        job.saving = true;
        let known = job.autosave.known.clone();
        let token = job.marker.token.clone();
        // The outbox finds the draft of the message again with this header.
        job.marker.quote = message.quote;
        let marker = job.marker.header();
        let (thread, original) = (job.thread.clone(), job.original.clone());
        let owner = job.owner.clone();
        self.record(&message, original.as_ref(), thread.as_deref());
        self.set_status("Sending…", cx);
        cx.spawn(async move |this, cx| {
            let session = store.clone();
            let (result, unsent) = cx
                .background_executor()
                .spawn(async move {
                    // Local files are read now, and leave memory after the send.
                    let files = match crate::attach::load(&message.files, &message.inline) {
                        Ok(files) => files,
                        Err(error) => return (Err(error), None),
                    };
                    let mut draft = respond::draft(&message, original.as_ref(), &files);
                    let result = autosave::send(store.as_ref(), &known, &token, &draft, thread.as_deref());
                    // Without a connection, the complete message goes into the outbox.
                    let waits = result.as_ref().err().and_then(|e| super::outbox::waits(e, known.draft.is_some()));
                    let unsent = waits.map(|sending| {
                        draft.marker = Some(&marker);
                        (draft.rfc822(), sending)
                    });
                    (result, unsent)
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.is_current_draft_store(&session) {
                    return;
                }
                let open = match &owner {
                    Owner::Composer(view) => this.compose.as_ref().is_some_and(|c| c.view == *view),
                    _ => false,
                };
                if let Some(job) = this.drafts.jobs.get_mut(&id) {
                    job.saving = false;
                }
                if let Some((raw, sending)) = unsent
                    && this.queue_send(id, open, raw, sending, cx)
                {
                    return this.show_draft_state(cx);
                }
                let held = this.drafts.jobs.get(&id).is_some_and(|job| job.held.is_some());
                if held {
                    return this.held_result(id, result, cx);
                }
                match result {
                    Ok(Outcome::Done(_)) => {
                        this.drafts.jobs.remove(&id);
                        this.edit_done(id);
                        if open {
                            this.compose = None;
                        }
                        this.set_status("Sent", cx);
                        this.sent(cx);
                        this.play(super::sound::Sound::Sent);
                        this.load_draft_count(cx);
                        this.sync(cx);
                    }
                    Ok(outcome) => {
                        if let Some(job) = this.drafts.jobs.get_mut(&id) {
                            job.autosave.finish(&Ok(outcome.clone()), Instant::now());
                        }
                        if let (true, Owner::Composer(view)) = (open, &owner) {
                            let ask = if outcome == Outcome::Changed { Ask::Changed } else { Ask::Gone };
                            view.update(cx, |composer, cx| composer.ask_soon(ask, cx));
                        }
                        this.end_send(&owner, cx);
                        this.set_status("Not sent: the draft changed in another app", cx);
                    }
                    Err(error) => {
                        this.end_send(&owner, cx);
                        this.set_status(not_sent(&error), cx);
                    }
                }
                this.show_draft_state(cx);
            })
            .ok();
        })
        .detach();
    }

    /// A send did not reach Gmail: the message `raw` goes into the outbox, and the
    /// composer or the reply box closes. `sending` says that Gmail may have sent it.
    /// False when the outbox did not take it: then the send fails as before.
    fn queue_send(&mut self, id: u64, open: bool, raw: String, sending: bool, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.drafts.jobs.get(&id) else {
            return false;
        };
        let draft = job.autosave.known.draft.as_ref().map(|d| d.id.clone());
        let expect = job.autosave.known.expect.clone();
        if !self.add_unsent(draft.clone(), expect, job.thread.clone(), raw, sending) {
            return false;
        }
        self.drafts.jobs.remove(&id);
        self.edit_done(id);
        if let Some(draft) = &draft {
            self.drafts.held.remove(draft);
        }
        if open {
            self.compose = None;
        }
        self.set_status("", cx);
        self.show_notice("No connection. The message waits in the Outbox".into(), None, cx);
        true
    }

    /// A send did not go. The composer can send again.
    fn end_send(&mut self, owner: &Owner, _: &mut Context<Self>) {
        if let Some(compose) = self.compose.as_mut()
            && let Owner::Composer(view) = owner
            && compose.view == *view
        {
            compose.sending = false;
        }
    }

    /// The user discards the message of the composer, and its draft in Gmail.
    pub(super) fn discard_composer(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.compose_job() else {
            return;
        };
        // The user discards a message of the outbox too.
        self.edit_done(id);
        self.compose = None;
        cx.notify();
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        job.owner = Owner::Closed;
        job.pending = None;
        if job.saving {
            job.then = Then::Discard;
            return;
        }
        self.discard_job(id, cx);
    }

    fn discard_job(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.remove(&id) else {
            return;
        };
        if job.autosave.known == Known::default() {
            return;
        }
        let Some(store) = self.draft_store() else {
            return;
        };
        let (known, token) = (job.autosave.known.clone(), job.marker.token.clone());
        let message = job.autosave.known.draft.as_ref().map(|d| d.message_id.clone());
        cx.spawn(async move |this, cx| {
            let session = store.clone();
            let result = cx
                .background_executor()
                .spawn(async move { autosave::discard(store.as_ref(), &known, &token) })
                .await;
            this.update(cx, |this, cx| {
                if !this.is_current_draft_store(&session) {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.remove_draft_messages(message.as_slice(), cx);
                        this.set_status("Draft discarded", cx);
                        this.load_draft_count(cx);
                    }
                    Err(error) => this.set_status(format!("Draft not discarded: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// The user answered a question about a draft that changed or went away.
    pub(super) fn resolve(&mut self, resolution: Resolution, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.compose_job() else {
            return;
        };
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let now = Instant::now();
        match resolution {
            Resolution::Mine => {
                let draft = job.autosave.known.draft.clone();
                job.autosave.resume(
                    Known {
                        draft,
                        expect: None,
                        unsure: false,
                    },
                    now,
                );
            }
            Resolution::New => {
                job.marker = Marker::new(job.marker.kind);
                job.saved = None;
                job.autosave.resume(Known::default(), now);
            }
            Resolution::Theirs => {
                let draft = job.autosave.known.draft.as_ref().map(|d| d.id.clone());
                self.drafts.jobs.remove(&id);
                self.compose = None;
                if let Some(draft) = draft {
                    self.open_draft(Some(draft), None, window, cx);
                }
                return cx.notify();
            }
        }
        self.start_ticks(cx);
        self.show_draft_state(cx);
    }

    /// Open a draft in the composer: by draft id, or by the id of its message.
    pub(super) fn open_draft(
        &mut self,
        draft: Option<String>,
        message: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.draft_store() else {
            return;
        };
        if self.compose.is_some() {
            return self.set_status("Close the open message first", cx);
        }
        self.set_status("Opening the draft…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let session = store.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let id = match (draft, message) {
                        (Some(id), _) => id,
                        (None, Some(message)) => store
                            .list(false)?
                            .0
                            .into_iter()
                            .find(|d| d.message_id == message)
                            .map(|d| d.id)
                            .ok_or_else(|| anyhow!("Gmail has no such draft now"))?,
                        (None, None) => return Err(anyhow!("no draft")),
                    };
                    store.open(&id)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                if !this.is_current_draft_store(&session) {
                    return;
                }
                match result {
                    Ok(opened) => this.show_draft(opened, window, cx),
                    Err(error) => this.set_status(format!("Draft not opened: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn show_draft(&mut self, opened: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let known = Known::of(opened.reference.clone());
        self.show_opened(opened, known, true, window, cx);
    }

    /// A message of the outbox comes back into the composer: the raw message, and
    /// the id of its Gmail draft when Fax knows it. Without an id, the token of the
    /// message finds a draft that a create may have made. The message saves at once,
    /// so that it is safe in Drafts. The result is the job of the composer, or `None`
    /// when the composer did not open.
    pub(super) fn open_unsent(
        &mut self,
        raw: &str,
        draft: Option<String>,
        thread: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let reference = DraftRef {
            id: draft.clone().unwrap_or_default(),
            message_id: String::new(),
            thread_id: thread.unwrap_or_default(),
        };
        let known = Known {
            unsure: draft.is_none(),
            draft: draft.is_some().then(|| reference.clone()),
            expect: None,
        };
        if !self.show_opened(open_raw(reference, raw), known, false, window, cx) {
            return None;
        }
        self.compose_job()
    }

    /// The job `id` is there: its editor is open, or its last save or send runs.
    pub(super) fn has_job(&self, id: u64) -> bool {
        self.drafts.jobs.contains_key(&id)
    }

    /// Show an opened draft in the composer. `known` is what Fax knows about its Gmail
    /// draft. With `baseline`, a close without a change saves nothing.
    fn show_opened(
        &mut self,
        opened: Opened,
        known: Known,
        baseline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.open_compose(window, cx) else {
            return false;
        };
        // A change of a scheduled message would stop its send. Gmail web also cancels
        // the schedule when the user opens the message.
        self.unschedule(&opened.reference.id, cx);
        let content = content::content(&opened);
        let kind = content
            .marker
            .kind
            .or((!opened.in_reply_to.is_empty()).then_some(Respond::Reply));
        let files = super::attach::forwarded(
            &opened.message.id,
            content.files.clone(),
            self.fixture.is_some(),
        );
        view.update(cx, |composer, cx| {
            composer.open_draft(&content, files.clone(), kind.is_some(), window, cx)
        });
        let id = self.compose_job().expect("the composer has a job");
        let thread = kind.map(|_| opened.reference.thread_id.clone());
        let original = kind.map(|_| original_of(&opened));
        if let (Some(kind), Some(compose)) = (kind, self.compose.as_mut()) {
            compose.answer = Some(respond::Answer {
                thread_id: opened.reference.thread_id.clone(),
                message: original.clone().expect("an answer has an original"),
                kind,
            });
        }
        if let Some(job) = self.drafts.jobs.get_mut(&id) {
            job.autosave = Autosave::new(known);
            if baseline {
                job.autosave.shown = Shown::Saved;
            }
            job.marker = content.marker.clone();
            job.marker.kind = kind;
            job.thread = thread;
            job.original = original;
            job.baseline = baseline;
        }
        self.load_files(&files, &opened.message.attachments, cx);
        self.set_status("", cx);
        // The content as opened, so that a close without a change saves nothing.
        if let Some(job) = self.drafts.jobs.get_mut(&id) {
            job.autosave.start();
        }
        view.update(cx, |composer, cx| composer.snapshot(cx));
        self.show_draft_state(cx);
        true
    }

    /// The draft link of a message in the mail view.
    pub(super) fn draft_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = respond::parse_draft_link(url, &self.files.token) {
            self.edit_draft(id, window, cx);
        }
    }

    /// Enter in the Drafts view opens the draft of the open thread.
    pub(super) fn open_selected_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.view != view() {
            return false;
        }
        let Some(message) = self.selected_thread().and_then(Thread::draft).map(|m| m.id.clone()) else {
            return false;
        };
        self.open_draft(None, Some(message), window, cx);
        true
    }

    /// `#` or the hover action in the Drafts view: ask before the discard of the
    /// drafts of these threads.
    pub(super) fn ask_discard(&mut self, threads: Vec<String>, cx: &mut Context<Self>) {
        if !threads.is_empty() {
            self.drafts.confirm = Some(threads);
            cx.notify();
        }
    }

    pub(super) fn discard_asked(&self) -> bool {
        self.drafts.confirm.is_some()
    }

    pub(super) fn cancel_discard(&mut self, cx: &mut Context<Self>) {
        self.drafts.confirm = None;
        cx.notify();
    }

    /// The user said yes: delete the drafts of the threads permanently.
    pub(super) fn confirm_discard(&mut self, cx: &mut Context<Self>) {
        let (Some(threads), Some(store)) = (self.drafts.confirm.take(), self.draft_store()) else {
            return;
        };
        let messages: Vec<String> = self
            .threads
            .iter()
            .filter(|t| threads.contains(&t.id))
            .flat_map(|t| t.messages.iter().filter(|m| m.is_draft()).map(|m| m.id.clone()))
            .collect();
        let count = messages.len();
        self.selection.clear();
        self.set_status("Discarding…", cx);
        cx.spawn(async move |this, cx| {
            let session = store.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (list, _) = store.list(false)?;
                    let mut done = Vec::new();
                    for draft in list.iter().filter(|d| messages.contains(&d.message_id)) {
                        store.delete(&draft.id)?;
                        done.push(draft.message_id.clone());
                    }
                    Ok::<_, anyhow::Error>(done)
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.is_current_draft_store(&session) {
                    return;
                }
                match result {
                    Ok(done) => {
                        this.remove_draft_messages(&done, cx);
                        let text = match count {
                            1 => "Draft discarded".to_string(),
                            n => format!("{n} drafts discarded"),
                        };
                        this.set_status(text, cx);
                    }
                    Err(error) => this.set_status(format!("Drafts not discarded: {error}"), cx),
                }
                this.load_draft_count(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Take discarded drafts out of their threads, and a thread without messages out
    /// of the list.
    fn remove_draft_messages(&mut self, messages: &[String], cx: &mut Context<Self>) {
        let strip = |threads: &mut Vec<Thread>| {
            for thread in threads.iter_mut() {
                thread.messages.retain(|m| !messages.contains(&m.id));
            }
            threads.retain(|t| !t.messages.is_empty());
        };
        strip(&mut self.threads);
        if let Some(fixture) = self.fixture.as_mut() {
            strip(fixture);
        }
        let threads = &self.threads;
        self.listed.retain(|r| threads.iter().any(|t| t.id == r.id));
        if let Some(selected) = &self.selected
            && !self.threads.iter().any(|t| &t.id == selected)
        {
            self.selected = None;
        }
        cx.notify();
    }

    /// The question of a discard in the list, where the notice shows.
    pub(super) fn render_discard_prompt(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let threads = self.drafts.confirm.as_ref()?;
        let text = match threads.len() {
            1 => "Delete this draft permanently?".to_string(),
            n => format!("Delete {n} drafts permanently?"),
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(8.))
                .rounded(theme::RADIUS_6)
                .font_weight(theme::WEIGHT_MEDIUM)
                .cursor_pointer()
                .child(label)
        };
        let content = div()
            .id("discard-question")
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(36.))
            .pl(px(12.))
            .pr(px(4.))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .child(text)
            .child(
                button("discard-cancel", "Cancel")
                    .text_color(p.text_secondary)
                    .hover(|style| style.bg(p.hover))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_discard(cx))),
            )
            .child(
                button("discard-confirm", "Discard")
                    .bg(p.destructive)
                    .text_color(p.destructive_foreground)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_discard(cx))),
            )
            .test_support();
        Some(
            div()
                .absolute()
                .bottom(px(24.))
                .left(super::SIDEBAR_WIDTH)
                .w(super::LIST_WIDTH + px(2.))
                .flex()
                .justify_center()
                .child(content),
        )
    }
}

/// The steps of the scenes with drafts. Demo mode only.
impl Fax {
    /// The drafts in Gmail of demo mode, for the tests.
    #[cfg(test)]
    pub(super) fn demo_drafts_now(&self) -> Vec<(DraftRef, String)> {
        let demo = self.drafts.demo.as_ref().expect("demo mode");
        demo.drafts.lock().unwrap().0.clone()
    }

    /// The open editor saves now: the composer, or else the reply box.
    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.compose_job().or(self.drafts.reply) else {
            return;
        };
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        job.autosave.now(Instant::now());
        self.ask_snapshot(id, cx);
    }

    /// Put a draft into Gmail of demo mode.
    pub(super) fn add_demo_draft(&mut self, reference: DraftRef, raw: String) {
        if let Some(demo) = &self.drafts.demo {
            demo.drafts.lock().unwrap().0.push((reference, raw));
            self.drafts.count = demo.count();
        }
    }

    /// A different client changes the draft `id` of demo mode.
    pub(super) fn demo_change_draft(&mut self, id: &str) {
        if let Some(demo) = &self.drafts.demo
            && let Some((reference, _)) = demo.drafts.lock().unwrap().0.iter_mut().find(|(r, _)| r.id == id)
        {
            reference.message_id = format!("{}-web", reference.message_id);
        }
    }

    /// The saves of demo mode fail with `error`, or work again with `None`.
    pub(super) fn demo_save_error(&mut self, error: Option<&str>) {
        if let Some(demo) = &self.drafts.demo {
            *demo.fail.lock().unwrap() = error.map(str::to_string);
        }
    }

    /// The sends of demo mode fail as without a network, or with `false`, as before.
    pub(super) fn demo_send_lost(&mut self, lost: bool) {
        if let Some(demo) = &self.drafts.demo {
            *demo.lost.lock().unwrap() = lost;
        }
    }

    /// The draft of the open composer changes in another app, or with `gone`, the
    /// other app sends or discards it.
    pub(super) fn demo_draft_elsewhere(&mut self, gone: bool) {
        let (Some(demo), Some(id)) = (&self.drafts.demo, self.compose_job()) else {
            return;
        };
        let Some(draft) = self.drafts.jobs.get(&id).and_then(|job| job.autosave.known.draft.clone()) else {
            return;
        };
        let mut drafts = demo.drafts.lock().unwrap();
        if gone {
            drafts.0.retain(|(r, _)| r.id != draft.id);
        } else if let Some((reference, _)) = drafts.0.iter_mut().find(|(r, _)| r.id == draft.id) {
            reference.message_id = format!("{}-web", reference.message_id);
        }
    }
}

impl Fax {
    /// Undo Send: close the editor, save the message as a draft now, and send it at
    /// the end of the hold.
    fn hold(&mut self, id: u64, message: Outgoing, cx: &mut Context<Self>) {
        let seconds = self.drafts.undo_send;
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if let Owner::Composer(view) = &job.owner
            && self.compose.as_ref().is_some_and(|compose| compose.view == *view)
        {
            self.compose = None;
        }
        let state = hold::State::start(Instant::now(), seconds);
        job.owner = Owner::Closed;
        job.then = Then::Nothing;
        job.baseline = false;
        job.held = Some(Held {
            state,
            message: message.clone(),
        });
        if let Some(draft) = &job.autosave.known.draft {
            self.drafts.held.add(&draft.id, unix_now());
        }
        // The content goes to Gmail now, so that it is safe while the hold runs.
        self.snapshot(id, message, false, cx);
        self.show_held_notice(id, "Sending…".into(), Some(Duration::from_secs(seconds)), cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(seconds)).await;
            this.update(cx, |this, cx| this.release(id, state, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// The end of the hold `state` of a job: send the message, unless the user
    /// undid it or sent it again with a new hold.
    fn release(&mut self, id: u64, state: hold::State, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let Some(held) = job.held.as_mut().filter(|held| held.state == state) else {
            return;
        };
        if !held.state.release() {
            return;
        }
        let message = held.message.clone();
        if job.saving {
            // The send comes after the save that runs, with the newest content.
            job.then = Then::Send(Box::new(message));
            job.pending = None;
            return;
        }
        self.deliver(id, message, cx);
    }

    /// A message waits in the Undo Send hold, or its send after the hold runs.
    pub(super) fn send_held(&self) -> bool {
        self.drafts.jobs.values().any(|job| {
            let state = job.held.as_ref().map(|held| held.state);
            matches!(state, Some(hold::State::Holding(_) | hold::State::Sending))
        })
    }

    /// Demo mode: end each hold now.
    pub(super) fn release_holds(&mut self, cx: &mut Context<Self>) {
        let holds: Vec<(u64, hold::State)> = self
            .drafts
            .jobs
            .iter()
            .filter_map(|(id, job)| Some((*id, job.held.as_ref()?.state)))
            .collect();
        for (id, state) in holds {
            self.release(id, state, cx);
        }
    }

    /// The result of the send after a hold. A failed send keeps the draft, and the
    /// notice can open the message again.
    fn held_result(&mut self, id: u64, result: Result<Outcome>, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        if let Some(draft) = &job.autosave.known.draft {
            self.drafts.held.remove(&draft.id);
        }
        match result {
            Ok(Outcome::Done(_)) => {
                self.drafts.jobs.remove(&id);
                self.edit_done(id);
                self.set_status("Sent", cx);
                self.play(super::sound::Sound::Sent);
                self.sent(cx);
                self.load_draft_count(cx);
                self.sync(cx);
            }
            Ok(outcome) => {
                job.autosave.finish(&Ok(outcome), Instant::now());
                if let Some(held) = job.held.as_mut() {
                    held.state.fail();
                }
                let text = "Not sent: the draft changed in another app";
                self.set_status(text, cx);
                self.show_held_notice(id, text.into(), None, cx);
            }
            Err(error) => {
                if let Some(held) = job.held.as_mut() {
                    held.state.fail();
                }
                self.set_status(not_sent(&error), cx);
                self.show_held_notice(id, "Not sent. The message is in Drafts".into(), None, cx);
            }
        }
        self.show_draft_state(cx);
    }

    /// Undo of a hold, or Open after a failed send: the message comes back into the
    /// composer, with its job and its draft.
    pub(super) fn undo_send(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let Some(held) = job.held.as_mut() else {
            return;
        };
        if self.compose.is_some() && matches!(held.state, hold::State::Failed) {
            return self.set_status("Close the open message first", cx);
        }
        if !held.state.undo() {
            return;
        }
        let message = job.held.take().expect("the job holds a message").message;
        if let Some(draft) = &job.autosave.known.draft {
            self.drafts.held.remove(&draft.id);
        }
        if job.reply && job.thread.is_some() && job.thread == self.selected {
            return self.undo_into_reply(id, message, window, cx);
        }
        if self.compose.is_some() {
            // The message stays a draft. The save that runs ends the job.
            if job.saving {
                job.then = Then::Close;
            } else {
                self.drafts.jobs.remove(&id);
            }
            self.show_notice("Sending undone. The message is in Drafts".into(), None, cx);
            return self.load_draft_count(cx);
        }
        let Some(view) = self.open_compose(window, cx) else {
            return;
        };
        // The composer gets the job of the message, not a new one.
        let new = self.compose_job().expect("the composer has a job");
        self.drafts.jobs.remove(&new);
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let kind = job.marker.kind;
        let content = content::of_outgoing(&message, &job.marker);
        view.update(cx, |composer, cx| {
            composer.open_draft(&content, message.files.clone(), kind.is_some(), window, cx)
        });
        job.owner = Owner::Composer(view.clone());
        job.baseline = true;
        if let Some(compose) = self.compose.as_mut() {
            compose.job = id;
            if let (Some(kind), Some(thread_id), Some(message)) = (kind, job.thread.clone(), job.original.clone()) {
                compose.answer = Some(respond::Answer { thread_id, message, kind });
            }
        }
        // The content as it came back, so that a close without a change saves nothing.
        if let Some(job) = self.drafts.jobs.get_mut(&id)
            && !job.saving
        {
            job.autosave.start();
        }
        view.update(cx, |composer, cx| composer.snapshot(cx));
        self.show_notice("Sending undone".into(), None, cx);
        self.show_draft_state(cx);
    }
}

/// The jobs of the reply box on demand (see `reply_box.rs`): its draft in the
/// thread, a reply draft in the box, Undo of a reply, and the move of a reply into
/// the composer.
impl Fax {
    /// The Gmail message of the saved draft of the reply box.
    pub(super) fn reply_draft_message(&self) -> Option<String> {
        let job = self.drafts.jobs.get(&self.drafts.reply?)?;
        job.autosave.known.draft.as_ref().map(|draft| draft.message_id.clone())
    }

    /// The message that the reply box answers: the newest message of the thread when
    /// the job of the box started. A message that arrives later does not change it.
    pub(super) fn reply_original(&self) -> Option<Message> {
        let job = self.drafts.reply.and_then(|id| self.drafts.jobs.get(&id));
        job.and_then(|job| job.original.clone())
            .or_else(|| self.selected_thread().map(|thread| thread.last().clone()))
    }

    /// "Edit draft" in the mail view: a reply draft that the reply box can hold
    /// opens in the box. Other drafts open in the composer.
    fn edit_draft(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.draft_store() else {
            return;
        };
        if self.compose.is_some() {
            return self.set_status("Close the open message first", cx);
        }
        self.set_status("Opening the draft…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let session = store.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let id = store
                        .list(false)?
                        .0
                        .into_iter()
                        .find(|d| d.message_id == message)
                        .map(|d| d.id)
                        .ok_or_else(|| anyhow!("Gmail has no such draft now"))?;
                    store.open(&id)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                // A result of an earlier session does not open.
                if !this.is_current_draft_store(&session) {
                    return;
                }
                match result {
                    Ok(opened) if this.fits_reply_box(&opened) => this.show_reply_draft(opened, window, cx),
                    Ok(opened) => this.show_draft(opened, window, cx),
                    Err(error) => this.set_status(format!("Draft not opened: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// The draft is a reply to the newest message of the open thread, with the
    /// recipients and the subject of the reply box, and without parts that the box
    /// cannot show: Cc, Bcc, files or lost formats.
    fn fits_reply_box(&self, opened: &Opened) -> bool {
        let Some(thread) = self.selected_thread() else {
            return false;
        };
        let content = content::content(opened);
        let original = thread.last();
        let kind = content
            .marker
            .kind
            .or((!opened.in_reply_to.is_empty()).then_some(Respond::Reply));
        let (to, _) = reply::recipients(original, &self.my_addresses(), Respond::Reply);
        let emails = |list: &[crate::compose::Recipient]| -> Vec<String> {
            list.iter().map(|r| r.email.to_lowercase()).collect()
        };
        opened.reference.thread_id == thread.id
            && kind == Some(Respond::Reply)
            && opened.in_reply_to == original.rfc_id
            && emails(&content.to) == emails(&to)
            && content.cc.is_empty()
            && content.bcc.is_empty()
            && content.subject == reply::subject(Respond::Reply, &original.subject)
            && content.files.is_empty()
            && content.lossy.is_empty()
            && !content.images_lost
    }

    /// Open a reply draft in the reply box, with its job.
    fn show_reply_draft(&mut self, opened: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let Some(original) = self.selected_thread().map(|thread| thread.last().clone()) else {
            return;
        };
        self.close_reply(cx);
        self.reset_reply(window, cx);
        let content = content::content(&opened);
        if super::from::find(&self.aliases, &content.from).is_some() {
            self.reply_from = Some(content.from.clone());
        }
        let signature = content.signature.clone().map(crate::signature::Signature::new);
        let default = self.reply_signature(cx);
        self.reply.update(cx, |reply, cx| {
            reply.open_draft(&content.body, signature, content.quote.clone(), content.below, window, cx);
            reply.set_default(default);
        });
        let thread = Some(opened.reference.thread_id.clone());
        let id = self.new_job(Owner::Reply, Some(Respond::Reply), thread, Some(original));
        self.drafts.reply = Some(id);
        if let Some(job) = self.drafts.jobs.get_mut(&id) {
            job.autosave = Autosave::new(Known::of(opened.reference.clone()));
            job.autosave.shown = Shown::Saved;
            job.marker = content.marker.clone();
            job.marker.kind = Some(Respond::Reply);
            job.baseline = true;
            // The content as opened, so that a close without a change saves nothing.
            job.autosave.start();
        }
        self.drafts.reply_asks.push_back(id);
        self.reply.update(cx, |reply, cx| reply.snapshot(cx));
        self.set_status("", cx);
        self.open_reply(window, cx);
    }

    /// Undo of a reply that the reply box sent: the message comes back into the box
    /// of its open thread, with its job and its draft.
    fn undo_into_reply(&mut self, id: u64, message: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reply(cx);
        self.reset_reply(window, cx);
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return;
        };
        let content = content::of_outgoing(&message, &job.marker);
        job.owner = Owner::Reply;
        job.baseline = true;
        job.reply = false;
        // The content as it came back, so that a close without a change saves nothing.
        if !job.saving {
            job.autosave.start();
        }
        self.drafts.reply = Some(id);
        let signature = content.signature.clone().map(crate::signature::Signature::new);
        let default = self.reply_signature(cx);
        self.reply.update(cx, |reply, cx| {
            reply.open_draft(&content.body, signature, content.quote.clone(), content.below, window, cx);
            reply.set_default(default);
        });
        self.reply_files.add(message.files.clone(), cx);
        self.drafts.reply_asks.push_back(id);
        self.reply.update(cx, |reply, cx| reply.snapshot(cx));
        self.show_notice("Sending undone".into(), None, cx);
        self.open_reply(window, cx);
        self.show_draft_state(cx);
    }

    /// `⌘⇧P`: the job of the reply box goes to the composer `view`, so that the
    /// reply keeps its one draft. A save that runs ends on this job. `files` and
    /// `quote` serve a snapshot of the box that still comes. False when the box had
    /// no job.
    pub(super) fn move_reply_job(&mut self, view: Entity<Composer>, files: Vec<Attached>, quote: Option<Quote>) -> bool {
        let (Some(id), Some(new)) = (self.drafts.reply.take(), self.compose_job()) else {
            return false;
        };
        let Some(job) = self.drafts.jobs.get_mut(&id) else {
            return false;
        };
        job.owner = Owner::Composer(view);
        job.files = files;
        job.quote = quote;
        job.baseline = true;
        if !job.saving {
            job.autosave.start();
        }
        self.drafts.jobs.remove(&new);
        if let Some(compose) = self.compose.as_mut() {
            compose.job = id;
        }
        true
    }
}

/// The time now in Unix seconds, for `held.json`.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// The reply of the reply box to `original`, as the reply box sends it.
pub(super) fn reply_message(
    original: &Message,
    me: &[String],
    from: Option<&crate::gmail::Alias>,
    parts: crate::editor::Parts,
    quote: Option<&Quote>,
    files: Vec<Attached>,
) -> Outgoing {
    let (to, _) = reply::recipients(original, me, Respond::Reply);
    let subject = reply::subject(Respond::Reply, &original.subject);
    let open = parts.quote.is_some().then_some(parts.open);
    let (text, html) = parts.mail();
    let (html, inline) = match quote {
        Some(quote) => quote.embed(html),
        None => (html, Vec::new()),
    };
    let (from, reply_address) = super::from::headers(from);
    Outgoing {
        from,
        reply_address,
        to: reply::header_items(&to),
        cc: Vec::new(),
        bcc: Vec::new(),
        subject,
        text,
        html,
        inline,
        files,
        quote: open,
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, TestAppContext};
    use crate::oauth;
    use crate::ui::test_support::{conversation, demo_drafts, inbox, input, open, press};

    #[gpui_kit::test]
    fn a_draft_count_from_an_old_session_does_not_change_the_sidebar(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        let count = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).count(&super::view()));
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.finish_draft_count(session, cx.background_spawn(async { Ok(3) }), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(count(cx), 3);

        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.finish_draft_count(session, cx.background_spawn(async { Ok(7) }), cx);
                fax.sign_out(cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(count(cx), 0);
    }

    /// The sent sound plays when Gmail has the message, after the Undo Send
    /// hold. A send that waits in the hold or that failed plays nothing.
    #[gpui_kit::test]
    fn the_sent_sound_plays_only_when_the_message_went_out(cx: &mut TestAppContext) {
        use crate::ui::sound::Sound;
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
                fax.notify.sounds.sent = true;
            })
        });
        let played = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).notify.sounds.played.clone());
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(gpui_kit::SharedString::from("compose-send"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(played(cx).is_empty());
        // Demo mode has no network, so the send after the hold fails.
        cx.executor().advance_clock(std::time::Duration::from_secs(10));
        cx.run_until_parked();
        assert!(played(cx).is_empty());
        // Gmail accepted the send.
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let id = *fax.drafts.jobs.keys().next().unwrap();
                fax.held_result(id, Ok(crate::autosave::Outcome::Done(None)), cx);
            })
        });
        assert_eq!(played(cx), [Sound::Sent]);
    }

    #[gpui_kit::test]
    fn a_draft_in_a_thread_changes_no_answer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = &mut fax.threads[0];
                let mut draft = thread.messages[0].clone();
                draft.id = "a-draft".into();
                draft.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
                draft.to = "Zed <zed@example.com>".into();
                draft.rfc_id = "<draft@example.com>".into();
                thread.messages.push(draft);
            })
        });
        // The newest message for an answer, a quote and Jev is the newest one that
        // is not a draft.
        cx.read(|cx| assert_eq!(fax.read(cx).threads[0].last().id, "a-2"));
        open(cx, window, "a");
        press(cx, window, "a");
        let (to, cc, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!((to, cc), (vec!["Ann Lee <ann@example.com>".to_string()], vec![]));
    }

    #[gpui_kit::test]
    fn the_reply_box_saves_a_draft_when_its_thread_closes(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Draft text");
        open(cx, window, "b");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        let (reference, raw) = &drafts[0];
        assert_eq!(reference.thread_id, "a");
        let opened = crate::gmail::drafts::open_raw(reference.clone(), raw);
        assert!(opened.message.body.contains("Draft text"), "{}", opened.message.body);
        assert_eq!(opened.in_reply_to, "<a2@example.com>");
        assert!(opened.marker.as_deref().is_some_and(|m| m.contains("kind=reply")));
        // A thread that the user only opened saves nothing.
        open(cx, window, "c");
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
    }

    #[gpui_kit::test]
    fn a_composer_saves_on_close_and_an_unchanged_draft_saves_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        // An untouched message saves nothing.
        press(cx, window, "c");
        press(cx, window, "escape");
        assert!(demo_drafts(cx, &fax).is_empty());
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));

        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        press(cx, window, "escape");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));

        // The draft opens again with its recipient. A close without a change does
        // not update it.
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.open_draft(Some(drafts[0].0.id.clone()), None, window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["ann@example.com"]);
        press(cx, window, "escape");
        let after = demo_drafts(cx, &fax);
        assert_eq!(after[0].0.message_id, drafts[0].0.message_id);
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
    }

    #[gpui_kit::test]
    fn a_draft_save_without_the_new_scope_ends_the_session(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.demo_save_error(Some(oauth::NEW_PERMISSION));
            })
        });
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        press(cx, window, "escape");
        cx.run_until_parked();
        // The autosave does not try again with the old token: the session ends.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.gmail.is_none());
            assert_eq!(fax.status.as_ref(), oauth::NEW_PERMISSION);
        });
    }

    #[gpui_kit::test]
    fn a_discard_in_the_drafts_view_asks_and_deletes_the_draft(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(true, cx);
                fax.set_view(crate::ui::drafts::view(), cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        let count = demo_drafts(cx, &fax).len();
        assert_eq!(cx.read(|cx| fax.read(cx).drafts.count), count);
        open(cx, window, "draft-offsite");
        press(cx, window, "#");
        assert!(cx.read(|cx| fax.read(cx).discard_asked()));
        // Escape keeps the draft.
        press(cx, window, "escape");
        assert!(!cx.read(|cx| fax.read(cx).discard_asked()));
        assert_eq!(demo_drafts(cx, &fax).len(), count);
        press(cx, window, "#");
        press(cx, window, "enter");
        let left = demo_drafts(cx, &fax);
        assert_eq!(left.len(), count - 1);
        assert!(!left.iter().any(|(r, _)| r.id == "r-offsite"));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.threads.iter().any(|t| t.id == "draft-offsite"));
            assert_eq!(fax.drafts.count, count - 1);
        });
    }
}

/// The tests of the jobs of the reply box on demand.
#[cfg(test)]
mod reply_box_tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::{AppContext as _, TestAppContext};
    use crate::ui::test_support::{conversation, demo_drafts, inbox, input, open, page_link, press};

    fn is_open(cx: &mut TestAppContext, fax: &gpui_kit::Entity<crate::ui::Fax>) -> bool {
        cx.read(|cx| fax.read(cx).reply_open)
    }

    fn notice(cx: &mut TestAppContext, fax: &gpui_kit::Entity<crate::ui::Fax>) -> String {
        cx.read(|cx| fax.read(cx).notice.as_ref().map(|n| n.text.to_string()).unwrap_or_default())
    }

    /// The number of drafts that demo mode created.
    fn created(cx: &mut TestAppContext, fax: &gpui_kit::Entity<crate::ui::Fax>) -> usize {
        cx.run_until_parked();
        cx.read(|cx| {
            let demo = fax.read(cx).drafts.demo.clone().unwrap();
            let drafts = demo.drafts.lock().unwrap();
            drafts.0.iter().filter(|(r, _)| r.id.starts_with("r-new-")).count()
        })
    }

    #[gpui_kit::test]
    fn undo_opens_the_reply_box_again_and_a_send_shows_sent(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Thanks");
        press(cx, window, "cmd-enter");
        cx.run_until_parked();
        assert!(!is_open(cx, &fax));
        assert_eq!(notice(cx, &fax), "Sending…");
        press(cx, window, "z");
        assert!(is_open(cx, &fax));
        assert!(!cx.read(|cx| fax.read(cx).reply.read(cx).is_empty(cx)));
        assert_eq!(notice(cx, &fax), "Sending undone");
        // The box has the job and the draft of the message again.
        press(cx, window, "cmd-enter");
        cx.run_until_parked();
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let id = *fax.drafts.jobs.keys().next().unwrap();
                fax.held_result(id, Ok(crate::autosave::Outcome::Done(None)), cx);
            })
        });
        assert_eq!(notice(cx, &fax), "Sent");
    }

    /// A message that arrives while the user writes in the reply box changes
    /// neither the recipient nor the message that the reply answers.
    #[gpui_kit::test]
    fn the_reply_box_answers_the_message_of_its_first_text(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "For Ann only");
        // Bob answers the thread, and the sync gives the new message.
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = &mut fax.threads[0];
                let mut bob = thread.messages[0].clone();
                bob.id = "a-3".into();
                (bob.from_name, bob.from_email) = ("Bob".into(), "bob@example.com".into());
                bob.rfc_id = "<a3@example.com>".into();
                thread.messages.push(bob);
            })
        });
        press(cx, window, "cmd-enter");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        let opened = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1);
        assert_eq!(opened.in_reply_to, "<a2@example.com>");
        assert!(opened.message.to.contains("ann@example.com"), "{}", opened.message.to);
        assert!(!opened.message.to.contains("bob@example.com"), "{}", opened.message.to);
    }

    #[gpui_kit::test]
    fn edit_draft_opens_a_reply_draft_in_the_reply_box(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "First words");
        press(cx, window, "escape");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        let (reference, raw) = drafts[0].clone();
        // Gmail gives the thread with the draft.
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let message = crate::gmail::drafts::open_raw(reference.clone(), &raw).message;
                fax.threads[0].messages.push(message);
                fax.load_mail(cx);
            })
        });
        let link = page_link(cx, &fax, &format!("draft/{}", reference.message_id));
        cx.update_window(window, |_, window, cx| fax.update(cx, |fax, cx| fax.draft_link(&link, window, cx)))
            .unwrap();
        cx.run_until_parked();
        assert!(is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        assert!(!cx.read(|cx| fax.read(cx).reply.read(cx).is_empty(cx)));
        // The box holds this draft, so the page leaves it out.
        assert_eq!(cx.read(|cx| fax.read(cx).hidden_draft()), Some(reference.message_id.clone()));
        input(cx, window, " and more");
        press(cx, window, "escape");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].0.id, reference.id);
        let saved = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1).message;
        assert!(saved.body.contains("and more"), "{}", saved.body);
    }

    #[gpui_kit::test]
    fn a_move_keeps_one_draft_and_a_running_save_lands_on_the_moved_job(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Moved text");
        // The save runs while the reply moves.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.save_now(cx)));
        assert!(cx.read(|cx| {
            let fax = fax.read(cx);
            fax.drafts.jobs.values().any(|job| job.saving)
        }));
        press(cx, window, "cmd-shift-p");
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
        assert_eq!(created(cx, &fax), 1);
        let draft = cx.read(|cx| {
            let fax = fax.read(cx);
            let job = &fax.drafts.jobs[&fax.compose.as_ref().unwrap().job];
            job.autosave.known.draft.clone().map(|d| d.id)
        });
        assert_eq!(draft.as_deref(), Some("r-new-1"));
        // The composer saves into the same draft.
        input(cx, window, " and more");
        cx.update(|cx| fax.update(cx, |fax, cx| fax.save_now(cx)));
        assert_eq!(created(cx, &fax), 1);
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        let saved = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1).message;
        assert!(saved.body.contains("and more"), "{}", saved.body);
    }
}
