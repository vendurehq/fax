use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::Datelike;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::compose::{Composer, ComposerEvent, Outgoing, Recipient, Suggest};
use crate::config::Config;
use crate::contacts::{self, Contacts};
use crate::gmail::{self, Draft, Fetched, Gmail, Label, SPAM, Thread, ThreadRef, TRASH};
use crate::jev::{self, Category, Triage};
use crate::mail_html;
use crate::net;
use crate::oauth::{self, Auth};
use crate::signature::{self, Signature};
use crate::store::TriageCache;
use crate::theme::{self, Palette, palette};

mod actions;
mod labels;
pub mod scenes;

use actions::{Kind, Tip};

const SIDEBAR_WIDTH: Pixels = px(244.);
const LIST_WIDTH: Pixels = px(400.);
const HEADER_HEIGHT: Pixels = px(44.);
/// The border of the reply box and the side padding of its text area.
const REPLY_INSET: Pixels = px(11.);
/// The reply box shows the top of the signature, so that the mail keeps
/// most of the pane.
const REPLY_SIGNATURE_HEIGHT: Pixels = px(96.);
/// Jev requests that run at the same time.
const TRIAGE_WORKERS: usize = 4;
const INBOX: &str = "INBOX";
/// Gmail's own views in the sidebar: label id, title and icon. They load as
/// `View::Label`, as the user's labels do.
const SYSTEM_VIEWS: [(&str, &str, &str); 4] = [
    (gmail::STARRED, "Starred", "star"),
    ("SENT", "Sent", "send"),
    (TRASH, "Trash", "trash"),
    (SPAM, "Spam", "octagon-alert"),
];

#[derive(Clone, PartialEq)]
enum View {
    Inbox,
    Action,
    Rest,
    Category(Category),
    /// A Gmail label of the user, or one of `SYSTEM_VIEWS`, by label id.
    Label(String),
}

impl View {
    /// Gmail label whose threads this view shows.
    fn source(&self) -> &str {
        match self {
            View::Label(id) => id,
            _ => INBOX,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Action,
    Rest,
    /// Jev has not answered yet, or no API key is set.
    Unsorted,
    Category(Category),
    /// All threads of the Gmail label that `View::Label` shows.
    Label,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Action => "Action required",
            Group::Rest => "Everything else",
            Group::Unsorted => "Unsorted",
            Group::Category(category) => category.name(),
            Group::Label => "Label",
        }
    }
}

enum Row {
    Header(Group, usize),
    /// Index into `Fax::threads`.
    Thread(usize),
}

struct Compose {
    view: Entity<Composer>,
    /// A send of this message runs.
    sending: bool,
    _events: Subscription,
}

/// The answer of a sync: the own address on the first sync, the labels, the listed
/// threads, and the data of those that changed.
type Synced = (Option<String>, Vec<Label>, Vec<ThreadRef>, Vec<Fetched>);

struct ThreadMeta {
    /// The history id that Gmail listed with the thread data. A new one means
    /// the thread changed. It is empty after a label change, so that the next
    /// sync loads the thread again.
    history_id: String,
    /// The bodies are loaded. A sync loads the headers only, which costs a
    /// third of the quota.
    bodies: bool,
}

pub struct Fax {
    focus: FocusHandle,
    config: Result<Config, String>,
    gmail: Option<Arc<Gmail>>,
    me: String,
    /// Gmail label name to label id, for the `Fax/*` labels.
    labels: Arc<HashMap<String, String>>,
    /// The user's own Gmail labels, without `Fax/*`.
    user_labels: Vec<Label>,
    /// Gmail label id that `threads` came from.
    loaded: String,
    threads: Vec<Thread>,
    /// What `threads` holds of each thread that came from Gmail. A thread
    /// without an entry is complete.
    meta: HashMap<String, ThreadMeta>,
    /// Counts each time that `threads` is replaced as a whole. A fetch that began
    /// in an earlier epoch can hold older data, so its result is dropped.
    epoch: u64,
    /// Threads whose bodies a fetch is loading. Each thread has one fetch at a time.
    loading: HashSet<String>,
    triage: HashMap<String, Triage>,
    cache: TriageCache,
    /// Threads that wait for Jev.
    queued: HashSet<String>,
    view: View,
    selected: Option<String>,
    status: SharedString,
    syncing: bool,
    list_scroll: ScrollHandle,
    reply: Entity<TextareaState>,
    compose: Option<Compose>,
    /// Address book for the composer. Set once per session, when the
    /// sent mail has loaded.
    contacts: Rc<OnceCell<Contacts>>,
    /// The default Gmail signature.
    signature: Option<Signature>,
    /// Set while the snapshot of the signature renders.
    signature_rendering: bool,
    /// The reply shows the signature. The user can remove it from one reply.
    reply_signature: bool,
    _signature_task: Task<()>,
    /// The window of the app. The signature renders in it.
    window: AnyWindowHandle,
    /// Shows the mail of the selected thread. `None` until a thread opens,
    /// and where no native web view exists, such as in tests.
    web: Option<Entity<WebView>>,
    /// Remote images of the selected thread load.
    images: bool,
    /// Threads that the user archived, deleted or marked as spam. Jev does not
    /// label them again.
    removed: Arc<Mutex<HashSet<String>>>,
    /// The actions whose requests run, and the one that the notice can undo.
    actions: HashMap<u64, actions::Done>,
    next_action: u64,
    notice: Option<actions::Notice>,
    picker: Option<labels::Picker>,
    /// Demo mode: all fixture threads. A view shows those that have its label.
    fixture: Option<Vec<Thread>>,
    /// A scene shows the hover actions of this row. A capture has no pointer.
    hovered: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Fax {
    pub fn new(
        config: Result<Config, String>,
        refresh_token: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .placeholder("Write a reply…")
        });
        let subscriptions = vec![
            cx.subscribe_in(&reply, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: true, ..
                } = event
                {
                    this.send_reply(window, cx);
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(window.appearance(), cx);
            }),
        ];
        let mut this = Self {
            focus: cx.focus_handle(),
            config,
            gmail: None,
            me: String::new(),
            labels: Arc::default(),
            user_labels: Vec::new(),
            loaded: INBOX.into(),
            threads: Vec::new(),
            meta: HashMap::new(),
            epoch: 0,
            loading: HashSet::new(),
            triage: HashMap::new(),
            // `connect` loads it, so that demo mode does not read it.
            cache: TriageCache::default(),
            queued: HashSet::new(),
            view: View::Inbox,
            selected: None,
            status: SharedString::default(),
            syncing: false,
            list_scroll: ScrollHandle::new(),
            reply,
            compose: None,
            contacts: Rc::default(),
            signature: None,
            signature_rendering: false,
            reply_signature: true,
            _signature_task: Task::ready(()),
            window: window.window_handle(),
            web: None,
            images: false,
            removed: Arc::default(),
            actions: HashMap::new(),
            next_action: 0,
            notice: None,
            picker: None,
            fixture: None,
            hovered: None,
            _subscriptions: subscriptions,
        };
        this.focus.focus(window, cx);
        if let (Ok(config), Some(token)) = (&this.config, refresh_token) {
            this.connect(config.clone(), token, cx);
        }
        this
    }

    // ---- account ----

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Ok(config) = self.config.clone() else {
            return;
        };
        let login = match oauth::begin_login(&config) {
            Ok(login) => login,
            Err(error) => return self.set_status(error.to_string(), cx),
        };
        cx.open_url(&login.url);
        self.set_status("Waiting for Google in your browser…", cx);
        cx.spawn(async move |this, cx| {
            let exchange_config = config.clone();
            let result = cx
                .background_executor()
                .spawn(async move { login.finish(&exchange_config) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(token) => this.connect(config, token, cx),
                Err(error) => this.set_status(error.to_string(), cx),
            })
            .ok();
        })
        .detach();
    }

    fn connect(&mut self, config: Config, refresh_token: String, cx: &mut Context<Self>) {
        let gmail = Arc::new(Gmail::new(Auth::new(config, refresh_token)));
        self.gmail = Some(gmail.clone());
        self.cache = TriageCache::load();
        if let Some(saved) = Contacts::load() {
            self.contacts.set(saved).ok();
        }
        self.sync(cx);
        self.load_signature(gmail, cx);
    }

    /// Load the signature. It is cheap and only helps the composer, so it
    /// loads apart from the sync.
    fn load_signature(&mut self, gmail: Arc<Gmail>, cx: &mut Context<Self>) {
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { gmail.signature() })
                .await;
            cx.update_window(window, |_, window, cx| {
                this.update(cx, |this, cx| match result {
                    Ok(signature) => this.set_signature(signature, window, cx),
                    Err(error) => this.set_status(format!("No signature: {error}"), cx),
                })
            })
            .ok();
        })
        .detach();
    }

    /// Build the address book, or add the sent mail that is newer than the saved
    /// one. It starts after the first inbox load and runs slowly to stay under the
    /// Gmail quota. A saved book works at once and refreshes once a day.
    fn load_contacts(&mut self, me: String, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let now = contacts::now();
        let after = match self.contacts.get() {
            Some(book) if !book.due(now) => return,
            Some(book) => book.refreshed(),
            None => None,
        };
        let contacts = self.contacts.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let sent = gmail.sent_recipients(after)?;
                    anyhow::Ok((Contacts::from_headers(sent.headers, &me), sent.until))
                })
                .await;
            this.update(cx, |this, cx| {
                // After a sign-out, the book is not the one of the session.
                if !Rc::ptr_eq(&this.contacts, &contacts) {
                    return;
                }
                match result {
                    Ok((newer, until)) => {
                        let book = match contacts.get() {
                            Some(book) => {
                                book.merge(newer);
                                book
                            }
                            None => contacts.get_or_init(|| newer),
                        };
                        // A refresh that had too much to read reaches only to `until`.
                        book.set_refreshed(until.unwrap_or(now), now);
                        book.save();
                    }
                    Err(error) => this.set_status(format!("No contacts: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Set the signature and render its snapshot. A composer that opens
    /// before the snapshot is ready shows the signature as text.
    fn set_signature(&mut self, html: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.signature = html.map(Signature::new);
        self.signature_rendering = self.signature.is_some();
        let Some(signature) = &self.signature else {
            self._signature_task = Task::ready(());
            return;
        };
        let render = signature::render(&signature.html, window, cx);
        self._signature_task = cx.spawn(async move |this, cx| {
            let result = render.await;
            this.update(cx, |this, _| {
                this.signature_rendering = false;
                match result {
                    Ok(snapshot) => {
                        if let Some(signature) = &mut this.signature {
                            signature.snapshot = Some(snapshot);
                        }
                    }
                    Err(error) => eprintln!("signature: {error:#}"),
                }
            })
            .ok();
        });
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        // Demo mode has no configuration and must not touch the keychain.
        if self.config.is_ok() {
            oauth::sign_out();
            Contacts::delete();
        }
        self.gmail = None;
        self.me.clear();
        self.user_labels.clear();
        self.view = View::Inbox;
        self.threads.clear();
        self.meta.clear();
        self.epoch += 1;
        self.queued.clear();
        self.triage.clear();
        self.selected = None;
        self.contacts = Rc::default();
        self.signature = None;
        self.actions.clear();
        self.notice = None;
        self.picker = None;
        self.removed = Arc::default();
        self.set_status("", cx);
    }

    fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    // ---- sync and triage ----

    fn sync(&mut self, cx: &mut Context<Self>) {
        if let Some(fixture) = &self.fixture {
            let source = self.view.source().to_string();
            let threads = fixture
                .iter()
                .filter(|thread| actions::in_view(thread, &source))
                .cloned()
                .collect();
            self.loaded = source;
            self.epoch += 1;
            self.set_threads(threads, cx);
            return self.set_status("Demo data", cx);
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if self.syncing {
            return;
        }
        self.syncing = true;
        self.set_status("Syncing…", cx);
        let first_sync = self.me.is_empty();
        let source = self.view.source().to_string();
        // A thread that Gmail lists with the same history id keeps its data. The open
        // thread loads again with its bodies when it has none.
        let selected = self.selected.clone();
        let epoch = self.epoch;
        let have: HashMap<String, String> = self
            .meta
            .iter()
            .filter(|(id, meta)| meta.bodies || selected.as_ref() != Some(*id))
            .map(|(id, meta)| (id.clone(), meta.history_id.clone()))
            .collect();
        let session = gmail.clone();
        cx.spawn(async move |this, cx| {
            let fetch_source = source.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let me = first_sync.then(|| gmail.profile_email()).transpose()?;
                    let fax_labels: Vec<String> = Category::ALL.iter().map(|c| c.label()).collect();
                    let labels = gmail.labels(&fax_labels)?;
                    let listed = gmail.thread_refs(&fetch_source)?;
                    let wanted: Vec<(&str, bool)> = gmail::changed(&listed, &have)
                        .into_iter()
                        .map(|t| (t.id.as_str(), selected.as_ref() == Some(&t.id)))
                        .collect();
                    let fetched = gmail.threads(&wanted)?;
                    anyhow::Ok((me, labels, listed, fetched))
                })
                .await;
            this.update(cx, |this, cx| {
                this.synced(&session, epoch, source, result, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Take the answer of a sync. `epoch` is the one in which it began, when it took its
    /// snapshot of the threads.
    fn synced(
        &mut self,
        session: &Arc<Gmail>,
        epoch: u64,
        source: String,
        result: Result<Synced>,
        cx: &mut Context<Self>,
    ) {
        self.syncing = false;
        // The user signed out while the request ran. Its answer belongs to the
        // old account. A new session, if there is one, syncs now.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return self.sync(cx);
        }
        match result {
            Ok((me, labels, listed, fetched)) => {
                if let Some(me) = me {
                    self.load_contacts(me.clone(), cx);
                    self.me = me;
                }
                self.set_labels(labels);
                // The user changed the view while the request ran. The view can be the
                // same again, but the threads are gone, and the request left out the
                // threads that it saw as unchanged.
                if self.view.source() != source || self.epoch != epoch {
                    return self.sync(cx);
                }
                self.loaded = source;
                self.set_listed(listed, fetched, cx);
            }
            Err(error) if error.to_string().contains("Sign in again") => {
                self.sign_out(cx);
                self.set_status(error.to_string(), cx);
            }
            Err(error) => self.set_status(error.to_string(), cx),
        }
    }

    /// Take the answer of a sync: the listed threads, and the data of those that
    /// changed. The other threads keep what the app has.
    fn set_listed(
        &mut self,
        listed: Vec<ThreadRef>,
        fetched: Vec<Fetched>,
        cx: &mut Context<Self>,
    ) {
        // A thread that the sync saw as unchanged needs the data that the app had when it
        // began. If the app has lost it, the sync starts again and loads the thread.
        let lacking = gmail::lacking(&listed, &self.threads, &fetched);
        if !lacking.is_empty() {
            for thread in lacking {
                self.meta.remove(&thread.id);
            }
            return self.sync(cx);
        }
        let mut old_meta = std::mem::take(&mut self.meta);
        let bodies: HashMap<&str, bool> = fetched
            .iter()
            .map(|f| (f.thread.id.as_str(), f.full))
            .collect();
        let mut meta: HashMap<String, ThreadMeta> = listed
            .iter()
            .map(|listed| {
                let bodies = bodies
                    .get(listed.id.as_str())
                    .copied()
                    .unwrap_or_else(|| old_meta.remove(&listed.id).is_some_and(|m| m.bodies));
                let history_id = listed.history_id.clone();
                (listed.id.clone(), ThreadMeta { history_id, bodies })
            })
            .collect();
        let fetched = fetched.into_iter().map(|f| f.thread).collect();
        let threads = gmail::merge(&listed, std::mem::take(&mut self.threads), fetched);
        meta.retain(|id, _| threads.iter().any(|t| &t.id == id));
        self.meta = meta;
        self.epoch += 1;
        self.set_threads(threads, cx);
    }

    fn set_labels(&mut self, labels: Vec<Label>) {
        let (fax, mut user): (Vec<Label>, Vec<Label>) = labels
            .into_iter()
            .filter(|label| label.user)
            .partition(|label| label.name.starts_with("Fax/"));
        user.sort_by_key(|label| label.name.to_lowercase());
        self.labels = Arc::new(fax.into_iter().map(|l| (l.name, l.id)).collect());
        self.user_labels = user;
        // The label of the open view can vanish in Gmail.
        if let View::Label(id) = &self.view
            && !self.user_labels.iter().any(|label| &label.id == id)
            && !SYSTEM_VIEWS.iter().any(|(system, ..)| system == id)
        {
            self.view = View::Inbox;
        }
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        if self.view.source() != self.loaded {
            self.threads.clear();
            self.meta.clear();
            self.epoch += 1;
            self.triage.clear();
            self.selected = None;
            self.sync(cx);
        }
        cx.notify();
    }

    fn label(&self, id: &str) -> Option<&Label> {
        self.user_labels.iter().find(|label| label.id == id)
    }

    fn view_title(&self, view: &View) -> SharedString {
        match view {
            View::Inbox => "Inbox".into(),
            View::Action => Group::Action.title().into(),
            View::Rest => Group::Rest.title().into(),
            View::Category(category) => category.name().into(),
            View::Label(id) => SYSTEM_VIEWS
                .iter()
                .find(|(system, ..)| system == id)
                .map(|(_, title, _)| (*title).into())
                .or_else(|| self.label(id).map(|label| label.name.clone().into()))
                .unwrap_or_default(),
        }
    }

    fn group_title(&self, group: Group) -> SharedString {
        match group {
            Group::Label => self.view_title(&self.view),
            group => group.title().into(),
        }
    }

    fn set_threads(&mut self, threads: Vec<Thread>, cx: &mut Context<Self>) {
        if self.loaded == INBOX {
            let inbox: Vec<&str> = threads.iter().map(|t| t.id.as_str()).collect();
            self.cache.prune(&inbox);
        }
        self.triage = threads
            .iter()
            .filter_map(|t| Some((t.id.clone(), self.cache.get(&t.id, &t.last().id)?)))
            .collect();
        self.threads = threads;
        if !self
            .threads
            .iter()
            .any(|t| Some(&t.id) == self.selected.as_ref())
        {
            self.selected = None;
        }
        self.load_mail(cx);
        // A sync can replace the open thread with one that has no bodies.
        if let Some(id) = self.selected.clone()
            && self.partial(&id)
        {
            self.load_thread(&id, cx);
        }
        let now = chrono::Local::now().format("%H:%M");
        self.set_status(format!("Synced {now}"), cx);
        // Jev sorts the inbox only. Mail under a label is often archived.
        if self.loaded == INBOX {
            self.triage_unsorted(cx);
        }
    }

    fn triage_unsorted(&mut self, cx: &mut Context<Self>) {
        let (Some(gmail), Ok(config)) = (self.gmail.clone(), &self.config) else {
            return;
        };
        let Some(api_key) = config.typesafe_api_key.clone() else {
            return;
        };
        // Jev needs the body of the newest message. A thread without bodies fetches it.
        let removed = self.removed.lock().unwrap().clone();
        let jobs: Vec<(Thread, bool)> = self
            .threads
            .iter()
            .filter(|t| !self.triage.contains_key(&t.id) && !self.queued.contains(&t.id))
            .filter(|t| !removed.contains(&t.id))
            .map(|t| (t.clone(), self.partial(&t.id)))
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.queued.extend(jobs.iter().map(|(t, _)| t.id.clone()));

        for chunk in jobs.chunks(jobs.len().div_ceil(TRIAGE_WORKERS)) {
            let chunk = chunk.to_vec();
            let (session, gmail, api_key) = (gmail.clone(), gmail.clone(), api_key.clone());
            let (me, labels) = (self.me.clone(), self.labels.clone());
            let removed = self.removed.clone();
            cx.spawn(async move |this, cx| {
                for (thread, partial) in chunk {
                    let (gmail, api_key) = (gmail.clone(), api_key.clone());
                    let (me, labels) = (me.clone(), labels.clone());
                    let removed = removed.clone();
                    let job = thread.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            triage_thread(&gmail, &api_key, &me, &labels, &job, partial, &removed)
                        })
                        .await;
                    let keep_going = this
                        .update(cx, |this, cx| this.triaged(&session, &thread, result, cx))
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Take the answer of Jev. The result is `false` after a sign-out, and the
    /// rest of the jobs stop.
    fn triaged(
        &mut self,
        session: &Arc<Gmail>,
        thread: &Thread,
        result: Result<(Triage, Change)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        self.queued.remove(&thread.id);
        match result {
            Ok((triage, change)) => {
                if !self.removed.lock().unwrap().contains(&thread.id) {
                    self.changed(&thread.id, &change);
                }
                self.cache.insert(&thread.id, &thread.last().id, triage);
                self.cache.save();
                // The answer is for the newest message of the job. The thread can leave
                // the list, or get a newer message, while Jev works.
                let current = self.threads.iter().find(|t| t.id == thread.id);
                if current.is_some_and(|t| t.last().id == thread.last().id) {
                    self.triage.insert(thread.id.clone(), triage);
                } else if current.is_some() {
                    self.triage_unsorted(cx);
                }
                cx.notify();
            }
            Err(error) => self.set_status(format!("Jev: {error}"), cx),
        }
        true
    }

    // ---- list ----

    fn rows(&self) -> Vec<Row> {
        if let View::Label(_) = self.view {
            let threads = (0..self.threads.len()).map(Row::Thread);
            return std::iter::once(Row::Header(Group::Label, self.threads.len()))
                .chain(threads)
                .filter(|_| !self.threads.is_empty())
                .collect();
        }
        let (mut action, mut rest, mut unsorted) = (Vec::new(), Vec::new(), Vec::new());
        for (index, thread) in self.threads.iter().enumerate() {
            match self.triage.get(&thread.id) {
                Some(triage) if triage.needs_action() => action.push(index),
                Some(_) => rest.push(index),
                None => unsorted.push(index),
            }
        }
        let groups = match self.view {
            View::Inbox => vec![
                (Group::Action, action),
                (Group::Rest, rest),
                (Group::Unsorted, unsorted),
            ],
            View::Action => vec![(Group::Action, action)],
            View::Rest => vec![(Group::Rest, rest)],
            View::Category(category) => {
                rest.retain(|i| self.triage[&self.threads[*i].id].category == category);
                vec![(Group::Category(category), rest)]
            }
            View::Label(_) => unreachable!("handled above"),
        };
        let mut rows = Vec::new();
        for (group, threads) in groups {
            if !threads.is_empty() {
                rows.push(Row::Header(group, threads.len()));
                rows.extend(threads.into_iter().map(Row::Thread));
            }
        }
        rows
    }

    /// Thread count for the sidebar. Only the inbox views have one, and
    /// only while the inbox is the loaded list.
    fn count(&self, view: &View) -> usize {
        if self.loaded != INBOX {
            return 0;
        }
        self.threads
            .iter()
            .filter(|thread| match (view, self.triage.get(&thread.id)) {
                (View::Label(_), _) => false,
                (View::Inbox, _) => true,
                (View::Action, Some(triage)) => triage.needs_action(),
                (View::Rest, Some(triage)) => !triage.needs_action(),
                (View::Category(category), Some(triage)) => {
                    !triage.needs_action() && triage.category == *category
                }
                (_, None) => false,
            })
            .count()
    }

    fn selected_thread(&self) -> Option<&Thread> {
        let id = self.selected.as_ref()?;
        self.threads.iter().find(|thread| &thread.id == id)
    }

    fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) {
            return;
        }
        self.selected = Some(id.to_string());
        self.images = false;
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        self.reply_signature = true;
        if self.web.is_none() {
            self.web = WebView::build(mail_web_view(), window, cx)
                .ok()
                .map(|web| cx.new(|_| web));
        }
        self.load_mail(cx);
        if self.partial(id) {
            self.load_thread(id, cx);
        }
        if let Some(thread) = self.threads.iter_mut().find(|t| t.id == id)
            && thread.unread()
        {
            for message in &mut thread.messages {
                message.unread = false;
            }
            self.modify(id, Vec::new(), vec!["UNREAD".into()], cx);
        }
        cx.notify();
    }

    /// The thread has the headers only.
    fn partial(&self, id: &str) -> bool {
        self.meta.get(id).is_some_and(|meta| !meta.bodies)
    }

    /// Fetch the bodies of a thread. The header shows meanwhile. A thread has one fetch
    /// at a time, so an older answer cannot arrive after a newer one. The result says if
    /// this call began a fetch.
    fn load_thread(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(gmail) = self.gmail.clone() else {
            return false;
        };
        if !self.loading.insert(id.to_string()) {
            return false;
        }
        let id = id.to_string();
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let job = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.thread(&job, true) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(Some(fetched)) => this.thread_loaded(fetched, epoch, cx),
                Ok(None) => {
                    this.loading.remove(&id);
                }
                Err(error) => {
                    this.loading.remove(&id);
                    this.set_status(format!("Not loaded: {error}"), cx);
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Take the bodies of a thread. `epoch` is the one in which the fetch began. A sync
    /// that finished since then can have newer messages and labels. It reloads the thread
    /// when the thread still has no bodies.
    fn thread_loaded(&mut self, fetched: Fetched, epoch: u64, cx: &mut Context<Self>) {
        self.loading.remove(&fetched.thread.id);
        if epoch != self.epoch {
            let id = fetched.thread.id;
            if self.selected.as_deref() == Some(&id) && self.partial(&id) {
                self.load_thread(&id, cx);
            }
            return;
        }
        let Fetched {
            mut thread,
            history_id,
            ..
        } = fetched;
        // The thread can leave the list while Gmail answers.
        let Some(slot) = self.threads.iter_mut().find(|t| t.id == thread.id) else {
            return;
        };
        // Opening marked the thread as read, and Gmail may not know it yet.
        if !slot.unread() {
            for message in &mut thread.messages {
                message.unread = false;
            }
        }
        let id = thread.id.clone();
        *slot = thread;
        self.meta.insert(
            id.clone(),
            ThreadMeta {
                history_id,
                bodies: true,
            },
        );
        if self.selected.as_deref() == Some(&id) {
            self.load_mail(cx);
        }
        cx.notify();
    }

    /// Put the selected thread into the web view.
    fn load_mail(&self, cx: &App) {
        if let (Some(web), Some(thread)) = (&self.web, self.selected_thread()) {
            let page = if self.partial(&thread.id) {
                let mut loading = thread.clone();
                for message in &mut loading.messages {
                    message.body = "Loading…".into();
                }
                mail_html::document(&loading, self.images, short_date)
            } else {
                mail_html::document(thread, self.images, short_date)
            };
            if let Err(error) = web.read(cx).raw().load_html(&page) {
                eprintln!("web view: {error}");
            }
        }
    }

    /// Move the selection up or down the visible list.
    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows();
        let threads: Vec<(usize, &str)> = rows
            .iter()
            .enumerate()
            .filter_map(|(row, item)| match item {
                Row::Thread(index) => Some((row, self.threads[*index].id.as_str())),
                Row::Header(..) => None,
            })
            .collect();
        if threads.is_empty() {
            return;
        }
        let current = threads
            .iter()
            .position(|(_, id)| Some(*id) == self.selected.as_deref());
        let next = match current {
            Some(position) => position.saturating_add_signed(delta).min(threads.len() - 1),
            None => 0,
        };
        let (row, id) = threads[next];
        let id = id.to_string();
        self.list_scroll.scroll_to_item(row);
        self.select(&id, window, cx);
    }

    fn modify(&mut self, id: &str, add: Vec<String>, remove: Vec<String>, cx: &mut Context<Self>) {
        // Demo mode has no configuration. It keeps the change in the
        // fixture data and shows no network error.
        if self.config.is_err() {
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let job = (id.clone(), add.clone(), remove.clone());
            let result = cx
                .background_executor()
                .spawn(async move { gmail.modify_thread(&job.0, &job.1, &job.2) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.changed(&id, &Change { add, remove }),
                Err(error) => this.set_status(error.to_string(), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Gmail changed the labels of a thread. Show the change at once. A message can
    /// have arrived before it, so the next sync loads the thread again.
    fn changed(&mut self, id: &str, change: &Change) {
        let Some(thread) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        for message in &mut thread.messages {
            message
                .label_ids
                .retain(|label| !change.remove.contains(label));
            for label in &change.add {
                if !message.label_ids.contains(label) {
                    message.label_ids.push(label.clone());
                }
            }
        }
        if let Some(meta) = self.meta.get_mut(id) {
            meta.history_id.clear();
        }
    }

    // ---- sending ----

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((reply, thread)) = self.take_reply(window, cx) {
            self.send(reply, thread, cx);
        }
    }

    /// Take the reply out of the reply box, as the message to send and the
    /// thread that it answers. An empty reply gives `None`.
    fn take_reply(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Outgoing, Thread)> {
        let body = self.reply.read(cx).value().to_string();
        let (Some(thread), false) = (self.selected_thread().cloned(), body.trim().is_empty())
        else {
            return None;
        };
        let last = thread.last();
        let to = if last.from_email == self.me {
            last.to.clone()
        } else if !last.reply_to.is_empty() {
            last.reply_to.clone()
        } else {
            last.from_email.clone()
        };
        let subject = if last.subject.to_lowercase().starts_with("re:") {
            last.subject.clone()
        } else {
            format!("Re: {}", last.subject)
        };
        // The reply box is plain text. A Markdown hard break keeps each
        // line break in the HTML part.
        let signature = self.signature.as_ref().filter(|_| self.reply_signature);
        let (text, html) = signature::parts(&body.replace('\n', "  \n"), signature);
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        self.reply_signature = true;
        self.focus.focus(window, cx);
        let reply = Outgoing {
            to: vec![to],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject,
            text,
            html,
        };
        Some((reply, thread))
    }

    fn open_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.is_some() {
            return;
        }
        let contacts = self.contacts.clone();
        let suggest: Suggest = Rc::new(move |query| {
            let Some(contacts) = contacts.get() else {
                return Vec::new();
            };
            contacts
                .search(query, 6)
                .into_iter()
                .map(|contact| Recipient {
                    name: contact.name,
                    email: contact.email,
                })
                .collect()
        });
        let signature = self.signature.clone();
        let view = cx.new(|cx| Composer::new(suggest, signature, window, cx));
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            ComposerEvent::Send(message) => {
                this.send_composed(view.clone(), message.clone(), window, cx)
            }
            ComposerEvent::Close => this.close_compose(window, cx),
        });
        self.compose = Some(Compose {
            view,
            sending: false,
            _events: events,
        });
        cx.notify();
    }

    fn close_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Send the message of the composer. The composer stays open until the
    /// send succeeds, so a failed send loses nothing.
    fn send_composed(
        &mut self,
        view: Entity<Composer>,
        message: Outgoing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(gmail), Some(compose)) = (self.gmail.clone(), self.compose.as_mut()) else {
            return;
        };
        if compose.sending {
            return;
        }
        compose.sending = true;
        self.set_status("Sending…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let draft = Draft {
                        to: &message.to,
                        cc: &message.cc,
                        bcc: &message.bcc,
                        subject: &message.subject,
                        body: &message.text,
                        html: Some(&message.html),
                        reply_to: None,
                    };
                    gmail.send(&draft, None)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                // The user can close the dialog, and open a new one, while
                // the send runs.
                let open = this.compose.as_mut().filter(|compose| compose.view == view);
                match result {
                    Ok(()) => {
                        if open.is_some() {
                            this.close_compose(window, cx);
                        }
                        this.set_status("Sent", cx);
                        this.sync(cx);
                    }
                    Err(error) => {
                        if let Some(compose) = open {
                            compose.sending = false;
                        }
                        this.set_status(not_sent(&error), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn send(&mut self, reply: Outgoing, thread: Thread, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.set_status("Sending…", cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let draft = Draft {
                        to: &reply.to,
                        cc: &reply.cc,
                        bcc: &reply.bcc,
                        subject: &reply.subject,
                        body: &reply.text,
                        html: Some(&reply.html),
                        reply_to: Some(thread.last()),
                    };
                    gmail.send(&draft, Some(&thread.id))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.set_status("Sent", cx);
                    this.sync(cx);
                }
                Err(error) => this.set_status(not_sent(&error), cx),
            })
            .ok();
        })
        .detach();
    }

    // ---- keyboard ----

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform && key == "r" {
            return self.sync(cx);
        }
        let reply = self.reply.focus_handle(cx).is_focused(window);
        if modifiers.platform && modifiers.shift && key == "s" && reply {
            self.reply_signature = false;
            cx.notify();
            return cx.stop_propagation();
        }
        if key == "escape" {
            return self.escape(window, cx);
        }
        // Single letters are shortcuts only while no text field has the focus. GPUI
        // reports a shifted symbol as the symbol without shift, on each layout: `#`
        // is shift-3 on a US keyboard and a key of its own on a German one.
        let other = modifiers.control || modifiers.alt || modifiers.platform || modifiers.function;
        if !self.focus.is_focused(window) || other || self.gmail.is_none() {
            return;
        }
        let selected = self.selected.clone();
        match (key, modifiers.shift, selected) {
            ("j" | "down", false, _) => self.step(1, window, cx),
            ("k" | "up", false, _) => self.step(-1, window, cx),
            ("c", false, _) => self.open_compose(window, cx),
            ("z", false, _) => self.undo(window, cx),
            ("r", false, Some(_)) => {
                self.reply.update(cx, |reply, cx| reply.focus(window, cx));
            }
            ("l", false, Some(_)) => self.open_labels(window, cx),
            (key, shift, Some(id)) => {
                let Some(kind) = self.key_action(key, shift) else {
                    return;
                };
                self.act(&id, kind, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The action of a key on the open thread. In Trash and in Spam, `#` and `!`
    /// take the thread back out, as the buttons do.
    fn key_action(&self, key: &str, shift: bool) -> Option<Kind> {
        let thread = self.selected_thread()?;
        Some(match (key, shift) {
            ("e", false) => Kind::Archive,
            ("#", false) if thread.has_label(TRASH) => Kind::Restore,
            ("#", false) => Kind::Delete,
            ("!", false) if thread.has_label(SPAM) => Kind::NotSpam,
            ("!", false) => Kind::Spam,
            ("u", true) => Kind::MarkUnread,
            ("i", true) => Kind::MarkRead,
            ("s", false) => Kind::Star,
            _ => return None,
        })
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return self.close_labels(window, cx);
        }
        self.focus.focus(window, cx);
    }
}

/// The status for a failed send. When the connection broke or Gmail failed, Gmail may
/// have taken the message, so the text must not say "not sent".
fn not_sent(error: &anyhow::Error) -> String {
    if error.is::<net::Unsure>() {
        error.to_string()
    } else {
        format!("Not sent: {error}")
    }
}

/// What a label change did to a thread.
struct Change {
    add: Vec<String>,
    remove: Vec<String>,
}

/// Ask Jev about the newest message, then make the Gmail labels match:
/// one `Fax/*` label for mail that needs no action, none for mail that does.
/// A `partial` thread has no bodies, so this loads the newest message.
fn triage_thread(
    gmail: &Gmail,
    api_key: &str,
    me: &str,
    labels: &HashMap<String, String>,
    thread: &Thread,
    partial: bool,
    removed: &Mutex<HashSet<String>>,
) -> Result<(Triage, Change)> {
    let triage = if partial {
        jev::triage(api_key, me, &gmail.message(&thread.last().id)?)?
    } else {
        jev::triage(api_key, me, thread.last())?
    };
    let wanted = (!triage.needs_action())
        .then(|| labels.get(&triage.category.label()))
        .flatten();
    let add: Vec<String> = wanted
        .filter(|id| !thread.has_label(id))
        .cloned()
        .into_iter()
        .collect();
    let remove: Vec<String> = labels
        .values()
        .filter(|id| Some(*id) != wanted && thread.has_label(id))
        .cloned()
        .collect();
    // The user took the thread out of the inbox while Jev read it.
    if removed.lock().unwrap().contains(&thread.id) {
        let none = Change {
            add: Vec::new(),
            remove: Vec::new(),
        };
        return Ok((triage, none));
    }
    gmail.modify_thread(&thread.id, &add, &remove)?;
    Ok((triage, Change { add, remove }))
}

/// A web view for untrusted mail: no JavaScript, and links open in the
/// default browser instead of in the view.
fn mail_web_view() -> WebViewBuilder<'static> {
    fn open_outside(url: &str) -> bool {
        let external = ["http://", "https://", "mailto:"]
            .iter()
            .any(|scheme| url.starts_with(scheme));
        if external {
            let _ = std::process::Command::new("open").arg(url).spawn();
        }
        external
    }
    WebViewBuilder::new()
        .with_javascript_disabled()
        .with_navigation_handler(|url| !open_outside(&url))
        .with_new_window_req_handler(|url, _| {
            open_outside(&url);
            NewWindowResponse::Deny
        })
}

// ---- rendering ----

fn icon(name: &str, color: Hsla) -> Icon {
    Icon::empty()
        .path(format!("icons/{name}.svg"))
        .size_4()
        .flex_none()
        .text_color(color)
}

fn icon_button(id: impl Into<ElementId>, name: &str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size_7()
        .rounded(theme::RADIUS_6)
        .cursor_pointer()
        .hover(|style| style.bg(p.hover))
        .child(icon(name, p.text_tertiary))
}

fn primary_button(id: &'static str, label: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h_7()
        .px_3()
        .rounded(theme::RADIUS_6)
        .bg(p.brand)
        .text_color(gpui_kit::white())
        .font_weight(theme::WEIGHT_MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(p.accent))
        .child(label)
}

/// A button of a thread action.
struct ActionSpec {
    kind: Kind,
    icon: &'static str,
    tip: &'static str,
    key: &'static str,
    /// The state is on, as for a starred thread.
    on: bool,
}

fn spec(kind: Kind, icon: &'static str, tip: &'static str, key: &'static str) -> ActionSpec {
    ActionSpec {
        kind,
        icon,
        tip,
        key,
        on: false,
    }
}

/// Archive, spam and delete, as Gmail groups them. In Trash and in Spam, the
/// delete and the spam button take the thread back to the inbox.
fn move_actions(thread: &Thread) -> Vec<ActionSpec> {
    let (trash, spam) = (thread.has_label(TRASH), thread.has_label(SPAM));
    let mut specs = Vec::new();
    if !trash && !spam {
        specs.push(if thread.has_label(INBOX) {
            spec(Kind::Archive, "archive", "Archive", "E")
        } else {
            spec(Kind::MoveToInbox, "inbox", "Move to inbox", "")
        });
    }
    specs.push(if spam {
        spec(Kind::NotSpam, "shield-check", "Not spam", "!")
    } else {
        spec(Kind::Spam, "octagon-alert", "Report spam", "!")
    });
    specs.push(if trash {
        spec(Kind::Restore, "inbox", "Move to inbox", "#")
    } else {
        spec(Kind::Delete, "trash", "Delete", "#")
    });
    specs
}

fn read_action(thread: &Thread) -> ActionSpec {
    if thread.unread() {
        spec(Kind::MarkRead, "mail-open", "Mark as read", "⇧I")
    } else {
        spec(Kind::MarkUnread, "mail", "Mark as unread", "⇧U")
    }
}

fn star_action(thread: &Thread) -> ActionSpec {
    if thread.starred() {
        ActionSpec {
            on: true,
            ..spec(Kind::Star, "star-fill", "Remove star", "S")
        }
    } else {
        spec(Kind::Star, "star", "Star", "S")
    }
}

fn with_tip(button: Stateful<Div>, text: &'static str, key: &'static str) -> Stateful<Div> {
    button.tooltip(move |_, cx| cx.new(|_| Tip { text, key }).into())
}

/// A thin rule between two groups of header buttons.
fn separator(p: Palette) -> Div {
    div().flex_none().w_px().h(px(16.)).mx(px(4.)).bg(p.border)
}

/// The column of the mail in the web view: the same width and side padding
/// as `main` in `mail_html.rs`.
fn mail_column() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(mail_html::COLUMN_WIDTH))
        .mx_auto()
        .px(px(mail_html::COLUMN_PADDING))
}

/// A full-width row that centers `column` as the web view centers its
/// column, so that the column starts on the left edge of the mail. The web
/// view keeps room for its scrollbar at the right.
fn mail_row(column: Div) -> Div {
    div()
        .flex_none()
        .pr(px(mail_html::SCROLLBAR_WIDTH))
        .child(column)
}

fn dot(color: Hsla) -> Div {
    div().flex_none().size_2().rounded_full().bg(color)
}

fn avatar(name: &str, size: Pixels, p: Palette) -> Div {
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(p.brand)
        .text_color(gpui_kit::white())
        .text_size(theme::TEXT_MICRO)
        .font_weight(theme::WEIGHT_SEMIBOLD)
        .child(initial)
}

fn category_color(category: Category, p: Palette) -> Hsla {
    match category {
        Category::Newsletter => p.blue,
        Category::Promotion => p.orange,
        Category::Receipt => p.green,
        Category::Notification => p.yellow,
        Category::Social => p.teal,
        Category::Calendar => p.red,
        Category::Update => p.text_tertiary,
    }
}

fn group_icon(group: Group, p: Palette) -> AnyElement {
    match group {
        Group::Action => icon("circle-dot", p.yellow).into_any_element(),
        Group::Rest => icon("circle-check", p.brand).into_any_element(),
        Group::Unsorted => icon("circle-dashed", p.text_tertiary).into_any_element(),
        Group::Category(category) => dot(category_color(category, p)).into_any_element(),
        Group::Label => icon("tag", p.text_tertiary).into_any_element(),
    }
}

fn section_title(title: &'static str, p: Palette) -> Div {
    div()
        .flex_none()
        .px_2()
        .pt_5()
        .pb_1()
        .text_size(theme::TEXT_MINI)
        .font_weight(theme::WEIGHT_MEDIUM)
        .text_color(p.text_tertiary)
        .child(title)
}

/// Linear label: outlined pill with a colored dot.
fn pill(label: impl Into<SharedString>, color: Hsla, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h_5()
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(p.border_strong)
        .text_size(theme::TEXT_MINI)
        .text_color(p.text_secondary)
        .child(dot(color))
        .child(label.into())
}

/// The color that the user gave the label in Gmail.
fn label_color(label: &Label, p: Palette) -> Hsla {
    label
        .color
        .as_deref()
        .and_then(|color| u32::from_str_radix(color.trim_start_matches('#'), 16).ok())
        .map(|color| rgb(color).into())
        .unwrap_or(p.text_tertiary)
}

fn triage_pill(triage: Option<&Triage>, p: Palette) -> Option<Div> {
    let triage = triage?;
    Some(if triage.needs_action() {
        pill(Group::Action.title(), p.yellow, p)
    } else {
        pill(
            triage.category.name(),
            category_color(triage.category, p),
            p,
        )
    })
}

fn short_date(millis: i64) -> String {
    let Some(date) = chrono::DateTime::from_timestamp_millis(millis) else {
        return String::new();
    };
    let date = date.with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    if date.date_naive() == now.date_naive() {
        date.format("%H:%M").to_string()
    } else if date.year() == now.year() {
        date.format("%b %-d").to_string()
    } else {
        date.format("%b %-d, %Y").to_string()
    }
}

fn empty_state(icon_name: &str, text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .text_color(p.text_tertiary)
        .child(icon(icon_name, p.text_quaternary).size_8())
        .child(text.into())
}

impl Fax {
    /// The button of `spec` for the thread `id`. A click does not reach the row
    /// below it, so it does not open the thread.
    fn action_button(
        &self,
        scope: &str,
        id: &str,
        spec: ActionSpec,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let color = if spec.on { p.yellow } else { p.text_tertiary };
        let element = SharedString::from(format!("{scope}-{}-{id}", spec.icon));
        let (id, kind) = (id.to_string(), spec.kind);
        let button = div()
            .id(element)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_7()
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .hover(|style| style.bg(p.hover))
            .child(icon(spec.icon, color))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.act(&id, kind.clone(), window, cx);
            }));
        with_tip(button, spec.tip, spec.key).test_support()
    }

    fn render_welcome(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let column = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .w(px(420.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_12()
                    .rounded(theme::RADIUS_12)
                    .bg(p.brand)
                    .child(icon("mail", gpui_kit::white()).size_6()),
            )
            .child(
                div()
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child("Sign in to Fax"),
            );
        let column = match &self.config {
            Ok(_) => column.child(
                primary_button("sign-in", "Continue with Google", p)
                    .h_10()
                    .w(px(280.))
                    .justify_center()
                    .rounded(theme::RADIUS_8)
                    .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
            ),
            Err(problem) => column
                .child(
                    div()
                        .text_center()
                        .text_color(p.text_tertiary)
                        .child(format!("{problem}, then start Fax again.")),
                )
                .child(
                    div()
                        .w_full()
                        .p_3()
                        .rounded(theme::RADIUS_8)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.panel)
                        .font_family("Menlo")
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_secondary)
                        .child(
                            "{\n  \"google_client_id\": \"…\",\n  \"google_client_secret\": \"…\",\n  \"typesafe_api_key\": \"…\"\n}",
                        ),
                ),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .window_control_area(WindowControlArea::Drag)
            .child(column.child(div().text_color(p.text_tertiary).child(self.status.clone())))
    }

    fn nav_item(
        &self,
        view: View,
        leading: AnyElement,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.view == view;
        let count = self.count(&view);
        let title = self.view_title(&view);
        let key = match &view {
            View::Label(id) => id.clone(),
            _ => title.to_string(),
        };
        div()
            .id(SharedString::from(format!("nav-{key}")))
            .flex()
            .items_center()
            .gap_2()
            .h_7()
            .px_2()
            .rounded(theme::RADIUS_6)
            .font_weight(theme::WEIGHT_MEDIUM)
            .text_color(if active { p.text } else { p.text_secondary })
            .when(active, |item| item.bg(p.selected))
            .cursor_pointer()
            .hover(|style| style.bg(p.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_view(view.clone(), cx);
            }))
            .child(div().flex().justify_center().w_4().child(leading))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(count > 0, |item| {
                item.child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .font_weight(theme::WEIGHT_NORMAL)
                        .text_color(p.text_tertiary)
                        .child(count.to_string()),
                )
            })
    }

    fn render_sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let account = self.me.split('@').next().unwrap_or_default().to_string();
        let status = if !self.queued.is_empty() {
            format!("Jev sorts {} threads…", self.queued.len()).into()
        } else if matches!(&self.config, Ok(config) if config.typesafe_api_key.is_none()) {
            "Add typesafe_api_key to sort mail".into()
        } else {
            self.status.clone()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(SIDEBAR_WIDTH)
            .h_full()
            // Room for the traffic lights. This strip also moves the window.
            .child(
                div()
                    .h(px(40.))
                    .flex_none()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h_9()
                    .pl_4()
                    .pr_2()
                    .child(avatar(&account, px(20.), p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child(account),
                    )
                    .child(icon_button("compose", "square-pen", p).on_click(
                        cx.listener(|this, _, window, cx| this.open_compose(window, cx)),
                    )),
            )
            .child(
                div()
                    .id("nav")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_px()
                    .px_2()
                    .pt_2()
                    .overflow_y_scroll()
                    .child(self.nav_item(
                        View::Inbox,
                        icon("inbox", p.text_tertiary).into_any_element(),
                        p,
                        cx,
                    ))
                    .child(self.nav_item(View::Action, group_icon(Group::Action, p), p, cx))
                    .child(self.nav_item(View::Rest, group_icon(Group::Rest, p), p, cx))
                    .child(div().flex_none().h_2())
                    .children(SYSTEM_VIEWS.iter().map(|(id, _, icon_name)| {
                        self.nav_item(
                            View::Label(id.to_string()),
                            icon(icon_name, p.text_tertiary).into_any_element(),
                            p,
                            cx,
                        )
                    }))
                    .child(section_title("Categories", p))
                    .children(Category::ALL.into_iter().map(|category| {
                        self.nav_item(
                            View::Category(category),
                            group_icon(Group::Category(category), p),
                            p,
                            cx,
                        )
                    }))
                    .when(!self.user_labels.is_empty(), |nav| {
                        nav.child(section_title("Labels", p))
                    })
                    .children(self.user_labels.iter().map(|label| {
                        self.nav_item(
                            View::Label(label.id.clone()),
                            dot(label_color(label, p)).into_any_element(),
                            p,
                            cx,
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h_10()
                    .pl_4()
                    .pr_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(status),
                    )
                    .child(
                        icon_button("sign-out", "log-out", p)
                            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                    ),
            )
    }

    fn render_row(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let thread = match row {
            Row::Header(group, count) => {
                return div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h_9()
                    .mx_2()
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .bg(p.hover)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child(match (&self.view, group) {
                        (View::Label(id), Group::Label) => SYSTEM_VIEWS
                            .iter()
                            .find(|(system, ..)| system == id)
                            .map(|(_, _, name)| icon(name, p.text_tertiary).into_any_element())
                            .unwrap_or_else(|| group_icon(*group, p)),
                        _ => group_icon(*group, p),
                    })
                    .child(self.group_title(*group))
                    .child(
                        div()
                            .font_weight(theme::WEIGHT_NORMAL)
                            .text_color(p.text_tertiary)
                            .child(count.to_string()),
                    )
                    .into_any_element();
            }
            Row::Thread(index) => &self.threads[*index],
        };
        let last = thread.last();
        let unread = thread.unread();
        let selected = self.selected.as_ref() == Some(&thread.id);
        let sender = if last.from_name.is_empty() {
            last.from_email.clone()
        } else {
            last.from_name.clone()
        };
        let id = thread.id.clone();
        let hovered = self.hovered.as_ref() == Some(&thread.id);
        let mut hover_actions = move_actions(thread);
        hover_actions.retain(|spec| matches!(spec.kind, Kind::Archive | Kind::Delete | Kind::Restore));
        hover_actions.push(read_action(thread));
        // Over the date and the pill, which hide while the pointer is on the row.
        let hover_actions = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(6.))
            .flex()
            .items_center()
            .gap(px(2.))
            .when(!hovered, |actions| {
                actions
                    .invisible()
                    .group_hover("row", |style| style.visible())
            })
            .children(
                hover_actions
                    .into_iter()
                    .map(|spec| self.action_button("row", &thread.id, spec, p, cx)),
            );
        let hide_on_hover = move |element: Div| {
            if hovered {
                element.invisible()
            } else {
                element.group_hover("row", |style| style.invisible())
            }
        };
        // The pill repeats the group title, so show it for categories only.
        let category = self
            .triage
            .get(&thread.id)
            .filter(|triage| !triage.needs_action());

        div()
            .id(SharedString::from(format!("thread-{id}")))
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .mx_2()
            .my_px()
            .px_2()
            .py_2()
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .relative()
            .group("row")
            .when(selected, |row| row.bg(p.selected))
            .when(hovered && !selected, |row| row.bg(p.hover))
            .hover(|style| style.bg(if selected { p.selected } else { p.hover }))
            .on_click(cx.listener(move |this, _, window, cx| this.select(&id, window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(if unread {
                        p.brand
                    } else {
                        gpui_kit::transparent_black()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .map(|sender| {
                                if unread {
                                    sender.font_weight(theme::WEIGHT_SEMIBOLD)
                                } else {
                                    sender.text_color(p.text_secondary)
                                }
                            })
                            .child(sender),
                    )
                    .when(thread.starred(), |line| {
                        line.child(icon("star-fill", p.yellow).size(px(12.)))
                    })
                    .child(hide_on_hover(
                        div()
                            .flex_none()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(short_date(last.date)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if unread {
                                p.text_secondary
                            } else {
                                p.text_tertiary
                            })
                            .child(last.subject.clone()),
                    )
                    .children(triage_pill(category, p).map(hide_on_hover)),
            )
            .child(hover_actions)
            // Lets UI tests find the row. It does nothing in release builds.
            .test_support()
            .into_any_element()
    }

    fn render_list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let rows = self.rows();
        let column = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(LIST_WIDTH)
            .h_full()
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(HEADER_HEIGHT)
                    .pl_4()
                    .pr_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child(self.view_title(&self.view)),
                    )
                    .child(
                        icon_button("sync", "refresh-cw", p)
                            .on_click(cx.listener(|this, _, _, cx| this.sync(cx))),
                    ),
            );
        if rows.is_empty() {
            let text = if self.syncing {
                "Loading…"
            } else {
                "No mail here"
            };
            return column.child(empty_state("inbox", text, p));
        }
        column.child(
            div()
                .id("thread-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .pb_2()
                .overflow_y_scroll()
                .track_scroll(&self.list_scroll)
                .children(rows.iter().map(|row| self.render_row(row, p, cx))),
        )
    }

    fn render_detail(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let pane = div().flex().flex_col().flex_1().min_w_0().h_full();
        let Some(thread) = self.selected_thread() else {
            return pane.child(empty_state("mail", "No conversation selected", p));
        };
        let last = thread.last();
        let signature = self
            .signature
            .as_ref()
            .filter(|_| self.reply_signature)
            .map(|signature| {
                signature::view(
                    signature,
                    "reply-remove-signature",
                    Some(REPLY_SIGNATURE_HEIGHT),
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.reply_signature = false;
                        cx.notify();
                    }),
                )
                .px(px(10.))
            });

        pane.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .h(HEADER_HEIGHT)
                .pl_6()
                .pr_2()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_tertiary)
                        .child(format!(
                            "{} › {}",
                            self.view_title(&self.view),
                            last.subject
                        )),
                )
                .children(
                    move_actions(thread)
                        .into_iter()
                        .map(|spec| self.action_button("header", &thread.id, spec, p, cx)),
                )
                .child(separator(p))
                .child(self.action_button("header", &thread.id, read_action(thread), p, cx))
                .child(separator(p))
                .child(with_tip(
                    icon_button("header-labels", "tag", p).on_click(
                        cx.listener(|this, _, window, cx| this.open_labels(window, cx)),
                    ),
                    "Labels",
                    "L",
                ))
                .child(self.action_button("header", &thread.id, star_action(thread), p, cx))
                .child(separator(p))
                .child(
                    icon_button("images", if self.images { "image-off" } else { "image" }, p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.images = !this.images;
                            this.load_mail(cx);
                            cx.notify();
                        })),
                )
                .child(
                    icon_button("reply", "corner-up-left", p).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.reply.update(cx, |reply, cx| reply.focus(window, cx));
                        },
                    )),
                ),
        )
        .child(mail_row(
            mail_column()
                .gap_3()
                .pt_6()
                .pb_4()
                .child(
                    div()
                        .text_size(theme::TEXT_TITLE)
                        .font_weight(theme::WEIGHT_SEMIBOLD)
                        .child(last.subject.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(triage_pill(self.triage.get(&thread.id), p))
                        .children(
                            self.user_labels
                                .iter()
                                .filter(|label| thread.has_label(&label.id))
                                .map(|label| pill(label.name.clone(), label_color(label, p), p)),
                        ),
                ),
        ))
        // The web view scrolls the mail itself. A native view cannot be
        // clipped, so it must not sit inside a GPUI scroll area.
        .child(div().flex_1().min_h_0().children(self.web.clone()))
        // A rule ends the mail, and a gap keeps the reply box away from the
        // last visible line of the web view.
        .child(
            div()
                .flex_none()
                .pt(px(12.))
                .pb(px(24.))
                .border_t_1()
                .border_color(p.border)
                .child(mail_row(
                    mail_column().child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            // The reply text starts on the left edge of the
                            // mail text: the box moves out by its border and
                            // the padding of the text area.
                            .mx(-REPLY_INSET)
                            .pb(px(10.))
                            .rounded(theme::RADIUS_8)
                            .border_1()
                            .border_color(p.border)
                            .bg(p.elevated)
                            .child(
                                Textarea::new(&self.reply)
                                    .appearance(false)
                                    .text_size(theme::TEXT_REGULAR),
                            )
                            .children(signature)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_3()
                                    .px(px(10.))
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_MINI)
                                            .text_color(p.text_tertiary)
                                            .child("⌘↵"),
                                    )
                                    .child(primary_button("send-reply", "Reply", p).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.send_reply(window, cx)
                                        }),
                                    )),
                            ),
                    ),
                )),
        )
    }
}

impl Render for Fax {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        // The native web view draws above all GPUI content, so hide it
        // when no thread is open and while the composer covers the window.
        if let Some(web) = &self.web {
            let visible =
                self.selected_thread().is_some() && self.compose.is_none() && self.picker.is_none();
            web.update(cx, |web, _| if visible { web.show() } else { web.hide() });
        }
        let root = div()
            .id("fax")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .relative()
            .flex()
            .size_full()
            .bg(p.bg)
            .font_family(theme::FONT)
            .text_size(theme::TEXT_SMALL)
            .text_color(p.text);

        if self.gmail.is_none() {
            return root.child(self.render_welcome(p, cx));
        }
        root.child(self.render_sidebar(p, cx))
            .child(
                // Linear draws the content as a panel inset in the window.
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .my_2()
                    .mr_2()
                    .rounded(theme::RADIUS_8)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .overflow_hidden()
                    .child(self.render_list(p, cx))
                    .child(self.render_detail(p, cx)),
            )
            .children(self.render_notice(p, cx))
            .children(self.render_labels(p, cx))
            .children(self.compose.as_ref().map(|compose| compose.view.clone()))
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro, which
    // shadows the `#[test]` that `#[gpui_kit::test]` expands to.
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions,
    };

    use super::{Fax, Row, View};
    use crate::compose;
    use crate::config::Config;
    use crate::gmail::{Fetched, Gmail, Label, Message, Thread, ThreadRef};
    use crate::jev::{Category, Triage};
    use crate::net;
    use crate::oauth::Auth;
    use crate::signature::Signature;
    use crate::theme;

    fn thread(id: &str) -> Thread {
        Thread {
            id: id.into(),
            messages: vec![Message {
                id: format!("{id}-1"),
                from_name: "Ann Lee".into(),
                from_email: "ann@example.com".into(),
                to: "me@example.com".into(),
                subject: format!("Subject {id}"),
                date: 1_700_000_000_000,
                snippet: String::new(),
                body: "First line\nSecond line".into(),
                html: None,
                unread: false,
                label_ids: vec!["INBOX".into()],
                rfc_id: String::new(),
                references: String::new(),
                reply_to: String::new(),
            }],
        }
    }

    fn label(id: &str, name: &str, user: bool) -> Label {
        Label {
            id: id.into(),
            name: name.into(),
            user,
            color: Some("#ffad46".into()),
        }
    }

    fn config() -> Config {
        Config {
            google_client_id: "id".into(),
            google_client_secret: "secret".into(),
            typesafe_api_key: None,
        }
    }

    fn order(fax: &Fax) -> Vec<String> {
        fax.rows()
            .iter()
            .map(|row| match row {
                Row::Header(group, count) => format!("{} {count}", fax.group_title(*group)),
                Row::Thread(index) => fax.threads[*index].id.clone(),
            })
            .collect()
    }

    #[gpui_kit::test]
    fn groups_the_inbox_and_follows_the_keyboard(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
            })
            .unwrap()
        });

        cx.update_window(window, |_, window, cx| {
            // The welcome screen renders while signed out.
            window.render_frame(cx);

            fax.update(cx, |fax, cx| {
                fax.gmail = Some(Arc::new(Gmail::new(Auth::new(config(), "token".into()))));
                fax.me = "me@example.com".into();
                fax.threads = vec![thread("news"), thread("todo"), thread("new")];
                let news = Triage {
                    action: 0.02,
                    category: Category::Newsletter,
                };
                let todo = Triage {
                    action: 0.97,
                    category: Category::Update,
                };
                fax.triage.insert("news".into(), news);
                fax.triage.insert("todo".into(), todo);
                cx.notify();
            });
            window.render_frame(cx);

            assert_eq!(
                order(fax.read(cx)),
                [
                    "Action required 1",
                    "todo",
                    "Everything else 1",
                    "news",
                    "Unsorted 1",
                    "new"
                ]
            );
            assert_eq!(fax.read(cx).count(&View::Category(Category::Newsletter)), 1);
            assert_eq!(fax.read(cx).count(&View::Category(Category::Update)), 0);

            // j and k walk the visible order, across the sections.
            window.press("j", cx);
            assert_eq!(fax.read(cx).selected.as_deref(), Some("todo"));
            window.press("j", cx);
            assert_eq!(fax.read(cx).selected.as_deref(), Some("news"));
            window.press("k", cx);
            assert_eq!(fax.read(cx).selected.as_deref(), Some("todo"));

            // A click on a row opens the thread.
            window.click(SharedString::from("thread-new"), cx);
            assert_eq!(fax.read(cx).selected.as_deref(), Some("new"));
        })
        .unwrap();

        // Each key in its own update, so the events of the composer reach
        // Fax before the test looks.
        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(window, |_, window, cx| window.press(key, cx))
                .unwrap()
        };
        let selected = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).selected.clone());

        // c opens the composer. While a text field has the focus,
        // letters are text and not shortcuts.
        press(cx, "c");
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
        press(cx, "k");
        assert_eq!(selected(cx).as_deref(), Some("new"));
        press(cx, "backspace");

        // Escape closes the empty composer, and letters are shortcuts again.
        press(cx, "escape");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        press(cx, "k");
        assert_eq!(selected(cx).as_deref(), Some("news"));

        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.view = View::Rest;
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(order(fax.read(cx)), ["Everything else 1", "news"]);

            // A Gmail label of the user shows its threads as one group,
            // and its pill shows on a thread that carries the label.
            fax.update(cx, |fax, cx| {
                fax.set_labels(vec![
                    label("INBOX", "INBOX", false),
                    label("L1", "To Do", true),
                    label("L0", "Fax/Newsletter", true),
                    label("L2", "Accounts", true),
                ]);
                fax.threads[0].messages[0].label_ids.push("L1".into());
                fax.view = View::Label("L1".into());
                fax.loaded = "L1".into();
                fax.selected = Some("news".into());
                cx.notify();
            });
            window.render_frame(cx);
            let fax = fax.read(cx);
            let names: Vec<&str> = fax.user_labels.iter().map(|l| l.name.as_str()).collect();
            assert_eq!(names, ["Accounts", "To Do"]);
            assert_eq!(
                fax.labels.get("Fax/Newsletter").map(String::as_str),
                Some("L0")
            );
            assert_eq!(order(fax), ["To Do 3", "news", "todo", "new"]);
            assert_eq!(fax.count(&View::Inbox), 0);
        })
        .unwrap();
    }

    fn listed(id: &str, history_id: &str) -> ThreadRef {
        ThreadRef {
            id: id.into(),
            history_id: history_id.into(),
        }
    }

    fn fetched(id: &str, history_id: &str, full: bool) -> Fetched {
        let mut thread = thread(id);
        if !full {
            thread.messages[0].body.clear();
        }
        Fetched {
            thread,
            history_id: history_id.into(),
            full,
        }
    }

    #[gpui_kit::test]
    fn a_sync_keeps_the_threads_that_did_not_change(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                // The first sync loads the headers of three threads.
                fax.set_listed(
                    vec![listed("a", "1"), listed("b", "1"), listed("c", "1")],
                    vec![
                        fetched("a", "1", false),
                        fetched("b", "1", false),
                        fetched("c", "1", false),
                    ],
                    cx,
                );
                assert!(["a", "b", "c"].iter().all(|id| fax.partial(id)));

                // The bodies of "a" load when the user opens it.
                fax.thread_loaded(fetched("a", "1", true), fax.epoch, cx);
                assert!(!fax.partial("a"));
                assert_eq!(
                    fax.threads
                        .iter()
                        .find(|t| t.id == "a")
                        .unwrap()
                        .last()
                        .body,
                    "First line\nSecond line"
                );

                // A sync lists the same history ids except for "c", and a new thread "d".
                // Only those two arrive. "a" keeps its bodies.
                let have: Vec<&str> = fax.meta.keys().map(String::as_str).collect();
                assert_eq!(have.len(), 3);
                fax.set_listed(
                    vec![
                        listed("a", "1"),
                        listed("b", "1"),
                        listed("c", "2"),
                        listed("d", "1"),
                    ],
                    vec![fetched("c", "2", false), fetched("d", "1", false)],
                    cx,
                );
                let ids: Vec<&str> = fax.threads.iter().map(|t| t.id.as_str()).collect();
                assert_eq!(ids.len(), 4);
                assert!(!fax.partial("a"), "an unchanged thread keeps its bodies");
                assert!(fax.partial("b") && fax.partial("c") && fax.partial("d"));
                assert_eq!(fax.meta["c"].history_id, "2");

                // A thread that Gmail does not list any more goes.
                fax.set_listed(vec![listed("a", "1")], Vec::new(), cx);
                assert_eq!(fax.threads.len(), 1);
                assert_eq!(fax.meta.len(), 1);
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_label_change_loads_the_thread_at_the_next_sync(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", true)], cx);
                // Gmail answers a label change with a history id. A message that
                // arrived before the change has that id too, so the app cannot
                // tell from it whether its messages are complete.
                fax.changed(
                    "a",
                    &super::Change {
                        add: vec!["L1".into()],
                        remove: vec!["INBOX".into()],
                    },
                );
                let thread = &fax.threads[0];
                assert!(thread.has_label("L1") && !thread.has_label("INBOX"));
                let have: std::collections::HashMap<String, String> = fax
                    .meta
                    .iter()
                    .map(|(id, meta)| (id.clone(), meta.history_id.clone()))
                    .collect();
                for history_id in ["1", "2"] {
                    let listed = [listed("a", history_id)];
                    assert_eq!(
                        crate::gmail::changed(&listed, &have).len(),
                        1,
                        "{history_id}"
                    );
                }
            });
        })
        .unwrap();
    }

    fn with_fax(
        cx: &mut TestAppContext,
        check: impl FnOnce(&mut Fax, &mut gpui_kit::Context<Fax>) + 'static,
    ) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, _, cx| fax.update(cx, check))
            .unwrap();
    }

    #[gpui_kit::test]
    fn a_late_body_fetch_does_not_replace_newer_data(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", false)], cx);
            // The fetch of the bodies begins here.
            let started = fax.epoch;
            let old = fetched("a", "1", true);
            // A sync finishes first. It brings a newer message and a label.
            let mut newer = fetched("a", "2", false);
            newer.thread.messages[0].id = "a-2".into();
            newer.thread.messages[0].label_ids.push("L1".into());
            fax.set_listed(vec![listed("a", "2")], vec![newer], cx);
            fax.thread_loaded(old, started, cx);
            let thread = &fax.threads[0];
            assert_eq!(thread.last().id, "a-2");
            assert!(thread.has_label("L1"));
            assert!(fax.partial("a"));
            assert_eq!(fax.meta["a"].history_id, "2");
            // A fetch that began after the sync is taken.
            fax.thread_loaded(fetched("a", "2", true), fax.epoch, cx);
            assert!(!fax.partial("a"));
        });
    }

    #[gpui_kit::test]
    fn a_late_jev_answer_is_for_the_message_it_read(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            let job = thread("a");
            let mut newer = thread("a");
            newer.messages[0].id = "a-2".into();
            fax.threads = vec![newer];
            fax.queued.insert("a".into());
            let triage = Triage {
                action: 0.9,
                category: Category::Update,
            };
            let change = super::Change {
                add: Vec::new(),
                remove: Vec::new(),
            };
            // The thread got a newer message while Jev read the older one.
            assert!(fax.triaged(&session, &job, Ok((triage, change)), cx));
            assert!(!fax.triage.contains_key("a"));
            assert!(!fax.queued.contains("a"));
            // The same message takes the answer.
            fax.threads = vec![thread("a")];
            let change = super::Change {
                add: Vec::new(),
                remove: Vec::new(),
            };
            assert!(fax.triaged(&session, &job, Ok((triage, change)), cx));
            assert!(fax.triage.contains_key("a"));
        });
    }

    #[gpui_kit::test]
    fn a_jev_answer_after_a_sign_out_is_dropped(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let old = Arc::new(Gmail::offline());
            fax.gmail = None;
            fax.threads = vec![thread("a")];
            let triage = Triage {
                action: 0.9,
                category: Category::Update,
            };
            let change = super::Change {
                add: Vec::new(),
                remove: Vec::new(),
            };
            let keep_going = fax.triaged(&old, &thread("a"), Ok((triage, change)), cx);
            assert!(!keep_going, "the rest of the jobs stop");
            assert!(fax.triage.is_empty());
        });
    }

    #[test]
    fn says_when_a_send_may_have_gone_out() {
        let lost = anyhow::Error::new(net::Unsure("Gmail may have sent the message.".into()));
        assert_eq!(super::not_sent(&lost), "Gmail may have sent the message.");
        let refused = anyhow::anyhow!("HTTP 403 insufficientPermissions: Insufficient Permission");
        assert_eq!(
            super::not_sent(&refused),
            "Not sent: HTTP 403 insufficientPermissions: Insufficient Permission"
        );
    }

    #[gpui_kit::test]
    fn a_sync_that_began_before_a_view_change_is_not_merged(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", true)], cx);
            // A sync begins. It sees "a" as unchanged, so it fetches nothing.
            fax.syncing = true;
            let began = fax.epoch;
            // The user opens a label and goes back. The label did not load, so the inbox
            // is still the loaded list, and its threads are gone.
            fax.set_view(View::Label("L1".into()), cx);
            fax.set_view(View::Inbox, cx);
            assert!(fax.threads.is_empty());
            let answer = (None, Vec::new(), vec![listed("a", "1")], Vec::new());
            fax.synced(&session, began, "INBOX".into(), Ok(answer), cx);
            // The answer left out "a", so it is not merged. Another sync loads the inbox.
            assert!(fax.syncing, "a new sync began");
            assert_eq!(fax.status, "Syncing…");
        });
    }

    #[gpui_kit::test]
    fn a_listed_thread_without_data_is_loaded_and_not_dropped(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.set_listed(vec![listed("b", "1")], vec![fetched("b", "1", true)], cx);
            fax.syncing = false;
            // Gmail lists "a" too, and the sync did not fetch it.
            fax.set_listed(vec![listed("a", "1"), listed("b", "1")], Vec::new(), cx);
            assert!(fax.syncing, "a new sync loads the thread");
            // The threads and what the app knows of them stay as they were.
            assert_eq!(fax.threads.len(), 1);
            assert!(fax.meta.contains_key("b") && !fax.meta.contains_key("a"));
        });
    }

    #[gpui_kit::test]
    fn a_thread_has_one_body_fetch_at_a_time(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.set_listed(
                vec![listed("a", "1"), listed("b", "1")],
                vec![fetched("a", "1", false), fetched("b", "1", false)],
                cx,
            );
            // Open "a", select "b", open "a" again before the first fetch is over.
            assert!(fax.load_thread("a", cx));
            assert!(fax.load_thread("b", cx));
            assert!(!fax.load_thread("a", cx), "the second fetch does not begin");
            // The answer ends the fetch.
            fax.thread_loaded(fetched("a", "1", true), fax.epoch, cx);
            assert!(!fax.partial("a"));
            assert!(fax.load_thread("a", cx));
        });
    }

    /// A window with the threads "a", "b" and "c" in the inbox, signed in to an
    /// account whose requests fail without network. `demo` makes the requests stay local.
    fn inbox(
        cx: &mut TestAppContext,
        demo: bool,
    ) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            let configured = if demo { Err("Demo mode".into()) } else { Ok(config()) };
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| Fax::new(configured, None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.gmail = Some(Arc::new(Gmail::offline()));
                fax.set_labels(vec![label("L1", "Clients", true), label("L2", "Travel", true)]);
                fax.set_listed(
                    vec![listed("a", "1"), listed("b", "1"), listed("c", "1")],
                    vec![fetched("a", "1", true), fetched("b", "1", true), fetched("c", "1", true)],
                    cx,
                );
            });
            window.render_frame(cx);
        })
        .unwrap();
        (window, fax)
    }

    fn ids(fax: &Fax) -> Vec<String> {
        fax.threads.iter().map(|t| t.id.clone()).collect()
    }

    fn press(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, key: &str) {
        cx.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap();
    }

    fn open(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &str) {
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from(format!("thread-{id}")), cx)
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn each_key_does_its_action_on_the_open_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let thread = |cx: &mut TestAppContext, id: &str| {
            cx.read(|cx| fax.read(cx).threads.iter().find(|t| t.id == id).cloned())
        };
        open(cx, window, "b");
        press(cx, window, "s");
        assert!(thread(cx, "b").unwrap().starred());
        press(cx, window, "s");
        assert!(!thread(cx, "b").unwrap().starred());
        press(cx, window, "shift-u");
        assert!(thread(cx, "b").unwrap().unread());
        press(cx, window, "shift-i");
        assert!(!thread(cx, "b").unwrap().unread());
        // `#` and `!` arrive as the symbol without shift on each layout.
        press(cx, window, "#");
        assert_eq!(cx.read(|cx| ids(fax.read(cx))), ["a", "c"]);
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("c"));
        press(cx, window, "!");
        assert_eq!(cx.read(|cx| ids(fax.read(cx))), ["a"]);
        press(cx, window, "e");
        assert!(cx.read(|cx| fax.read(cx).threads.is_empty()));
        // The fixture keeps the changes, so Trash and Spam show them.
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(View::Label("TRASH".into()), cx);
                assert!(fax.threads.is_empty(), "no fixture outside of the scenes");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keys_do_nothing_while_a_text_field_has_the_focus(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "r");
        for key in ["e", "#", "!", "s", "shift-u", "l", "z"] {
            press(cx, window, key);
        }
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(!fax.threads[0].starred() && !fax.threads[0].unread());
            assert!(fax.picker.is_none() && fax.notice.is_none());
        });
    }

    /// The reply to the open thread, as `send_reply` would send it.
    fn take_reply(
        cx: &mut TestAppContext,
        window: gpui_kit::AnyWindowHandle,
        fax: &gpui_kit::Entity<Fax>,
    ) -> Option<(compose::Outgoing, Thread)> {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.take_reply(window, cx))
        })
        .unwrap()
    }

    fn input(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, text: &str) {
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
    }

    fn shown(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &'static str) -> bool {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(SharedString::from(id)).is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_reply_has_the_signature_until_the_user_removes_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.signature = Some(Signature::new("<p>Ann Lee</p>".into()));
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        assert!(shown(cx, window, "reply-remove-signature"));

        // An empty reply sends nothing, also with the signature.
        assert!(take_reply(cx, window, &fax).is_none());
        input(cx, window, "  ");
        assert!(take_reply(cx, window, &fax).is_none());

        // The text is Markdown. Each line break stays a line break.
        press(cx, window, "cmd-a");
        input(cx, window, "Thanks, **Ann**.");
        press(cx, window, "shift-enter");
        input(cx, window, "See you");
        let (reply, thread) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(
            reply,
            compose::Outgoing {
                to: vec!["ann@example.com".into()],
                cc: vec![],
                bcc: vec![],
                subject: "Re: Subject a".into(),
                text: "Thanks, Ann.\nSee you\n\n-- \nAnn Lee".into(),
                html: "<p style=\"margin:0 0 12px\">Thanks, <strong>Ann</strong>.<br>See you</p>\
                       <br><div><p>Ann Lee</p></div>"
                    .into(),
            }
        );
        // The send uses the thread id and the last message for In-Reply-To
        // and References.
        assert_eq!(thread, cx.read(|cx| fax.read(cx).threads[0].clone()));
        assert_eq!(cx.read(|cx| fax.read(cx).reply.read(cx).value().len()), 0);

        // The key removes the signature from this reply only.
        press(cx, window, "r");
        input(cx, window, "Hi");
        press(cx, window, "cmd-shift-s");
        assert!(!shown(cx, window, "reply-remove-signature"));
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi");
        assert_eq!(reply.html, "<p style=\"margin:0 0 12px\">Hi</p>");
        assert!(shown(cx, window, "reply-remove-signature"));

        // A click removes it too, and the next thread shows it again.
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from("reply-remove-signature"), cx)
        })
        .unwrap();
        assert!(!shown(cx, window, "reply-remove-signature"));
        open(cx, window, "b");
        assert!(shown(cx, window, "reply-remove-signature"));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, thread) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi\n\n-- \nAnn Lee");
        assert_eq!(thread.id, "b");
    }

    #[gpui_kit::test]
    fn a_reply_without_a_signature_has_none(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        assert!(!shown(cx, window, "reply-remove-signature"));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi");
        assert_eq!(reply.html, "<p style=\"margin:0 0 12px\">Hi</p>");
    }

    #[gpui_kit::test]
    fn a_click_on_a_row_action_does_not_open_the_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            window.hover(SharedString::from("thread-b"), cx);
            window.click(SharedString::from("row-trash-b"), cx);
        })
        .unwrap();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert_eq!(fax.selected, None);
        });
        cx.update_window(window, |_, window, cx| {
            window.hover(SharedString::from("thread-a"), cx);
            window.click(SharedString::from("row-mail-a"), cx);
        })
        .unwrap();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.threads[0].unread());
            assert_eq!(fax.selected, None);
        });
    }

    #[gpui_kit::test]
    fn a_failed_action_puts_the_thread_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "b");
        press(cx, window, "e");
        cx.read(|cx| {
            let fax = fax.read(cx);
            // The change shows before Gmail answers.
            assert_eq!(ids(fax), ["a", "c"]);
            assert!(fax.removed.lock().unwrap().contains("b"));
        });
        // The offline account fails the request.
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads[1].has_label("INBOX"));
            assert_eq!(fax.status, "Demo mode has no network");
            assert!(fax.notice.is_none(), "nothing to undo");
            assert!(!fax.removed.lock().unwrap().contains("b"));
            // The thread loads again at the next sync.
            assert_eq!(fax.meta["b"].history_id, "");
            assert!(fax.meta["b"].bodies);
        });
        // Undo after the failure does nothing.
        press(cx, window, "z");
        assert_eq!(cx.read(|cx| ids(fax.read(cx)).len()), 3);
    }

    #[gpui_kit::test]
    fn a_failure_after_a_view_change_does_not_bring_the_thread_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "a");
        press(cx, window, "#");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("L1".into()), cx))
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.threads.iter().any(|t| t.id == "a"));
            assert!(fax.status.contains("no network"), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn a_change_marks_the_thread_as_stale(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "c");
        press(cx, window, "s");
        cx.read(|cx| assert_eq!(fax.read(cx).meta["c"].history_id, ""));
    }

    #[gpui_kit::test]
    fn undo_puts_the_thread_back_and_selects_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "b");
        press(cx, window, "e");
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("c"));
        let notice = |cx: &mut TestAppContext| {
            cx.read(|cx| fax.read(cx).notice.as_ref().map(|n| (n.text.clone(), n.undo.is_some())))
        };
        assert_eq!(notice(cx), Some(("Conversation archived".into(), true)));
        press(cx, window, "z");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads[1].has_label("INBOX"));
            assert_eq!(fax.selected.as_deref(), Some("b"));
            assert!(fax.actions.is_empty());
        });
        assert_eq!(notice(cx), Some(("Action undone".into(), false)));
        // The notice goes after 6 seconds.
        cx.executor().advance_clock(std::time::Duration::from_secs(7));
        cx.run_until_parked();
        assert_eq!(notice(cx), None);
    }

    #[gpui_kit::test]
    fn an_undo_waits_for_the_request_of_its_action(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "a");
        press(cx, window, "s");
        // Undo before Gmail answers. The thread shows the old state at once.
        press(cx, window, "z");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.threads[0].starred());
            let done = fax.actions.values().next().unwrap();
            assert_eq!(done.status, super::actions::Status::Running);
        });
        // The action fails, so no inverse request goes, and the thread stays as it is.
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.threads[0].starred());
            assert!(fax.actions.is_empty());
            assert!(!fax.status.starts_with("Not undone"));
        });
    }

    #[gpui_kit::test]
    fn a_late_result_after_a_sign_out_is_dropped(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "a");
        press(cx, window, "e");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let old = fax.gmail.clone().unwrap();
                fax.gmail = Some(Arc::new(Gmail::offline()));
                fax.finished(0, &old, Err(anyhow::anyhow!("late")), cx);
                assert_ne!(fax.status, "late");
                assert_eq!(fax.threads.len(), 2);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_failed_undo_shows_the_action_again(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                // The undo of an archive put "a" back, and Gmail refused it.
                let session = fax.gmail.clone().unwrap();
                let undo = [crate::gmail::Op::labels(&["INBOX"], &[])];
                fax.undo_finished("a", &session, &undo, Err(anyhow::anyhow!("HTTP 400")), cx);
                assert_eq!(ids(fax), ["b", "c"]);
                assert_eq!(fax.status, "Not undone: HTTP 400");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_label_picker_toggles_a_label(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "l");
        cx.update_window(window, |_, window, cx| {
            window.input("tra", cx);
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("pick-L2")).is_some());
            assert!(window.try_find(SharedString::from("pick-L1")).is_none());
        })
        .unwrap();
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.threads[0].has_label("L2"));
            assert!(fax.picker.is_some(), "the picker stays open");
        });
        press(cx, window, "enter");
        assert!(cx.read(|cx| !fax.read(cx).threads[0].has_label("L2")));
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.picker.is_none());
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Travel removed");
        });
        // The root has the focus again, so keys work.
        press(cx, window, "s");
        assert!(cx.read(|cx| fax.read(cx).threads[0].starred()));
    }

    #[gpui_kit::test]
    fn jev_does_not_label_a_thread_that_the_user_archived(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                // Under a label, an archived thread stays in the list.
                fax.threads[0].messages[0].label_ids.push("L1".into());
                fax.loaded = "L1".into();
                fax.act("a", super::Kind::Archive, window, cx);
                assert_eq!(fax.threads[0].id, "a");
                let session = fax.gmail.clone().unwrap();
                let triage = Triage {
                    action: 0.1,
                    category: Category::Newsletter,
                };
                let change = super::Change {
                    add: vec!["L-fax".into()],
                    remove: Vec::new(),
                };
                fax.triaged(&session, &fax.threads[0].clone(), Ok((triage, change)), cx);
                assert!(!fax.threads[0].has_label("L-fax"));
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_dropped_answer_starts_a_new_fetch_for_the_open_thread(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", false)], cx);
            fax.selected = Some("a".into());
            assert!(fax.load_thread("a", cx));
            let began = fax.epoch;
            // A sync brings a newer thread without bodies. Its own reload finds the fetch
            // of "a" still running, so it does not begin another.
            fax.set_listed(vec![listed("a", "2")], vec![fetched("a", "2", false)], cx);
            assert!(fax.loading.contains("a"));
            // The old answer arrives. It is older than the sync, so it is dropped, and
            // the thread, which still has no bodies, loads again.
            fax.thread_loaded(fetched("a", "1", true), began, cx);
            assert!(fax.partial("a"));
            assert_eq!(fax.meta["a"].history_id, "2");
            assert!(fax.loading.contains("a"), "a new fetch began");
        });
    }
}
