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

// Keep this list sorted by module name.
mod actions;
pub(crate) mod attach;
mod attach_preview;
mod bulk;
mod context_menu;
mod drafts;
mod edit_keys;
mod external;
mod feedback;
mod files;
mod filter_list;
mod fold;
mod history_sync;
pub(crate) mod from;
mod images;
mod inbox_zero;
mod instant;
mod invite;
mod label_edit;
mod labels;
mod local_mail;
pub(crate) mod later;
mod local_search;
mod notify;
mod offline;
mod outbox;
mod palette;
mod poll;
mod profile;
mod reply_box;
mod respond;
pub mod scenes;
mod scheduled;
mod search;
mod select;
mod settings;
mod setup;
mod setup_file;
pub(crate) mod signatures;
mod smart;
mod smart_log;
mod smart_sync;
mod sound;
pub(crate) mod templates;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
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
    /// Inbox threads after the first page. Jev does not sort them.
    Older,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Action => "Action required",
            Group::Rest => "Everything else",
            Group::Unsorted => "Unsorted",
            Group::Category(category) => category.name(),
            Group::Older => "Older",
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
    /// A link filled this message, and the user has not edited it.
    unmodified_link: bool,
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
    /// The ticket of the local mail store for the piece that loads. See `local_mail`.
    ticket: u64,
    /// The history sync. See `history_sync`.
    history: history_sync::Pass,
    /// Background work waits while the view loads.
    _hold: Hold,
}

impl Run {
    /// One line on stderr. It has counts, a label id and times only, never mail content.
    fn report(&self, outcome: &str) {
        eprintln!(
            "fax: sync view={} path={} page={} listed={} fetched={} {} total={:.2}s outcome={outcome}",
            self.source,
            if self.history.start.is_some() { "history" } else { "list" },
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
    /// The reply box shows below the thread. See `reply_box`.
    reply_open: bool,
    /// The next parts of the reply box go into the composer (`⌘⇧P`), not out.
    reply_move: bool,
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
    /// The template picker of the reply box.
    templates: Option<templates::Picker>,
    signatures: signatures::State,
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
    /// The thread that shows the original colors of its HTML mail on a dark
    /// page. See `images.rs`.
    original_colors: Option<String>,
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
    /// The setup screen and the Jev key.
    setup: setup::Setup,
    /// The settings page (`⌘,`), or `None`. See `settings`.
    settings: Option<settings::Page>,
    /// The attachments of the open thread.
    files: files::Files,
    /// The open and closed messages of each thread that opened.
    folds: fold::Folds,
    updates: update::Updates,
    /// Demo mode: all fixture threads. A view shows those that have its label.
    fixture: Option<Vec<Thread>>,
    /// A scene shows the hover actions of this row. A capture has no pointer.
    hovered: Option<String>,
    /// The menu of a right click on a row. See `context_menu`.
    context_menu: Option<context_menu::Menu>,
    /// Demo mode: the messages that the app would send. See `record`.
    outbox: Vec<String>,
    drafts: drafts::Drafts,
    scheduled: scheduled::Scheduled,
    /// The check for new mail. See `poll`.
    poll: poll::Poll,
    /// The threads with bodies on disk. See `local_mail`.
    local: local_mail::LocalMail,
    /// The base of the history sync. See `history_sync`.
    history: history_sync::History,
    /// Notifications for new mail and the Dock badge. See `notify`.
    notify: notify::Notify,
    /// The last sync of the inbox listed no thread. See `inbox_zero`.
    inbox_zero: bool,
    /// The changes that wait for a connection. See `offline`.
    offline: offline::Offline,
    /// The messages that wait for a connection. See `outbox`.
    unsent: outbox::Outbox,
    /// The IMAP signal for new mail. See `instant`.
    instant: instant::Instant,
    /// The invite cards. See `invite`.
    invites: invite::Invites,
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
                    EditorEvent::Output(parts) if std::mem::take(&mut this.reply_move) => {
                        this.move_reply(parts.clone(), window, cx);
                    }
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
                    EditorEvent::Templates => this.open_reply_templates(window, cx),
                    EditorEvent::Signatures => this.toggle_reply_signatures(window, cx),
                    EditorEvent::Body(body) => this.reply_template_body(body.clone()),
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
            cx.observe_self(|this, _| this.update_badge()),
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
            reply_open: false,
            reply_move: false,
            compose: None,
            contacts: Rc::default(),
            signature: None,
            aliases: Vec::new(),
            reply_from: None,
            reply_picker: None,
            templates: None,
            signatures: Default::default(),
            web: None,
            page: Rc::default(),
            images: true,
            show_images: true,
            original_colors: None,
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
            settings: None,
            files: files::Files::default(),
            folds: fold::Folds::default(),
            updates: update::Updates::default(),
            fixture: None,
            hovered: None,
            context_menu: None,
            outbox: Vec::new(),
            drafts: drafts::Drafts::default(),
            scheduled: scheduled::Scheduled::default(),
            poll: poll::Poll::new(window.is_window_active()),
            local: local_mail::LocalMail::default(),
            history: history_sync::History::default(),
            notify: notify::Notify::default(),
            inbox_zero: false,
            offline: offline::Offline::default(),
            unsent: outbox::Outbox::default(),
            instant: instant::Instant::default(),
            invites: invite::Invites::default(),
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
        self.open_local_mail(cx);
        self.show_stored(cx);
        self.load_queue(cx);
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
        self.notify = notify::Notify::load();
        self.drafts.held = crate::hold::Records::load();
        cx.set_global(crate::templates::Templates::load());
        cx.set_global(crate::signatures::Signatures::load());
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
        let signature = self.reply_signature(cx);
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
        // Background work of the session sends no more requests.
        if let Some(gmail) = &self.gmail {
            gmail.stop();
        }
        // The local mail belongs to the account.
        if let Err(error) = self.end_local_mail(self.config.is_ok() && end == SessionEnd::SignOut) {
            eprintln!("fax: local mail not deleted: {error}");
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
        self.stop_instant();
        self.invites = invite::Invites::default();
        self.notify.forget();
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
        self.history = history_sync::History::default();
        self.offline = offline::Offline::default();
        self.unsent = outbox::Outbox::default();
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
            self.sync_ended(true);
            return self.set_status("Demo data", cx);
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let size = self.listed.len().clamp(gmail::PAGE_SIZE, gmail::MAX_RESULTS);
        self.start_run(None, size, cx);
        self.set_status("Syncing…", cx);
        self.load_labels(gmail, cx);
        self.sync_requests(cx);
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
            ticket: self.ticket(),
            history: history_sync::Pass::default(),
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
                    self.account_known(cx);
                    self.load_queue(cx);
                    self.start_instant(cx);
                    self.check_calendar_scope(cx);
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
        let tail: Option<Vec<ThreadRef>> = {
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
                .map(|at| at + 1);
            start.map(|start| {
                self.listed[start..]
                    .iter()
                    .filter(|r| !ids.contains(r.id.as_str()))
                    .cloned()
                    .collect()
            })
        };
        // The new list has no thread of the old list, so threads can lie between them.
        // The list goes on from the new list and its token.
        let Some(tail) = tail else {
            self.next_page = next;
            return top;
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
        let ticket = self.ticket();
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
        run.ticket = ticket;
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
                Some(active) if active.id == run => this.request_list(cx),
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
        if let Some(plan) = self.run.as_mut().and_then(|run| run.history.plan.as_mut()) {
            plan.gone.extend(gone.iter().cloned());
        }
        self.drop_gone(&gone);
        // A body fetch that runs can hold older data than the piece.
        if fetched.iter().any(|f| self.loading.contains(&f.thread.id)) {
            self.epoch += 1;
        }
        if let Some(ticket) = self.run.as_ref().map(|run| run.ticket) {
            self.keep_on_disk(&fetched, ticket);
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
        if error.is_none() && self.settle_history(cx) {
            return;
        }
        let Some(run) = self.run.take() else {
            return;
        };
        self.sync_ended(error.is_none());
        run.report(if error.is_some() { "failed" } else { "done" });
        if error.is_none() {
            if !run.fill {
                if run.page.is_none() {
                    self.history_done(&run.history.known);
                }
                self.save_list(run.ticket);
                let now = chrono::Local::now().format("%H:%M");
                self.set_status(format!("Synced {now}"), cx);
                self.inbox_synced(run.page.is_none(), cx);
                self.start_caching(cx);
                self.replay(cx);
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

    /// Gmail no longer has these threads. They leave the list, the memory and the
    /// local store, and a fetch that began before cannot put one back on disk. The
    /// caller calls `set_threads`, which closes an open one.
    fn drop_gone(&mut self, ids: &[String]) {
        self.listed.retain(|r| !ids.contains(&r.id));
        self.threads.retain(|t| !ids.contains(&t.id));
        for id in ids {
            self.meta.remove(id);
            self.store.remove(id);
            self.thrown_on_disk(id);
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
        self.stop_caching();
        self.stash();
        self.reset_list();
        self.selected = None;
        self.next_page = None;
        self.history.base = None;
        self.loaded = self.view.source();
        let at = self
            .lists
            .iter()
            .position(|(source, _)| *source == self.loaded);
        // A view that the session did not open yet shows its stored list.
        if at.is_none() && !self.me.is_empty() {
            let me = self.me.clone();
            self.show_from_disk(&me, cx);
            return self.sync(cx);
        }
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
        self.settings = None;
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

    /// The count after the title of the list. Each view but the inbox has one group
    /// and no header row, so its count is here.
    fn list_count(&self) -> Option<usize> {
        if self.view == View::Inbox {
            return None;
        }
        Some(self.rows().len()).filter(|count| *count > 0)
    }

    fn set_threads(&mut self, threads: Vec<Thread>, cx: &mut Context<Self>) {
        self.threads = self.overlay(threads);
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
        let answer = result.as_ref().ok().map(|asked| asked.triage);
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
        self.jev_answered(&thread.id, &thread.last().id, answer, cx);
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
        // A view that is not an inbox view has one group. The header of the list
        // shows its title and its count, so it has no header row.
        if let View::Label(_) | View::All | View::Search(_) = self.view {
            return listed.map(|(at, index)| Row::Thread(at, index)).collect();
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
            // A view with one group shows no header row. The header of the list
            // shows its title and its count.
            View::Action => return action,
            View::Rest => return rest,
            View::Category(category) => {
                rest.retain(|row| {
                    matches!(row, Row::Thread(_, Some(index))
                        if self.triage[&self.threads[*index].id].category == category)
                });
                return rest;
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
                return matches;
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
        self.end_preview(cx);
        self.selected = Some(id.to_string());
        self.open_from_disk(id);
        self.images = self.show_images;
        self.reply_open = false;
        self.reply_from = None;
        self.reply_picker = None;
        self.close_reply_signatures();
        let signature = self.reply_signature(cx);
        self.reply
            .update(cx, |reply, cx| reply.reset(signature, window, cx));
        self.reply_files = attach::FileList::default();
        self.quotes_loaded(id, cx);
        if self.web.is_none() {
            let weak = cx.weak_entity();
            let async_cx = window.to_async(cx);
            // The handler runs on the main thread, outside of GPUI updates.
            // Each handler checks the token of the page and ignores other URLs.
            let on_link = move |url: String, command: bool| {
                let weak = weak.clone();
                async_cx
                    .spawn(async move |cx| {
                        weak.update_in(cx, |this, window, cx| {
                            this.file_link(&url, command, window, cx);
                            this.mail_link(&url, command, window, cx);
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
        self.load_invite(cx);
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
        let (epoch, ticket, session) = (self.epoch, self.ticket(), gmail.clone());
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
            this.update(cx, |this, cx| this.take_thread(&session, ticket, id, epoch, result, cx))
                .ok();
        })
        .detach();
        true
    }

    /// Take the answer of `load_thread`. An answer for the account before a sign-out
    /// changes nothing.
    fn take_thread(
        &mut self,
        session: &Arc<Gmail>,
        ticket: u64,
        id: String,
        epoch: u64,
        result: Result<Option<Fetched>>,
        cx: &mut Context<Self>,
    ) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        match result {
            Ok(Some(fetched)) => {
                self.keep_on_disk(std::slice::from_ref(&fetched), ticket);
                self.thread_loaded(fetched, epoch, cx);
            }
            Ok(None) => {
                self.loading.remove(&id);
                self.drop_gone(&[id]);
                let threads = std::mem::take(&mut self.threads);
                self.set_threads(threads, cx);
            }
            Err(error) => {
                self.loading.remove(&id);
                self.set_status(format!("Not loaded: {error}"), cx);
            }
        }
    }

    /// Take the bodies of a thread. `epoch` is the one in which the fetch began. A sync
    /// that finished since then can have newer messages and labels. It reloads the thread
    /// when the thread still has no bodies, unless the answer is not older than the list.
    fn thread_loaded(&mut self, fetched: Fetched, epoch: u64, cx: &mut Context<Self>) {
        self.loading.remove(&fetched.thread.id);
        if epoch != self.epoch && !self.not_older(&fetched) {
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
        // A queued change shows until Gmail has it.
        self.offline.overlay_one(&mut thread);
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
            self.load_invite(cx);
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
        // The draft of the open reply box is in the box, not in the page.
        let shown = thread.zip(self.hidden_draft()).and_then(|(t, id)| reply_box::without(t, &id));
        let thread = shown.as_ref().or(thread);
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
            original_colors: thread.is_some_and(|t| self.original_colors(t)),
            end_row: !self.reply_open,
        };
        if let (Some(web), Some(thread)) = (&self.web, thread) {
            let images = self.remote_images(thread);
            let page = if self.partial(&thread.id) {
                // The local mail store can give the bodies of some messages.
                let mut loading = thread.clone();
                for message in &mut loading.messages {
                    if message.body.is_empty() && message.html.is_none() {
                        message.body = "Loading…".into();
                    }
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
        if self.queue_change(id, &Change { add: add.clone(), remove: remove.clone() }, cx) {
            return;
        }
        // Demo mode has no configuration. It keeps the change in the
        // fixture data and shows no network error.
        if self.config.is_err() {
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let id = id.to_string();
        let session = gmail.clone();
        cx.spawn(async move |this, cx| {
            let job = (id.clone(), add.clone(), remove.clone());
            let result = cx
                .background_executor()
                .spawn(async move { gmail.modify_thread(&job.0, &job.1, &job.2) })
                .await;
            this.update(cx, |this, cx| this.modified(&session, &id, &Change { add, remove }, result, cx))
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
        let (Some(thread), Some(original), false) =
            (self.selected_thread().cloned(), self.reply_original(), parts.empty)
        else {
            return None;
        };
        let quote = self.reply.read(cx).quote().cloned();
        self.end_chip_preview_of(attach_preview::Owner::Reply, cx);
        let files = self.reply_files.take();
        let reply = drafts::reply_message(
            &original,
            &self.my_addresses(),
            self.reply_alias(&original),
            parts,
            quote.as_ref(),
            files,
        );
        // The reply box closes at a send. Undo opens it again.
        self.reset_reply(window, cx);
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
            ComposerEvent::Close => {
                if this.compose.as_ref().is_some_and(|compose| compose.unmodified_link) {
                    this.discard_composer(cx);
                    this.focus.focus(window, cx);
                } else {
                    this.close_composer(cx);
                }
            }
            ComposerEvent::Changed => {
                if let Some(compose) = this.compose.as_mut() {
                    compose.unmodified_link = false;
                }
                this.composer_changed(cx);
            }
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
            ComposerEvent::Preview(index) => {
                this.preview_chip(attach_preview::Owner::Compose, *index, cx)
            }
        });
        let job = self.composer_job(view.clone());
        self.compose = Some(Compose {
            view: view.clone(),
            unmodified_link: false,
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

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.setup_file_key(event, window, cx) {
            return;
        }
        if self.context_menu_key(key, window, cx) {
            return cx.stop_propagation();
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
        // The keys of the reply box open it first.
        if modifiers.platform && modifiers.shift && key == "a" && self.compose.is_none() && self.settings.is_none() {
            self.open_reply(window, cx);
            return self.attach_to_reply(window, cx);
        }
        if modifiers.platform && !modifiers.shift && !modifiers.alt && key == "y" && self.compose.is_none() && self.files.picker.is_none() && self.settings.is_none() {
            self.preview_reply_files(window, cx);
            return cx.stop_propagation();
        }
        if modifiers.platform && modifiers.shift && key == "f" && self.compose.is_none() && self.selected.is_some() && self.settings.is_none() {
            if self.aliases.len() > 1 {
                self.open_reply(window, cx);
            }
            self.toggle_reply_from(window, cx);
            return cx.stop_propagation();
        }
        if modifiers.platform && modifiers.shift && key == "p" && self.reply_open && self.settings.is_none() {
            self.move_reply_out(cx);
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
        // While the mail view has the keys, `⌘A` goes to the Edit menu.
        if modifiers.platform && key == "a" && self.focus.is_focused(window) && !self.mail_has_keys(cx) && self.gmail.is_some() && self.settings.is_none() {
            self.select_all(cx);
            return cx.stop_propagation();
        }
        // Single letters are shortcuts only while no text field has the focus. GPUI
        // reports a shifted symbol as the symbol without shift, on each layout: `#`
        // is shift-3 on a US keyboard and a key of its own on a German one. The
        // settings page covers the list and the thread, so their keys do nothing.
        let other = modifiers.control || modifiers.alt || modifiers.platform || modifiers.function;
        if !self.focus.is_focused(window) || other || self.gmail.is_none() || self.settings.is_some() {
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
            if self.unsent.view.is_some() {
                self.outbox_key(key, window, cx);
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
        if modifiers.shift && self.invite_key(key, window, cx) {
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
            ("r", false, Some(_)) => self.open_reply(window, cx),
            ("a", false, Some(_)) => self.respond(Respond::ReplyAll, None, window, cx),
            ("f", false, Some(_)) => self.respond(Respond::Forward, None, window, cx),
            ("l", false, Some(_)) => self.open_labels(window, cx),
            ("m", false, Some(_)) => self.open_more_like_this(cx),
            ("m", true, _) => self.edit_view_filter(window, cx),
            ("h", true, _) => self.open_log(cx),
            ("y", true, _) => self.open_sync(cx),
            ("o", true, _) => self.open_outbox(cx),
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
    /// then closes the reply box, then leaves a text field. On the list, it clears the selection, and then, in the
    /// results of a search, it goes back to the view before the search.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_context_menu(cx) {
            return;
        }
        if self.palette.is_open() {
            return self.close_palette(window, cx);
        }
        if self.feedback.is_open() {
            return self.close_feedback(window, cx);
        }
        if self.close_later(window, cx) || self.escape_templates(window, cx) {
            return;
        }
        if self.discard_asked() {
            return self.cancel_discard(cx);
        }
        if self.setup_file_is_open() {
            return self.close_setup_file(window, cx);
        }
        if self.close_signature_editor(window, cx) {
            return;
        }
        if self.settings.is_some() {
            return self.close_settings(window, cx);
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
        if self.unsent.view.is_some() {
            return self.close_outbox(window, cx);
        }
        if self.close_invite_note(window, cx) {
            return;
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
        if self.files.picker.is_some() || self.files.preview.is_some() {
            return self.escape_files(window, cx);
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
        if self.reply_open && self.reply.read(cx).focus_handle(cx).contains_focused(window, cx) {
            return self.close_reply_box(window, cx);
        }
        self.focus.focus(window, cx);
    }

    /// A dialog covers the mail. The web views hide, and `⌘K` does not open the
    /// palette. Add each new dialog here.
    fn dialog_open(&self) -> bool {
        self.palette.is_open()
            || self.feedback.is_open()
            || self.picker.is_some()
            || self.files.picker.is_some()
            || self.label_edit.is_some()
            || self.filter_list.is_some()
            || self.smart.covers()
            || self.setup_file_is_open()
            || self.signature_editor_open()
            || self.scheduled.covers()
            || self.templates.is_some()
            || self.unsent.view.is_some()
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

fn open_mail_link_outside(url: &str) -> bool {
    let external = ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme));
    // In a capture, the browser would take the focus.
    if external && !cfg!(test) && !crate::focus_guard::in_capture() {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    external
}

fn navigate_mail(url: String, page: &str, on_link: impl FnOnce(String)) -> bool {
    // A mail cannot invoke an action through the app URL handler.
    if external::handles(&url) {
        return false;
    }
    if url.starts_with("fax-attachment:") || url.starts_with("fax:") {
        on_link(url);
        return false;
    }
    // A link or refresh in a mail cannot load a different page.
    !open_mail_link_outside(&url) && own_page(&url, page)
}

fn mail_web_view(
    page: Rc<RefCell<String>>,
    on_link: impl Fn(String, bool) + 'static,
) -> WebViewBuilder<'static> {
    WebViewBuilder::new()
        .with_javascript_disabled()
        // A store that is not saved: an image host gets no cookie of an
        // earlier session, and none of the editor.
        .with_incognito(true)
        .with_navigation_handler(move |url| {
            navigate_mail(url, &page.borrow(), |url| {
                // The page has no script, so the modifiers come from AppKit.
                on_link(url, crate::quick_look::command_down());
            })
        })
        .with_new_window_req_handler(|url, _| {
            open_mail_link_outside(&url);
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
        Group::Older => icon("clock-arrow-down", p.text_tertiary).into_any_element(),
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
        let status = if external::is_status(&self.status) {
            self.status.clone().into_any_element()
        } else if !self.queued.is_empty() {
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
            .children(self.render_offline(p))
            .children(self.render_outbox_line(p, cx))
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
                        icon_button("settings-open", "settings", p).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_settings(window, cx);
                            },
                        )),
                        "Settings",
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
                        icon_button("sign-out", "log-out", p).on_click(cx.listener(|this, _, _, cx| {
                            if this.confirm_drop(cx) {
                                this.sign_out(cx);
                            }
                        })),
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
                    .child(group_icon(*group, p))
                    .child(group.title())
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
        // Over the star, the paperclip, the date and the pill, which hide while the
        // pointer is on the row.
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
            .on_mouse_down(MouseButton::Right, {
                let id = id.clone();
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_context_menu(&id, event.position, window, cx)
                })
            })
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
                        line.child(hide_on_hover(
                            div().flex_none().child(icon("star-fill", p.yellow).size(px(12.))),
                        ))
                    })
                    .when(thread.has_attachment(), |line| {
                        line.child(hide_on_hover(
                            div()
                                .flex_none()
                                .child(icon("paperclip", p.text_tertiary).size(px(12.))),
                        ))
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
        if rows.is_empty() && self.shows_inbox_zero() {
            return column.child(inbox_zero::render(p));
        }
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
                .children(self.colors_button(thread, p, cx))
                .child(with_tip(
                    icon_button("reply", "reply", p).on_click(cx.listener(
                        |this, event: &ClickEvent, window, cx| {
                            let command = event.modifiers().platform;
                            this.answer(Respond::Reply, None, command, window, cx);
                        },
                    )),
                    "Reply",
                    "R",
                ).test_support())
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
                )
                .children(self.render_invite(thread, p, cx)),
        ))
        // The web view scrolls the mail itself. A native view cannot be
        // clipped, so it must not sit inside a GPUI scroll area.
        .child(div().flex_1().min_h_0().children(self.web.clone()))
        // A rule ends the mail, and a gap keeps the reply box away from the
        // last visible line of the web view. The box shows after Reply only.
        .when(self.reply_open, |pane| pane.child(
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
                                    .child(templates::button("reply-templates-button", p).on_click(
                                        cx.listener(|this, _, window, cx| this.open_reply_templates(window, cx)),
                                    ))
                                    .child(signatures::button("reply-signature-button", p).on_click(
                                        cx.listener(|this, _, window, cx| this.toggle_reply_signatures(window, cx)),
                                    ))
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
                            .children(reply_from_list)
                            .children(self.render_reply_signatures(p, cx)),
                    ),
                )),
        ))
    }
}

impl Render for Fax {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A composer that closed after its save leaves no focus: the keys go to the list.
        if self.compose.is_none() && window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        self.guard_chip_preview(cx);
        let p = palette(cx);
        // The native web view draws above all GPUI content, so hide it
        // when no thread is open and while the composer covers the window.
        let visible =
            self.selected_thread().is_some()
                && self.compose.is_none()
                && !self.dialog_open()
                && self.settings.is_none()
                && self.view != View::Scheduled
                && self.selection.is_empty();
        if let Some(web) = &self.web {
            web.update(cx, |web, _| if visible { web.show() } else { web.hide() });
        }
        self.reply
            .update(cx, |reply, cx| reply.set_visible(visible && self.reply_open, cx));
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
            // Signed out, the page takes the place of the welcome screen.
            let page = self.render_settings(p, cx).map(|page| {
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(div().h(px(40.)).flex_none().window_control_area(WindowControlArea::Drag))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .mx_2()
                            .mb_2()
                            .rounded(theme::RADIUS_12)
                            .border_1()
                            .border_color(p.border)
                            .bg(p.panel)
                            .overflow_hidden()
                            .child(page),
                    )
            });
            return root
                .child(page.unwrap_or_else(|| self.render_welcome(p, cx)))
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
                    .map(|panel| match self.render_settings(p, cx) {
                        Some(page) => panel.child(page),
                        None => panel.child(self.render_list(p, cx)).child(self.render_detail(p, cx)),
                    }),
            )
            .children(self.render_notice(p, cx))
            .children(self.render_discard_prompt(p, cx))
            .children(self.render_labels(p, cx))
            .children(self.render_palette(p, cx))
            .children(self.render_files(p, cx))
            .children(self.render_smart_picker(p, cx))
            .children(self.render_smart_editor(p, cx))
            .children(self.render_log(p, cx))
            .children(self.render_outbox(p, cx))
            .children(self.render_sync(p, cx))
            .children(self.render_setup_file(p, cx))
            .children(self.render_signature_editor(p, cx))
            .children(self.render_label_dialog(p, cx))
            .children(self.render_filters(p, cx))
            .children(self.render_late(p, cx))
            .children(self.render_later(p, cx))
            .children(self.render_templates(p, cx))
            .children(self.render_feedback(p, cx))
            .children(self.render_context_menu(window, p, cx))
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

