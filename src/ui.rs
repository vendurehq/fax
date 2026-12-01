use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Datelike;
use gpui_kit::component::Icon;
use gpui_kit::component::input::Escape;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::compose::{Composer, ComposerEvent, Outgoing, Recipient, Suggest};
use crate::config::Config;
use crate::contacts::{self, Contacts};
use crate::editor::{self, Editor, EditorEvent, Parts};
use crate::gmail::{self, Fetched, Gmail, Hold, Label, SPAM, Source, TRASH, Thread, ThreadRef};
use crate::jev::{self, Category, Triage};
use crate::mail_html;
use crate::menu;
use crate::net::{self, Tally};
use crate::oauth::{self, Auth};
use crate::reply::Respond;
use crate::signature::Signature;
use crate::store::TriageStore;
use crate::theme::{self, Palette, palette};

mod actions;
pub(crate) mod attach;
mod bulk;
mod drafts;
mod files;
mod filter_list;
mod fold;
pub(crate) mod from;
mod feedback;
mod images;
mod label_edit;
mod labels;
pub(crate) mod later;
mod local_search;
mod palette;
mod poll;
mod profile;
mod respond;
pub mod scenes;
mod scheduled;
mod search;
mod select;
mod smart;
mod smart_log;
mod smart_sync;
mod setup;
mod setup_file;
mod undo_send;
mod update;

use actions::{Kind, Tip};

const SIDEBAR_WIDTH: Pixels = px(244.);
const LIST_WIDTH: Pixels = px(400.);
const HEADER_HEIGHT: Pixels = px(44.);
/// The reply box grows with its text and the signature to this height,
/// and scrolls after that. The mail keeps most of the pane.
const REPLY_MAX_HEIGHT: Pixels = px(200.);
const REPLY_MIN_HEIGHT: Pixels = px(72.);
/// Jev requests that run at the same time.
const TRIAGE_WORKERS: usize = 4;
/// A sync fetches the threads of a view in pieces of this size, from the top of the
/// list down. With the 6 fetch workers, the first rows show after two requests each.
const PIECE: usize = 12;
/// The store keeps the data of at most this many threads, about 10 views of 50.
/// Above it, the views that the user saw longest ago go first.
const STORED_THREADS: usize = 500;
/// The open view keeps the data of at most this many threads. Its list grows with each
/// page, but the threads farthest from the place of the user lose their data. Their rows
/// show as loading rows, and load again when they come near.
const LOADED_THREADS: usize = 300;
/// The rows this near the top row in view, above and below it, load their data.
const NEAR: usize = 30;
/// The next page loads when the end of the list is this many rows below the top row in
/// view, or nearer.
const NEAR_END: usize = 30;
/// Rows that show while the threads of a view load.
const LOADING_ROWS: usize = 8;
const INBOX: &str = "INBOX";
/// Gmail's own views in the sidebar: label id, title and icon. They load as
/// `View::Label`, as the user's labels do.
const SYSTEM_VIEWS: [(&str, &str, &str); 5] = [
    (gmail::STARRED, "Starred", "star"),
    (gmail::drafts::DRAFT, "Drafts", "file-pen"),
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
    /// All Mail: each thread except spam and trash.
    All,
    /// The results of a Gmail search query.
    Search(String),
    /// The matches of a smart filter in the first page of the inbox, by filter id.
    Smart(u32),
    /// The messages that Fax sends later. See `scheduled`.
    Scheduled,
}

impl View {
    /// The threads that this view shows.
    fn source(&self) -> Source {
        match self {
            View::Label(id) => Source::Label(id.clone()),
            View::All => Source::All,
            View::Search(query) => Source::Search(query.clone()),
            _ => INBOX.into(),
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
    /// All threads of a view that is not an inbox view: a label, All Mail or a search.
    Label,
    /// Inbox threads after the first page. Jev does not sort them.
    Older,
    /// The matches of a smart filter. `Fax::group_title` gives its name.
    Smart(u32),
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Action => "Action required",
            Group::Rest => "Everything else",
            Group::Unsorted => "Unsorted",
            Group::Category(category) => category.name(),
            Group::Label => "Label",
            Group::Older => "Older",
            Group::Smart(_) => "Smart filter",
        }
    }
}

enum Row {
    Header(Group, usize),
    /// A listed thread: its index into `Fax::listed`, and into `Fax::threads` when it
    /// has data. A row without data shows as a loading row.
    Thread(usize, Option<usize>),
}

/// What the list knows of a row, to keep its place when rows come and go.
#[derive(PartialEq)]
enum RowKey {
    Header(Group),
    /// The hash of the thread id.
    Thread(u64),
    Loading(usize),
}

fn row_key(id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

struct Compose {
    view: Entity<Composer>,
    /// A send of this message runs.
    sending: bool,
    /// The message that the composer answers or forwards.
    answer: Option<respond::Answer>,
    /// The job of the draft. See `drafts`.
    job: u64,
    _events: Subscription,
}

struct ThreadMeta {
    /// The history id that Gmail listed with the thread data. A new one means
    /// the thread changed. It is empty after a label change, so that the next
    /// sync loads the thread again.
    history_id: String,
    /// The bodies are loaded. A sync loads the headers only, which costs a
    /// third of the quota.
    bodies: bool,
}

/// A thread of the store: its data and what the app has of it.
struct Stored {
    thread: Thread,
    meta: ThreadMeta,
}

/// The sync of the open view. A newer sync, or a sign-out, ends it.
struct Run {
    id: u64,
    source: Source,
    /// The token of the page that this run lists, or `None` for a sync from the top.
    page: Option<String>,
    /// The threads that the list asks for.
    size: usize,
    /// The run lists nothing. It fetches the rows near the place of the user that have
    /// no data.
    fill: bool,
    /// The token of the page after the list, when it has arrived.
    next: Option<String>,
    started: Instant,
    tally: Arc<Tally>,
    /// The threads to fetch, top of the list first, with `full` for each. `None`
    /// until the list arrives.
    wanted: Option<Vec<(String, bool)>>,
    listed: usize,
    fetched: usize,
    /// Rate limits in a row. Each one makes the next wait longer.
    limits: u32,
    /// Background work waits while the view loads.
    _hold: Hold,
}

impl Run {
    /// One line on stderr. It has counts, a label id and times only, never mail content.
    fn report(&self, outcome: &str) {
        eprintln!(
            "fax: sync view={} page={} listed={} fetched={} {} total={:.2}s outcome={outcome}",
            self.source,
            match (self.fill, &self.page) {
                (true, _) => "fill",
                (false, Some(_)) => "next",
                (false, None) => "first",
            },
            self.listed,
            self.fetched,
            self.tally.line(),
            self.started.elapsed().as_secs_f64(),
        );
    }
}

/// Whole seconds for the status line, at least 1.
fn seconds(wait: Duration) -> u64 {
    wait.as_secs_f64().ceil().max(1.) as u64
}

pub struct Fax {
    focus: FocusHandle,
    config: Result<Config, String>,
    gmail: Option<Arc<Gmail>>,
    me: String,
    /// The display name of the primary send-as address. It can be empty.
    me_name: String,
    /// The photo of the account. Without it, the sidebar shows the initial.
    photo: Option<Arc<Image>>,
    /// Gmail label name to label id, for the `Fax/*` labels.
    labels: Arc<HashMap<String, String>>,
    /// The user's own Gmail labels, without `Fax/*`.
    user_labels: Vec<Label>,
    /// The source that `threads` came from.
    loaded: Source,
    /// The list of the loaded view, in the order of Gmail. `threads` has the listed
    /// threads that have data, in the same order. At most `LOADED_THREADS` have data.
    listed: Vec<ThreadRef>,
    threads: Vec<Thread>,
    /// The token of the page after `listed`. `None` at the end of the list, and until
    /// the first list of the view arrives.
    next_page: Option<String>,
    /// What `threads` holds of each thread that came from Gmail. A thread
    /// without an entry is complete.
    meta: HashMap<String, ThreadMeta>,
    /// Counts each time that `threads` is replaced as a whole. A fetch that began
    /// in an earlier epoch can hold older data, so its result is dropped.
    epoch: u64,
    /// Threads of the session that are not in `threads`, so that a view change
    /// fetches only the threads that are new or changed. Sign-out clears it.
    store: HashMap<String, Stored>,
    /// The last list of each view that the user saw, except the open one, by source.
    /// The view seen last is at the end.
    lists: Vec<(Source, Vec<ThreadRef>)>,
    /// Threads whose bodies a fetch is loading. Each thread has one fetch at a time.
    loading: HashSet<String>,
    triage: HashMap<String, Triage>,
    cache: TriageStore,
    /// Threads that wait for Jev.
    queued: HashSet<String>,
    view: View,
    selected: Option<String>,
    status: SharedString,
    run: Option<Run>,
    next_run: u64,
    /// The id of the sync that runs. The fetch workers of an older one stop.
    current_run: Arc<AtomicU64>,
    /// The rows of the list. It lays out only the rows in view.
    list: ListState,
    /// The rows that the list has, to tell it what changed.
    row_keys: Vec<RowKey>,
    /// The place of the user: the index into `listed` of the top row in view.
    seen: usize,
    /// The reply box: the text and the signature.
    reply: Entity<Editor>,
    /// The files of the reply.
    reply_files: attach::FileList,
    compose: Option<Compose>,
    /// Address book for the composer. Set once per session, when the
    /// sent mail has loaded.
    contacts: Rc<OnceCell<Contacts>>,
    /// The default Gmail signature.
    signature: Option<Signature>,
    /// The send-as addresses of the account.
    aliases: Vec<crate::gmail::Alias>,
    /// The From address that the user chose in the reply box of the open thread.
    reply_from: Option<String>,
    /// The open list of the From addresses of the reply box.
    reply_picker: Option<from::Picker>,
    /// Shows the mail of the selected thread. `None` until a thread opens,
    /// and where no native web view exists, such as in tests.
    web: Option<Entity<WebView>>,
    /// The URL of the page that `load_mail` loaded last, without its fragment.
    /// The mail view loads no other page.
    page: Rc<RefCell<String>>,
    /// The state of the image button of the selected thread. It starts as
    /// `show_images`. See `images.rs`.
    images: bool,
    /// The setting "Show images in mails".
    show_images: bool,
    /// Threads that the user archived, deleted or marked as spam. Jev does not
    /// label them again.
    removed: Arc<Mutex<HashSet<String>>>,
    /// The actions whose requests run, and the one that the notice can undo.
    actions: HashMap<u64, actions::Done>,
    next_action: u64,
    /// The bulk actions whose requests run, and the one that the notice can undo. They
    /// share the ids of `actions`.
    bulks: HashMap<u64, bulk::Bulk>,
    /// The selected threads of the open view, for a bulk action.
    selection: select::Selection,
    notice: Option<actions::Notice>,
    picker: Option<labels::Picker>,
    /// The dialog to create, rename or delete a label.
    label_edit: Option<label_edit::Dialog>,
    filter_list: Option<filter_list::FilterList>,
    feedback: feedback::Feedback,
    search: search::Search,
    /// The search palette (`⌘K`).
    palette: palette::State,
    smart: smart::Smart,
    /// The setup screen and the Jev dialog.
    setup: setup::Setup,
    /// The attachments of the open thread.
    files: files::Files,
    /// The open and closed messages of each thread that opened.
    folds: fold::Folds,
    updates: update::Updates,
    /// Demo mode: all fixture threads. A view shows those that have its label.
    fixture: Option<Vec<Thread>>,
    /// A scene shows the hover actions of this row. A capture has no pointer.
    hovered: Option<String>,
    /// Demo mode: the messages that the app would send. See `record`.
    outbox: Vec<String>,
    drafts: drafts::Drafts,
    scheduled: scheduled::Scheduled,
    /// The check for new mail. See `poll`.
    poll: poll::Poll,
    _subscriptions: Vec<Subscription>,
}

impl Fax {
    pub fn new(
        config: Result<Config, String>,
        refresh_token: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = cx.new(|cx| Editor::new(editor::Kind::Reply, None, window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&reply, window, |this, _, event: &EditorEvent, window, cx| {
                match event {
                    EditorEvent::Send => this.send_reply(cx),
                    EditorEvent::Later => this.open_reply_later(window, cx),
                    EditorEvent::Escape => this.escape(window, cx),
                    EditorEvent::Output(parts) => {
                        let at = this.scheduled.reply_at.take();
                        if let Some((reply, thread)) = this.take_reply(parts.clone(), window, cx) {
                            this.send_reply_box(reply, thread, at, cx);
                        }
                    }
                    EditorEvent::Snapshot(parts) => this.reply_snapshot(parts.clone(), cx),
                    EditorEvent::Edited => this.reply_changed(cx),
                    EditorEvent::Attach => this.attach_to_reply(window, cx),
                    EditorEvent::Drop(paths) => this.reply_paths(paths.clone(), cx),
                    EditorEvent::Tab(_) | EditorEvent::Link(_) => {}
                }
            }),
            cx.observe(&reply, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(window.appearance(), cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_activated(window.is_window_active(), cx);
            }),
        ];
        let mut this = Self {
            focus: cx.focus_handle(),
            config,
            gmail: None,
            me: String::new(),
            me_name: String::new(),
            photo: None,
            labels: Arc::default(),
            user_labels: Vec::new(),
            loaded: INBOX.into(),
            listed: Vec::new(),
            threads: Vec::new(),
            next_page: None,
            meta: HashMap::new(),
            epoch: 0,
            store: HashMap::new(),
            lists: Vec::new(),
            loading: HashSet::new(),
            triage: HashMap::new(),
            // `connect` loads it, so that demo mode does not read it.
            cache: TriageStore::default(),
            queued: HashSet::new(),
            view: View::Inbox,
            selected: None,
            status: SharedString::default(),
            run: None,
            next_run: 0,
            current_run: Arc::default(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            row_keys: Vec::new(),
            seen: 0,
            reply,
            reply_files: attach::FileList::default(),
            compose: None,
            contacts: Rc::default(),
            signature: None,
            aliases: Vec::new(),
            reply_from: None,
            reply_picker: None,
            web: None,
            page: Rc::default(),
            images: true,
            show_images: true,
            removed: Arc::default(),
            actions: HashMap::new(),
            next_action: 0,
            bulks: HashMap::new(),
            selection: select::Selection::default(),
            notice: None,
            picker: None,
            label_edit: None,
            filter_list: None,
            feedback: feedback::Feedback::default(),
            search: search::Search::default(),
            palette: palette::State::default(),
            smart: smart::Smart::default(),
            setup: setup::Setup::default(),
            files: files::Files::default(),
            folds: fold::Folds::default(),
            updates: update::Updates::default(),
            fixture: None,
            hovered: None,
            outbox: Vec::new(),
            drafts: drafts::Drafts::default(),
            scheduled: scheduled::Scheduled::default(),
            poll: poll::Poll::new(window.is_window_active()),
            _subscriptions: subscriptions,
        };
        let fax = cx.weak_entity();
        // GPUI calls this handler while it borrows the list state, so a read of
        // the list state here panics. The deferred call reads it after the scroll.
        this.list.set_scroll_handler(move |_, _, cx| {
            let fax = fax.clone();
            cx.defer(move |cx| {
                fax.update(cx, |fax, cx| fax.scrolled(cx)).ok();
            });
        });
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
        self.cache = TriageStore::load();
        self.smart.store = crate::smart::SmartStore::load();
        self.smart.log = crate::smart_log::Log::load();
        self.smart.sync.state = crate::smart_sync::SyncState::load();
        self.load_examples(cx);
        if let Some(saved) = Contacts::load() {
            self.contacts.set(saved).ok();
        }
        self.sync(cx);
        self.start_poll(cx);
        self.load_aliases(gmail.clone(), cx);
        self.load_photo(gmail, cx);
        self.drafts.undo_send = crate::config::undo_send_seconds();
        self.show_images = crate::config::shows_images();
        self.drafts.held = crate::hold::Records::load();
        self.unsent_at_start(cx);
        self.load_schedule(cx);
    }

    /// Load the send-as addresses and their signatures. It is cheap and only helps
    /// the composer, so it loads apart from the sync.
    fn load_aliases(&mut self, gmail: Arc<Gmail>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.aliases() })
                .await;
            this.update(cx, |this, cx| {
                // After a sign-out, the answer belongs to the old account.
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                match result {
                    Ok(aliases) => this.set_aliases(aliases, cx),
                    Err(error) => this.set_status(format!("No signature: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Load the photo of the account once for each session. A failure keeps the
    /// initial and shows no error.
    fn load_photo(&mut self, gmail: Arc<Gmail>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.photo() })
                .await;
            this.update(cx, |this, cx| {
                // After a sign-out, the photo belongs to the old account.
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                match result {
                    Ok(photo) => {
                        this.photo = photo.map(Arc::new);
                        cx.notify();
                    }
                    // The error can contain the URL of the photo.
                    Err(_) => eprintln!("fax: the photo of the account did not load"),
                }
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

    /// Set the signature. A composer or a reply box that opened before it
    /// arrived gets it too. See `Editor::set_signature`.
    fn set_signature(&mut self, html: Option<String>, cx: &mut Context<Self>) {
        self.signature = html.map(Signature::new);
        let signature = self.signature.clone();
        if let Some(compose) = &self.compose {
            let signature = signature.clone();
            compose
                .view
                .update(cx, |composer, cx| composer.set_signature(signature, cx));
        }
        let signature = self.reply_signature();
        self.reply
            .update(cx, |reply, cx| reply.set_signature(signature, cx));
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.end_session(SessionEnd::SignOut, cx);
    }

    /// End the session after an error of Google that `session_end` names.
    fn end_session(&mut self, end: SessionEnd, cx: &mut Context<Self>) {
        // Demo mode has no configuration and must not touch the keychain.
        if self.config.is_ok() {
            oauth::sign_out();
        }
        // A missing scope keeps the files, so the next sign-in continues with them.
        if self.config.is_ok() && end == SessionEnd::SignOut {
            Contacts::delete();
            // The triage results and the smart filters belong to the account.
            self.cache.delete();
            self.smart.store.delete();
            self.smart.log.delete();
            self.smart.sync.state.delete();
        }
        self.cache = TriageStore::default();
        self.smart = smart::Smart::default();
        self.gmail = None;
        self.poll.stop();
        self.clear_drafts();
        self.clear_schedule();
        self.me.clear();
        self.me_name.clear();
        self.photo = None;
        self.aliases.clear();
        self.reply_from = None;
        self.user_labels.clear();
        self.view = View::Inbox;
        self.loaded = INBOX.into();
        if let Some(run) = self.run.take() {
            run.report("signed out");
        }
        self.current_run.store(0, Ordering::Relaxed);
        self.listed.clear();
        self.threads.clear();
        self.reset_list();
        self.next_page = None;
        self.meta.clear();
        self.store.clear();
        self.lists.clear();
        self.epoch += 1;
        self.queued.clear();
        self.triage.clear();
        self.selected = None;
        self.contacts = Rc::default();
        self.signature = None;
        self.actions.clear();
        self.bulks.clear();
        self.selection.clear();
        self.notice = None;
        self.picker = None;
        self.label_edit = None;
        self.filter_list = None;
        self.search = search::Search::default();
        self.removed = Arc::default();
        self.set_status("", cx);
    }

    fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    // ---- sync and triage ----

    /// Sync the open view. A sync that runs ends, and this one starts at once. It lists
    /// as many threads as the view has, at least a page and at most `MAX_RESULTS`, so
    /// that the user keeps the place and the list has no gap. See `merge_top` for a
    /// longer list.
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.load_draft_count(cx);
        if let Some(fixture) = &self.fixture {
            let source = self.view.source();
            let mut threads: Vec<Thread> = fixture
                .iter()
                .filter(|thread| actions::in_view(thread, &source))
                .filter(|thread| search::demo_matches(&source, thread))
                .cloned()
                .collect();
            self.keep_demo_pin(&source, &mut threads);
            self.listed = threads
                .iter()
                .map(|t| ThreadRef {
                    id: t.id.clone(),
                    history_id: String::new(),
                })
                .collect();
            self.loaded = source;
            self.epoch += 1;
            self.set_threads(threads, cx);
            return self.set_status("Demo data", cx);
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let size = self.listed.len().clamp(gmail::PAGE_SIZE, gmail::MAX_RESULTS);
        self.start_run(None, size, cx);
        self.set_status("Syncing…", cx);
        self.load_labels(gmail, cx);
        self.list(cx);
    }

    /// Start a run of the open view that lists `size` threads from the page `page` on.
    /// A run that runs ends.
    fn start_run(&mut self, page: Option<String>, size: usize, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if let Some(old) = self.run.take() {
            old.report("replaced");
        }
        self.next_run += 1;
        self.current_run.store(self.next_run, Ordering::Relaxed);
        self.run = Some(Run {
            id: self.next_run,
            source: self.view.source(),
            page,
            size,
            fill: false,
            next: None,
            started: Instant::now(),
            tally: Arc::default(),
            wanted: None,
            listed: 0,
            fetched: 0,
            limits: 0,
            _hold: gmail.hold(),
        });
        cx.notify();
    }

    /// The list scrolled. The top row in view is the place of the user now.
    fn scrolled(&mut self, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top().item_ix;
        self.seen = self
            .rows()
            .iter()
            .skip(top)
            .find_map(|row| match row {
                Row::Thread(at, _) => Some(*at),
                Row::Header(..) => None,
            })
            .unwrap_or(self.listed.len());
        self.load_near(cx);
    }

    /// The rows near the place of the user, as indexes into `listed`.
    fn near(&self) -> Range<usize> {
        let end = (self.seen + NEAR).min(self.listed.len());
        self.seen.saturating_sub(NEAR).min(end)..end
    }

    /// The rows near the place of the user that have no data: from the place down
    /// first, then up.
    fn near_missing(&self) -> Vec<(String, bool)> {
        let shown: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        let near = self.near();
        let at = self.seen.clamp(near.start, near.end);
        (at..near.end)
            .chain((near.start..at).rev())
            .map(|index| &self.listed[index].id)
            .filter(|id| !shown.contains(id.as_str()))
            .map(|id| (id.clone(), false))
            .collect()
    }

    /// Load what the place of the user needs: the data of the rows near it, else the
    /// next page when the end of the list is near. While a run runs, the run does it
    /// when it ends.
    fn load_near(&mut self, cx: &mut Context<Self>) {
        if self.run.is_some() {
            return;
        }
        let missing = self.near_missing();
        if missing.is_empty() {
            return self.load_more(cx);
        }
        self.start_run(None, 0, cx);
        let listed = self.listed.len();
        if let Some(run) = &mut self.run {
            run.fill = true;
            run.listed = listed;
            run.wanted = Some(missing);
        }
        self.fetch_next(cx);
    }

    /// Load the next page of the open view when the end of the list is near the place
    /// of the user. The inbox views of Jev show the first page only, so they do not page.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let pages = matches!(
            self.view,
            View::Inbox | View::Label(_) | View::All | View::Search(_)
        );
        if self.run.is_some() || !pages || self.seen + NEAR_END < self.listed.len() {
            return;
        }
        let Some(page) = self.next_page.clone() else {
            return;
        };
        self.start_run(Some(page), gmail::PAGE_SIZE, cx);
        self.set_status("Loading older threads…", cx);
        self.list(cx);
    }

    /// Load the labels, and the own address on the first sync. The list does not wait
    /// for them.
    fn load_labels(&mut self, gmail: Arc<Gmail>, cx: &mut Context<Self>) {
        let first_sync = self.me.is_empty();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let me = first_sync.then(|| gmail.profile_email()).transpose()?;
                    let fax_labels: Vec<String> = Category::ALL.iter().map(|c| c.label()).collect();
                    anyhow::Ok((me, gmail.labels(&fax_labels)?))
                })
                .await;
            this.update(cx, |this, cx| this.take_labels(&session, result, cx))
                .ok();
        })
        .detach();
    }

    fn take_labels(
        &mut self,
        session: &Arc<Gmail>,
        result: Result<(Option<String>, Vec<Label>)>,
        cx: &mut Context<Self>,
    ) {
        // After a sign-out, the answer belongs to the old account.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        match result {
            Ok((me, labels)) => {
                if let Some(me) = me.filter(|_| self.me.is_empty()) {
                    self.load_contacts(me.clone(), cx);
                    self.me = me;
                    if self.loaded == INBOX {
                        self.triage_unsorted(cx);
                    }
                }
                self.set_labels(labels);
                self.start_sync(cx);
                // The label of the open view vanished, so the view is the inbox now.
                if self.view.source() != self.loaded {
                    self.open_source(cx);
                }
                cx.notify();
            }
            Err(error) if let Some(end) = session_end(&error.to_string()) => {
                self.end_session(end, cx);
                self.set_status(error.to_string(), cx);
            }
            Err(error) => self.set_status(error.to_string(), cx),
        }
    }

    /// The sync `run` runs, for the account `session`.
    fn current(&self, run: u64, session: &Arc<Gmail>) -> bool {
        self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session))
            && self.run.as_ref().is_some_and(|r| r.id == run)
    }

    /// Request the list of the view of the sync that runs.
    fn list(&mut self, cx: &mut Context<Self>) {
        let (Some(gmail), Some(run)) = (self.gmail.clone(), &self.run) else {
            return;
        };
        let (id, source, tally) = (run.id, run.source.clone(), run.tally.clone());
        let (size, page) = (run.size, run.page.clone());
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.thread_refs(&source, size, page.as_deref(), &tally) })
                .await;
            this.update(cx, |this, cx| this.take_page(id, &session, result, cx))
                .ok();
        })
        .detach();
    }

    /// Take a list and the token of the page after it.
    fn take_page(
        &mut self,
        run: u64,
        session: &Arc<Gmail>,
        result: Result<(Vec<ThreadRef>, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        let result = result.map(|(listed, next)| {
            if let Some(active) = self.run.as_mut().filter(|active| active.id == run) {
                active.next = next;
            }
            listed
        });
        self.take_list(run, session, result, cx);
    }

    /// Take the list of the view. The threads that the app has show at once. The sync
    /// then fetches the new and the changed ones, from the top down.
    fn take_list(
        &mut self,
        run: u64,
        session: &Arc<Gmail>,
        result: Result<Vec<ThreadRef>>,
        cx: &mut Context<Self>,
    ) {
        if !self.current(run, session) {
            return;
        }
        let mut listed = match result {
            Ok(listed) => listed,
            Err(error) => return self.run_failed(error, cx),
        };
        if let Some(run) = self.run.as_ref().filter(|run| run.page.is_none()) {
            self.keep_pin(&run.source, &mut listed);
        }
        let run = self.run.as_mut().expect("the run is current");
        let (page, size, next) = (run.page.is_some(), run.size, run.next.take());
        let before = self.listed.len();
        self.search.listed(&self.loaded);
        if page {
            self.next_page = next;
            let listed = self.hold_out(listed);
            self.append(listed, cx);
        } else {
            let listed = self.merge_top(listed, size, next);
            if self.loaded == INBOX {
                // Undo can put back the threads of an action, with their triage.
                let acted = self.acted();
                let inbox: Vec<&str> = listed
                    .iter()
                    .map(|t| t.id.as_str())
                    .chain(acted.iter().map(String::as_str))
                    .collect();
                self.cache.prune(&inbox);
            }
            let listed = self.hold_out(listed);
            self.set_listed(listed, Vec::new(), cx);
        }
        // A thread that Gmail lists with the same history id keeps its data. The open
        // thread loads again with its bodies when it has none. The run fetches the first
        // page, the rows near the place of the user, the rows that have data and a new
        // page. The other rows load when they come near.
        let selected = self.selected.clone();
        let have: HashMap<String, String> = self
            .meta
            .iter()
            .filter(|(id, meta)| meta.bodies || selected.as_ref() != Some(*id))
            .map(|(id, meta)| (id.clone(), meta.history_id.clone()))
            .collect();
        let first = gmail::PAGE_SIZE.min(self.listed.len());
        let new = if page { before.min(self.listed.len()) } else { self.listed.len() };
        let mut fetch: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        for r in self.listed[..first]
            .iter()
            .chain(&self.listed[self.near()])
            .chain(&self.listed[new..])
        {
            fetch.insert(&r.id);
        }
        let wanted = gmail::changed(&self.listed, &have)
            .into_iter()
            .filter(|t| fetch.contains(t.id.as_str()))
            .map(|t| (t.id.clone(), selected.as_ref() == Some(&t.id)))
            .collect();
        let count = self.listed.len();
        if let Some(run) = &mut self.run {
            run.listed = count;
            run.wanted = Some(wanted);
        }
        self.fetch_next(cx);
    }

    /// A sync lists at most `MAX_RESULTS` threads from the top. When the view has more,
    /// the threads after them keep the places of the last list, and the token of the
    /// page after the last list stays. So the list has no gap and no thread twice.
    fn merge_top(
        &mut self,
        top: Vec<ThreadRef>,
        size: usize,
        next: Option<String>,
    ) -> Vec<ThreadRef> {
        if next.is_none() || self.listed.len() <= size {
            self.next_page = next;
            return top;
        }
        let tail: Vec<ThreadRef> = {
            let old: HashMap<&str, usize> = self
                .listed
                .iter()
                .enumerate()
                .map(|(at, r)| (r.id.as_str(), at))
                .collect();
            let ids: HashSet<&str> = top.iter().map(|r| r.id.as_str()).collect();
            // A thread moves up only, when it gets a message. So the last thread of the
            // new list that the old list has marks where the old list goes on. A thread
            // above that place that the new list does not have left the view.
            let start = top
                .iter()
                .rev()
                .find_map(|r| old.get(r.id.as_str()))
                .map_or(0, |at| at + 1);
            self.listed[start..]
                .iter()
                .filter(|r| !ids.contains(r.id.as_str()))
                .cloned()
                .collect()
        };
        let mut merged = top;
        merged.extend(tail);
        merged
    }

    /// Put the threads of a next page after the list. A thread that the list has keeps
    /// its place. The store gives the data that it has.
    fn append(&mut self, page: Vec<ThreadRef>, cx: &mut Context<Self>) {
        let new: Vec<ThreadRef> = {
            let have: HashSet<&str> = self.listed.iter().map(|r| r.id.as_str()).collect();
            page.into_iter()
                .filter(|r| !have.contains(r.id.as_str()))
                .collect()
        };
        let mut threads = std::mem::take(&mut self.threads);
        for r in &new {
            if let Some(stored) = self.store.remove(&r.id) {
                self.meta.insert(r.id.clone(), stored.meta);
                threads.push(stored.thread);
            }
        }
        self.listed.extend(new);
        self.set_threads(threads, cx);
    }

    /// The next threads that the sync fetches.
    fn piece(&self) -> Vec<(String, bool)> {
        let wanted = self.run.as_ref().and_then(|run| run.wanted.as_ref());
        wanted.into_iter().flatten().take(PIECE).cloned().collect()
    }

    /// Fetch the next piece, or end the sync when nothing is left. A piece that would
    /// take the quota of the last minute above the limit waits first.
    fn fetch_next(&mut self, cx: &mut Context<Self>) {
        // A fill follows the place of the user.
        if self.run.as_ref().is_some_and(|run| run.fill) {
            let missing = self.near_missing();
            if let Some(run) = &mut self.run {
                run.wanted = Some(missing);
            }
        }
        let piece = self.piece();
        let (Some(gmail), Some(run)) = (self.gmail.clone(), &mut self.run) else {
            return;
        };
        if piece.is_empty() {
            return self.finish(None, cx);
        }
        let id = run.id;
        let units = piece
            .iter()
            .map(|(_, full)| Gmail::thread_cost(*full))
            .sum();
        if let Some(wait) = gmail.view_wait(units) {
            run.tally.budget(wait);
            self.set_status(
                format!(
                    "Waiting for the Gmail quota. Next try in {} s",
                    seconds(wait)
                ),
                cx,
            );
            return self.resume(id, wait, cx);
        }
        let (tally, current) = (run.tally.clone(), self.current_run.clone());
        let asked = piece.len();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let (fetched, result) = cx
                .background_executor()
                .spawn(async move {
                    let wanted: Vec<(&str, bool)> = piece
                        .iter()
                        .map(|(id, full)| (id.as_str(), *full))
                        .collect();
                    let current = || current.load(Ordering::Relaxed) == id;
                    gmail.threads(&wanted, &current, &tally)
                })
                .await;
            this.update(cx, |this, cx| {
                this.take_piece(id, &session, asked, fetched, result, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Continue the sync `run` after `wait`, if it still runs.
    fn resume(&mut self, run: u64, wait: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| match &this.run {
                Some(active) if active.id == run && active.wanted.is_some() => this.fetch_next(cx),
                Some(active) if active.id == run => this.list(cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Take a piece of `asked` threads. A piece of an older sync can only fill gaps
    /// of the store, so that it never replaces newer data.
    fn take_piece(
        &mut self,
        run: u64,
        session: &Arc<Gmail>,
        asked: usize,
        fetched: Vec<Fetched>,
        result: Result<()>,
        cx: &mut Context<Self>,
    ) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        if !self.current(run, session) {
            for Fetched {
                thread,
                history_id,
                full,
            } in fetched
            {
                if !self.store.contains_key(&thread.id)
                    && !self.threads.iter().any(|t| t.id == thread.id)
                {
                    let meta = ThreadMeta {
                        history_id,
                        bodies: full,
                    };
                    self.stow(thread, Some(meta));
                }
            }
            return;
        }
        let mut gone = Vec::new();
        if let Some(active) = &mut self.run {
            let wanted = active.wanted.get_or_insert_default();
            if result.is_ok() {
                // Gmail gives no data for a thread that is gone since the list.
                gone = wanted
                    .drain(..asked.min(wanted.len()))
                    .map(|(id, _)| id)
                    .filter(|id| !fetched.iter().any(|f| &f.thread.id == id))
                    .collect();
                active.limits = 0;
            } else {
                wanted.retain(|(id, _)| !fetched.iter().any(|f| &f.thread.id == id));
            }
            active.fetched += fetched.len();
        }
        if !gone.is_empty() {
            self.listed.retain(|r| !gone.contains(&r.id));
        }
        // A body fetch that runs can hold older data than the piece.
        if fetched.iter().any(|f| self.loading.contains(&f.thread.id)) {
            self.epoch += 1;
        }
        self.place(fetched);
        let threads = std::mem::take(&mut self.threads);
        self.set_threads(threads, cx);
        match result {
            Ok(()) => self.fetch_next(cx),
            Err(error) => self.run_failed(error, cx),
        }
    }

    /// A request of the sync failed. After a rate limit, the list keeps what it has, the
    /// status says how long the wait is, and the sync goes on after it.
    fn run_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        if let Some(run) = &self.run {
            self.search.failed(&run.source, &error);
        }
        if let (Some(limited), Some(run)) = (error.downcast_ref::<net::Limited>(), &mut self.run) {
            let wait = net::backoff(run.limits.min(5), limited.0, rand::random::<f64>());
            run.limits += 1;
            run.tally.retry(wait);
            let id = run.id;
            self.set_status(
                format!("Gmail limits the requests. Next try in {} s", seconds(wait)),
                cx,
            );
            return self.resume(id, wait, cx);
        }
        let text = error.to_string();
        self.finish(Some(&text), cx);
        if let Some(end) = session_end(&text) {
            self.end_session(end, cx);
        }
        self.set_status(text, cx);
    }

    /// End the sync that runs, with the error that ended it, if any.
    fn finish(&mut self, error: Option<&str>, cx: &mut Context<Self>) {
        let Some(run) = self.run.take() else {
            return;
        };
        run.report(if error.is_some() { "failed" } else { "done" });
        if error.is_none() {
            if !run.fill {
                let now = chrono::Local::now().format("%H:%M");
                self.set_status(format!("Synced {now}"), cx);
            }
            self.load_near(cx);
        }
        cx.notify();
    }

    /// Take a new list of the open view, and the data of threads that were fetched. A
    /// listed thread keeps the data that the view or the store has, until its own data
    /// arrives. A thread that leaves the list goes into the store.
    fn set_listed(
        &mut self,
        listed: Vec<ThreadRef>,
        fetched: Vec<Fetched>,
        cx: &mut Context<Self>,
    ) {
        let mut old_meta = std::mem::take(&mut self.meta);
        let mut known: HashMap<String, Thread> = HashMap::new();
        let ids: HashSet<&str> = listed.iter().map(|r| r.id.as_str()).collect();
        for thread in std::mem::take(&mut self.threads) {
            let meta = old_meta.remove(&thread.id);
            if ids.contains(thread.id.as_str()) {
                if let Some(meta) = meta {
                    self.meta.insert(thread.id.clone(), meta);
                }
                known.insert(thread.id.clone(), thread);
            } else {
                self.stow(thread, meta);
            }
        }
        let mut threads = Vec::new();
        for r in &listed {
            if let Some(thread) = known.remove(&r.id) {
                threads.push(thread);
            } else if let Some(stored) = self.store.remove(&r.id) {
                self.meta.insert(r.id.clone(), stored.meta);
                threads.push(stored.thread);
            }
        }
        self.threads = threads;
        self.listed = listed;
        self.epoch += 1;
        self.place(fetched);
        let threads = std::mem::take(&mut self.threads);
        self.set_threads(threads, cx);
    }

    /// Put fetched threads into the open view, where Gmail lists them.
    fn place(&mut self, fetched: Vec<Fetched>) {
        let rank: HashMap<&str, usize> = self
            .listed
            .iter()
            .enumerate()
            .map(|(at, r)| (r.id.as_str(), at))
            .collect();
        let mut other = Vec::new();
        for Fetched {
            thread,
            history_id,
            full,
        } in fetched
        {
            let meta = ThreadMeta {
                history_id,
                bodies: full,
            };
            let Some(&at) = rank.get(thread.id.as_str()) else {
                other.push((thread, meta));
                continue;
            };
            self.meta.insert(thread.id.clone(), meta);
            let place = |t: &Thread| rank.get(t.id.as_str()).copied().unwrap_or(usize::MAX);
            match self.threads.binary_search_by_key(&at, place) {
                Ok(index) => self.threads[index] = thread,
                Err(index) => self.threads.insert(index, thread),
            }
        }
        for (thread, meta) in other {
            self.stow(thread, Some(meta));
        }
    }

    /// The listed threads of the open view that have no data.
    #[cfg(test)]
    fn missing(&self) -> usize {
        let shown: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        self.listed
            .iter()
            .filter(|r| !shown.contains(r.id.as_str()))
            .count()
    }

    /// Put a thread into the store. Without a meta entry, it is complete and stale.
    fn stow(&mut self, thread: Thread, meta: Option<ThreadMeta>) {
        let meta = meta.unwrap_or(ThreadMeta {
            history_id: String::new(),
            bodies: true,
        });
        self.store
            .insert(thread.id.clone(), Stored { thread, meta });
    }

    /// Take a thread out of the open view, into the store. Another view can list it.
    fn take_out(&mut self, id: &str) {
        self.listed.retain(|r| r.id != id);
        self.keep_selection();
        if let Some(index) = self.threads.iter().position(|t| t.id == id) {
            let thread = self.threads.remove(index);
            let meta = self.meta.remove(id);
            self.stow(thread, meta);
        }
    }

    /// Mark a thread as stale, in the view or in the store, so that the next sync
    /// loads it again.
    fn stale(&mut self, id: &str) {
        if let Some(meta) = self.meta.get_mut(id) {
            meta.history_id.clear();
        }
        if let Some(stored) = self.store.get_mut(id) {
            stored.meta.history_id.clear();
        }
    }

    /// Leave the open view: its list and its threads go into the store. The list keeps
    /// what one sync can list again.
    fn stash(&mut self) {
        let mut listed = std::mem::take(&mut self.listed);
        listed.truncate(gmail::MAX_RESULTS);
        self.lists.retain(|(source, _)| *source != self.loaded);
        self.lists.push((self.loaded.clone(), listed));
        let mut meta = std::mem::take(&mut self.meta);
        for thread in std::mem::take(&mut self.threads) {
            let entry = meta.remove(&thread.id);
            self.stow(thread, entry);
        }
        // Above the limit, forget the views seen longest ago, and their threads.
        while self.store.len() > STORED_THREADS {
            let kept: HashSet<String> = self
                .lists
                .iter()
                .flat_map(|(_, list)| list.iter().map(|r| r.id.clone()))
                .collect();
            self.store.retain(|id, _| kept.contains(id));
            if self.store.len() <= STORED_THREADS || self.lists.is_empty() {
                break;
            }
            self.lists.remove(0);
        }
    }

    /// Open the view of `self.view`: its last list shows at once, and a sync corrects it.
    /// A thread that an action took out of the view since then does not show.
    fn open_source(&mut self, cx: &mut Context<Self>) {
        self.stash();
        self.reset_list();
        self.selected = None;
        self.next_page = None;
        self.loaded = self.view.source();
        let at = self
            .lists
            .iter()
            .position(|(source, _)| *source == self.loaded);
        let listed = at.map(|at| self.lists.remove(at).1).unwrap_or_default();
        let mut threads = Vec::new();
        for r in &listed {
            let shows = self
                .store
                .get(&r.id)
                .is_some_and(|stored| actions::in_view(&stored.thread, &self.loaded));
            if shows && let Some(stored) = self.store.remove(&r.id) {
                self.meta.insert(r.id.clone(), stored.meta);
                threads.push(stored.thread);
            }
        }
        let shown: HashSet<&str> = threads.iter().map(|t: &Thread| t.id.as_str()).collect();
        self.listed = listed
            .into_iter()
            .filter(|r| shown.contains(r.id.as_str()))
            .collect();
        self.epoch += 1;
        self.set_threads(threads, cx);
        self.sync(cx);
    }

    /// The list of a new view starts at its top.
    fn reset_list(&mut self) {
        self.list.reset(0);
        self.row_keys.clear();
        self.seen = 0;
    }

    fn set_labels(&mut self, labels: Vec<Label>) {
        let (fax, mut user): (Vec<Label>, Vec<Label>) = labels
            .into_iter()
            .filter(|label| label.user)
            .partition(|label| label.name.starts_with("Fax/"));
        user.sort_by_key(|label| label_edit::sort_key(&label.name));
        self.labels = Arc::new(fax.into_iter().map(|l| (l.name, l.id)).collect());
        self.user_labels = user;
        // The label of the open view can vanish in Gmail.
        if let View::Label(id) = &self.view
            && !self.user_labels.iter().any(|label| &label.id == id)
            && !SYSTEM_VIEWS.iter().any(|(system, ..)| system == id)
        {
            self.view = View::Inbox;
        }
        // The label of an open dialog can vanish in Gmail too.
        if let Some(label_edit::Mode::Rename(id) | label_edit::Mode::Delete(id)) =
            self.label_edit.as_ref().map(|dialog| &dialog.mode)
            && !self.user_labels.iter().any(|label| &label.id == id)
        {
            self.label_edit = None;
        }
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.selection.clear();
        if self.view == View::Scheduled {
            self.load_summaries(cx);
        }
        if self.view.source() != self.loaded {
            self.open_source(cx);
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
            View::All => "All Mail".into(),
            View::Search(query) => format!("Search: {query}").into(),
            View::Smart(id) => self.filter_name(*id),
            View::Scheduled => "Scheduled".into(),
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
            // The header of the list shows the query.
            Group::Label if matches!(self.view, View::Search(_)) => "Results".into(),
            Group::Label => self.view_title(&self.view),
            Group::Smart(id) => self.filter_name(id),
            group => group.title().into(),
        }
    }

    fn set_threads(&mut self, threads: Vec<Thread>, cx: &mut Context<Self>) {
        self.threads = threads;
        self.keep_selection();
        self.trim();
        self.triage = self
            .threads
            .iter()
            .filter_map(|t| Some((t.id.clone(), self.cache.get(&t.id, &t.last().id)?)))
            .collect();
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
        cx.notify();
        // Jev sorts the inbox only. Mail under a label is often archived.
        if self.loaded == INBOX {
            self.triage_unsorted(cx);
        }
    }

    /// Above `LOADED_THREADS`, the threads farthest from the place of the user lose their
    /// data. The first page and the open thread keep it.
    fn trim(&mut self) {
        if self.threads.len() <= LOADED_THREADS {
            return;
        }
        let far: HashSet<usize> = {
            let rank: HashMap<&str, usize> = self
                .listed
                .iter()
                .enumerate()
                .map(|(at, r)| (r.id.as_str(), at))
                .collect();
            let distance = |t: &Thread| match rank.get(t.id.as_str()) {
                _ if self.selected.as_ref() == Some(&t.id) || self.selection.contains(&t.id) => 0,
                Some(&at) if at < gmail::PAGE_SIZE => 0,
                Some(&at) => at.abs_diff(self.seen),
                None => usize::MAX,
            };
            let mut order: Vec<(usize, usize)> = self
                .threads
                .iter()
                .enumerate()
                .map(|(index, t)| (distance(t), index))
                .collect();
            order.sort_unstable();
            order[LOADED_THREADS..].iter().map(|(_, index)| *index).collect()
        };
        let meta = &mut self.meta;
        let mut index = 0;
        self.threads.retain(|t| {
            let keep = !far.contains(&index);
            index += 1;
            if !keep {
                meta.remove(&t.id);
            }
            keep
        });
    }

    fn triage_unsorted(&mut self, cx: &mut Context<Self>) {
        let (Some(gmail), Ok(config)) = (self.gmail.clone(), &self.config) else {
            return;
        };
        let Some(api_key) = config.typesafe_api_key.clone() else {
            return;
        };
        // Jev needs the own address. The first sync loads it next to the list.
        if self.me.is_empty() {
            return;
        }
        // The smart filters wait for the texts of their examples, so that a mail
        // gets one request for the triage and the filters.
        self.load_examples(cx);
        if self.smart.loading {
            return;
        }
        let jobs = self.jev_jobs();
        if jobs.is_empty() {
            return;
        }
        self.queued.extend(jobs.iter().map(|job| job.thread.id.clone()));

        for chunk in jobs.chunks(jobs.len().div_ceil(TRIAGE_WORKERS)) {
            let chunk = chunk.to_vec();
            let (session, gmail, api_key) = (gmail.clone(), gmail.clone(), api_key.clone());
            let (me, labels) = (self.me.clone(), self.labels.clone());
            let removed = self.removed.clone();
            let texts = self.smart.texts.clone();
            cx.spawn(async move |this, cx| {
                for job in chunk {
                    let (gmail, api_key) = (gmail.clone(), api_key.clone());
                    let (me, labels) = (me.clone(), labels.clone());
                    let (removed, texts) = (removed.clone(), texts.clone());
                    let thread = job.thread.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            triage_thread(&gmail, &api_key, &me, &labels, &job, &removed, &texts)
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

    /// The threads that Jev must read: those without a triage, and those with a smart
    /// filter that has no answer of its current revision.
    fn jev_jobs(&self) -> Vec<Job> {
        let ready = self.smart.ready();
        // Jev needs the body of the newest message. A thread without bodies fetches it.
        let removed = self.removed.lock().unwrap().clone();
        // Jev sorts the first page of the inbox. Older pages stay in "Older", so that
        // a scroll through old mail starts no Jev requests.
        let first: HashSet<&str> = self
            .listed
            .iter()
            .take(gmail::PAGE_SIZE)
            .map(|r| r.id.as_str())
            .collect();
        self.threads
            .iter()
            .filter(|t| first.contains(t.id.as_str()))
            .filter(|t| !self.queued.contains(&t.id) && !removed.contains(&t.id))
            // A draft is not incoming mail. `Thread::last` skips drafts too.
            .filter(|t| t.messages.iter().any(|m| !m.is_draft()))
            .filter_map(|t| {
                let triage = self.triage.get(&t.id).copied();
                let filters = self.smart_wanted(t, &ready);
                (triage.is_none() || !filters.is_empty()).then(|| Job {
                    thread: t.clone(),
                    partial: self.partial(&t.id),
                    triage,
                    filters,
                })
            })
            .collect()
    }

    /// Take the answer of Jev. The result is `false` after a sign-out, and the
    /// rest of the jobs stop.
    fn triaged(
        &mut self,
        session: &Arc<Gmail>,
        thread: &Thread,
        result: Result<Asked>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        self.queued.remove(&thread.id);
        match result {
            Ok(asked) => {
                if !self.removed.lock().unwrap().contains(&thread.id) {
                    self.changed(&thread.id, &asked.change);
                }
                let triage = asked.triage;
                self.cache.insert(&thread.id, &thread.last().id, triage);
                self.take_answers(thread, &asked);
                self.log_acts(&thread.id, &asked.done);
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
        if self.view == View::Scheduled {
            return Vec::new();
        }
        let data: HashMap<&str, usize> = self
            .threads
            .iter()
            .enumerate()
            .map(|(index, t)| (t.id.as_str(), index))
            .collect();
        let listed = self
            .listed
            .iter()
            .enumerate()
            .map(|(at, r)| (at, data.get(r.id.as_str()).copied()));
        if let View::Label(_) | View::All | View::Search(_) = self.view {
            if self.listed.is_empty() {
                return Vec::new();
            }
            let threads = listed.map(|(at, index)| Row::Thread(at, index));
            return std::iter::once(Row::Header(Group::Label, self.listed.len()))
                .chain(threads)
                .collect();
        }
        let (mut action, mut rest, mut unsorted) = (Vec::new(), Vec::new(), Vec::new());
        let mut older = Vec::new();
        for (at, index) in listed {
            let row = Row::Thread(at, index);
            let triage = index.and_then(|index| self.triage.get(&self.threads[index].id));
            match triage {
                _ if at >= gmail::PAGE_SIZE => older.push(row),
                Some(triage) if triage.needs_action() => action.push(row),
                Some(_) => rest.push(row),
                None => unsorted.push(row),
            }
        }
        let groups = match self.view {
            View::Inbox => vec![
                (Group::Action, action),
                (Group::Rest, rest),
                (Group::Unsorted, unsorted),
                (Group::Older, older),
            ],
            View::Action => vec![(Group::Action, action)],
            View::Rest => vec![(Group::Rest, rest)],
            View::Category(category) => {
                rest.retain(|row| {
                    matches!(row, Row::Thread(_, Some(index))
                        if self.triage[&self.threads[*index].id].category == category)
                });
                vec![(Group::Category(category), rest)]
            }
            View::Smart(id) => {
                let mut matches = action;
                matches.append(&mut rest);
                matches.append(&mut unsorted);
                matches.retain(|row| {
                    matches!(row, Row::Thread(_, Some(index))
                        if self.smart_match(id, &self.threads[*index]))
                });
                matches.sort_by_key(|row| match row {
                    Row::Thread(at, _) => *at,
                    Row::Header(..) => 0,
                });
                vec![(Group::Smart(id), matches)]
            }
            View::Label(_) | View::All | View::Search(_) | View::Scheduled => unreachable!("handled above"),
        };
        let mut rows = Vec::new();
        for (group, threads) in groups {
            if !threads.is_empty() {
                rows.push(Row::Header(group, threads.len()));
                rows.extend(threads);
            }
        }
        rows
    }

    /// Thread count for the sidebar. Only the inbox views have one, and
    /// only while the inbox is the loaded list.
    fn count(&self, view: &View) -> usize {
        if *view == drafts::view() {
            return self.drafts.count;
        }
        if *view == View::Scheduled {
            return self.scheduled.schedule.entries().len();
        }
        if self.loaded != INBOX {
            return 0;
        }
        if *view == View::Inbox {
            return self.listed.len();
        }
        if let View::Smart(id) = view {
            let first: HashSet<&str> = self
                .listed
                .iter()
                .take(gmail::PAGE_SIZE)
                .map(|r| r.id.as_str())
                .collect();
            return self
                .threads
                .iter()
                .filter(|t| first.contains(t.id.as_str()) && self.smart_match(*id, t))
                .count();
        }
        self.threads
            .iter()
            .filter(|thread| match (view, self.triage.get(&thread.id)) {
                (View::Label(_) | View::All | View::Search(_) | View::Inbox | View::Smart(_) | View::Scheduled, _) => {
                    false
                }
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
        // The text of the reply box saves as a draft before the box resets.
        self.close_reply(cx);
        self.selected = Some(id.to_string());
        self.images = self.show_images;
        self.reply_from = None;
        self.reply_picker = None;
        let signature = self.reply_signature();
        self.reply
            .update(cx, |reply, cx| reply.reset(signature, window, cx));
        self.reply_files = attach::FileList::default();
        self.quotes_loaded(id, cx);
        if self.web.is_none() {
            let weak = cx.weak_entity();
            let async_cx = window.to_async(cx);
            // The handler runs on the main thread, outside of GPUI updates.
            // Each handler checks the token of the page and ignores other URLs.
            let on_link = move |url: String| {
                let weak = weak.clone();
                async_cx
                    .spawn(async move |cx| {
                        weak.update_in(cx, |this, window, cx| {
                            this.file_link(&url, window, cx);
                            this.mail_link(&url, window, cx);
                            this.draft_link(&url, window, cx);
                            this.fold_link(&url, cx);
                        })
                            .ok();
                    })
                    .detach();
            };
            self.web = WebView::build(mail_web_view(self.page.clone(), on_link), window, cx)
                .ok()
                .map(|web| cx.new(|_| web));
        }
        self.open_fold(id);
        self.load_images(cx);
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
                .spawn(async move {
                    let (started, tally) = (Instant::now(), Tally::default());
                    let result = gmail.thread(&job, true, &tally);
                    eprintln!(
                        "fax: thread load {} total={:.2}s outcome={}",
                        tally.line(),
                        started.elapsed().as_secs_f64(),
                        if result.is_ok() { "done" } else { "failed" },
                    );
                    result
                })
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
            self.load_images(cx);
            self.load_mail(cx);
        }
        self.quotes_loaded(&id, cx);
        cx.notify();
    }

    /// Put the selected thread into the web view. Each page has a new token for
    /// its attachment rows.
    fn load_mail(&mut self, cx: &App) {
        use base64::Engine as _;
        self.files.token = files::token();
        let thread = self.selected_thread();
        let expanded = thread.map(|t| self.folds.expanded(t)).unwrap_or_default();
        let quotes = thread.map(|t| self.folds.quotes(&t.id)).unwrap_or_default();
        let recipients = thread.map(|t| self.folds.recipients(&t.id)).unwrap_or_default();
        let page = mail_html::Page {
            token: &self.files.token,
            me: profile::lines(&self.me_name, &self.me).0,
            address: &self.me,
            inline: &self.files.inline,
            expanded: &expanded,
            quotes: &quotes,
            recipients: &recipients,
        };
        if let (Some(web), Some(thread)) = (&self.web, thread) {
            let images = self.remote_images(thread);
            let page = if self.partial(&thread.id) {
                let mut loading = thread.clone();
                for message in &mut loading.messages {
                    message.body = "Loading…".into();
                }
                mail_html::document(&loading, images, short_date, &page)
            } else {
                mail_html::document(thread, images, short_date, &page)
            };
            // A page from a `data:` URL scrolls to the element of its fragment
            // when it loads. The mail view has no script to scroll. A larger
            // page loads at its top.
            let anchor = self.folds.anchor.as_ref().filter(|_| page.len() / 3 * 4 < MAX_DATA_URL);
            let loaded = match anchor {
                Some(anchor) => {
                    let url = format!(
                        "data:text/html;charset=utf-8;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&page)
                    );
                    *self.page.borrow_mut() = url.clone();
                    web.read(cx).raw().load_url(&format!("{url}#{anchor}"))
                }
                None => {
                    // `loadHTMLString` with no base URL loads `about:blank`.
                    *self.page.borrow_mut() = "about:blank".into();
                    web.read(cx).raw().load_html(&page)
                }
            };
            if let Err(error) = loaded {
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
                Row::Thread(_, Some(index)) => Some((row, self.threads[*index].id.as_str())),
                Row::Thread(_, None) | Row::Header(..) => None,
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
        self.list.scroll_to_reveal_item(row);
        self.select(&id, window, cx);
        self.scrolled(cx);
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
        let stored = self.store.values_mut().map(|stored| &mut stored.thread);
        let Some(thread) = self.threads.iter_mut().chain(stored).find(|t| t.id == id) else {
            return;
        };
        // `apply` also keeps the unread mark in step with the label.
        thread.apply(&gmail::Op::Labels {
            add: change.add.clone(),
            remove: change.remove.clone(),
        });
        self.stale(id);
    }

    // ---- sending ----

    /// Ask the reply box for the parts. `take_reply` gets them.
    fn send_reply(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = self.reply_files.problem() {
            return self.set_status(problem, cx);
        }
        self.reply.update(cx, |reply, cx| reply.send(cx));
    }

    /// Take the reply out of the reply box, as the message to send and the
    /// thread that it answers. A reply without text gives `None`, also with
    /// the signature.
    fn take_reply(
        &mut self,
        parts: Parts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Outgoing, Thread)> {
        let (Some(thread), false) = (self.selected_thread().cloned(), parts.empty) else {
            return None;
        };
        let quote = self.reply.read(cx).quote().cloned();
        let files = self.reply_files.take();
        let reply = drafts::reply_message(
            thread.last(),
            &self.my_addresses(),
            self.reply_alias(thread.last()),
            parts,
            quote.as_ref(),
            files,
        );
        let signature = self.reply_signature();
        self.reply
            .update(cx, |reply, cx| reply.reset(signature, window, cx));
        self.focus.focus(window, cx);
        Some((reply, thread))
    }

    fn open_compose(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Composer>> {
        if self.compose.is_some() {
            return None;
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
        let demo = self.fixture.is_some();
        let aliases = self.aliases.clone();
        let view = cx.new(|cx| {
            let mut composer = Composer::new(suggest, signature, window, cx);
            composer.set_aliases(aliases, cx);
            if demo {
                composer.set_demo();
            }
            composer
        });
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            ComposerEvent::Send(message) => {
                this.send_composed(view.clone(), message.clone(), None, window, cx)
            }
            ComposerEvent::Later => this.open_composer_later(window, cx),
            ComposerEvent::Schedule(message, at) => {
                this.send_composed(view.clone(), message.clone(), Some(*at), window, cx)
            }
            ComposerEvent::Close => this.close_composer(cx),
            ComposerEvent::Changed => this.composer_changed(cx),
            ComposerEvent::Snapshot(message) => {
                this.composer_snapshot(view, message.clone(), cx);
                // A close without a change to save closes at once.
                if this.compose.is_none() {
                    this.focus.focus(window, cx);
                }
            }
            ComposerEvent::Discard => {
                this.discard_composer(cx);
                this.focus.focus(window, cx);
            }
            ComposerEvent::Resolve(resolution) => this.resolve(*resolution, window, cx),
        });
        let job = self.composer_job(view.clone());
        self.compose = Some(Compose {
            view: view.clone(),
            sending: false,
            answer: None,
            job,
            _events: events,
        });
        cx.notify();
        Some(view)
    }

    /// Send the message of the composer. The composer stays open until the
    /// send succeeds, so a failed send loses nothing.
    fn send_composed(
        &mut self,
        view: Entity<Composer>,
        message: Outgoing,
        at: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(compose) = self.compose.as_mut().filter(|compose| compose.view == view) else {
            return;
        };
        if compose.sending || self.gmail.is_none() {
            return;
        }
        compose.sending = true;
        self.send_composer(message, at, cx);
        // Undo Send and Send later close the composer at once.
        if self.compose.is_none() {
            self.focus.focus(window, cx);
        }
    }

    // ---- keyboard ----

    /// `⌘⇧U` and "Check for Updates…" in the app menu. Not on the setup screen.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) -> bool {
        let on = self.gmail.is_some();
        if on {
            self.update_key(cx);
        }
        on
    }

    /// `⌘,` and "Settings…" in the app menu. Not on the first setup screen.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on = self.gmail.is_some() || self.config.is_ok();
        if on {
            self.open_jev(window, cx);
        }
        on
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.setup_file_key(event, window, cx) {
            return;
        }
        // Stop the key, or AppKit also gives it to the app menu.
        if modifiers.platform && modifiers.shift && key == "i" && self.compose.is_none() {
            // The feedback dialog replaces the palette.
            self.close_palette(window, cx);
            self.open_feedback(window, cx);
            return cx.stop_propagation();
        }
        if modifiers.platform && modifiers.alt && key == "r" {
            return self.reveal_saved(cx);
        }
        if modifiers.platform && key == "r" {
            return self.sync(cx);
        }
        if modifiers.platform && modifiers.shift && key == "a" && self.compose.is_none() {
            return self.attach_to_reply(window, cx);
        }
        if modifiers.platform && modifiers.shift && key == "f" && self.compose.is_none() && self.selected.is_some() {
            self.toggle_reply_from(window, cx);
            return cx.stop_propagation();
        }
        if modifiers.platform && !modifiers.shift && !modifiers.alt && key == "k" && self.palette_key(window, cx) {
            return cx.stop_propagation();
        }
        if key == "escape" {
            return self.escape(window, cx);
        }
        if modifiers.platform && modifiers.shift && key == "g" && self.smart.editor.is_some() {
            self.create_gmail_filter(window, cx);
            return cx.stop_propagation();
        }
        if modifiers.platform && modifiers.shift && key == "e" && self.smart.editor.is_some() {
            self.suggest_description(window, cx);
            return cx.stop_propagation();
        }
        // Stop these two keys, or AppKit also gives them to the app menu.
        if modifiers.platform && modifiers.shift && key == "u" && self.check_for_updates(cx) {
            return cx.stop_propagation();
        }
        if modifiers.platform && key == "," && self.open_settings(window, cx) {
            return cx.stop_propagation();
        }
        if modifiers.platform && key == "a" && self.focus.is_focused(window) && self.gmail.is_some() {
            self.select_all(cx);
            return cx.stop_propagation();
        }
        // Single letters are shortcuts only while no text field has the focus. GPUI
        // reports a shifted symbol as the symbol without shift, on each layout: `#`
        // is shift-3 on a US keyboard and a key of its own on a German one.
        let other = modifiers.control || modifiers.alt || modifiers.platform || modifiers.function;
        if !self.focus.is_focused(window) || other || self.gmail.is_none() {
            return;
        }
        if self.discard_asked() {
            if key == "enter" {
                self.confirm_discard(cx);
            }
            return cx.stop_propagation();
        }
        // A dialog of smart filters gets its keys before the keys of the open view.
        // The question about a scheduled message comes first.
        if self.scheduled.schedule.asked().is_none() {
            if self.smart.picker_open() {
                self.picker_key(key, window, cx);
                return cx.stop_propagation();
            }
            if self.smart.sync.view.is_some() {
                self.sync_key(key, cx);
                return cx.stop_propagation();
            }
            if self.smart.log_view.is_some() {
                self.log_key(key, cx);
                return cx.stop_propagation();
            }
        }
        if self.scheduled_key(key, window, cx) {
            return cx.stop_propagation();
        }
        // The Scheduled view shows no thread, so the keys of a thread do nothing.
        if self.view == View::Scheduled && !matches!((key, modifiers.shift), ("c" | "/" | "z", false)) {
            return;
        }
        // In the Drafts view, `#` discards the drafts and Enter opens the draft.
        if self.view == drafts::view() && key == "#" && !modifiers.shift {
            let threads = if self.selection.is_empty() {
                self.selected.clone().into_iter().collect()
            } else {
                self.selected_threads().iter().map(|t| t.id.clone()).collect()
            };
            self.ask_discard(threads, cx);
            return cx.stop_propagation();
        }
        if key == "enter" && !modifiers.shift && self.open_selected_draft(window, cx) {
            return cx.stop_propagation();
        }
        if !modifiers.shift && self.reopen_key(key, window, cx) {
            return cx.stop_propagation();
        }
        if !self.selection.is_empty() && self.selection_key(key, modifiers.shift, window, cx) {
            return cx.stop_propagation();
        }
        let selected = self.selected.clone();
        match (key, modifiers.shift, selected) {
            ("j" | "down", false, _) => self.step(1, window, cx),
            ("k" | "up", false, _) => self.step(-1, window, cx),
            ("j" | "down", true, _) => self.extend_selection(1, cx),
            ("k" | "up", true, _) => self.extend_selection(-1, cx),
            ("x", false, _) => self.toggle_open(cx),
            ("c", false, _) => {
                self.open_compose(window, cx);
            }
            ("/", false, _) => self.open_search(window, cx),
            ("z", false, _) => self.undo(window, cx),
            ("r", false, Some(_)) => {
                self.reply.update(cx, |reply, cx| reply.focus(window, cx));
            }
            ("a", false, Some(_)) => self.respond(Respond::ReplyAll, None, window, cx),
            ("f", false, Some(_)) => self.respond(Respond::Forward, None, window, cx),
            ("l", false, Some(_)) => self.open_labels(window, cx),
            ("m", false, Some(_)) => self.open_more_like_this(cx),
            ("m", true, _) => self.edit_view_filter(window, cx),
            ("h", true, _) => self.open_log(cx),
            ("y", true, _) => self.open_sync(cx),
            ("n", false, Some(_)) => self.not_this(window, cx),
            ("l", true, _) => self.open_label_dialog(label_edit::Mode::Create, window, cx),
            ("r", true, _) if self.view_label().is_some() => {
                let id = self.view_label().unwrap_or_default();
                self.open_label_dialog(label_edit::Mode::Rename(id), window, cx);
            }
            ("d", true, _) if self.view_label().is_some() => {
                let id = self.view_label().unwrap_or_default();
                self.open_label_dialog(label_edit::Mode::Delete(id), window, cx);
            }
            ("f", true, _) => self.open_filters(window, cx),
            ("v", false, Some(_)) => self.open_files(window, cx),
            (";", false, Some(_)) => self.toggle_all(cx),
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
            ("e", true) => Kind::MoveToInbox,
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

    /// Escape closes a label dialog, the filters, the smart filter editor, the "More like this"
    /// list, the label picker or the file list, then leaves the search field,
    /// then leaves a text field. On the list, it clears the selection, and then, in the
    /// results of a search, it goes back to the view before the search.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_open() {
            return self.close_palette(window, cx);
        }
        if self.feedback.is_open() {
            return self.close_feedback(window, cx);
        }
        if self.close_later(window, cx) {
            return;
        }
        if self.discard_asked() {
            return self.cancel_discard(cx);
        }
        if self.setup_file_is_open() {
            return self.close_setup_file(window, cx);
        }
        if self.setup.jev_is_open() {
            return self.close_jev(window, cx);
        }
        if self.label_edit.is_some() {
            return self.close_label_dialog(window, cx);
        }
        if self.filter_list.is_some() {
            return self.close_filters(window, cx);
        }
        if self.smart.sync.view.is_some() {
            return self.escape_sync(window, cx);
        }
        if self.smart.log_view.is_some() {
            return self.close_log(window, cx);
        }
        if self.close_editor(window, cx) {
            return;
        }
        if self.smart.picker_open() {
            return self.close_picker(window, cx);
        }
        if self.picker.is_some() {
            return self.close_labels(window, cx);
        }
        if self.files.picker.is_some() {
            return self.close_files(window, cx);
        }
        if self.search.is_open() {
            return self.close_search(window, cx);
        }
        if self.focus.is_focused(window) && !self.selection.is_empty() {
            return self.clear_selection(cx);
        }
        if self.focus.is_focused(window) && matches!(self.view, View::Search(_)) {
            return self.leave_search(cx);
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

/// A thread for Jev: the triage when it has none yet, and the smart filters that
/// need an answer.
#[derive(Clone)]
struct Job {
    thread: Thread,
    /// The thread has no bodies, so the newest message must load.
    partial: bool,
    /// The triage of the cache, or `None` to ask for it.
    triage: Option<Triage>,
    filters: Vec<crate::smart::SmartFilter>,
}

/// The answer of Jev for a job, and the label change that Fax made.
struct Asked {
    triage: Triage,
    /// The revision of each filter that Jev was asked about.
    revisions: HashMap<u32, u32>,
    answers: HashMap<u32, f64>,
    /// The filters whose actions Fax did.
    acted: HashSet<u32>,
    /// The acts of each filter that changed the thread, for the log.
    done: Vec<(u32, Vec<crate::smart::Act>)>,
    change: Change,
}

/// Ask Jev about the newest message, in one request for the triage and the smart
/// filters, then make the Gmail labels match: one `Fax/*` label for mail that needs
/// no action, none for mail that does, and the label of each smart filter that is
/// on and matches.
fn triage_thread(
    gmail: &Gmail,
    api_key: &str,
    me: &str,
    labels: &HashMap<String, String>,
    job: &Job,
    removed: &Mutex<HashSet<String>>,
    texts: &crate::smart::Texts,
) -> Result<Asked> {
    let thread = &job.thread;
    let loaded;
    let message = if job.partial {
        loaded = gmail.message(&thread.last().id)?;
        &loaded
    } else {
        thread.last()
    };
    let mut state = jev::state(me, message);
    let mut questions = match job.triage {
        Some(_) => serde_json::Map::new(),
        None => jev::questions(),
    };
    crate::smart::add_questions(&mut state, &mut questions, &job.filters, texts);
    let response = jev::ask(api_key, &jev::request(state, questions))?;
    let triage = match job.triage {
        Some(triage) => triage,
        None => jev::parse_response(&response)?,
    };
    let answers = crate::smart::parse_response(&response, &job.filters)?;
    let revisions = job.filters.iter().map(|f| (f.id, f.revision)).collect();
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    if job.triage.is_none() {
        let wanted = (!triage.needs_action())
            .then(|| labels.get(&triage.category.label()))
            .flatten();
        add.extend(wanted.filter(|id| !thread.has_label(id)).cloned());
        remove.extend(
            labels
                .values()
                .filter(|id| Some(*id) != wanted && thread.has_label(id))
                .cloned(),
        );
    }
    // A mail can hide itself only when Jev says that it needs no action, and when
    // its sender is the sender of an example of the filter.
    let (mut acted, mut done) = (HashSet::new(), Vec::new());
    // Smart filters do not act on a thread that holds only drafts.
    let filters = if thread.only_drafts() { &[][..] } else { &job.filters[..] };
    for filter in filters {
        let may_hide = !triage.needs_action()
            && crate::smart::known_sender(filter, texts, &message.from_email);
        let acts = crate::smart::decide(filter, answers.get(&filter.id).copied(), may_hide);
        if !acts.iter().any(|act| *act != crate::smart::Act::Show) {
            continue;
        }
        acted.insert(filter.id);
        let has = |label: &str| {
            (thread.has_label(label) || add.iter().any(|l| l == label))
                && !remove.iter().any(|l| l == label)
        };
        let effective = crate::smart::effective(&acts, has);
        let (more, less) = crate::smart::changes(&effective);
        add.extend(more);
        remove.extend(less);
        if !effective.is_empty() {
            done.push((filter.id, effective));
        }
    }
    // The user took the thread out of the inbox while Jev read it.
    if removed.lock().unwrap().contains(&thread.id) {
        let none = Change {
            add: Vec::new(),
            remove: Vec::new(),
        };
        return Ok(Asked {
            triage,
            revisions,
            answers,
            acted: HashSet::new(),
            done: Vec::new(),
            change: none,
        });
    }
    gmail.modify_thread(&thread.id, &add, &remove)?;
    Ok(Asked {
        triage,
        revisions,
        answers,
        acted,
        done,
        change: Change { add, remove },
    })
}

/// A web view for untrusted mail: no JavaScript, and links open in the
/// default browser instead of in the view. A link to an attachment and a
/// `fax:` link of a message header go to `on_link`, which checks the token
/// of the page.
/// The longest `data:` URL that the mail view loads. In a test on macOS 27,
/// WebKit showed a page of 24.0 MB as a `data:` URL, and an empty view with no
/// error for one of 24.8 MB (`check-mail-huge`).
const MAX_DATA_URL: usize = 16 * 1024 * 1024;

/// The mail view may show `url`: it is the page that the app loaded last, or
/// a part of that page. A mail cannot know this URL, because each page has a
/// new token.
fn own_page(url: &str, loaded: &str) -> bool {
    !loaded.is_empty() && url.split('#').next() == Some(loaded)
}

fn mail_web_view(
    page: Rc<RefCell<String>>,
    on_link: impl Fn(String) + 'static,
) -> WebViewBuilder<'static> {
    fn open_outside(url: &str) -> bool {
        let external = ["http://", "https://", "mailto:"]
            .iter()
            .any(|scheme| url.starts_with(scheme));
        // In a capture, the browser would take the focus.
        if external && !crate::focus_guard::in_capture() {
            let _ = std::process::Command::new("open").arg(url).spawn();
        }
        external
    }
    WebViewBuilder::new()
        .with_javascript_disabled()
        // A store that is not saved: an image host gets no cookie of an
        // earlier session, and none of the editor.
        .with_incognito(true)
        .with_navigation_handler(move |url| {
            if url.starts_with("fax-attachment:") || url.starts_with("fax:") {
                on_link(url);
                return false;
            }
            // Each other URL, such as `data:`, `about:` or `file:` from a link
            // or a meta refresh of a mail, does not load.
            !open_outside(&url) && own_page(&url, &page.borrow())
        })
        .with_new_window_req_handler(|url, _| {
            open_outside(&url);
            NewWindowResponse::Deny
        })
}

// ---- rendering ----

pub(crate) fn icon(name: &str, color: Hsla) -> Icon {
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

/// The button that discards a draft. Gmail deletes it permanently.
pub(crate) fn discard_button(id: &'static str, p: Palette) -> Stateful<Div> {
    with_tip(icon_button(id, "trash", p), "Discard draft", "⌘⇧D")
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
        .bg(p.primary)
        .shadow(p.control_shadow())
        .text_color(p.primary_text)
        .font_weight(theme::WEIGHT_MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(p.primary_hover))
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
            spec(Kind::MoveToInbox, "inbox", "Move to inbox", "⇧E")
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
/// as `main` in `mail_html.rs`. GPUI counts the padding in the width, and
/// CSS does not.
fn mail_column() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(mail_html::COLUMN_WIDTH + 2. * mail_html::COLUMN_PADDING))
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

/// The brand mark at the left edge of the selected row.
fn selected_marker(p: Palette) -> Div {
    div()
        .absolute()
        .left_0()
        .top(px(10.))
        .bottom(px(10.))
        .w(px(2.))
        .rounded_full()
        .bg(p.brand)
}

fn avatar(name: &str, size: Pixels, p: Palette) -> Div {
    let initial = mail_html::initial(name, "");
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(p.selected)
        .text_color(p.text_tertiary)
        .text_size(theme::TEXT_MICRO)
        .font_weight(theme::WEIGHT_SEMIBOLD)
        .child(initial)
}

fn category_color(category: Category, p: Palette) -> Hsla {
    match category {
        Category::Newsletter => p.blue,
        Category::Promotion => p.gold,
        Category::Receipt => p.green,
        Category::Notification => p.yellow,
        Category::Social => p.violet,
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
        Group::Older => icon("clock-arrow-down", p.text_tertiary).into_any_element(),
        Group::Smart(_) => icon("sparkles", p.violet).into_any_element(),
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

/// A label: an outline badge with a colored dot.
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

/// A row of the list whose thread loads: grey bars where the sender, the date and
/// the subject go. It has the height of a thread row.
fn loading_row(index: usize, p: Palette) -> Div {
    const SENDERS: [f32; 4] = [128., 96., 152., 112.];
    const SUBJECTS: [f32; 4] = [236., 280., 200., 256.];
    // A space gives the line the height of a line of text.
    let bar = |width: f32| {
        div()
            .flex()
            .items_center()
            .child(div().w(px(width)).h(px(8.)).rounded(px(4.)).bg(p.selected))
            .child(div().w_0().overflow_hidden().child("\u{a0}"))
    };
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap_1()
        .mx_2()
        .my_px()
        .px_2()
        .py_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(gpui_kit::transparent_black()))
                .child(div().flex_1().child(bar(SENDERS[index % 4])))
                .child(bar(32.)),
        )
        .child(div().pl_4().child(bar(SUBJECTS[index % 4])))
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
        let status = div().text_color(p.text_tertiary).child(self.status.clone());
        if let Err(problem) = &self.config {
            return div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .window_control_area(WindowControlArea::Drag)
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.import_paths(paths.paths().to_vec(), window, cx)
                }))
                .child(self.render_setup(problem, p, cx).child(status));
        }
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
                    .bg(p.brand_fill)
                    .child(icon("mail", p.brand_foreground).size_6()),
            )
            .child(
                div()
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child("Sign in to Fax"),
            );
        let column = column.child(
            primary_button("sign-in", "Continue with Google", p)
                .h_10()
                .w(px(280.))
                .justify_center()
                .rounded(theme::RADIUS_8)
                .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
        );
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .window_control_area(WindowControlArea::Drag)
            .child(column.child(status))
    }

    /// The icon of the active view is the brand mark.
    fn nav_icon_color(&self, view: &View, p: Palette) -> Hsla {
        if self.view == *view {
            p.brand
        } else {
            p.text_tertiary
        }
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
            View::Smart(id) => format!("smart-{id}"),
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
            .when(active, |item| item.bg(p.sidebar_active))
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
        let status = if !self.queued.is_empty() {
            format!("Jev sorts {} threads…", self.queued.len()).into_any_element()
        } else if self.jev_key().is_none() {
            self.render_jev_off(p, cx).into_any_element()
        } else {
            self.status.clone().into_any_element()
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
                    .h(px(44.))
                    .pl_4()
                    .pr_2()
                    .child(profile::profile(&self.me_name, &self.me, self.photo.clone(), p))
                    .child(
                        icon_button("compose", "square-pen", p).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_compose(window, cx);
                            },
                        )),
                    ),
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
                        icon("inbox", self.nav_icon_color(&View::Inbox, p)).into_any_element(),
                        p,
                        cx,
                    ))
                    .child(self.nav_item(View::Action, group_icon(Group::Action, p), p, cx))
                    .child(self.nav_item(View::Rest, group_icon(Group::Rest, p), p, cx))
                    .child(div().flex_none().h_2())
                    .children(SYSTEM_VIEWS.iter().enumerate().flat_map(|(index, (id, _, icon_name))| {
                        let item = self.nav_item(
                            View::Label(id.to_string()),
                            icon(icon_name, self.nav_icon_color(&View::Label(id.to_string()), p))
                                .into_any_element(),
                            p,
                            cx,
                        );
                        // Scheduled comes after Drafts.
                        let scheduled = (index == 1).then(|| self.render_scheduled_nav(p, cx)).flatten();
                        std::iter::once(item).chain(scheduled)
                    }))
                    .child(self.nav_item(
                        View::All,
                        icon("mails", self.nav_icon_color(&View::All, p)).into_any_element(),
                        p,
                        cx,
                    ))
                    .child(section_title("Categories", p))
                    .children(Category::ALL.into_iter().map(|category| {
                        self.nav_item(
                            View::Category(category),
                            group_icon(Group::Category(category), p),
                            p,
                            cx,
                        )
                    }))
                    .children(self.render_smart_nav(p, cx))
                    .child(self.render_label_nav(p, cx)),
            )
            .children(self.render_update(p, cx))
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
                    .child(with_tip(
                        icon_button("jev-key", "key-round", p)
                            .on_click(cx.listener(|this, _, window, cx| this.open_jev(window, cx))),
                        "Jev key",
                        "⌘,",
                    ))
                    .child(with_tip(
                        icon_button("filters-open", "funnel", p).on_click(
                            cx.listener(|this, _, window, cx| this.open_filters(window, cx)),
                        ),
                        "Filters",
                        "⇧F",
                    ))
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
                        (View::All, Group::Label) => icon("mails", p.text_tertiary).into_any_element(),
                        (View::Search(_), Group::Label) => {
                            icon("search", p.text_tertiary).into_any_element()
                        }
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
            Row::Thread(at, None) => return loading_row(*at, p).into_any_element(),
            Row::Thread(_, Some(index)) => &self.threads[*index],
        };
        // A row of the Drafts view shows the draft: its recipients and its subject.
        let draft = (self.view == drafts::view()).then(|| thread.draft()).flatten();
        let last = draft.unwrap_or(thread.last());
        let unread = thread.unread();
        let selected = self.selected.as_ref() == Some(&thread.id);
        let sender = match draft {
            Some(draft) => drafts::recipients(draft),
            None if last.from_name.is_empty() => last.from_email.clone(),
            None => last.from_name.clone(),
        };
        let id = thread.id.clone();
        let hovered = self.hovered.as_ref() == Some(&thread.id);
        let checked = self.selection.contains(&thread.id);
        // The checkbox shows on hover, and on each row while a selection exists. It
        // takes the place of the unread dot.
        let selecting = !self.selection.is_empty();
        let marked = checked || (selected && !selecting);
        let check_id = thread.id.clone();
        let checkbox = div()
            .id(SharedString::from(format!("check-{id}")))
            .absolute()
            .top(px(9.))
            .left(px(3.))
            .flex()
            .items_center()
            .justify_center()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .map(|check| {
                if checked {
                    check
                        .border_color(p.primary)
                        .bg(p.primary)
                        .child(icon("check", p.primary_text).size(px(10.)))
                } else {
                    check.border_color(p.control_border).bg(p.panel)
                }
            })
            .when(!selecting && !hovered, |check| {
                check.invisible().group_hover("row", |style| style.visible())
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_row(&check_id, cx);
            }));
        let mut hover_actions = move_actions(thread);
        hover_actions.retain(|spec| matches!(spec.kind, Kind::Archive | Kind::Delete | Kind::Restore));
        hover_actions.push(read_action(thread));
        if draft.is_some() {
            hover_actions.clear();
        }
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
            )
            .when(draft.is_some(), |actions| {
                let id = thread.id.clone();
                actions.child(
                    discard_button("row-discard", p).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ask_discard(vec![id.clone()], cx);
                    })),
                )
            });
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
            // A checked row is the selected row of the Vendure table: the muted
            // fill and the brand bar. Without a selection, the open row has the
            // same mark. During a selection, the open row is only the cursor, so
            // it has the hover fill.
            .when(marked, |row| row.bg(p.selected).child(selected_marker(p)))
            .when(!marked && (hovered || selected), |row| row.bg(p.hover))
            .hover(move |style| style.bg(if marked { p.selected } else { p.hover }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click_row(&id, event.modifiers(), window, cx)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(if unread && !checked && !selecting {
                        p.brand
                    } else {
                        gpui_kit::transparent_black()
                    }))
                    .when(draft.is_some(), |line| {
                        line.child(div().flex_none().text_color(p.destructive_text).child("Draft"))
                    })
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
                    .when(thread.has_attachment(), |line| {
                        line.child(icon("paperclip", p.text_tertiary).size(px(12.)))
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
                    .children(
                        self.smart_pill(thread, p)
                            .or_else(|| triage_pill(category, p))
                            .map(hide_on_hover),
                    ),
            )
            .child(hover_actions)
            .child(checkbox)
            // Lets UI tests find the row. It does nothing in release builds.
            .test_support()
            .into_any_element()
    }

    /// Tell the list which rows changed since the last frame, so that it keeps its place.
    fn show_rows(&mut self, rows: &[Row], loading: usize) {
        let keys: Vec<RowKey> = rows
            .iter()
            .map(|row| match row {
                Row::Header(group, _) => RowKey::Header(*group),
                Row::Thread(at, _) => RowKey::Thread(row_key(&self.listed[*at].id)),
            })
            .chain((0..loading).map(RowKey::Loading))
            .collect();
        if keys == self.row_keys {
            return;
        }
        let old = &self.row_keys;
        let start = old.iter().zip(&keys).take_while(|(a, b)| a == b).count();
        let end = old[start..]
            .iter()
            .rev()
            .zip(keys[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        self.list
            .splice(start..old.len() - end, keys.len() - start - end);
        self.row_keys = keys;
    }

    fn render_list(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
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
                    .children(self.render_back(p, cx))
                    .child(self.render_title(p))
                    .children(self.render_search_button(p, cx))
                    .child(
                        icon_button("sync", "refresh-cw", p)
                            .on_click(cx.listener(|this, _, _, cx| this.sync(cx))),
                    ),
            )
            .children(self.render_smart_banner(p, cx));
        if self.view == View::Scheduled {
            return self.render_scheduled_list(column, p, cx);
        }
        // A row without data shows as a loading row. Before the list arrives, an empty
        // view shows loading rows too, and so does the end of the list while its next
        // page is listed.
        let loading = match &self.run {
            Some(run) if run.wanted.is_none() && (rows.is_empty() || run.page.is_some()) => {
                LOADING_ROWS
            }
            _ => 0,
        };
        if rows.is_empty() && loading == 0 {
            let (icon_name, text) = self.empty_text();
            return column.child(empty_state(icon_name, text, p));
        }
        self.show_rows(&rows, loading);
        let rows = Rc::new(rows);
        column.child(
            list(
                self.list.clone(),
                // An item of the list is as wide as its content, unless it fills the list.
                cx.processor(move |this, index: usize, _, cx| {
                    let row = match rows.get(index) {
                        Some(row) => this.render_row(row, p, cx),
                        None => loading_row(index, p).into_any_element(),
                    };
                    div().flex().flex_col().w_full().child(row).into_any_element()
                }),
            )
            .flex_1()
            .min_h_0()
            .pb_2(),
        )
    }

    fn render_detail(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let pane = div().flex().flex_col().flex_1().min_w_0().h_full();
        if let Some(panel) = self.render_selection(p, cx) {
            return pane.child(panel);
        }
        if self.view == View::Scheduled {
            return pane.child(self.render_scheduled_detail(p, cx));
        }
        let Some(thread) = self.selected_thread() else {
            return pane.child(empty_state("mail", "No conversation selected", p));
        };
        let last = thread.last();
        let reply_from_list = self.reply_picker.as_ref().map(|picker| {
            div().flex().px(px(10.)).pb(px(4.)).child(
                from::list(
                    "reply-from-list",
                    &self.aliases,
                    picker,
                    p,
                    cx,
                    Self::pick_reply_from,
                    Self::reply_from_key,
                )
                .test_support(),
            )
        });
        let reply_height = self
            .reply
            .read(cx)
            .height()
            .clamp(REPLY_MIN_HEIGHT, REPLY_MAX_HEIGHT);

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
                .child(with_tip(
                    icon_button("header-more", "sparkles", p)
                        .on_click(cx.listener(|this, _, _, cx| this.open_more_like_this(cx))),
                    "More like this",
                    "M",
                ))
                .when(matches!(self.view, View::Smart(_)), |header| {
                    header.child(with_tip(
                        icon_button("header-not-this", "thumbs-down", p)
                            .on_click(cx.listener(|this, _, window, cx| this.not_this(window, cx))),
                        "Not this",
                        "N",
                    ))
                })
                .when(!files::listed_in(thread).is_empty(), |header| {
                    header.child(with_tip(
                        icon_button("header-files", "paperclip", p).on_click(
                            cx.listener(|this, _, window, cx| this.open_files(window, cx)),
                        ),
                        "Attachments",
                        "V",
                    ))
                })
                .child(self.action_button("header", &thread.id, star_action(thread), p, cx))
                .child(separator(p))
                .when(thread.messages.len() > 1, |header| {
                    let (icon_name, tip) = if self.all_expanded() {
                        ("chevrons-down-up", "Collapse all")
                    } else {
                        ("chevrons-up-down", "Expand all")
                    };
                    header.child(with_tip(
                        icon_button("header-fold", icon_name, p)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
                        tip,
                        ";",
                    ))
                })
                // Mail in Spam never loads remote images.
                .when(!thread.has_label(SPAM), |header| {
                    let (icon_name, tip) = if self.images {
                        ("image-off", "Hide images")
                    } else {
                        ("image", "Show images")
                    };
                    header.child(with_tip(
                        icon_button("images", icon_name, p).on_click(cx.listener(|this, _, _, cx| {
                            this.images = !this.images;
                            this.load_mail(cx);
                            cx.notify();
                        })),
                        tip,
                        "",
                    ))
                })
                .child(with_tip(
                    icon_button("reply", "reply", p).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.reply.update(cx, |reply, cx| reply.focus(window, cx));
                        },
                    )),
                    "Reply",
                    "R",
                ))
                .child(with_tip(
                    icon_button("reply-all", "reply-all", p).on_click(cx.listener(
                        |this, _, window, cx| this.respond(Respond::ReplyAll, None, window, cx),
                    )),
                    "Reply all",
                    "A",
                ))
                .child(with_tip(
                    icon_button("forward", "forward", p).on_click(cx.listener(
                        |this, _, window, cx| this.respond(Respond::Forward, None, window, cx),
                    )),
                    "Forward",
                    "F",
                )),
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
                            .pb(px(10.))
                            // Files dropped outside the text. The text takes
                            // its own drops.
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                this.reply_paths(paths.paths().to_vec(), cx)
                            }))
                            .rounded(theme::RADIUS_8)
                            .border_1()
                            .border_color(p.border)
                            .bg(p.elevated)
                            // The native view is a rectangle. The inset keeps
                            // it inside the round corners.
                            .child(
                                div()
                                    .id("reply-editor")
                                    .mx(px(4.))
                                    .mt(px(4.))
                                    .h(reply_height)
                                    .child(self.reply.clone()),
                            )
                            .children(self.render_reply_files(p, cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_3()
                                    .px(px(10.))
                                    .child(
                                        attach::attach_button("reply-attach", p).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.attach_to_reply(window, cx)
                                            }),
                                        ),
                                    )
                                    .children(
                                        self.reply_from_alias()
                                            .filter(|_| self.aliases.len() > 1)
                                            .map(|alias| {
                                                div()
                                                    .flex()
                                                    .min_w_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(div().text_color(p.text_tertiary).child("From"))
                                                    .child(
                                                        from::button("reply-from", alias, p)
                                                            .min_w_0()
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.toggle_reply_from(window, cx)
                                                            }))
                                                            .test_support(),
                                                    )
                                            }),
                                    )
                                    .child(div().flex_1())
                                    .children(self.reply_saved().map(|saved| {
                                        div()
                                            .id("reply-saved")
                                            .text_color(p.text_tertiary)
                                            .child(saved)
                                            .test_support()
                                    }))
                                    .child(
                                        div()
                                            .id("reply-later")
                                            .flex()
                                            .items_center()
                                            .h_7()
                                            .px_2()
                                            .rounded(theme::RADIUS_6)
                                            .text_color(p.text_secondary)
                                            .font_weight(theme::WEIGHT_MEDIUM)
                                            .cursor_pointer()
                                            .hover(|style| style.bg(p.hover).text_color(p.text))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_reply_later(window, cx)
                                            }))
                                            .child("Send later"),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_MINI)
                                            .text_color(p.text_tertiary)
                                            .child("⌘↵"),
                                    )
                                    .child(primary_button("send-reply", "Reply", p).on_click(
                                        cx.listener(|this, _, _, cx| this.send_reply(cx)),
                                    )),
                            )
                            .children(reply_from_list),
                    ),
                )),
        )
    }
}

impl Render for Fax {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A composer that closed after its save leaves no focus: the keys go to the list.
        if self.compose.is_none() && window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let p = palette(cx);
        // The native web view draws above all GPUI content, so hide it
        // when no thread is open and while the composer covers the window.
        let visible =
            self.selected_thread().is_some()
                && self.compose.is_none()
                && self.picker.is_none()
                && !self.palette.is_open()
                && self.files.picker.is_none()
                && !self.smart.covers()
                && !self.setup.jev_is_open()
                && !self.setup_file_is_open()
                && self.label_edit.is_none()
                && self.filter_list.is_none()
                && !self.feedback.is_open()
                && !self.scheduled.covers()
                && self.view != View::Scheduled
                && self.selection.is_empty();
        if let Some(web) = &self.web {
            web.update(cx, |web, _| if visible { web.show() } else { web.hide() });
        }
        self.reply
            .update(cx, |reply, cx| reply.set_visible(visible, cx));
        let root = div()
            .id("fax")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &menu::CheckForUpdates, _, cx| {
                this.check_for_updates(cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SendFeedback, window, cx| {
                this.close_palette(window, cx);
                this.open_feedback(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::OpenSettings, window, cx| {
                this.open_settings(window, cx);
            }))
            .relative()
            .flex()
            .size_full()
            .bg(p.bg)
            .font_family(theme::FONT)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_SMALL)
            .line_height(relative(theme::LINE_RELATIVE))
            .text_color(p.text);

        if self.gmail.is_none() {
            return root
                .child(self.render_welcome(p, cx))
                .children(self.render_jev(p, cx))
                .children(self.render_setup_file(p, cx))
                .children(self.render_feedback(p, cx));
        }
        root.child(self.render_sidebar(p, cx))
            .child(
                // The content is a `surface` panel inset in the `background`.
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .my_2()
                    .mr_2()
                    .rounded(theme::RADIUS_12)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .overflow_hidden()
                    .child(self.render_list(p, cx))
                    .child(self.render_detail(p, cx)),
            )
            .children(self.render_notice(p, cx))
            .children(self.render_discard_prompt(p, cx))
            .children(self.render_labels(p, cx))
            .children(self.render_palette(p, cx))
            .children(self.render_files(p, cx))
            .children(self.render_smart_picker(p, cx))
            .children(self.render_smart_editor(p, cx))
            .children(self.render_log(p, cx))
            .children(self.render_sync(p, cx))
            .children(self.render_jev(p, cx))
            .children(self.render_setup_file(p, cx))
            .children(self.render_label_dialog(p, cx))
            .children(self.render_filters(p, cx))
            .children(self.render_late(p, cx))
            .children(self.render_later(p, cx))
            .children(self.render_feedback(p, cx))
            .children(self.compose.as_ref().map(|compose| compose.view.clone()))
    }
}

/// How an error of Google ends the session.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SessionEnd {
    /// Google revoked the token. Delete it and the files of the account.
    SignOut,
    /// The token lacks a scope of Fax. Delete it, and keep the files for the
    /// next sign-in.
    SignInAgain,
}

fn session_end(error: &str) -> Option<SessionEnd> {
    if error.contains(oauth::NEW_PERMISSION) {
        Some(SessionEnd::SignInAgain)
    } else if error.contains("Sign in again") {
        Some(SessionEnd::SignOut)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro, which
    // shadows the `#[test]` that `#[gpui_kit::test]` expands to.
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions, px,
    };

    use super::{Fax, Row, SessionEnd, View, own_page, session_end};
    use crate::oauth;
    use crate::compose;
    use crate::editor::{EditorEvent, Parts};
    use crate::config::Config;
    use crate::gmail::{Fetched, Gmail, Label, Message, Thread, ThreadRef};
    use std::collections::HashMap;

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
                cc: String::new(),
                bcc: String::new(),
                attachments: Vec::new(),
                has_attachment: false,
            }],
        }
    }

    pub(super) fn label(id: &str, name: &str, user: bool) -> Label {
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
            client_from: crate::config::KeySource::Keychain,
            typesafe_api_key: None,
            jev_key_from: None,
        }
    }

    fn order(fax: &Fax) -> Vec<String> {
        fax.rows()
            .iter()
            .map(|row| match row {
                Row::Header(group, count) => format!("{} {count}", fax.group_title(*group)),
                Row::Thread(_, Some(index)) => fax.threads[*index].id.clone(),
                Row::Thread(at, None) => format!("loading {}", fax.listed[*at].id),
            })
            .collect()
    }

    #[gpui_kit::test]
    fn groups_the_inbox_and_follows_the_keyboard(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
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
                fax.listed = refs(&["news", "todo", "new"]);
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

    pub(super) fn listed(id: &str, history_id: &str) -> ThreadRef {
        ThreadRef {
            id: id.into(),
            history_id: history_id.into(),
        }
    }

    pub(super) fn fetched(id: &str, history_id: &str, full: bool) -> Fetched {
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

    fn asked(triage: Triage, change: super::Change) -> super::Asked {
        super::Asked {
            triage,
            revisions: Default::default(),
            answers: Default::default(),
            acted: Default::default(),
            done: Default::default(),
            change,
        }
    }

    fn with_fax(
        cx: &mut TestAppContext,
        check: impl FnOnce(&mut Fax, &mut gpui_kit::Context<Fax>) + 'static,
    ) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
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
            assert!(fax.triaged(&session, &job, Ok(asked(triage, change)), cx));
            assert!(!fax.triage.contains_key("a"));
            assert!(!fax.queued.contains("a"));
            // The same message takes the answer.
            fax.threads = vec![thread("a")];
            let change = super::Change {
                add: Vec::new(),
                remove: Vec::new(),
            };
            assert!(fax.triaged(&session, &job, Ok(asked(triage, change)), cx));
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
            let keep_going = fax.triaged(&old, &thread("a"), Ok(asked(triage, change)), cx);
            assert!(!keep_going, "the rest of the jobs stop");
            assert!(fax.triage.is_empty());
        });
    }

    #[test]
    fn the_mail_view_loads_only_its_own_page() {
        let page = "data:text/html;charset=utf-8;base64,PGI+YTwvYj4=";
        assert!(own_page(page, page));
        assert!(own_page(&format!("{page}#m-1"), page), "a jump in the page");
        assert!(own_page("about:blank#q-1", "about:blank"));
        for url in [
            "data:text/html,<b>other</b>",
            "data:text/html;charset=utf-8;base64,PGk+YjwvaT4=",
            "about:blank",
            "file:///etc/hosts",
            "javascript:alert(1)",
        ] {
            assert!(!own_page(url, page), "{url}");
        }
        assert!(!own_page(page, "about:blank"));
        assert!(!own_page("about:blank", ""), "no page loaded yet");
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

    /// The id of the sync that runs.
    pub(super) fn run(fax: &Fax) -> u64 {
        fax.run.as_ref().expect("a sync runs").id
    }

    /// The threads that the sync that runs must still fetch.
    fn wanted(fax: &Fax) -> Vec<(String, bool)> {
        fax.run.as_ref().unwrap().wanted.clone().unwrap_or_default()
    }

    pub(super) fn refs(ids: &[&str]) -> Vec<ThreadRef> {
        ids.iter().map(|id| listed(id, "1")).collect()
    }

    #[gpui_kit::test]
    fn a_listed_thread_without_data_is_fetched_and_not_dropped(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_listed(vec![listed("b", "1")], vec![fetched("b", "1", true)], cx);
            fax.sync(cx);
            // Gmail lists "a" too. The app has no data for it, so the sync fetches it.
            fax.take_list(run(fax), &session, Ok(refs(&["a", "b"])), cx);
            assert_eq!(ids(fax), ["b"]);
            assert_eq!(fax.missing(), 1);
            assert_eq!(wanted(fax), [("a".to_string(), false)]);
            assert!(fax.meta.contains_key("b") && !fax.meta.contains_key("a"));
        });
    }

    #[gpui_kit::test]
    fn a_view_change_keeps_the_stored_threads(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_listed(
                refs(&["a", "b", "c"]),
                vec![
                    fetched("a", "1", true),
                    fetched("b", "1", false),
                    fetched("c", "1", false),
                ],
                cx,
            );
            let triage = Triage {
                action: 0.1,
                category: Category::Update,
            };
            fax.cache.insert("a", "a-1", triage);
            // A label that was never open has no list yet.
            fax.set_view(View::Label("L1".into()), cx);
            assert!(fax.threads.is_empty());
            assert_eq!(fax.run.as_ref().unwrap().source, "L1");
            // Its list shows the threads that the app has at once, in the order of
            // Gmail. It fetches only the new thread and the changed one.
            let list = vec![listed("b", "1"), listed("d", "1"), listed("c", "2")];
            fax.take_list(run(fax), &session, Ok(list), cx);
            assert_eq!(ids(fax), ["b", "c"]);
            assert_eq!(fax.missing(), 1);
            assert_eq!(
                wanted(fax),
                [("d".to_string(), false), ("c".to_string(), false)]
            );
            // The inbox, seen before, shows its last list at once.
            fax.set_view(View::Inbox, cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(!fax.partial("a"), "a keeps its bodies");
            assert!(
                fax.triage.contains_key("a"),
                "the triage comes from the cache"
            );
            // The sync of the inbox finds no change, so it fetches nothing and ends.
            fax.take_list(run(fax), &session, Ok(refs(&["a", "b", "c"])), cx);
            assert!(fax.run.is_none());
            assert!(fax.status.starts_with("Synced"), "{}", fax.status);
            // A sign-out forgets all of it. Without a configuration, it leaves the
            // keychain and the files of the user alone.
            fax.config = Err("Demo mode".into());
            fax.sign_out(cx);
            assert!(fax.store.is_empty() && fax.lists.is_empty() && fax.listed.is_empty());
        });
    }

    /// A sign-out with a configuration. In a test build, the keychain, the contacts file
    /// and the triage file are out of reach, so the test can only check the state in
    /// memory.
    #[gpui_kit::test]
    fn a_sign_out_forgets_the_session(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            assert!(fax.config.is_ok());
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.cache = crate::store::TriageStore::load();
            fax.set_listed(refs(&["a"]), vec![fetched("a", "1", true)], cx);
            fax.set_view(View::Label("L1".into()), cx);
            fax.sign_out(cx);
            assert!(fax.gmail.is_none() && fax.run.is_none());
            assert!(fax.threads.is_empty() && fax.store.is_empty() && fax.lists.is_empty());
            assert_eq!(fax.loaded, "INBOX");
            assert_eq!(crate::oauth::stored_refresh_token(), None);
            assert!(crate::contacts::Contacts::load().is_none());
        });
    }

    #[gpui_kit::test]
    fn a_view_change_during_a_sync_starts_the_new_sync_at_once(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_listed(refs(&["a"]), vec![fetched("a", "1", true)], cx);
            fax.sync(cx);
            let old = run(fax);
            fax.set_view(View::Label("L1".into()), cx);
            let new = run(fax);
            assert_ne!(old, new);
            assert_eq!(fax.status, "Syncing…");
            // The list of the old sync arrives late. It does not change the new view.
            fax.take_list(old, &session, Ok(refs(&["a", "x"])), cx);
            assert!(fax.threads.is_empty());
            assert_eq!(run(fax), new);
            // Its thread data goes into the store, but never over data that the store has.
            fax.take_piece(old, &session, 2, vec![fetched("x", "1", false)], Ok(()), cx);
            fax.take_piece(old, &session, 2, vec![fetched("a", "0", false)], Ok(()), cx);
            assert!(fax.threads.is_empty());
            assert!(fax.store.contains_key("x"));
            assert!(fax.store["a"].meta.bodies, "the newer data stays");
            // The new list shows "x" from the store and fetches nothing.
            fax.take_list(new, &session, Ok(refs(&["x"])), cx);
            assert_eq!(ids(fax), ["x"]);
            assert!(fax.run.is_none());
        });
    }

    #[gpui_kit::test]
    fn rows_show_in_pieces_in_the_order_of_gmail(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            let names: Vec<String> = (0..15).map(|n| format!("t{n:02}")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            // The inbox has "t05" already.
            fax.set_listed(refs(&["t05"]), vec![fetched("t05", "1", false)], cx);
            fax.set_view(View::Label("L1".into()), cx);
            fax.take_list(run(fax), &session, Ok(refs(&names)), cx);
            assert_eq!(ids(fax), ["t05"]);
            assert_eq!(fax.missing(), 14);
            // The first piece is the top of the list.
            let piece: Vec<String> = fax.piece().into_iter().map(|(id, _)| id).collect();
            let top: Vec<&str> = names.iter().copied().filter(|id| *id != "t05").collect();
            assert_eq!(piece, top[..super::PIECE]);
            // The threads of a piece arrive in any order. They show in the order of Gmail.
            let mut arrived: Vec<Fetched> =
                piece.iter().map(|id| fetched(id, "1", false)).collect();
            arrived.reverse();
            fax.take_piece(run(fax), &session, piece.len(), arrived, Ok(()), cx);
            assert_eq!(ids(fax), names[..13]);
            assert_eq!(fax.missing(), 2);
            let rest = fax.piece();
            assert_eq!(rest.len(), 2);
            let arrived = rest.iter().map(|(id, _)| fetched(id, "1", false)).collect();
            fax.take_piece(run(fax), &session, 2, arrived, Ok(()), cx);
            assert_eq!(ids(fax), names);
            assert!(fax.run.is_none(), "the sync is done");
        });
    }

    #[gpui_kit::test]
    fn a_rate_limit_keeps_the_list_and_says_how_long(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_view(View::Label("L1".into()), cx);
            fax.take_list(run(fax), &session, Ok(refs(&["a", "b"])), cx);
            let limited = anyhow::Error::new(net::Limited(Some(std::time::Duration::from_secs(5))));
            fax.take_piece(
                run(fax),
                &session,
                2,
                vec![fetched("a", "1", false)],
                Err(limited),
                cx,
            );
            assert_eq!(ids(fax), ["a"]);
            assert_eq!(fax.status, "Gmail limits the requests. Next try in 5 s");
            assert_eq!(wanted(fax), [("b".to_string(), false)]);
            assert!(fax.run.is_some(), "the sync goes on after the wait");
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
    pub(super) fn inbox(
        cx: &mut TestAppContext,
        demo: bool,
    ) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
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

    pub(super) fn ids(fax: &Fax) -> Vec<String> {
        fax.threads.iter().map(|t| t.id.clone()).collect()
    }

    pub(super) fn press(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, key: &str) {
        cx.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap();
    }

    pub(super) fn open(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &str) {
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from(format!("thread-{id}")), cx)
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_scroll_over_the_list_moves_the_place_of_the_user(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let names: Vec<String> = (0..40).map(|n| format!("t{n:02}")).collect();
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let listed = names.iter().map(|id| listed(id, "1")).collect();
                let threads = names.iter().map(|id| fetched(id, "1", false)).collect();
                fax.set_listed(listed, threads, cx);
            });
            let delta = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
            window.scroll(SharedString::from("thread-t01"), delta, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert!(fax.read(cx).seen > 0, "the place of the user moved down"));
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
        let parts: Rc<RefCell<Option<Parts>>> = Rc::default();
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        let _output = cx.update(|cx| {
            let parts = parts.clone();
            cx.subscribe(&reply, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(output) = event {
                    *parts.borrow_mut() = Some(output.clone());
                }
            })
        });
        cx.update(|cx| reply.update(cx, |reply, cx| reply.send(cx)));
        let mut parts = parts.take().expect("the reply box gives its parts");
        // The tests of the signature do not look at the quote.
        parts.quote = None;
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.take_reply(parts, window, cx))
        })
        .unwrap()
    }

    fn reply_signature(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> bool {
        cx.read(|cx| fax.read(cx).reply.read(cx).has_signature())
    }

    fn input(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, text: &str) {
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
    }

    #[gpui_kit::test]
    fn a_reply_goes_from_the_address_that_got_the_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let alias = |email: &str, signature: &str| crate::gmail::Alias {
            email: email.into(),
            name: "Ann Lee".into(),
            reply_to: (email == "team@example.com").then(|| "help@example.com".into()),
            signature: Some(signature.into()),
            default: email == "me@example.com",
            primary: email == "me@example.com",
        };
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.threads[1].messages[0].to = "Team <team@example.com>".into();
                fax.set_aliases(vec![alias("me@example.com", "<p>Me</p>"), alias("team@example.com", "<p>Team</p>")], cx);
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <me@example.com>"));
        assert_eq!(reply.reply_address, None);
        assert!(reply.html.contains("<p>Me</p>"));

        open(cx, window, "b");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <team@example.com>"));
        assert_eq!(reply.reply_address.as_deref(), Some("help@example.com"));
        assert!(reply.html.contains("<p>Team</p>") && !reply.html.contains("<p>Me</p>"));
        // The aliases are addresses of the user.
        assert_eq!(reply.to, ["Ann Lee <ann@example.com>"]);

        // The key opens the list of the reply box. The choice changes the signature.
        press(cx, window, "r");
        press(cx, window, "cmd-shift-f");
        assert!(cx.read(|cx| fax.read(cx).reply_picker.is_some()));
        press(cx, window, "down");
        press(cx, window, "enter");
        assert!(cx.read(|cx| fax.read(cx).reply_picker.is_none()));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <me@example.com>"));
        assert!(reply.html.contains("<p>Me</p>") && !reply.html.contains("<p>Team</p>"));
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
        assert!(reply_signature(cx, &fax));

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
                from: None,
                reply_address: None,
                to: vec!["Ann Lee <ann@example.com>".into()],
                cc: vec![],
                bcc: vec![],
                subject: "Re: Subject a".into(),
                text: "Thanks, Ann.\nSee you\n\n-- \nAnn Lee".into(),
                html: "<p style=\"margin:0 0 12px\">Thanks, <strong>Ann</strong>.<br>See you</p>\
                       <br><div class=\"gmail_signature\"><p>Ann Lee</p></div>"
                    .into(),
                inline: Vec::new(),
                files: Vec::new(),
                quote: None,
            }
        );
        // The send uses the thread id and the last message for In-Reply-To
        // and References.
        assert_eq!(thread, cx.read(|cx| fax.read(cx).threads[0].clone()));
        assert!(cx.read(|cx| fax.read(cx).reply.read(cx).is_empty(cx)));

        // The key removes the signature from this reply only.
        press(cx, window, "r");
        input(cx, window, "Hi");
        press(cx, window, "cmd-shift-s");
        assert!(!reply_signature(cx, &fax));
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi");
        assert_eq!(reply.html, "<p style=\"margin:0 0 12px\">Hi</p>");
        assert!(reply_signature(cx, &fax));

        // The next thread shows it again.
        press(cx, window, "r");
        press(cx, window, "cmd-shift-s");
        assert!(!reply_signature(cx, &fax));
        open(cx, window, "b");
        assert!(reply_signature(cx, &fax));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, thread) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi\n\n-- \nAnn Lee");
        assert_eq!(thread.id, "b");
    }

    /// Give "a" two messages: Ann wrote to the user and Bob, with Cy in Cc,
    /// and the user answered Ann. Keep each message that the app sends.
    fn conversation(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) {
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.me = "me@example.com".into();
                let thread = &mut fax.threads[0];
                let first = &mut thread.messages[0];
                first.to = "me@example.com, Bob <bob@example.com>".into();
                first.cc = "Cy <cy@example.com>".into();
                first.rfc_id = "<a1@example.com>".into();
                first.attachments = vec![crate::gmail::Attachment {
                    part_id: "1".into(),
                    name: "plan.pdf".into(),
                    mime_type: "application/pdf".into(),
                    size: 4,
                    content_id: None,
                    inline: false,
                    body: crate::gmail::AttachmentBody::Id("x".into()),
                }];
                let mut second = first.clone();
                second.id = "a-2".into();
                (second.from_name, second.from_email) = ("Me".into(), "me@example.com".into());
                second.to = "Ann Lee <ann@example.com>".into();
                second.cc = String::new();
                second.rfc_id = "<a2@example.com>".into();
                second.references = "<a1@example.com>".into();
                second.subject = "Re: Subject a".into();
                second.attachments = Vec::new();
                thread.messages.push(second);
                fax.fixture = Some(Vec::new());
            })
        });
    }

    fn outbox(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<String> {
        cx.read(|cx| fax.read(cx).outbox.clone())
    }

    /// A click on a link of the mail view.
    fn answer_link(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, fax: &gpui_kit::Entity<Fax>, url: String) {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.mail_link(&url, window, cx))
        })
        .unwrap();
    }

    /// The link of a control of a message header: `path` is `<kind>/<id>`.
    fn page_link(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, path: &str) -> String {
        cx.read(|cx| format!("fax:{}/{path}", fax.read(cx).files.token))
    }

    #[gpui_kit::test]
    fn only_the_controls_of_the_page_open_a_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let composer = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).compose.is_some());
        let old = page_link(cx, &fax, "forward/a-1");
        // A link or a refresh of the mail does not know the token.
        answer_link(cx, window, &fax, "fax:forward/a-1".into());
        answer_link(cx, window, &fax, format!("fax:{}/forward/a-1", "0".repeat(32)));
        answer_link(cx, window, &fax, "fax:/forward/a-1".into());
        assert!(!composer(cx));
        // A new page has a new token, and the old one does nothing.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.load_mail(cx)));
        answer_link(cx, window, &fax, old);
        assert!(!composer(cx));
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        assert!(composer(cx));
    }

    #[gpui_kit::test]
    fn a_reply_quotes_the_newest_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let parts: Rc<RefCell<Option<Parts>>> = Rc::default();
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        let _output = cx.update(|cx| {
            let parts = parts.clone();
            cx.subscribe(&reply, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(output) = event {
                    *parts.borrow_mut() = Some(output.clone());
                }
            })
        });
        cx.update(|cx| reply.update(cx, |reply, cx| reply.send(cx)));
        let parts = parts.take().unwrap();
        let (reply, _) = cx
            .update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| fax.take_reply(parts, window, cx))
            })
            .unwrap()
            .unwrap();
        assert!(reply.text.starts_with("Hi\n\nOn "), "{}", reply.text);
        assert!(
            reply
                .text
                .ends_with(" Ann Lee <ann@example.com> wrote:\n\n> First line\n> Second line")
        );
        assert!(reply.html.contains("<blockquote class=\"gmail_quote\""));
    }

    #[gpui_kit::test]
    fn reply_all_answers_the_message_of_its_control(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        // The control of the first message.
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        let (to, cc, subject) = cx.read(|cx| {
            let composer = fax.read(cx).compose.as_ref().unwrap().view.read(cx);
            composer.recipients(cx)
        });
        assert_eq!(to, ["Ann Lee <ann@example.com>", "Bob <bob@example.com>"]);
        assert_eq!(cc, ["Cy <cy@example.com>"]);
        assert_eq!(subject, "Re: Subject a");
        input(cx, window, "Sounds good");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        for line in [
            "threadId: a\r\n",
            "To: Ann Lee <ann@example.com>, Bob <bob@example.com>\r\n",
            "Cc: Cy <cy@example.com>\r\n",
            "Subject: Re: Subject a\r\n",
            "In-Reply-To: <a1@example.com>\r\nReferences: <a1@example.com>\r\n",
            "Sounds good\n\nOn ",
            "> First line\n> Second line",
        ] {
            assert!(sent[0].contains(line), "{line:?} in {}", sent[0]);
        }
    }

    #[gpui_kit::test]
    fn keys_answer_the_newest_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        // The newest message is from the user, so a reply all goes to its recipients.
        press(cx, window, "a");
        let (to, cc, _) = cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .unwrap()
                .view
                .read(cx)
                .recipients(cx)
        });
        assert_eq!(
            (to, cc),
            (vec!["Ann Lee <ann@example.com>".to_string()], vec![])
        );
        // An answer without text closes without a question.
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));

        press(cx, window, "f");
        let (to, _, subject) = cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .unwrap()
                .view
                .read(cx)
                .recipients(cx)
        });
        assert!(to.is_empty());
        assert_eq!(subject, "Fwd: Re: Subject a");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        for line in [
            "threadId: a\r\n",
            "To: zed@example.com\r\n",
            "Subject: Fwd: Re: Subject a\r\n",
            "In-Reply-To: <a2@example.com>\r\nReferences: <a1@example.com> <a2@example.com>\r\n",
            "---------- Forwarded message ---------\nFrom: Me <me@example.com>\nDate: ",
            "To: Ann Lee <ann@example.com>\n\n\nFirst line\nSecond line",
        ] {
            assert!(sent[0].contains(line), "{line:?} in {}", sent[0]);
        }
    }

    /// Reply all and forward on a thread that is open in `view`.
    fn answer_in(cx: &mut TestAppContext, view: View) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(view.clone(), cx);
                let session = fax.gmail.clone().unwrap();
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
            })
        })
        .unwrap();
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |_, cx| cx.notify()));
        open(cx, window, "a");
        cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("a")));
        cx.read(|cx| assert!(fax.read(cx).view == view));
        let recipients = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let composer = fax.read(cx).compose.as_ref().unwrap().view.read(cx);
                composer.recipients(cx)
            })
        };
        // Reply all from the control of the first message.
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        let (to, cc, subject) = recipients(cx);
        assert_eq!(to, ["Ann Lee <ann@example.com>", "Bob <bob@example.com>"]);
        assert_eq!(cc, ["Cy <cy@example.com>"]);
        assert_eq!(subject, "Re: Subject a");
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        // Forward with its key.
        press(cx, window, "f");
        let (to, _, subject) = recipients(cx);
        assert!(to.is_empty());
        assert_eq!(subject, "Fwd: Re: Subject a");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("threadId: a\r\n") && sent[0].contains("To: zed@example.com\r\n"));
    }

    /// The list lays out a row as wide as its content, unless the row fills the list.
    /// A narrow row would have its hover buttons in the middle, under a click.
    #[gpui_kit::test]
    fn a_row_with_a_short_sender_opens_on_a_click(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.threads[0].messages[0].from_name = "Me".into();
                cx.notify();
            })
        });
        open(cx, window, "a");
        cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("a")));
    }

    #[gpui_kit::test]
    fn reply_all_and_forward_work_in_all_mail(cx: &mut TestAppContext) {
        answer_in(cx, View::All);
    }

    #[gpui_kit::test]
    fn reply_all_and_forward_work_in_a_search(cx: &mut TestAppContext) {
        answer_in(cx, View::Search("subject".into()));
    }

    #[gpui_kit::test]
    fn a_forward_carries_the_attachments_of_the_original(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("compose-files")).is_some());
        })
        .unwrap();
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert!(
            sent[0].contains("\r\nAttachment: plan.pdf <> application/pdf 4 bytes"),
            "{}",
            sent[0]
        );
    }

    fn composer_files(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<crate::attach::Attached> {
        cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .map(|c| c.view.read(cx).files().to_vec())
                .unwrap_or_default()
        })
    }

    #[gpui_kit::test]
    fn a_forward_waits_for_the_bytes_of_its_attachments(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        // Not demo mode: the bytes load from Gmail, which the offline
        // client refuses.
        cx.update(|cx| fax.update(cx, |fax, _| fax.fixture = None));
        open(cx, window, "a");
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        let files = composer_files(cx, &fax);
        assert!(matches!(files[0].source, crate::attach::Source::Loading { .. }));
        cx.run_until_parked();
        let files = composer_files(cx, &fax);
        assert!(matches!(files[0].source, crate::attach::Source::Failed(_)), "{files:?}");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        assert!(cx.read(|cx| fax.read(cx).compose.as_ref().is_some_and(|c| !c.sending)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("compose-note")).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_reply_does_not_carry_the_attachments_of_the_original(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        assert!(composer_files(cx, &fax).is_empty());
    }

    #[gpui_kit::test]
    fn the_composer_attaches_removes_and_sends_files(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        press(cx, window, "c");
        input(cx, window, "zed@example.com");
        // Demo mode attaches the fixture files in place of the open panel.
        press(cx, window, "cmd-shift-a");
        assert_eq!(composer_files(cx, &fax).len(), 2);
        let view = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.clone());
        // A chip with the focus: Tab goes to the next one, Backspace removes it.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |composer, cx| composer.file_list().focus(0, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        let focused = cx
            .update_window(window, |_, window, cx| view.read(cx).files_focused(window))
            .unwrap();
        assert_eq!(focused, Some(0));
        press(cx, window, "tab");
        let focused = cx
            .update_window(window, |_, window, cx| view.read(cx).files_focused(window))
            .unwrap();
        assert_eq!(focused, Some(1));
        press(cx, window, "backspace");
        let names: Vec<String> = composer_files(cx, &fax).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Halden proposal.pdf"]);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-attach"), cx);
        })
        .unwrap();
        assert_eq!(composer_files(cx, &fax).len(), 3);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-send"), cx);
        })
        .unwrap();
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].matches("\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes").count(), 2);
    }

    #[gpui_kit::test]
    fn the_reply_box_sends_its_files_once(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Here they are");
        press(cx, window, "cmd-shift-a");
        let count = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).reply_files.files().len());
        assert_eq!(count(cx), 2);
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert!(sent[0].contains("\r\nAttachment: Halden proposal.pdf"), "{}", sent[0]);
        assert!(!sent[0].contains("plan.pdf"), "{}", sent[0]);
        assert_eq!(count(cx), 0);
        // Another thread starts without the files of the last one.
        press(cx, window, "cmd-shift-a");
        assert_eq!(count(cx), 2);
        open(cx, window, "b");
        assert_eq!(count(cx), 0);
        // A selection hides the reply box, so the key attaches nothing.
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.focus.focus(window, cx))
        })
        .unwrap();
        press(cx, window, "x");
        assert_eq!(cx.read(|cx| fax.read(cx).selection.len()), 1);
        press(cx, window, "cmd-shift-a");
        assert_eq!(count(cx), 0);
    }

    #[gpui_kit::test]
    fn an_answer_waits_for_the_bodies_of_the_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.set_listed(vec![listed("a", "2")], vec![fetched("a", "2", false)], cx)
            })
        });
        open(cx, window, "a");
        press(cx, window, "f");
        let waiting = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                fax.read(cx)
                    .compose
                    .as_ref()
                    .unwrap()
                    .view
                    .read(cx)
                    .waiting()
            })
        };
        assert!(waiting(cx));
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.thread_loaded(fetched("a", "2", true), fax.epoch, cx)
            })
        });
        assert!(!waiting(cx));
        assert!(cx.read(|cx| fax.read(cx).reply.read(cx).quoted()));
    }

    #[gpui_kit::test]
    fn a_reply_without_a_signature_has_none(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        assert!(!reply_signature(cx, &fax));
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

    /// The thread ids of the rows of the open view.
    fn row_ids(fax: &Fax) -> Vec<String> {
        fax.rows()
            .iter()
            .filter_map(|row| match row {
                super::Row::Thread(at, _) => Some(fax.listed[*at].id.clone()),
                super::Row::Header(..) => None,
            })
            .collect()
    }

    /// The inbox of `inbox` with a triage for each thread, and a filter in preview.
    fn with_filter(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let triage = Triage {
                    action: 0.1,
                    category: Category::Update,
                };
                for thread in fax.threads.clone() {
                    fax.cache.insert(&thread.id, &thread.last().id, triage);
                    fax.triage.insert(thread.id.clone(), triage);
                }
                let filter = crate::smart::SmartFilter::new(1, "Trips", "Flights and hotels.");
                fax.smart.store.filters.push(filter);
            })
        });
        (window, fax)
    }

    fn answer(probability: f64, acted: bool) -> crate::smart::Answer {
        crate::smart::Answer {
            revision: 0,
            probability,
            acted,
        }
    }

    #[gpui_kit::test]
    fn more_like_this_makes_a_filter_whose_view_shows_its_matches(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let triage = Triage {
                    action: 0.1,
                    category: Category::Update,
                };
                for thread in fax.threads.clone() {
                    fax.cache.insert(&thread.id, &thread.last().id, triage);
                }
            })
        });
        open(cx, window, "b");
        press(cx, window, "m");
        // Without filters, the picker has one row: a new filter.
        press(cx, window, "enter");
        cx.update_window(window, |_, window, cx| {
            window.input("Trips", cx);
            fax.update(cx, |fax, cx| {
                let editor = fax.smart.editor.as_ref().unwrap();
                assert_eq!(editor.examples.len(), 1);
                editor.description.update(cx, |input, cx| {
                    input.set_value("Flights and hotels.", window, cx)
                });
                fax.save_editor(window, cx);
            });
        })
        .unwrap();
        // The id of a new filter is random.
        let id = cx.read(|cx| fax.read(cx).smart.store.filters[0].id);
        cx.read(|cx| {
            let fax = fax.read(cx);
            let filter = &fax.smart.store.filters[0];
            assert_eq!((filter.name.as_str(), filter.mode), ("Trips", crate::smart::Mode::Preview));
            assert_eq!(filter.examples[0].thread_id, "b");
            assert!(fax.view == View::Smart(id));
            // The example matches at once. The other threads wait for Jev.
            assert_eq!(row_ids(fax), ["b"]);
            assert_eq!(fax.count(&View::Smart(id)), 1);
        });
        // A second thread goes to the filter from the picker, in the inbox.
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Inbox, cx));
            window.render_frame(cx);
        })
        .unwrap();
        open(cx, window, "c");
        press(cx, window, "m");
        press(cx, window, "enter");
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Smart(id), cx)));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.smart.store.filters[0].examples.len(), 2);
            assert_eq!(row_ids(fax), ["b", "c"]);
            assert_eq!(fax.notice.as_ref().unwrap().text, "Added to Trips as an example");
        });
    }

    #[gpui_kit::test]
    fn not_this_takes_the_thread_out_and_removes_the_label_of_the_filter(cx: &mut TestAppContext) {
        let (window, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let filter = fax.smart.store.get_mut(1).unwrap();
                filter.mode = crate::smart::Mode::On;
                filter.actions.label = Some("L2".into());
                for (id, p) in [("a", 0.95), ("b", 0.8), ("c", 0.3)] {
                    fax.cache.set_answer(id, &format!("{id}-1"), 1, answer(p, true));
                }
                fax.changed("a", &super::Change { add: vec!["L2".into()], remove: Vec::new() });
                fax.set_view(View::Smart(1), cx);
                assert_eq!(row_ids(fax), ["a", "b"]);
            })
        });
        open(cx, window, "a");
        press(cx, window, "n");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(row_ids(fax), ["b"]);
            let example = &fax.smart.store.filters[0].examples[0];
            assert_eq!((example.thread_id.as_str(), example.matches), ("a", false));
            let thread = fax.threads.iter().find(|t| t.id == "a").unwrap();
            assert!(!thread.has_label("L2"));
            assert_eq!(fax.notice.as_ref().unwrap().text, "Not Trips. Label Travel removed");
            assert_eq!(fax.selected.as_deref(), Some("b"));
        });
    }

    #[gpui_kit::test]
    fn a_filter_that_turns_on_labels_its_matches_once(cx: &mut TestAppContext) {
        let (window, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.cache.set_answer("a", "a-1", 1, answer(0.8, false));
                fax.cache.set_answer("b", "b-1", 1, answer(0.5, false));
                fax.set_view(View::Smart(1), cx);
            })
        });
        let turn_on = |cx: &mut TestAppContext, mode| {
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| {
                    fax.edit_view_filter(window, cx);
                    let editor = fax.smart.editor.as_mut().unwrap();
                    editor.mode = mode;
                    editor.label = Some("L2".into());
                    fax.save_editor(window, cx);
                })
            })
            .unwrap();
        };
        turn_on(cx, crate::smart::Mode::On);
        let labelled = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let fax = fax.read(cx);
                fax.threads.iter().filter(|t| t.has_label("L2")).map(|t| t.id.clone()).collect::<Vec<_>>()
            })
        };
        assert_eq!(labelled(cx), ["a"]);
        assert!(cx.read(|cx| fax.read(cx).cache.answers("a", "a-1").unwrap()[&1].acted));
        // The user removes the label. Off and on again does not add it again.
        cx.update(|cx| fax.update(cx, |fax, _| fax.changed("a", &super::Change { add: Vec::new(), remove: vec!["L2".into()] })));
        turn_on(cx, crate::smart::Mode::Preview);
        turn_on(cx, crate::smart::Mode::On);
        assert!(labelled(cx).is_empty());
    }

    #[gpui_kit::test]
    fn smart_filters_skip_a_thread_that_holds_only_drafts(cx: &mut TestAppContext) {
        let (window, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let thread = fax.threads.iter_mut().find(|t| t.id == "a").unwrap();
                for message in &mut thread.messages {
                    message.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
                }
                fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
                fax.set_view(View::Smart(1), cx);
            })
        });
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.edit_view_filter(window, cx);
                let editor = fax.smart.editor.as_mut().unwrap();
                editor.mode = crate::smart::Mode::On;
                editor.label = Some("L2".into());
                fax.save_editor(window, cx);
            })
        })
        .unwrap();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.threads.iter().find(|t| t.id == "a").unwrap().has_label("L2"));
            assert!(fax.smart.log.entries.is_empty());
        });
        // A draft cannot be an example of a filter.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Inbox, cx)));
        open(cx, window, "a");
        press(cx, window, "m");
        assert!(!cx.read(|cx| fax.read(cx).smart.picker_open()));
    }

    #[gpui_kit::test]
    fn a_filter_hides_only_mail_of_a_known_sender_and_the_log_undoes_it(cx: &mut TestAppContext) {
        let (window, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                for thread in &mut fax.threads {
                    thread.messages[0].unread = true;
                    thread.messages[0].label_ids.push("UNREAD".into());
                }
                // A stranger, whose mail says what the example says.
                fax.threads[1].messages[0].from_email = "mallory@other.example.com".into();
                let example = &fax.threads[0].messages[0];
                fax.smart.texts = Arc::new(crate::smart::Texts::from([(
                    example.id.clone(),
                    crate::smart::ExampleText::of(example),
                )]));
                fax.smart.store.filters[0].add_example(crate::smart::Example {
                    thread_id: "a".into(),
                    message_id: "a-1".into(),
                    matches: true,
                });
                fax.cache.set_answer("b", "b-1", 1, answer(0.99, false));
                fax.cache.set_answer("c", "c-1", 1, answer(0.8, false));
            })
        });
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(View::Smart(1), cx);
                fax.edit_view_filter(window, cx);
                let editor = fax.smart.editor.as_mut().unwrap();
                editor.mode = crate::smart::Mode::On;
                editor.label = Some("L2".into());
                (editor.star, editor.skip_inbox, editor.mark_read) = (true, true, true);
                fax.save_editor(window, cx);
                fax.set_view(View::Inbox, cx);
            })
        })
        .unwrap();
        let find = |fax: &Fax, id: &str| {
            let stored = fax.store.values().map(|s| &s.thread);
            fax.threads.iter().chain(stored).find(|t| t.id == id).unwrap().clone()
        };
        cx.read(|cx| {
            let fax = fax.read(cx);
            // The example is the mail of a known sender at 1.0: it is hidden.
            let a = find(fax, "a");
            assert!(a.has_label("L2") && a.has_label("STARRED"));
            assert!(!a.has_label("INBOX") && !a.has_label("UNREAD"));
            assert!(!fax.listed.iter().any(|r| r.id == "a"));
            // The stranger at 0.99 and the known sender at 0.8 get the label and the
            // star, and stay in the inbox, unread.
            for id in ["b", "c"] {
                let thread = find(fax, id);
                assert!(thread.has_label("L2") && thread.has_label("STARRED"), "{id}");
                assert!(thread.has_label("INBOX") && thread.has_label("UNREAD"), "{id}");
            }
            let log = &fax.smart.log.entries;
            assert_eq!(log.len(), 3);
            assert_eq!(log[2].thread, "a");
            assert!(log[2].acts.contains(&crate::smart::Act::SkipInbox));
            assert!(log[2].acts.contains(&crate::smart::Act::MarkRead));
            assert!(!log[1].acts.iter().any(|act| act.hides()));
        });
        press(cx, window, "shift-h");
        assert_eq!(cx.read(|cx| fax.read(cx).smart.log_view), Some(0));
        press(cx, window, "j");
        press(cx, window, "j");
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            let a = find(fax, "a");
            assert!(a.has_label("INBOX") && a.has_label("UNREAD"));
            assert!(!a.has_label("L2") && !a.has_label("STARRED"));
            assert!(fax.smart.log.entries[2].undone);
            // The answer stays acted on, so the filter does not hide it again.
            assert!(fax.cache.answers("a", "a-1").unwrap()[&1].acted);
        });
        press(cx, window, "escape");
        assert_eq!(cx.read(|cx| fax.read(cx).smart.log_view), None);
    }

    #[gpui_kit::test]
    fn jev_reads_a_thread_once_for_the_triage_and_the_filters(cx: &mut TestAppContext) {
        let (_, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                // Each thread has its triage, and the filter has no answers yet.
                let jobs = fax.jev_jobs();
                assert_eq!(jobs.len(), 3);
                assert!(jobs.iter().all(|job| job.triage.is_some() && job.filters.len() == 1));
                // A current answer needs no request. An answer of an older revision does.
                fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
                fax.smart.store.get_mut(1).unwrap().set_text("Trips", "Flights.");
                fax.cache.set_answer("b", "b-1", 1, crate::smart::Answer { revision: 1, ..answer(0.9, false) });
                let ids: Vec<String> = fax.jev_jobs().iter().map(|j| j.thread.id.clone()).collect();
                assert_eq!(ids, ["a", "c"]);
                // A filter waits for the texts of its examples. Then only the triage is due.
                let filter = fax.smart.store.get_mut(1).unwrap();
                filter.add_example(crate::smart::Example {
                    thread_id: "x".into(),
                    message_id: "x-1".into(),
                    matches: true,
                });
                assert!(fax.jev_jobs().is_empty());
                fax.triage.remove("c");
                let jobs = fax.jev_jobs();
                assert_eq!(jobs.len(), 1);
                assert!(jobs[0].triage.is_none() && jobs[0].filters.is_empty());
                // An off filter is not asked.
                fax.smart.store.get_mut(1).unwrap().mode = crate::smart::Mode::Off;
                fax.triage.insert("c".into(), Triage { action: 0.1, category: Category::Update });
                assert!(fax.jev_jobs().is_empty());
            })
        });
    }

    #[gpui_kit::test]
    fn the_answers_keep_the_revision_that_jev_read(cx: &mut TestAppContext) {
        let (_, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = fax.threads[0].clone();
                let asked = super::Asked {
                    triage: Triage { action: 0.1, category: Category::Update },
                    revisions: HashMap::from([(1, 4)]),
                    answers: HashMap::new(),
                    acted: Default::default(),
                    done: Default::default(),
                    change: super::Change { add: Vec::new(), remove: Vec::new() },
                };
                fax.take_answers(&thread, &asked);
                // A missing answer is no match, so the filter is not asked again.
                let answer = fax.cache.answers("a", "a-1").unwrap()[&1];
                assert_eq!((answer.revision, answer.probability), (4, 0.0));
            })
        });
    }

    #[gpui_kit::test]
    fn without_a_jev_key_smart_filters_send_no_request(cx: &mut TestAppContext) {
        let (_, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.smart.store.filters[0].add_example(crate::smart::Example {
                    thread_id: "a".into(),
                    message_id: "a-9".into(),
                    matches: true,
                });
                assert!(fax.jev_key().is_none());
                fax.load_examples(cx);
                assert!(!fax.smart.loading);
                fax.setup.demo_key = Some(crate::config::KeySource::Keychain);
                fax.load_examples(cx);
                assert!(fax.smart.loading);
            })
        });
    }

    #[gpui_kit::test]
    fn the_filter_editor_makes_a_label_with_the_name_of_the_filter(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "b");
        press(cx, window, "m");
        press(cx, window, "enter");
        let chip = |cx: &mut TestAppContext, text: &str| {
            cx.update_window(window, |_, window, cx| window.input(text, cx)).unwrap();
            cx.read(|cx| fax.read(cx).new_label_name(cx))
        };
        // A label has this name, so there is no chip to make it.
        assert_eq!(chip(cx, "Travel"), None);
        assert_eq!(chip(cx, " plans").as_deref(), Some("Travel plans"));
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.new_filter_label(window, cx));
        })
        .unwrap();
        cx.read(|cx| {
            let fax = fax.read(cx);
            let label = fax.user_labels.iter().find(|l| l.name == "Travel plans").unwrap();
            assert_eq!(fax.smart.editor.as_ref().unwrap().label.as_ref(), Some(&label.id));
            // The thread gets the label only when the filter is on and saved.
            assert!(!fax.threads.iter().any(|t| t.has_label(&label.id)));
        });
    }

    #[gpui_kit::test]
    fn a_new_filter_gets_a_suggested_description_and_cmd_shift_e_suggests_again(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "b");
        press(cx, window, "m");
        press(cx, window, "enter");
        let read = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let fax = fax.read(cx);
                let thread = fax.threads.iter().find(|t| t.id == "b").unwrap();
                let text = crate::smart::ExampleText::of(thread.last());
                let category = fax.triage.get("b").map(|t| t.category.name());
                let expected = crate::smart_suggest::suggest(&[&text], category).unwrap();
                let editor = fax.smart.editor.as_ref().unwrap();
                (expected, editor.description.read(cx).value().to_string())
            })
        };
        let (expected, value) = read(cx);
        assert_eq!(value, expected);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let description = fax.smart.editor.as_ref().unwrap().description.clone();
                description.update(cx, |d, cx| d.set_value("", window, cx));
            })
        })
        .unwrap();
        assert_eq!(read(cx).1, "");
        press(cx, window, "cmd-shift-e");
        assert_eq!(read(cx).1, expected);
    }

    #[gpui_kit::test]
    fn the_filter_editor_makes_a_gmail_filter_for_the_sender_of_its_examples(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "b");
        press(cx, window, "m");
        press(cx, window, "enter");
        cx.update_window(window, |_, window, cx| window.input("News", cx)).unwrap();
        // Without an action, there is nothing for Gmail to do.
        press(cx, window, "cmd-shift-g");
        assert!(cx.read(|cx| fax.read(cx).filter_list.is_none()));
        let sender = cx.read(|cx| {
            let fax = fax.read(cx);
            fax.threads.iter().find(|t| t.id == "b").unwrap().last().from_email.clone()
        });
        let label = cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let label = fax.user_labels[0].id.clone();
                let editor = fax.smart.editor.as_mut().unwrap();
                editor.label = Some(label.clone());
                editor.skip_inbox = true;
                label
            })
        });
        press(cx, window, "cmd-shift-g");
        cx.read(|cx| {
            let fax = fax.read(cx);
            // The smart filter is saved, and the Filters dialog shows the new filter.
            assert!(fax.smart.editor.is_none());
            assert_eq!(fax.smart.store.filters.len(), 1);
            let Some(Ok(filters)) = &fax.filter_list.as_ref().unwrap().filters else {
                panic!("no filters");
            };
            let created = filters.last().unwrap();
            assert_eq!(created.criteria.from.as_deref(), Some(sender.as_str()));
            assert_eq!(created.action.add_label_ids, [label]);
            assert_eq!(created.action.remove_label_ids, ["INBOX"]);
        });
    }

    #[gpui_kit::test]
    fn a_sync_change_waits_for_review_and_its_hiding_actions_wait_for_the_editor(
        cx: &mut TestAppContext,
    ) {
        use crate::smart::{Act, decide};
        use crate::smart_sync::Outcome;
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_smart_filters(cx);
                fax.demo_sync("remote", cx);
            })
        });
        // The change of the other Mac is not active before the user accepts it.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(matches!(fax.smart.sync.found, Some(Outcome::Review(_))));
            assert!(fax.smart.store.get(7).is_none());
        });
        press(cx, window, "shift-y");
        press(cx, window, "enter");
        assert!(cx.read(|cx| matches!(
            fax.read(cx).smart.sync.view,
            Some(super::smart_sync::SyncView::Review { .. })
        )));
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.smart.sync.found.is_none());
            let receipts = fax.smart.store.get(7).unwrap();
            assert!(receipts.unconfirmed);
            // Its skip of the inbox waits for the editor on this Mac.
            assert_eq!(decide(receipts, Some(0.99), true), [Act::Show]);
        });
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).smart.sync.view.is_none()));
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Smart(7), cx)));
        press(cx, window, "shift-m");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.save_editor(window, cx))
        })
        .unwrap();
        cx.read(|cx| {
            let receipts = fax.read(cx).smart.store.get(7).unwrap();
            assert!(!receipts.unconfirmed);
            assert_eq!(
                decide(receipts, Some(0.99), true),
                [Act::Show, Act::SkipInbox]
            );
        });
    }

    #[gpui_kit::test]
    fn a_concurrent_edit_needs_a_choice_and_a_decline_changes_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_smart_filters(cx);
                fax.demo_sync("conflict", cx);
            })
        });
        let before = cx.read(|cx| fax.read(cx).smart.store.filters.clone());
        press(cx, window, "shift-y");
        press(cx, window, "enter");
        // Without a choice for "Trips", Enter accepts nothing.
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(matches!(
                fax.smart.sync.view,
                Some(super::smart_sync::SyncView::Review { .. })
            ));
            assert_eq!(fax.smart.store.filters, before);
        });
        press(cx, window, "d");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.smart.store.filters, before);
            assert!(fax.smart.sync.found.is_none());
            assert_eq!(fax.smart.sync.state.declined.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_token_without_the_new_scope_asks_to_sign_in_again_and_keeps_the_data(
        cx: &mut TestAppContext,
    ) {
        let (_, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.take_labels(&session, Err(anyhow::anyhow!(oauth::NEW_PERMISSION)), cx);
            })
        });
        cx.read(|cx| {
            let fax = fax.read(cx);
            // No session, so no more requests: the sign-in screen shows, with the reason.
            assert!(fax.gmail.is_none());
            assert_eq!(fax.status.as_ref(), oauth::NEW_PERMISSION);
        });
        // A missing scope keeps the files of the account. A revoked token deletes them.
        let wrapped = format!("labels: {}", oauth::NEW_PERMISSION);
        assert_eq!(session_end(&wrapped), Some(SessionEnd::SignInAgain));
        let revoked = "Google revoked the session. Sign in again.";
        assert_eq!(session_end(revoked), Some(SessionEnd::SignOut));
        assert_eq!(session_end("HTTP 500"), None);
    }

    #[gpui_kit::test]
    fn escape_closes_the_filter_editor_and_a_deleted_filter_leaves(cx: &mut TestAppContext) {
        let (window, fax) = with_filter(cx);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
                fax.set_view(View::Smart(1), cx);
            })
        });
        press(cx, window, "shift-m");
        assert!(cx.read(|cx| fax.read(cx).smart.editor.is_some()));
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).smart.editor.is_none()));
        press(cx, window, "shift-m");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.delete_filter(window, cx);
                assert!(!fax.smart.store.filters.is_empty(), "the first click asks");
                fax.delete_filter(window, cx);
            })
        })
        .unwrap();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.smart.store.filters.is_empty());
            assert!(fax.view == View::Inbox);
            assert!(fax.cache.answers("a", "a-1").unwrap().is_empty());
        });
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
                fax.triaged(&session, &fax.threads[0].clone(), Ok(asked(triage, change)), cx);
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

    #[gpui_kit::test]
    fn an_archived_thread_leaves_the_stored_inbox_list(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.threads[0].messages[0].label_ids.push("L1".into());
                fax.set_view(View::Label("L1".into()), cx);
                fax.take_list(run(fax), &session, Ok(refs(&["a"])), cx);
                // Under the label, the archived thread stays in the list.
                fax.act("a", super::Kind::Archive, window, cx);
                assert_eq!(ids(fax), ["a"]);
                // The inbox shows its last list without it.
                fax.set_view(View::Inbox, cx);
                assert_eq!(ids(fax), ["b", "c"]);
                // Archived from the inbox, a thread keeps its new state in the store.
                fax.act("b", super::Kind::Archive, window, cx);
                assert!(!fax.store["b"].thread.has_label("INBOX"));
                assert_eq!(fax.store["b"].meta.history_id, "", "it loads again");
            })
        })
        .unwrap();
    }

    pub(super) fn names(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|n| format!("t{n:03}")).collect()
    }

    pub(super) fn refs_of(ids: &[String]) -> Vec<ThreadRef> {
        ids.iter().map(|id| listed(id, "1")).collect()
    }

    /// Give the sync that runs the data of each thread that it wants.
    pub(super) fn fetch_all(fax: &mut Fax, session: &Arc<Gmail>, cx: &mut gpui_kit::Context<Fax>) {
        while fax.run.as_ref().is_some_and(|run| run.wanted.is_some()) {
            let piece = fax.piece();
            let arrived = piece.iter().map(|(id, _)| fetched(id, "1", false)).collect();
            fax.take_piece(run(fax), session, piece.len(), arrived, Ok(()), cx);
        }
    }

    /// Scroll the list so that the row `at` of the list is the top row in view.
    fn scroll(fax: &mut Fax, at: usize, cx: &mut gpui_kit::Context<Fax>) {
        fax.seen = at;
        fax.load_near(cx);
    }

    /// The rows `range` of the list have data.
    fn loaded(fax: &Fax, range: std::ops::Range<usize>) -> bool {
        let shown: std::collections::HashSet<&str> =
            fax.threads.iter().map(|t| t.id.as_str()).collect();
        range.into_iter().all(|at| shown.contains(fax.listed[at].id.as_str()))
    }

    fn listed_ids(fax: &Fax) -> Vec<String> {
        fax.listed.iter().map(|r| r.id.clone()).collect()
    }

    #[gpui_kit::test]
    fn older_threads_load_page_by_page_and_a_sync_keeps_them(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.set_view(View::All, cx);
            assert_eq!(fax.run.as_ref().unwrap().size, 50, "a view lists a page first");
            let first = names(0..50);
            fax.take_page(run(fax), &session, Ok((refs_of(&first), Some("p2".into()))), cx);
            assert_eq!(fax.next_page.as_deref(), Some("p2"));
            // No next page while the sync runs.
            let syncing = run(fax);
            fax.load_more(cx);
            assert_eq!(run(fax), syncing);
            fetch_all(fax, &session, cx);
            assert!(fax.run.is_none());

            // At the top, no page loads. Near the end, the next page loads after the list.
            fax.load_more(cx);
            assert!(fax.run.is_none());
            scroll(fax, 49, cx);
            let paging = fax.run.as_ref().expect("the next page loads");
            assert_eq!((paging.page.as_deref(), paging.size), (Some("p2"), 50));
            assert_eq!(fax.status, "Loading older threads…");
            // Its list has a thread that moved from the first page. It keeps its place.
            let mut second = names(50..60);
            second.insert(0, "t049".into());
            fax.take_page(run(fax), &session, Ok((refs_of(&second), None)), cx);
            assert_eq!(fax.listed.len(), 60);
            assert_eq!(fax.listed[49].id, "t049");
            assert_eq!(wanted(fax).len(), 10, "it fetches only the new threads");
            fetch_all(fax, &session, cx);
            assert_eq!(ids(fax), names(0..60));
            // The end of the list: nothing more loads.
            assert_eq!(fax.next_page, None);
            fax.load_more(cx);
            assert!(fax.run.is_none());

            // A sync lists as many threads as the view has, so the list has no gap, and
            // it fetches only what changed.
            scroll(fax, 0, cx);
            fax.sync(cx);
            assert_eq!(fax.run.as_ref().unwrap().size, 60);
            fax.take_page(run(fax), &session, Ok((refs_of(&names(0..60)), Some("p3".into()))), cx);
            assert!(fax.run.is_none(), "nothing changed");
            assert_eq!(ids(fax), names(0..60));
            assert_eq!(fax.next_page.as_deref(), Some("p3"));

            // A view change drops the token. Back in the view, the sync lists all of its
            // last list again and gives a new token.
            fax.set_view(View::Inbox, cx);
            assert_eq!(fax.next_page, None);
            fax.set_view(View::All, cx);
            assert_eq!(ids(fax), names(0..60));
            assert_eq!(fax.next_page, None);
            assert_eq!(fax.run.as_ref().unwrap().size, 60);
        });
    }

    #[gpui_kit::test]
    fn the_inbox_pages_to_its_end_and_keeps_its_data_bounded(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            let session = Arc::new(Gmail::offline());
            fax.gmail = Some(session.clone());
            fax.config = Ok(Config {
                typesafe_api_key: Some("key".into()),
                ..config()
            });
            fax.me = "me@example.com".into();
            fax.sync(cx);
            let first = Ok((refs_of(&names(0..50)), Some("p1".into())));
            fax.take_page(run(fax), &session, first, cx);
            fetch_all(fax, &session, cx);
            // 13 pages of 50. Each page has a token, but the last. Each page has the last
            // thread of the page before it too, as when a thread moves down.
            let pages = 13;
            for page in 1..pages {
                let end = fax.listed.len();
                scroll(fax, end - 1, cx);
                let paging = fax.run.as_ref().expect("the next page loads");
                assert_eq!(paging.page, Some(format!("p{page}")));
                let mut refs = names(page * 50..page * 50 + 50);
                refs.insert(0, format!("t{:03}", page * 50 - 1));
                let next = (page + 1 < pages).then(|| format!("p{}", page + 1));
                fax.take_page(run(fax), &session, Ok((refs_of(&refs), next)), cx);
                fetch_all(fax, &session, cx);
                assert!(fax.threads.len() <= super::LOADED_THREADS);
            }
            // The last page has no token, so nothing more loads.
            assert_eq!(fax.next_page, None);
            assert!(fax.run.is_none());
            assert_eq!(listed_ids(fax), names(0..650), "in order, once each, no gap");
            assert_eq!(fax.rows().len(), 650 + 2, "with the titles Unsorted and Older");
            // The data has a bound. The first page and the rows near the place keep it.
            assert_eq!(fax.threads.len(), super::LOADED_THREADS);
            assert!(fax.meta.len() <= super::LOADED_THREADS);
            assert!(fax.store.len() <= super::STORED_THREADS);
            assert!(loaded(fax, 0..50) && loaded(fax, 600..650));
            assert!(!loaded(fax, 270..330), "far rows lose their data");
            // Jev sorts the first page only.
            assert_eq!(fax.queued.len(), 50);
            assert!(fax.queued.iter().all(|id| id.as_str() < "t050"));

            // Back up the list, the rows near the place load again, and only those.
            scroll(fax, 300, cx);
            assert!(fax.run.as_ref().is_some_and(|run| run.fill));
            assert_eq!(wanted(fax).len(), 2 * super::NEAR);
            fetch_all(fax, &session, cx);
            assert!(loaded(fax, 270..330));
            assert!(fax.threads.len() <= super::LOADED_THREADS);
            scroll(fax, 0, cx);
            assert!(fax.run.is_none() && loaded(fax, 0..super::NEAR));
            assert_eq!(fax.queued.len(), 50, "a scroll starts no Jev request");

            // A sync of the long list lists the most that one call gives. Two threads
            // are new and one went. The threads after the 500 keep their places, and
            // the open thread and the place stay.
            scroll(fax, 380, cx);
            fetch_all(fax, &session, cx);
            fax.selected = Some("t400".into());
            let rows = fax.rows();
            fax.show_rows(&rows, 0);
            let row = rows
                .iter()
                .position(|row| matches!(row, Row::Thread(at, _) if fax.listed[*at].id == "t400"))
                .unwrap();
            fax.list.scroll_to(gpui_kit::ListOffset {
                item_ix: row,
                offset_in_item: gpui_kit::px(0.),
            });
            fax.sync(cx);
            assert_eq!(fax.run.as_ref().unwrap().size, crate::gmail::MAX_RESULTS);
            let mut top = vec!["n1".to_string(), "n2".to_string()];
            top.extend(names(0..499).into_iter().filter(|id| id != "t010"));
            fax.take_page(run(fax), &session, Ok((refs_of(&top), Some("s1".into()))), cx);
            let mut all = top.clone();
            all.extend(names(499..650));
            assert_eq!(listed_ids(fax), all, "no gap and no thread twice");
            assert_eq!(fax.next_page, None, "the end of the view stays the end");
            // It fetches the new threads, the open thread with its bodies, and a row
            // near the place that moved into it without data.
            let fetch = [("n1", false), ("n2", false), ("t349", false), ("t400", true)];
            assert_eq!(wanted(fax), fetch.map(|(id, full)| (id.to_string(), full)));
            fetch_all(fax, &session, cx);
            assert_eq!(fax.selected.as_deref(), Some("t400"));
            let rows = fax.rows();
            fax.show_rows(&rows, 0);
            let top_row = fax.list.logical_scroll_top().item_ix;
            assert!(matches!(rows[top_row], Row::Thread(at, _) if fax.listed[at].id == "t400"));
            assert!(fax.threads.len() <= super::LOADED_THREADS);
            assert!(fax.store.len() <= super::STORED_THREADS);
        });
    }

    #[gpui_kit::test]
    fn an_action_and_its_undo_work_far_down_a_long_list(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                let all = names(0..600);
                let arrived = all.iter().map(|id| fetched(id, "1", false)).collect();
                fax.set_listed(refs_of(&all), arrived, cx);
                assert_eq!(fax.threads.len(), super::LOADED_THREADS);
                let shows = |fax: &Fax, id: &str| fax.threads.iter().any(|t| t.id == id);
                // "t400" has no data. Near it, it loads again.
                assert!(!shows(fax, "t400"));
                assert_eq!(order(fax)[400 + 2], "loading t400");
                scroll(fax, 390, cx);
                fetch_all(fax, &session, cx);
                assert!(shows(fax, "t400"));
                // Archive takes it out of the inbox. Undo puts it back in its place, also
                // after the user went far up the list.
                fax.act("t400", super::Kind::Archive, window, cx);
                assert!(!fax.listed.iter().any(|r| r.id == "t400"));
                scroll(fax, 100, cx);
                fetch_all(fax, &session, cx);
                fax.undo(window, cx);
                assert_eq!(listed_ids(fax), names(0..600));
                let thread = fax.threads.iter().find(|t| t.id == "t400").unwrap();
                assert!(thread.has_label("INBOX"));
                // Delete takes a far thread out, and the others keep their order.
                scroll(fax, 440, cx);
                fetch_all(fax, &session, cx);
                fax.act("t450", super::Kind::Delete, window, cx);
                let mut rest = names(0..600);
                rest.retain(|id| id != "t450");
                assert_eq!(listed_ids(fax), rest);
                assert!(fax.threads.len() <= super::LOADED_THREADS);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn jev_sorts_the_first_page_of_the_inbox_only(cx: &mut TestAppContext) {
        with_fax(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.config = Ok(Config {
                typesafe_api_key: Some("key".into()),
                ..config()
            });
            fax.me = "me@example.com".into();
            let all = names(0..52);
            let arrived = all.iter().map(|id| fetched(id, "1", false)).collect();
            fax.set_listed(refs_of(&all), arrived, cx);
            assert_eq!(fax.queued.len(), 50);
            assert!(!fax.queued.contains("t050") && !fax.queued.contains("t051"));
            let order = order(fax);
            assert_eq!(order[0], "Unsorted 50");
            assert_eq!(&order[51..], ["Older 2", "t050", "t051"]);
        });
    }

    #[gpui_kit::test]
    fn a_search_runs_from_its_field_and_goes_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("L1".into()), cx))
        })
        .unwrap();
        press(cx, window, "/");
        cx.read(|cx| {
            let fax = fax.read(cx);
            let text = fax.search.text(cx).expect("the field is open");
            assert_eq!(text, "", "the key is not typed");
        });
        input(cx, window, "from:ann \"open point\"");
        press(cx, window, "enter");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let query = "from:ann \"open point\"".to_string();
                assert!(fax.view == View::Search(query.clone()));
                assert_eq!(fax.view_title(&fax.view), "Search: from:ann \"open point\"");
                assert_eq!(fax.run.as_ref().unwrap().source, super::Source::Search(query));
                // Gmail refuses the query. The field stays open and says why.
                let session = fax.gmail.clone().unwrap();
                let refused = anyhow::anyhow!("HTTP 400: Invalid query");
                fax.take_page(run(fax), &session, Err(refused), cx);
                assert_eq!(fax.status, "HTTP 400: Invalid query");
                assert!(fax.search.is_open());
                assert_eq!(fax.empty_text().1, "Gmail did not accept this search");
            })
        })
        .unwrap();
        // The query is changed and runs again. An empty result is calm.
        input(cx, window, " x");
        press(cx, window, "enter");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.take_page(run(fax), &session, Ok((Vec::new(), None)), cx);
                assert!(fax.threads.is_empty() && fax.run.is_none());
                assert_eq!(fax.empty_text().1, "No conversations match this search");
            })
        })
        .unwrap();
        // Escape leaves the field and keeps the results. The next one goes back.
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.search.is_open());
            assert!(matches!(fax.view, View::Search(_)));
        });
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).view == View::Label("L1".into())));
    }

    #[gpui_kit::test]
    fn actions_in_a_search_and_in_all_mail_keep_archived_threads(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                for view in [View::All, View::Search("subject".into())] {
                    fax.set_view(view, cx);
                    fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                    // Archive keeps the thread, and Undo gives it its inbox back.
                    fax.act("a", super::Kind::Archive, window, cx);
                    assert_eq!(ids(fax), ["a", "b", "c"]);
                    assert!(!fax.threads[0].has_label("INBOX"));
                    fax.undo(window, cx);
                    assert!(fax.threads[0].has_label("INBOX"));
                    // Delete takes it out, and Undo puts it back in its place.
                    fax.act("b", super::Kind::Delete, window, cx);
                    assert_eq!(ids(fax), ["a", "c"]);
                    fax.undo(window, cx);
                    assert_eq!(ids(fax), ["a", "b", "c"]);
                }
                // A search for the inbox loses the archived thread.
                fax.set_view(View::Search("in:inbox subject".into()), cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                fax.act("c", super::Kind::Archive, window, cx);
                assert_eq!(ids(fax), ["a", "b"]);
            })
        })
        .unwrap();
    }

    fn with_attachments(fax: &mut Fax, id: &str) {
        use crate::gmail::{Attachment, AttachmentBody};
        let thread = fax.threads.iter_mut().find(|t| t.id == id).unwrap();
        let file = |part: &str, name: &str, mime: &str| Attachment {
            part_id: part.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 4,
            content_id: None,
            inline: false,
            body: AttachmentBody::Data(b"data".to_vec()),
        };
        let message = &mut thread.messages[0];
        message.attachments = vec![
            file("1", "report.pdf", "application/pdf"),
            file("2", "tool.command", "application/octet-stream"),
        ];
        message.has_attachment = true;
    }

    #[gpui_kit::test]
    fn only_the_rows_of_the_page_open_or_save_a_file(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        let link = |cx: &mut TestAppContext, url: String| {
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| fax.file_link(&url, window, cx))
            })
            .unwrap();
            cx.run_until_parked();
        };
        let (token, message) = cx.read(|cx| {
            let fax = fax.read(cx);
            (fax.files.token.clone(), fax.selected_thread().unwrap().messages[0].id.clone())
        });
        let status = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).status.to_string());
        assert_eq!(token.len(), 32);
        let before = status(cx);
        // A link in the mail does not know the token.
        link(cx, format!("fax-attachment:{}/save/{message}/1", "0".repeat(32)));
        link(cx, format!("fax-attachment:/open/{message}/1"));
        assert_eq!(status(cx), before);
        // A program file does not open.
        link(cx, format!("fax-attachment:{token}/open/{message}/2"));
        assert!(status(cx).starts_with("Fax does not open .command files"), "{}", status(cx));
        // A test build writes no file.
        link(cx, format!("fax-attachment:{token}/save/{message}/1"));
        assert_eq!(status(cx), "Not saved: A test build saves no files");
        link(cx, format!("fax-attachment:{token}/open/{message}/1"));
        assert_eq!(status(cx), "Not opened: A test build opens no files");
        cx.read(|cx| assert!(fax.read(cx).files.busy.is_empty()));
        // A new page has a new token, and the old one does nothing.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.load_mail(cx)));
        cx.read(|cx| assert_ne!(fax.read(cx).files.token, token));
    }

    #[gpui_kit::test]
    fn the_file_list_opens_with_v_and_hides_the_mail(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "v");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.files.picker.is_none());
            assert_eq!(fax.status, "No attachments");
        });
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        cx.read(|cx| assert!(fax.read(cx).selected_thread().unwrap().has_attachment()));
        press(cx, window, "v");
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_some()));
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_none()));
    }

    // ---- selection and bulk actions ----

    fn selection(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<String> {
        cx.read(|cx| {
            let fax = fax.read(cx);
            let mut ids: Vec<String> = fax
                .threads
                .iter()
                .filter(|t| fax.selection.contains(&t.id))
                .map(|t| t.id.clone())
                .collect();
            ids.sort();
            ids
        })
    }

    fn notice(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<(String, bool)> {
        cx.read(|cx| {
            let notice = fax.read(cx).notice.as_ref()?;
            Some((notice.text.to_string(), notice.undo.is_some()))
        })
    }

    #[gpui_kit::test]
    fn keys_select_rows_and_one_undo_reverses_the_bulk_action(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "x");
        press(cx, window, "shift-j");
        assert_eq!(selection(cx, &fax), ["a", "b"]);
        // The range does not open the threads.
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("a"));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("bulk-archive")).is_some());
        })
        .unwrap();
        press(cx, window, "e");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["c"]);
            assert!(fax.selection.is_empty(), "the archived threads left the view");
            assert_eq!(fax.selected.as_deref(), Some("c"), "no thread of the set opened");
            assert!(fax.removed.lock().unwrap().contains("a"));
        });
        assert_eq!(notice(cx, &fax), Some(("2 conversations archived".into(), true)));
        press(cx, window, "z");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
            assert_eq!(fax.selected.as_deref(), Some("a"));
            assert!(fax.bulks.is_empty());
            assert!(!fax.removed.lock().unwrap().contains("a"));
        });
        assert_eq!(notice(cx, &fax), Some(("Action undone".into(), false)));
    }

    #[gpui_kit::test]
    fn a_partial_failure_puts_back_only_the_threads_that_failed(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.select("a", window, cx);
                fax.select_all(cx);
                fax.bulk_act(super::Kind::Archive, window, cx);
                assert!(fax.threads.is_empty());
                let action = fax.next_action - 1;
                let session = fax.gmail.clone().unwrap();
                let ops = [crate::gmail::Op::labels(&[], &["INBOX"])];
                let fail = || Err(anyhow::anyhow!("HTTP 404 notFound: Requested entity was not found."));
                fax.bulk_item(action, false, 0, "a", &ops, &session, Ok(()), cx);
                fax.bulk_item(action, false, 1, "b", &ops, &session, fail(), cx);
                fax.bulk_item(action, false, 2, "c", &ops, &session, Ok(()), cx);
                // Only "b" is back, in the place that it had.
                assert_eq!(ids(fax), ["b"]);
                assert!(fax.threads[0].has_label("INBOX"));
                assert!(!fax.removed.lock().unwrap().contains("b"));
                assert!(fax.removed.lock().unwrap().contains("a"));
                fax.bulk_end(action, false, &session, cx);
                assert_eq!(fax.notice.as_ref().unwrap().text, "3 conversations archived. 1 failed");
                assert_eq!(
                    fax.status,
                    "1 of 3 not changed: HTTP 404 notFound: Requested entity was not found."
                );
                // The requests of the task go to the old account and are dropped.
                fax.gmail = Some(Arc::new(Gmail::offline()));
                // Undo puts back the threads that Gmail changed. "b" stays as it is.
                fax.undo(window, cx);
                assert_eq!(ids(fax), ["a", "b", "c"]);
                assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
            })
        })
        .unwrap();
    }

    /// The inbox with "a", "b", "c" and "d" in two sections: "a" and "c" need action.
    /// "a" is open, and a Cmd-click selects "a", "b" and "c".
    fn two_sections(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let all = ["a", "b", "c", "d"];
                fax.set_listed(refs(&all), all.iter().map(|id| fetched(id, "1", true)).collect(), cx);
                for (id, action) in [("a", 0.9), ("b", 0.1), ("c", 0.9), ("d", 0.1)] {
                    let triage = Triage { action, category: Category::Update };
                    // A sync takes the triage from the cache.
                    fax.cache.insert(id, &format!("{id}-1"), triage);
                    fax.triage.insert(id.into(), triage);
                }
                fax.click_row("a", gpui_kit::Modifiers::default(), window, cx);
                for id in ["a", "b", "c"] {
                    fax.click_row(id, gpui_kit::Modifiers::command(), window, cx);
                }
                assert_eq!(fax.order(), ["a", "c", "b", "d"]);
            });
            window.render_frame(cx);
        })
        .unwrap();
        (window, fax)
    }

    /// The Delete button of the selection panel. Gmail does the first thread, then a
    /// sync lists the view while the other requests wait for it. Gmail still lists
    /// those threads, but the list must not show them again.
    #[gpui_kit::test]
    fn a_sync_during_a_bulk_delete_does_not_put_the_rows_back(cx: &mut TestAppContext) {
        let (window, fax) = two_sections(cx);
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from("bulk-delete"), cx);
        })
        .unwrap();
        let check = |fax: &Fax| {
            assert_eq!(fax.order(), ["d"]);
            assert_eq!(fax.count(&View::Inbox), 1);
            assert_eq!(fax.count(&View::Action), 0);
            assert_eq!(fax.count(&View::Rest), 1);
            assert!(fax.selection.is_empty());
            assert_eq!(fax.selected.as_deref(), Some("d"), "no thread of the set opened");
            let notice = fax.notice.as_ref().unwrap();
            assert_eq!(notice.text, "3 conversations moved to Trash");
            assert!(notice.undo.is_some());
        };
        cx.read(|cx| check(fax.read(cx)));
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let action = fax.next_action - 1;
                let session = fax.gmail.clone().unwrap();
                let trash = [crate::gmail::Op::Trash];
                fax.bulk_item(action, false, 0, "a", &trash, &session, Ok(()), cx);
                fax.sync(cx);
                fax.take_list(run(fax), &session, Ok(refs(&["b", "c", "d"])), cx);
                check(fax);
                fax.bulk_item(action, false, 1, "b", &trash, &session, Ok(()), cx);
                fax.bulk_item(action, false, 2, "c", &trash, &session, Ok(()), cx);
                fax.bulk_end(action, false, &session, cx);
                check(fax);
                assert_eq!(fax.status, "");
                // The requests of the task go to the old account and are dropped.
                fax.gmail = Some(Arc::new(Gmail::offline()));
                // Undo puts each thread back in its place, also after the sync.
                fax.undo(window, cx);
                assert_eq!(fax.order(), ["a", "c", "b", "d"]);
                assert!(fax.threads.iter().all(|t| !t.has_label("TRASH")));
                assert_eq!(fax.count(&View::Inbox), 4);
                assert_eq!(fax.selected.as_deref(), Some("a"));
            })
        })
        .unwrap();
    }

    /// Gmail fails for "b" after a sync listed the view. Only "b" comes back.
    #[gpui_kit::test]
    fn a_thread_that_fails_after_a_sync_comes_back(cx: &mut TestAppContext) {
        let (window, fax) = two_sections(cx);
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from("bulk-delete"), cx);
            fax.update(cx, |fax, cx| {
                let action = fax.next_action - 1;
                let session = fax.gmail.clone().unwrap();
                let trash = [crate::gmail::Op::Trash];
                fax.bulk_item(action, false, 0, "a", &trash, &session, Ok(()), cx);
                fax.sync(cx);
                fax.take_list(run(fax), &session, Ok(refs(&["b", "c", "d"])), cx);
                let fail = || Err(anyhow::anyhow!("HTTP 500 backendError"));
                fax.bulk_item(action, false, 1, "b", &trash, &session, fail(), cx);
                fax.bulk_item(action, false, 2, "c", &trash, &session, Ok(()), cx);
                fax.bulk_end(action, false, &session, cx);
                assert_eq!(fax.order(), ["b", "d"]);
                assert!(!fax.threads[0].has_label("TRASH"));
                assert_eq!(fax.count(&View::Inbox), 2);
                assert_eq!(fax.status, "1 of 3 not changed: HTTP 500 backendError");
                assert_eq!(fax.notice.as_ref().unwrap().text, "3 conversations moved to Trash. 1 failed");
                fax.gmail = Some(Arc::new(Gmail::offline()));
            })
        })
        .unwrap();
    }

    /// Each action that takes rows out of a view, in that view: a sync or a next page
    /// while the requests wait does not show the rows again. The last case is one thread with
    /// `e` while its request runs.
    #[gpui_kit::test]
    fn a_sync_while_an_action_runs_keeps_its_rows_out(cx: &mut TestAppContext) {
        use super::Kind;
        let cases: [(View, Option<Kind>, &[&str]); 10] = [
            (View::Inbox, Some(Kind::Archive), &["INBOX"]),
            (View::Inbox, Some(Kind::Spam), &["INBOX"]),
            (View::Label("L1".into()), Some(Kind::Label("L1".into())), &["L1"]),
            (View::Label("STARRED".into()), Some(Kind::Star), &["STARRED"]),
            // `#` in Trash and `!` in Spam move the threads to the inbox.
            (View::Label("TRASH".into()), Some(Kind::Delete), &["TRASH"]),
            (View::Label("SPAM".into()), Some(Kind::Spam), &["SPAM"]),
            (View::All, Some(Kind::Delete), &["L1"]),
            (View::Search("invoice".into()), Some(Kind::Delete), &["INBOX"]),
            (View::Search("in:inbox invoice".into()), Some(Kind::Archive), &["INBOX"]),
            (View::Inbox, None, &["INBOX"]),
        ];
        for (case, (view, kind, labels)) in cases.into_iter().enumerate() {
            let (window, fax) = inbox(cx, false);
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| {
                    let session = fax.gmail.clone().unwrap();
                    let name = format!("case {case}: {kind:?}");
                    if view == View::Inbox {
                        fax.sync(cx);
                    } else {
                        fax.set_view(view.clone(), cx);
                    }
                    fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                    let data = ["a", "b", "c"].map(|id| {
                        let mut data = fetched(id, "1", true);
                        data.thread.messages[0].label_ids = labels.iter().map(|l| l.to_string()).collect();
                        data
                    });
                    fax.place(data.into());
                    match kind {
                        Some(kind) => {
                            fax.select_all(cx);
                            fax.bulk_act(kind, window, cx);
                            assert!(fax.order().is_empty(), "{name}");
                        }
                        None => {
                            fax.select("a", window, cx);
                            fax.act("a", Kind::Archive, window, cx);
                            assert_eq!(fax.order(), ["b", "c"], "{name}");
                        }
                    }
                    let shown = fax.order();
                    fax.sync(cx);
                    fax.take_list(run(fax), &session, Ok(refs(&["a", "b", "c"])), cx);
                    assert_eq!(fax.order(), shown, "{name}");
                    // A next page, as a scroll loads it, does not show them either.
                    fax.start_run(Some("p2".into()), crate::gmail::PAGE_SIZE, cx);
                    fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                    assert_eq!(fax.order(), shown, "{name}");
                    fax.gmail = Some(Arc::new(Gmail::offline()));
                })
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn a_failed_bulk_action_puts_each_thread_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "b");
        press(cx, window, "cmd-a");
        press(cx, window, "#");
        assert!(cx.read(|cx| fax.read(cx).threads.is_empty()));
        // The offline account fails each request.
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads.iter().all(|t| !t.has_label("TRASH")));
            assert!(fax.notice.is_none(), "nothing to undo");
            assert_eq!(fax.status, "3 of 3 not changed: Demo mode has no network");
            assert!(fax.bulks.is_empty());
        });
    }

    #[gpui_kit::test]
    fn an_undo_while_a_bulk_action_runs_stops_its_requests(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, "a");
        press(cx, window, "cmd-a");
        press(cx, window, "e");
        // Undo before the first request goes. The threads come back at once.
        press(cx, window, "z");
        assert_eq!(cx.read(|cx| ids(fax.read(cx))), ["a", "b", "c"]);
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            // No request went, so none failed and none is undone.
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
            assert!(fax.bulks.is_empty());
            assert_eq!(fax.status, "");
        });
    }

    #[gpui_kit::test]
    fn a_range_goes_over_the_page_boundary_and_loads_no_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let all = names(0..60);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let data = all.iter().map(|id| fetched(id, "1", false)).collect();
                fax.set_listed(refs_of(&all), data, cx);
                fax.next_page = Some("p3".into());
                fax.select("t048", window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        for _ in 0..3 {
            press(cx, window, "shift-down");
        }
        // The first page ends at t049. "Older" has the second page.
        assert_eq!(selection(cx, &fax), names(48..52));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.selected.as_deref(), Some("t048"));
            assert!(!fax.loading.contains("t050"), "a range loads no bodies");
        });
        press(cx, window, "shift-k");
        assert_eq!(selection(cx, &fax), names(48..51));
        // ⌘A selects the loaded rows only, and the panel says so.
        press(cx, window, "cmd-a");
        assert_eq!(selection(cx, &fax).len(), 60);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("bulk-clear")).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_selection_survives_a_sync_and_clears_on_a_view_change(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.click_row("a", gpui_kit::Modifiers::command(), window, cx);
                fax.click_row("c", gpui_kit::Modifiers::command(), window, cx);
                // A sync where "a" left the view and "d" is new.
                fax.set_listed(
                    vec![listed("d", "1"), listed("b", "1"), listed("c", "2")],
                    vec![fetched("d", "1", true), fetched("c", "2", true)],
                    cx,
                );
                assert_eq!(fax.selection.len(), 1);
                assert!(fax.selection.contains("c"));
                // A Shift-click selects the range from the last toggled row.
                fax.click_row("d", gpui_kit::Modifiers::shift(), window, cx);
                assert_eq!(fax.selection.len(), 3);
                // A plain click opens a thread and clears the selection.
                fax.click_row("b", gpui_kit::Modifiers::default(), window, cx);
                assert!(fax.selection.is_empty());
                assert_eq!(fax.selected.as_deref(), Some("b"));
                fax.select_all(cx);
                fax.set_view(View::Label("L1".into()), cx);
                assert!(fax.selection.is_empty());
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn escape_closes_the_picker_then_clears_the_selection_then_leaves_a_search(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.set_view(View::Search("subject".into()), cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                let mut labeled = fetched("a", "1", true);
                labeled.thread.messages[0].label_ids.push("L1".into());
                fax.place(vec![labeled]);
            })
        })
        .unwrap();
        open(cx, window, "a");
        press(cx, window, "x");
        press(cx, window, "shift-j");
        press(cx, window, "l");
        // "Clients" (L1) is on "a" only. Enter adds it to "b", and again removes it from both.
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.threads[..2].iter().all(|t| t.has_label("L1")));
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Clients added to 1 conversation");
        });
        press(cx, window, "enter");
        cx.read(|cx| assert!(fax.read(cx).threads.iter().all(|t| !t.has_label("L1"))));
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.picker.is_none());
            assert_eq!(fax.selection.len(), 2);
        });
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.selection.is_empty());
            assert!(matches!(fax.view, View::Search(_)));
        });
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).view == View::Inbox));
    }

    #[gpui_kit::test]
    fn the_bulk_rules_hold_in_all_mail(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.set_view(View::All, cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                fax.act("a", super::Kind::Archive, window, cx);
                fax.select_all(cx);
                // Archive changes "b" and "c". All Mail keeps them.
                fax.bulk_act(super::Kind::Archive, window, cx);
                assert_eq!(ids(fax), ["a", "b", "c"]);
                assert!(fax.threads.iter().all(|t| !t.has_label("INBOX")));
                assert_eq!(fax.notice.as_ref().unwrap().text, "2 conversations archived");
                assert_eq!(fax.selection.len(), 3);
                // Now none is in the inbox: the panel has Archive off, and the key does nothing.
                let selected = fax.selected_threads();
                let choices = super::bulk::choices(&selected, true);
                assert!(choices.iter().any(|c| c.kind == Some(super::Kind::Archive) && c.off.is_some()));
                fax.bulk_act(super::Kind::MoveToInbox, window, cx);
                assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
                // Delete takes them out of All Mail and out of the selection.
                fax.bulk_act(super::Kind::Delete, window, cx);
                assert!(fax.threads.is_empty() && fax.selection.is_empty());
            })
        })
        .unwrap();
    }

    // ---- drafts ----

    fn demo_drafts(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<(crate::gmail::drafts::DraftRef, String)> {
        cx.run_until_parked();
        cx.read(|cx| fax.read(cx).demo_drafts_now())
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
    fn undo_send_holds_the_message_as_a_draft_and_brings_it_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
            })
        });
        let send = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(SharedString::from("compose-send"), cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        let reopen = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).notice.as_ref().and_then(|n| n.reopen));
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        send(cx);
        // The composer closes, the message is a draft, and nothing went out.
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        assert!(outbox(cx, &fax).is_empty());
        assert!(matches!(reopen(cx), Some(super::actions::Reopen::Undo(_))));

        // Undo: the message is back in the composer, with its draft.
        press(cx, window, "z");
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["ann@example.com"]);
        cx.executor().advance_clock(std::time::Duration::from_secs(11));
        cx.run_until_parked();
        assert!(outbox(cx, &fax).is_empty());
        assert_eq!(demo_drafts(cx, &fax).len(), 1);

        // At the end of the hold, the message goes. Demo mode has no network, so
        // the send fails, the draft stays, and Open brings the message back.
        send(cx);
        cx.executor().advance_clock(std::time::Duration::from_secs(9));
        cx.run_until_parked();
        assert!(outbox(cx, &fax).is_empty());
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(outbox(cx, &fax).len(), 1);
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        assert!(matches!(reopen(cx), Some(super::actions::Reopen::Open(_))));
        press(cx, window, "o");
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
    }

    /// Demo mode with the demo clock of Schedule Send at today 09:30 plus `seconds`.
    fn clock(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, seconds: i64) {
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_clock(seconds, cx)));
        cx.run_until_parked();
    }

    fn waiting(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<(String, crate::schedule::Ask)> {
        cx.read(|cx| {
            let (entry, ask) = fax.read(cx).scheduled.schedule.asked()?;
            Some((entry.draft.clone(), ask.clone()))
        })
    }

    #[gpui_kit::test]
    fn send_later_schedules_the_draft_and_sends_it_at_its_time(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        clock(cx, &fax, 0);
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        press(cx, window, "cmd-shift-enter");
        // The first choice is tomorrow at 08:00.
        press(cx, window, "enter");
        cx.run_until_parked();
        let entries = cx.read(|cx| fax.read(cx).scheduled.schedule.entries().to_vec());
        assert_eq!(entries.len(), 1);
        let tomorrow = 22 * 3600 + 30 * 60;
        let time = |at: i64| super::later::local(at).format("%H:%M").to_string();
        assert_eq!(time(entries[0].at), "08:00");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        assert_eq!(entries[0].draft, drafts[0].0.id);
        assert_eq!(entries[0].message, drafts[0].0.message_id);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none());
            let notice = fax.notice.as_ref().unwrap();
            assert_eq!(notice.text.to_string(), "Scheduled for Tomorrow, 08:00");
            assert_eq!(notice.reopen, Some(super::actions::Reopen::Unschedule));
            assert_eq!(fax.count(&View::Scheduled), 1);
        });

        // Not before its time.
        clock(cx, &fax, tomorrow - 1);
        assert!(outbox(cx, &fax).is_empty());
        // At its time, Fax reads the draft and sends it without its header. Demo mode
        // has no network: the send fails, the message stays a draft, and Fax asks.
        clock(cx, &fax, tomorrow);
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("To: ann@example.com\r\n"), "{}", sent[0]);
        assert!(!sent[0].contains("X-Fax-Draft"));
        let (draft, ask) = waiting(cx, &fax).unwrap();
        assert_eq!(draft, entries[0].draft);
        assert_eq!(ask, crate::schedule::Ask::Failed("Demo mode has no network".into()));
        // "Keep as draft".
        press(cx, window, "d");
        assert!(cx.read(|cx| fax.read(cx).scheduled.schedule.entries().is_empty()));
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        assert_eq!(outbox(cx, &fax).len(), 1);
    }

    #[gpui_kit::test]
    fn a_reply_goes_later_in_its_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        clock(cx, &fax, 0);
        let thread = cx.read(|cx| fax.read(cx).threads[0].id.clone());
        open(cx, window, &thread);
        press(cx, window, "r");
        input(cx, window, "Thanks, I will check.");
        press(cx, window, "cmd-shift-enter");
        assert!(cx.read(|cx| fax.read(cx).scheduled.covers()));
        press(cx, window, "down");
        press(cx, window, "enter");
        cx.run_until_parked();
        let entries = cx.read(|cx| fax.read(cx).scheduled.schedule.entries().to_vec());
        assert_eq!(entries.len(), 1);
        // The second choice is this afternoon at 13:00.
        assert_eq!(super::later::local(entries[0].at).format("%H:%M").to_string(), "13:00");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts[0].0.thread_id, thread);
        let saved = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1).message;
        assert!(saved.body.contains("Thanks, I will check."), "{}", saved.body);
        assert!(!cx.read(|cx| fax.read(cx).scheduled.covers()));
        assert!(outbox(cx, &fax).is_empty());
    }

    #[gpui_kit::test]
    fn a_scheduled_draft_that_changed_elsewhere_is_not_sent(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        clock(cx, &fax, 0);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_scheduled(cx);
                fax.demo_change_draft("r-later-1");
            })
        });
        clock(cx, &fax, 90 * 60);
        assert!(outbox(cx, &fax).is_empty());
        cx.read(|cx| {
            let fax = fax.read(cx);
            let notice = fax.notice.as_ref().unwrap();
            assert_eq!(notice.text.to_string(), super::scheduled::CHANGED);
            assert_eq!(notice.reopen, Some(super::actions::Reopen::Scheduled));
            let left: Vec<&str> = fax.scheduled.schedule.entries().iter().map(|e| e.draft.as_str()).collect();
            assert_eq!(left, ["r-later-2"]);
        });
        assert!(waiting(cx, &fax).is_none());
    }

    #[gpui_kit::test]
    fn a_late_message_asks_and_the_scheduled_view_acts(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        clock(cx, &fax, 0);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_scheduled(cx);
                fax.set_view(View::Scheduled, cx);
            })
        });
        // At a start or after a wake, 90 minutes after its time: Fax asks and sends nothing.
        clock(cx, &fax, 3 * 3600);
        assert!(outbox(cx, &fax).is_empty());
        assert_eq!(waiting(cx, &fax), Some(("r-later-1".into(), crate::schedule::Ask::Late)));
        // Other keys wait for the answer.
        press(cx, window, "c");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        // "Send now".
        press(cx, window, "s");
        cx.run_until_parked();
        assert_eq!(outbox(cx, &fax).len(), 1);
        assert!(outbox(cx, &fax)[0].contains("threadId: draft-later-1\r\n"));
        press(cx, window, "d");
        assert!(waiting(cx, &fax).is_none());
        // The other message: Enter cancels its schedule and opens it.
        press(cx, window, "enter");
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.scheduled.schedule.entries().is_empty());
            assert!(fax.compose.is_some());
            assert_eq!(fax.count(&View::Scheduled), 0);
        });
        assert_eq!(demo_drafts(cx, &fax).len(), 2);
    }

    #[gpui_kit::test]
    fn a_held_message_stays_when_its_save_needs_the_new_scope(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
                fax.demo_save_error(Some(oauth::NEW_PERMISSION));
            })
        });
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-send"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(10));
        cx.run_until_parked();
        // The composer closed for the hold. The message is only in its job, so the
        // failed save does not end the session, and Open brings the message back.
        let reopen = cx.read(|cx| fax.read(cx).notice.as_ref().and_then(|n| n.reopen));
        assert!(matches!(reopen, Some(super::actions::Reopen::Open(_))), "{reopen:?}");
        press(cx, window, "o");
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["ann@example.com"]);
    }

    #[gpui_kit::test]
    fn a_message_to_schedule_stays_when_its_save_needs_the_new_scope(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.demo_save_error(Some(oauth::NEW_PERMISSION));
            })
        });
        clock(cx, &fax, 0);
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        press(cx, window, "cmd-shift-enter");
        press(cx, window, "enter");
        cx.run_until_parked();
        // The composer closed. The message is only in its job, so the failed save
        // does not end the session. The job keeps the message, and Fax tries again.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.gmail.is_some());
            assert!(fax.status.starts_with("Not scheduled yet:"), "{}", fax.status);
            assert!(fax.status.ends_with("Fax tries again"), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn the_sync_dialog_gets_its_keys_over_the_scheduled_view(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        clock(cx, &fax, 0);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_scheduled(cx);
                fax.set_view(View::Scheduled, cx);
                fax.demo_smart_filters(cx);
                fax.demo_sync("remote", cx);
                // The cloud button in the sidebar opens the dialog in each view.
                fax.open_sync(cx);
            })
        });
        // Enter goes to the dialog, not to the highlighted scheduled message.
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none());
            assert_eq!(fax.scheduled.schedule.entries().len(), 2);
            assert!(matches!(fax.smart.sync.view, Some(super::smart_sync::SyncView::Review { .. })));
        });
    }

    #[gpui_kit::test]
    fn a_hold_that_the_app_did_not_finish_shows_at_the_start(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.drafts.held.add("r-1", 1);
                fax.unsent_at_start(cx);
            })
        });
        let notice = cx.read(|cx| fax.read(cx).notice.as_ref().map(|n| (n.text.to_string(), n.reopen)));
        assert_eq!(
            notice,
            Some(("A message was not sent. It is in Drafts".into(), Some(super::actions::Reopen::Drafts)))
        );
        assert!(cx.read(|cx| fax.read(cx).drafts.held.entries().is_empty()));
    }

    #[gpui_kit::test]
    fn a_discard_in_the_drafts_view_asks_and_deletes_the_draft(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(true, cx);
                fax.set_view(super::drafts::view(), cx);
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

    // ---- setup and Jev key ----

    fn jev_key(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<crate::config::KeySource> {
        cx.update(|cx| fax.read(cx).jev_key())
    }

    #[gpui_kit::test]
    fn cmd_comma_adds_and_removes_the_jev_key_in_demo_mode(cx: &mut TestAppContext) {
        use crate::config::KeySource;
        let (window, fax) = inbox(cx, true);
        assert_eq!(jev_key(cx, &fax), None);
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| window.input("ts_demo_0000", cx))
            .unwrap();
        press(cx, window, "enter");
        assert_eq!(jev_key(cx, &fax), Some(KeySource::Keychain));
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.setup.jev_is_open());
            assert_eq!(fax.status, "Jev key saved");
        });
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("jev-remove", cx)
        })
            .unwrap();
        assert_eq!(jev_key(cx, &fax), None);
        press(cx, window, "cmd-,");
        press(cx, window, "escape");
        cx.update(|cx| assert!(!fax.read(cx).setup.jev_is_open()));
    }

    #[gpui_kit::test]
    fn a_test_build_keeps_the_jev_key_out_of_the_keychain(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| window.input("ts_demo_0000", cx))
            .unwrap();
        press(cx, window, "enter");
        assert_eq!(jev_key(cx, &fax), None);
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(fax.status.starts_with("Key not saved"), "{}", fax.status);
            assert!(fax.setup.jev_is_open());
        });
    }

    #[gpui_kit::test]
    fn the_setup_screen_saves_no_file_in_a_test_build(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let mut fax = Fax::new(Err("No Google OAuth client".into()), None, window, cx);
                    fax.open_setup(window, cx);
                    fax
                })
            })
            .unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input("123-abc.apps.googleusercontent.com", cx);
        })
        .unwrap();
        press(cx, window, "tab");
        cx.update_window(window, |_, window, cx| window.input("demo-secret", cx))
            .unwrap();
        press(cx, window, "enter");
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(fax.config.is_err());
            assert!(fax.status.starts_with("Not saved: A test build"), "{}", fax.status);
        });
    }

    /// The GPUI parts of the thread view and the column of the mail page
    /// have the same left and right edges in each pane width: narrower than
    /// the column, equal to it, and wider. `main` of the mail page has
    /// `box-sizing: content-box` and is centered in the room left of its
    /// scrollbar.
    #[gpui_kit::test]
    fn the_mail_row_has_the_edges_of_the_mail_page(cx: &mut TestAppContext) {
        use gpui_kit::{
            Bounds, Context, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
            Window, WindowBounds, canvas, div, point, px, size,
        };

        use crate::mail_html::{COLUMN_PADDING, COLUMN_WIDTH, SCROLLBAR_WIDTH};

        struct Probe(Rc<RefCell<Option<Bounds<Pixels>>>>);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let seen = self.0.clone();
                div().flex().flex_col().size_full().child(super::mail_row(
                    super::mail_column().child(
                        canvas(move |bounds, _, _| *seen.borrow_mut() = Some(bounds), |_, _, _, _| {})
                            .w_full()
                            .h(px(1.)),
                    ),
                ))
            }
        }

        cx.update(gpui_kit::init);
        for pane in [600., 824., COLUMN_WIDTH + 2. * COLUMN_PADDING + SCROLLBAR_WIDTH, 1400.] {
            let seen = Rc::new(RefCell::new(None));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(pane), px(400.)),
                ))),
                ..Default::default()
            };
            let probe = seen.clone();
            let (window, _) = cx
                .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Probe(probe))))
                .unwrap();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            let bounds = seen.borrow().expect("the probe painted");

            let room = pane - SCROLLBAR_WIDTH;
            let outer = room.min(COLUMN_WIDTH + 2. * COLUMN_PADDING);
            let left = (room - outer) / 2. + COLUMN_PADDING;
            let right = left + outer - 2. * COLUMN_PADDING;
            assert_eq!(
                (f32::from(bounds.left()), f32::from(bounds.right())),
                (left, right),
                "pane {pane}"
            );
            cx.update_window(window, |_, window, _| window.remove_window())
                .unwrap();
        }
    }
}
