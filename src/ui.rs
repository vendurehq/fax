use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use chrono::Datelike;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::compose::{Composer, ComposerEvent, Outgoing, Recipient, Suggest};
use crate::signature::{self, Signature};
use crate::config::Config;
use crate::contacts::Contacts;
use crate::gmail::{Draft, Gmail, Label, Thread};
use crate::jev::{self, Category, Triage};
use crate::mail_html;
use crate::oauth::{self, Auth};
use crate::store::TriageCache;
use crate::theme::{self, Palette, palette};

pub mod scenes;

const SIDEBAR_WIDTH: Pixels = px(244.);
const LIST_WIDTH: Pixels = px(400.);
const HEADER_HEIGHT: Pixels = px(44.);
/// The border of the reply box and the side padding of its text area.
const REPLY_INSET: Pixels = px(11.);
/// Jev requests that run at the same time.
const TRIAGE_WORKERS: usize = 4;
const INBOX: &str = "INBOX";

#[derive(Clone, PartialEq)]
enum View {
    Inbox,
    Action,
    Rest,
    Category(Category),
    /// A Gmail label of the user, by label id.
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
    _signature_task: Task<()>,
    /// The window of the app. The signature renders in it.
    window: AnyWindowHandle,
    /// Shows the mail of the selected thread. `None` until a thread opens,
    /// and where no native web view exists, such as in tests.
    web: Option<Entity<WebView>>,
    /// Remote images of the selected thread load.
    images: bool,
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
            _signature_task: Task::ready(()),
            window: window.window_handle(),
            web: None,
            images: false,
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
        self.sync(cx);
        self.load_composer_data(gmail, cx);
    }

    /// Load the signature and the address book. They are slow and only
    /// help the composer, so they load apart from the sync.
    fn load_composer_data(&mut self, gmail: Arc<Gmail>, cx: &mut Context<Self>) {
        let signature_gmail = gmail.clone();
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { signature_gmail.signature() })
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

        let contacts = self.contacts.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let me = gmail.profile_email()?;
                    anyhow::Ok(Contacts::from_headers(gmail.sent_recipients()?, &me))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(loaded) => {
                    contacts.set(loaded).ok();
                }
                Err(error) => this.set_status(format!("No contacts: {error}"), cx),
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
        }
        self.gmail = None;
        self.me.clear();
        self.user_labels.clear();
        self.view = View::Inbox;
        self.threads.clear();
        self.triage.clear();
        self.selected = None;
        self.contacts = Rc::default();
        self.signature = None;
        self.set_status("", cx);
    }

    fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    // ---- sync and triage ----

    fn sync(&mut self, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this, cx| {
            let fetch_source = source.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let me = first_sync.then(|| gmail.profile_email()).transpose()?;
                    let fax_labels: Vec<String> = Category::ALL.iter().map(|c| c.label()).collect();
                    let labels = gmail.labels(&fax_labels)?;
                    anyhow::Ok((me, labels, gmail.threads(&fetch_source)?))
                })
                .await;
            this.update(cx, |this, cx| {
                this.syncing = false;
                match result {
                    Ok((me, labels, threads)) => {
                        if let Some(me) = me {
                            this.me = me;
                        }
                        this.set_labels(labels);
                        // The user changed the view while the request ran.
                        if this.view.source() != source {
                            return this.sync(cx);
                        }
                        this.loaded = source;
                        this.set_threads(threads, cx);
                    }
                    Err(error) if error.to_string().contains("Sign in again") => {
                        this.sign_out(cx);
                        this.set_status(error.to_string(), cx);
                    }
                    Err(error) => this.set_status(error.to_string(), cx),
                }
            })
            .ok();
        })
        .detach();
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
        {
            self.view = View::Inbox;
        }
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        if self.view.source() != self.loaded {
            self.threads.clear();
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
            View::Label(id) => self
                .label(id)
                .map(|label| label.name.clone().into())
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
        let jobs: Vec<Thread> = self
            .threads
            .iter()
            .filter(|t| !self.triage.contains_key(&t.id) && !self.queued.contains(&t.id))
            .cloned()
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.queued.extend(jobs.iter().map(|t| t.id.clone()));

        for chunk in jobs.chunks(jobs.len().div_ceil(TRIAGE_WORKERS)) {
            let chunk = chunk.to_vec();
            let (gmail, api_key) = (gmail.clone(), api_key.clone());
            let (me, labels) = (self.me.clone(), self.labels.clone());
            cx.spawn(async move |this, cx| {
                for thread in chunk {
                    let (gmail, api_key) = (gmail.clone(), api_key.clone());
                    let (me, labels) = (me.clone(), labels.clone());
                    let job = thread.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { triage_thread(&gmail, &api_key, &me, &labels, &job) })
                        .await;
                    let alive = this.update(cx, |this, cx| this.triaged(&thread, result, cx));
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn triaged(&mut self, thread: &Thread, result: Result<Triage>, cx: &mut Context<Self>) {
        self.queued.remove(&thread.id);
        match result {
            Ok(triage) => {
                self.cache.insert(&thread.id, &thread.last().id, triage);
                self.cache.save();
                // The thread can leave the list while Jev works.
                if self.threads.iter().any(|t| t.id == thread.id) {
                    self.triage.insert(thread.id.clone(), triage);
                }
                cx.notify();
            }
            Err(error) => self.set_status(format!("Jev: {error}"), cx),
        }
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
        if self.web.is_none() {
            self.web = WebView::build(mail_web_view(), window, cx)
                .ok()
                .map(|web| cx.new(|_| web));
        }
        self.load_mail(cx);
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

    /// Put the selected thread into the web view.
    fn load_mail(&self, cx: &App) {
        if let (Some(web), Some(thread)) = (&self.web, self.selected_thread()) {
            let page = mail_html::document(thread, self.images, short_date);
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

    fn archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.modify(&id, Vec::new(), vec![INBOX.into()], cx);
        // Under a label, an archived thread keeps its place in the list.
        if self.loaded != INBOX {
            if let Some(thread) = self.threads.iter_mut().find(|t| t.id == id) {
                for message in &mut thread.messages {
                    message.label_ids.retain(|label| label != INBOX);
                }
            }
            return cx.notify();
        }
        // Select the neighbour first, so that the list keeps its place.
        self.step(1, window, cx);
        if self.selected.as_ref() == Some(&id) {
            self.step(-1, window, cx);
        }
        if self.selected.as_ref() == Some(&id) {
            self.selected = None;
        }
        self.threads.retain(|thread| thread.id != id);
        self.triage.remove(&id);
        cx.notify();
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
            let result = cx
                .background_executor()
                .spawn(async move { gmail.modify_thread(&id, &add, &remove) })
                .await;
            if let Err(error) = result {
                this.update(cx, |this, cx| this.set_status(error.to_string(), cx))
                    .ok();
            }
        })
        .detach();
    }

    // ---- sending ----

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.reply.read(cx).value().to_string();
        let (Some(thread), false) = (self.selected_thread().cloned(), body.trim().is_empty())
        else {
            return;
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
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        self.focus.focus(window, cx);
        self.send(to, subject, body, Some(thread), cx);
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
                        this.set_status(format!("Not sent: {error}"), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn send(
        &mut self,
        to: String,
        subject: String,
        body: String,
        reply_to: Option<Thread>,
        cx: &mut Context<Self>,
    ) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.set_status("Sending…", cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let draft = Draft {
                        to: std::slice::from_ref(&to),
                        cc: &[],
                        bcc: &[],
                        subject: &subject,
                        body: &body,
                        html: None,
                        reply_to: reply_to.as_ref().map(|thread| thread.last()),
                    };
                    gmail.send(&draft, reply_to.as_ref().map(|thread| thread.id.as_str()))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.set_status("Sent", cx);
                    this.sync(cx);
                }
                Err(error) => this.set_status(format!("Not sent: {error}"), cx),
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
        if key == "escape" {
            return self.escape(window, cx);
        }
        // Single letters are shortcuts only while no text field has the focus.
        if !self.focus.is_focused(window) || modifiers.modified() || self.gmail.is_none() {
            return;
        }
        match key {
            "j" | "down" => self.step(1, window, cx),
            "k" | "up" => self.step(-1, window, cx),
            "e" => self.archive(window, cx),
            "c" => self.open_compose(window, cx),
            "r" if self.selected.is_some() => {
                self.reply.update(cx, |reply, cx| reply.focus(window, cx));
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }
}

/// Ask Jev about the newest message, then make the Gmail labels match:
/// one `Fax/*` label for mail that needs no action, none for mail that does.
fn triage_thread(
    gmail: &Gmail,
    api_key: &str,
    me: &str,
    labels: &HashMap<String, String>,
    thread: &Thread,
) -> Result<Triage> {
    let triage = jev::triage(api_key, me, thread.last())?;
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
    gmail.modify_thread(&thread.id, &add, &remove)?;
    Ok(triage)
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

fn icon_button(id: &'static str, name: &str, p: Palette) -> Stateful<Div> {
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
                    .child(group_icon(*group, p))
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
            .when(selected, |row| row.bg(p.selected))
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
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(short_date(last.date)),
                    ),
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
                    .children(triage_pill(category, p)),
            )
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
                )
                .child(
                    icon_button("archive", "archive", p)
                        .on_click(cx.listener(|this, _, window, cx| this.archive(window, cx))),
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
            let visible = self.selected_thread().is_some() && self.compose.is_none();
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
    use crate::gmail::{Gmail, Label, Message, Thread};
    use crate::jev::{Category, Triage};
    use crate::oauth::Auth;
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
}
