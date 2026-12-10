//! Schedule Send in the app: the picker of the reply box and of a new time, the
//! checks of the time, the send of a due message, the Scheduled view, the question
//! about a late message and the notices. The rules and the record are in
//! `crate::schedule`.
//!
//! Fax checks the time each `schedule::CHECK` seconds or sooner while a message is
//! scheduled. It does not keep the Mac awake and does not wake it. After a wake, the
//! next check sees the time of the clock. Fax has no helper that runs after it quits.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::{Reopen, key_hint};
use super::later::{self, Picker};
use super::{Fax, View, drafts, empty_state, icon};
use crate::autosave::Store;
use crate::compose::Outgoing;
use crate::gmail::drafts::{DraftRef, without_marker};
use crate::reply;
use crate::schedule::{self, Ask, Entry, Refused, Verdict};
use crate::theme::{self, Palette};

/// The text when a different client changed, sent or deleted a scheduled message.
pub(super) const CHANGED: &str = "A scheduled message changed in a different client. It was not sent.";
/// How long a notice about a scheduled message shows.
const NOTICE_TIME: Duration = Duration::from_secs(10);
/// A send this late or more says its time in the notice.
const LATE_NOTICE: i64 = 60;

/// The recipients and the subject of a scheduled message, for its row.
#[derive(Clone)]
struct Summary {
    to: String,
    subject: String,
}

/// What the picker in the dialog gives a time to.
enum Target {
    Reply,
    /// A new time for this scheduled draft.
    Draft(String),
}

#[derive(Default)]
pub(super) struct Scheduled {
    pub(super) schedule: schedule::Schedule,
    /// Demo mode: the clock of the app is ahead of the real clock by this many
    /// seconds. See `demo_clock`.
    pub(super) offset: i64,
    /// A loop of checks runs.
    ticking: bool,
    summaries: HashMap<String, Summary>,
    /// The drafts whose summaries load.
    loading: HashSet<String>,
    /// The row of the Scheduled view that the keys act on.
    highlight: usize,
    picker: Option<(Target, Picker)>,
    /// The time of the reply that the reply box gives the parts for.
    pub(super) reply_at: Option<i64>,
    /// The draft of the notice: its Undo or its Open acts on it.
    notice_draft: Option<String>,
}

impl Scheduled {
    pub(super) fn covers(&self) -> bool {
        self.picker.is_some() || self.schedule.asked().is_some()
    }
}

/// The recipients of a message for its row: the names, or else the addresses.
fn recipients(to: &[String]) -> String {
    let names: Vec<String> = reply::addresses(&to.join(", "))
        .into_iter()
        .map(|r| if r.name.is_empty() { r.email } else { r.name })
        .collect();
    if names.is_empty() { "No recipients".into() } else { names.join(", ") }
}

impl Fax {
    /// The time now, in Unix seconds. Demo mode has a clock of its own.
    pub(super) fn schedule_now(&self) -> i64 {
        chrono::Utc::now().timestamp() + self.scheduled.offset
    }

    fn time_label(&self, at: i64) -> String {
        let now = self.schedule_now();
        schedule::label(&later::local(at), &later::local(now))
    }

    /// Load the record at the start, and check the times.
    pub(super) fn load_schedule(&mut self, cx: &mut Context<Self>) {
        self.scheduled.schedule = schedule::Schedule::load();
        self.check_schedule(cx);
    }

    /// Forget the schedule at a sign-out. The messages stay drafts in Gmail.
    pub(super) fn clear_schedule(&mut self) {
        self.scheduled.schedule.clear();
        self.scheduled = Scheduled::default();
    }

    /// Check the times now, and then again while a message is scheduled.
    fn check_schedule(&mut self, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        for draft in self.scheduled.schedule.due(now) {
            self.check_scheduled(draft, cx);
        }
        if self.scheduled.highlight >= self.scheduled.schedule.entries().len() {
            self.scheduled.highlight = self.scheduled.schedule.entries().len().saturating_sub(1);
        }
        cx.notify();
        if self.scheduled.ticking || self.scheduled.schedule.entries().is_empty() {
            return;
        }
        self.scheduled.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, _| {
                        let now = this.schedule_now();
                        let schedule = &this.scheduled.schedule;
                        let wait = (!schedule.entries().is_empty())
                            .then(|| schedule.next(now).unwrap_or(schedule::CHECK));
                        this.scheduled.ticking = wait.is_some();
                        wait
                    })
                    .ok()
                    .flatten();
                let Some(wait) = wait else {
                    break;
                };
                cx.background_executor().timer(Duration::from_secs(wait as u64)).await;
                if this.update(cx, |this, cx| this.check_due(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// One check of the loop: start the due messages.
    fn check_due(&mut self, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        for draft in self.scheduled.schedule.due(now) {
            self.check_scheduled(draft, cx);
        }
        cx.notify();
    }

    /// Read the draft of a due message (60 units), and send it when it did not change.
    fn check_scheduled(&mut self, draft: String, cx: &mut Context<Self>) {
        let Some(store) = self.draft_store() else {
            return self.scheduled.schedule.unread(&draft);
        };
        cx.spawn(async move |this, cx| {
            let (id, session) = (draft.clone(), store.clone());
            let result = cx.background_executor().spawn(async move { store.raw(&id) }).await;
            this.update(cx, |this, cx| this.scheduled_read(&session, draft, result, cx)).ok();
        })
        .detach();
    }

    fn scheduled_read(
        &mut self,
        session: &Arc<dyn Store + Send + Sync>,
        draft: String,
        result: anyhow::Result<Option<(DraftRef, String)>>,
        cx: &mut Context<Self>,
    ) {
        // After a sign-out, the answer belongs to the old account.
        if !self.is_current_draft_store(session) {
            return;
        }
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                self.scheduled.schedule.unread(&draft);
                return self.set_status(format!("Scheduled message not checked: {error}"), cx);
            }
        };
        let now = self.schedule_now();
        let message = found.as_ref().map(|(reference, _)| reference.message_id.as_str());
        match self.scheduled.schedule.checked(&draft, message, now) {
            Some(Verdict::Send) => {
                let (reference, raw) = found.expect("a draft to send");
                self.send_scheduled(reference, raw, cx);
            }
            Some(Verdict::Changed) => {
                self.scheduled.summaries.remove(&draft);
                let open = found.is_some().then_some(Reopen::Scheduled);
                self.scheduled_notice(CHANGED.into(), open, Some(draft), cx);
            }
            Some(Verdict::Sent) => {
                self.scheduled.summaries.remove(&draft);
                self.scheduled_notice("Scheduled message sent".into(), None, None, cx);
                self.load_draft_count(cx);
                self.sync(cx);
            }
            Some(Verdict::Ask) | None => {}
        }
        cx.notify();
    }

    /// `drafts.send` of the draft as Gmail has it, without the header of Fax (100
    /// units). The record says "sending" before the request.
    fn send_scheduled(&mut self, reference: DraftRef, raw: String, cx: &mut Context<Self>) {
        let Some(store) = self.draft_store() else {
            return;
        };
        let draft = reference.id.clone();
        let at = self.scheduled.schedule.get(&draft).map_or(0, |entry| entry.at);
        let raw = without_marker(&raw);
        let thread = (!reference.thread_id.is_empty()).then_some(reference.thread_id);
        if self.fixture.is_some() {
            self.outbox
                .push(format!("threadId: {}\r\n{raw}", thread.as_deref().unwrap_or_default()));
        }
        self.scheduled.schedule.sending(&draft);
        cx.spawn(async move |this, cx| {
            let (id, session) = (draft.clone(), store.clone());
            let result = cx
                .background_executor()
                .spawn(async move { store.send_raw(&id, &raw, thread.as_deref()) })
                .await;
            this.update(cx, |this, cx| {
                // After a sign-out, the answer belongs to the old account.
                if !this.is_current_draft_store(&session) {
                    return;
                }
                let schedule = &mut this.scheduled.schedule;
                match result {
                    Ok(()) => {
                        schedule.sent(&draft);
                        this.scheduled.summaries.remove(&draft);
                        let now = this.schedule_now();
                        let text = if now - at >= LATE_NOTICE {
                            format!("Scheduled message sent late, at {}", later::local(now).format("%H:%M"))
                        } else {
                            "Scheduled message sent".into()
                        };
                        this.scheduled_notice(text, None, None, cx);
                        this.load_draft_count(cx);
                        this.sync(cx);
                    }
                    Err(error) if error.is::<crate::net::Unsure>() => {
                        // The next check reads the draft before it tries again.
                        schedule.unsure(&draft);
                        this.set_status(error.to_string(), cx);
                    }
                    Err(error) => {
                        schedule.failed(&draft, error.to_string());
                        this.set_status(super::not_sent(&error), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The draft of a message that the user sent later is saved: add it to the
    /// schedule.
    pub(super) fn add_scheduled(&mut self, draft: DraftRef, at: i64, message: &Outgoing, cx: &mut Context<Self>) {
        let from = message
            .from
            .as_deref()
            .and_then(|from| reply::addresses(from).into_iter().next())
            .map(|recipient| recipient.email);
        let entry = Entry {
            draft: draft.id.clone(),
            message: draft.message_id,
            at,
            from,
            sending: false,
        };
        let now = self.schedule_now();
        let text = match self.scheduled.schedule.add(entry, now) {
            Ok(()) => {
                let summary = Summary {
                    to: recipients(&message.to),
                    subject: message.subject.clone(),
                };
                self.scheduled.summaries.insert(draft.id.clone(), summary);
                self.set_status("", cx);
                let text = format!("Scheduled for {}", self.time_label(at));
                self.scheduled_notice(text, Some(Reopen::Unschedule), Some(draft.id), cx);
                return self.check_schedule(cx);
            }
            Err(Refused::Past) => "Not scheduled: the time has passed. The message is in Drafts",
            Err(Refused::Full) => "Not scheduled: Fax has 100 scheduled messages. The message is in Drafts",
            Err(_) => "Not scheduled. The message is in Drafts",
        };
        self.scheduled_notice(text.into(), Some(Reopen::Drafts), None, cx);
    }

    fn scheduled_notice(&mut self, text: String, reopen: Option<Reopen>, draft: Option<String>, cx: &mut Context<Self>) {
        self.show_notice_for(text, None, NOTICE_TIME, cx);
        if let Some(notice) = &mut self.notice {
            notice.reopen = reopen;
        }
        self.scheduled.notice_draft = draft;
        cx.notify();
    }

    /// Undo of the notice after "Send later", and Open after a changed draft: the
    /// message stays a draft and opens in the composer.
    pub(super) fn reopen_scheduled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.scheduled.notice_draft.take() else {
            return;
        };
        self.notice = None;
        self.open_scheduled(draft, window, cx);
    }

    /// Cancel the schedule of a draft, if it has one. The message stays a draft.
    pub(super) fn unschedule(&mut self, draft: &str, cx: &mut Context<Self>) -> bool {
        if self.scheduled.schedule.get(draft).is_none() {
            return true;
        }
        match self.scheduled.schedule.cancel(draft) {
            Ok(()) => {
                self.scheduled.summaries.remove(draft);
                cx.notify();
                true
            }
            Err(_) => {
                self.set_status("This message is sending now", cx);
                false
            }
        }
    }

    /// Open: cancel the schedule and open the draft in the composer, as Gmail web does.
    fn open_scheduled(&mut self, draft: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.is_some() {
            return self.set_status("Close the open message first", cx);
        }
        if self.unschedule(&draft, cx) {
            self.open_draft(Some(draft), None, window, cx);
        }
    }

    fn keep_as_draft(&mut self, draft: String, cx: &mut Context<Self>) {
        if self.unschedule(&draft, cx) {
            self.scheduled_notice("Schedule canceled. The message is in Drafts".into(), None, None, cx);
        }
    }

    fn send_scheduled_now(&mut self, draft: String, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        match self.scheduled.schedule.send_now(&draft, now) {
            Ok(()) => self.check_schedule(cx),
            Err(_) => self.set_status("This message is sending now", cx),
        }
    }

    // ---- the picker ----

    /// `⌘⇧↵` in the reply box.
    pub(super) fn open_reply_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_thread().is_some() {
            self.open_later(Target::Reply, window, cx);
        }
    }

    fn open_later(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        let picker = Picker::open(now, window, cx, |this| this.later_picker(), Self::pick_later);
        self.scheduled.picker = Some((target, picker));
        cx.notify();
    }

    fn later_picker(&mut self) -> Option<&mut Picker> {
        self.scheduled.picker.as_mut().map(|(_, picker)| picker)
    }

    /// `⌘⇧↵` in the composer: its picker opens in the composer.
    pub(super) fn open_composer_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        if let Some(compose) = &self.compose {
            compose.view.update(cx, |composer, cx| composer.open_later(now, window, cx));
        }
    }

    pub(super) fn close_later(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((_, picker)) = self.scheduled.picker.take() else {
            return false;
        };
        picker.close(window, cx);
        cx.notify();
        true
    }

    fn pick_later(&mut self, at: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, picker)) = self.scheduled.picker.take() else {
            return;
        };
        picker.close(window, cx);
        match target {
            Target::Reply => {
                if let Some(problem) = self.reply_files.problem() {
                    return self.set_status(problem, cx);
                }
                self.scheduled.reply_at = Some(at);
                self.reply.update(cx, |reply, cx| reply.send(cx));
            }
            Target::Draft(draft) => {
                let now = self.schedule_now();
                match self.scheduled.schedule.change(&draft, at, now) {
                    Ok(()) => {
                        let text = format!("Scheduled for {}", self.time_label(at));
                        self.scheduled_notice(text, None, None, cx);
                        self.check_schedule(cx);
                    }
                    Err(Refused::Past) => self.set_status("This time has passed", cx),
                    Err(_) => self.set_status("This message is sending now", cx),
                }
            }
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    // ---- keys ----

    /// The keys of the question about a late message and of the Scheduled view. It
    /// gives `true` when it used the key.
    pub(super) fn scheduled_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((entry, _)) = self.scheduled.schedule.asked() {
            let draft = entry.draft.clone();
            match key {
                "s" => self.send_scheduled_now(draft, cx),
                "t" => self.open_later(Target::Draft(draft), window, cx),
                "d" => self.keep_as_draft(draft, cx),
                _ => {}
            }
            // The question waits for an answer.
            return true;
        }
        if self.view != View::Scheduled {
            return false;
        }
        let count = self.scheduled.schedule.entries().len();
        let draft = self
            .scheduled
            .schedule
            .entries()
            .get(self.scheduled.highlight)
            .map(|entry| entry.draft.clone());
        match (key, draft) {
            ("j" | "down", _) => self.scheduled.highlight = (self.scheduled.highlight + 1).min(count.saturating_sub(1)),
            ("k" | "up", _) => self.scheduled.highlight = self.scheduled.highlight.saturating_sub(1),
            ("enter", Some(draft)) => self.open_scheduled(draft, window, cx),
            ("t", Some(draft)) => self.open_later(Target::Draft(draft), window, cx),
            ("s", Some(draft)) => self.send_scheduled_now(draft, cx),
            ("backspace", Some(draft)) => self.keep_as_draft(draft, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    // ---- the Scheduled view ----

    /// Load the recipients and the subjects of the rows that do not have them
    /// (60 units each). It runs when the view opens.
    pub(super) fn load_summaries(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.draft_store() else {
            return;
        };
        let missing: Vec<String> = self
            .scheduled
            .schedule
            .entries()
            .iter()
            .map(|entry| entry.draft.clone())
            .filter(|draft| !self.scheduled.summaries.contains_key(draft) && !self.scheduled.loading.contains(draft))
            .collect();
        for draft in missing {
            self.scheduled.loading.insert(draft.clone());
            let store = store.clone();
            cx.spawn(async move |this, cx| {
                let (id, session) = (draft.clone(), store.clone());
                let result = cx.background_executor().spawn(async move { store.open(&id) }).await;
                this.update(cx, |this, cx| {
                    // After a sign-out, the answer belongs to the old account.
                    if !this.is_current_draft_store(&session) {
                        return;
                    }
                    this.scheduled.loading.remove(&draft);
                    if let Ok(opened) = result {
                        let summary = Summary {
                            to: drafts::recipients(&opened.message),
                            subject: opened.message.subject,
                        };
                        this.scheduled.summaries.insert(draft, summary);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// The sidebar entry, only while a message is scheduled.
    pub(super) fn render_scheduled_nav(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.scheduled.schedule.entries().is_empty() {
            return None;
        }
        let color = self.nav_icon_color(&View::Scheduled, p);
        Some(self.nav_item(View::Scheduled, icon("calendar-clock", color).into_any_element(), p, cx))
    }

    fn subject(&self, draft: &str) -> (String, String) {
        match self.scheduled.summaries.get(draft) {
            Some(summary) if summary.subject.is_empty() => (summary.to.clone(), "(no subject)".into()),
            Some(summary) => (summary.to.clone(), summary.subject.clone()),
            None => ("Loading…".into(), String::new()),
        }
    }

    /// The list of the Scheduled view: the recipients, the subject and the send time.
    pub(super) fn render_scheduled_list(&self, column: Div, p: Palette, cx: &mut Context<Self>) -> Div {
        let entries = self.scheduled.schedule.entries();
        if entries.is_empty() {
            return column.child(empty_state("calendar-clock", "No scheduled messages", p));
        }
        let rows = entries.iter().enumerate().map(|(index, entry)| {
            let (to, subject) = self.subject(&entry.draft);
            let waits = self.scheduled.schedule.is_asked(&entry.draft);
            let time = if entry.sending { "Sending…".to_string() } else { self.time_label(entry.at) };
            div()
                .id(SharedString::from(format!("scheduled-{}", entry.draft)))
                .flex()
                .flex_col()
                .gap(px(2.))
                .mx_2()
                .px_3()
                .py(px(10.))
                .rounded(theme::RADIUS_8)
                .cursor_pointer()
                .when(index == self.scheduled.highlight, |row| row.bg(p.selected))
                .hover(|row| row.bg(p.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scheduled.highlight = index;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().font_weight(theme::WEIGHT_MEDIUM).child(to))
                        .child(
                            div()
                                .flex_none()
                                .text_size(theme::TEXT_MINI)
                                .text_color(if waits { p.destructive_text } else { p.text_tertiary })
                                .child(time),
                        ),
                )
                .child(div().min_w_0().truncate().text_color(p.text_secondary).child(subject))
                .test_support()
        });
        column.child(
            div()
                .id("scheduled-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_px()
                .py_2()
                .overflow_y_scroll()
                .children(rows),
        )
    }

    /// The detail pane of the Scheduled view: the highlighted message and its actions.
    pub(super) fn render_scheduled_detail(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(entry) = self.scheduled.schedule.entries().get(self.scheduled.highlight) else {
            return empty_state("calendar-clock", "No scheduled messages", p);
        };
        let (to, subject) = self.subject(&entry.draft);
        let draft = entry.draft.clone();
        let at = later::local(entry.at);
        let line = |label: &'static str, value: String| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(72.)).flex_none().text_color(p.text_tertiary).child(label))
                .child(div().min_w_0().child(value))
        };
        let action = |id: &'static str, label: &'static str, key: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .border_1()
                .border_color(p.control_border)
                .font_weight(theme::WEIGHT_MEDIUM)
                .cursor_pointer()
                .hover(|style| style.bg(p.hover))
                .child(label)
                .child(key_hint(key, p.text_tertiary))
        };
        let (open, time, now, cancel) = (draft.clone(), draft.clone(), draft.clone(), draft);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .p(px(24.))
            .child(div().text_size(theme::TEXT_TITLE).font_weight(theme::WEIGHT_SEMIBOLD).child(subject))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(line("To", to))
                    .children(entry.from.clone().map(|from| line("From", from)))
                    .child(line(
                        "Sends",
                        format!("{} ({})", self.time_label(entry.at), schedule::zone(&at)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        action("scheduled-open", "Open", "↵")
                            .on_click(cx.listener(move |this, _, window, cx| this.open_scheduled(open.clone(), window, cx))),
                    )
                    .child(
                        action("scheduled-time", "Change time", "T").on_click(cx.listener(move |this, _, window, cx| {
                            this.open_later(Target::Draft(time.clone()), window, cx)
                        })),
                    )
                    .child(
                        action("scheduled-now", "Send now", "S")
                            .on_click(cx.listener(move |this, _, _, cx| this.send_scheduled_now(now.clone(), cx))),
                    )
                    .child(
                        action("scheduled-cancel", "Cancel", "⌫")
                            .on_click(cx.listener(move |this, _, _, cx| this.keep_as_draft(cancel.clone(), cx))),
                    ),
            )
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(format!("{} Open and Cancel keep the message as a draft.", later::LIMITS)),
            )
    }

    /// The question about a late message, or a message whose send failed. It is a
    /// dialog: the web views hide while it shows.
    pub(super) fn render_late(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.scheduled.picker.is_some() {
            return None;
        }
        let (entry, ask) = self.scheduled.schedule.asked()?;
        let time = self.time_label(entry.at);
        let text = match ask {
            Ask::Late => format!("This message was scheduled for {time}. Send now, change the time, or keep as a draft."),
            Ask::Failed(error) => format!(
                "This message was scheduled for {time} and was not sent: {error}. Send now, change the time, or keep as a draft."
            ),
        };
        let (to, subject) = self.subject(&entry.draft);
        let draft = entry.draft.clone();
        let button = |id: &'static str, label: &'static str, key: &'static str, hint: Hsla| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .font_weight(theme::WEIGHT_MEDIUM)
                .cursor_pointer()
                .child(label)
                .child(key_hint(key, hint))
        };
        let (keep, time, now) = (draft.clone(), draft.clone(), draft);
        let dialog = div()
            .id("scheduled-late")
            .flex()
            .flex_col()
            .gap_3()
            .w(px(460.))
            .p(px(20.))
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("clock-alert", p.text_tertiary))
                    .child(div().font_weight(theme::WEIGHT_SEMIBOLD).child(match ask {
                        Ask::Late => "A scheduled message is late",
                        Ask::Failed(_) => "A scheduled message was not sent",
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(theme::WEIGHT_MEDIUM).child(to))
                    .child(div().truncate().text_color(p.text_secondary).child(subject)),
            )
            .child(div().text_color(p.text_secondary).child(text))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("late-keep", "Keep as draft", "D", p.text_tertiary)
                            .text_color(p.text_secondary)
                            .hover(|style| style.bg(p.hover))
                            .on_click(cx.listener(move |this, _, _, cx| this.keep_as_draft(keep.clone(), cx))),
                    )
                    .child(
                        button("late-time", "Change time", "T", p.text_tertiary)
                            .border_1()
                            .border_color(p.control_border)
                            .hover(|style| style.bg(p.hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_later(Target::Draft(time.clone()), window, cx)
                            })),
                    )
                    .child(
                        button("late-send", "Send now", "S", p.primary_text.opacity(0.7))
                            .bg(p.primary)
                            .text_color(p.primary_text)
                            .shadow(p.control_shadow())
                            .hover(|style| style.bg(p.primary_hover))
                            .on_click(cx.listener(move |this, _, _, cx| this.send_scheduled_now(now.clone(), cx))),
                    ),
            );
        Some(
            div()
                .id("scheduled-late-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .child(dialog),
        )
    }

    /// The picker of the reply box or of a new time, as a dialog.
    pub(super) fn render_later(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (_, picker) = self.scheduled.picker.as_ref()?;
        Some(
            div()
                .id("later-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_later(window, cx);
                }))
                .child(
                    later::render("later-picker", picker, p, cx, |this| this.later_picker(), Self::pick_later)
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .test_support(),
                ),
        )
    }
}

/// The steps of the scenes with scheduled messages. Demo mode only.
impl Fax {
    /// The demo clock: today at 09:30 in the time zone of the Mac, plus `seconds`.
    /// So the quick choices of the picker do not change with the time of a capture.
    pub(super) fn demo_clock(&mut self, seconds: i64, cx: &mut Context<Self>) {
        let today = chrono::Local::now().date_naive();
        let start = chrono::NaiveTime::from_hms_opt(9, 30, 0).expect("a valid time");
        let base = chrono::TimeZone::from_local_datetime(&chrono::Local, &today.and_time(start))
            .earliest()
            .map_or_else(|| chrono::Utc::now().timestamp(), |time| time.timestamp());
        self.scheduled.offset = base + seconds - chrono::Utc::now().timestamp();
        self.check_schedule(cx);
    }

    /// The drafts of `demo::scheduled` in Gmail of demo mode, scheduled at their times
    /// after the demo clock.
    pub(super) fn demo_scheduled(&mut self, cx: &mut Context<Self>) {
        let now = self.schedule_now();
        for (reference, raw, after, from) in crate::demo::scheduled() {
            let opened = crate::gmail::drafts::open_raw(reference.clone(), &raw);
            self.add_demo_draft(reference.clone(), raw);
            let entry = Entry {
                draft: reference.id.clone(),
                message: reference.message_id.clone(),
                at: now + after,
                from: from.map(str::to_string),
                sending: false,
            };
            if self.scheduled.schedule.add(entry, now).is_ok() {
                let summary = Summary {
                    to: drafts::recipients(&opened.message),
                    subject: opened.message.subject,
                };
                self.scheduled.summaries.insert(reference.id, summary);
            }
        }
        self.check_schedule(cx);
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::TestAppContext;
    use crate::ui::{Fax, View};
    use crate::oauth;
    use crate::ui::test_support::{demo_drafts, inbox, input, open, outbox, press};

    /// Demo mode with the demo clock of Schedule Send at today 09:30 plus `seconds`.
    fn clock(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, seconds: i64) {
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_clock(seconds, cx)));
        cx.run_until_parked();
    }

    fn clock_at(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, at: i64) {
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.scheduled.offset = at - chrono::Utc::now().timestamp();
                fax.check_schedule(cx);
            })
        });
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
        let at = entries[0].at;
        let time = |at: i64| crate::ui::later::local(at).format("%H:%M").to_string();
        assert_eq!(time(at), "08:00");
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        assert_eq!(entries[0].draft, drafts[0].0.id);
        assert_eq!(entries[0].message, drafts[0].0.message_id);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none());
            let notice = fax.notice.as_ref().unwrap();
            assert_eq!(notice.text.to_string(), "Scheduled for Tomorrow, 08:00");
            assert_eq!(notice.reopen, Some(crate::ui::actions::Reopen::Unschedule));
            assert_eq!(fax.count(&View::Scheduled), 1);
        });

        // Not before its time.
        clock_at(cx, &fax, at - 60);
        assert!(outbox(cx, &fax).is_empty());
        // At its time, Fax reads the draft and sends it without its header. Demo mode
        // has no network: the send fails, the message stays a draft, and Fax asks.
        clock_at(cx, &fax, at);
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
        assert_eq!(crate::ui::later::local(entries[0].at).format("%H:%M").to_string(), "13:00");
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
        let at = cx.read(|cx| fax.read(cx).scheduled.schedule.get("r-later-1").unwrap().at);
        clock_at(cx, &fax, at);
        assert!(outbox(cx, &fax).is_empty());
        cx.read(|cx| {
            let fax = fax.read(cx);
            let notice = fax.notice.as_ref().unwrap();
            assert_eq!(notice.text.to_string(), crate::ui::scheduled::CHANGED);
            assert_eq!(notice.reopen, Some(crate::ui::actions::Reopen::Scheduled));
            let left: Vec<&str> = fax.scheduled.schedule.entries().iter().map(|e| e.draft.as_str()).collect();
            assert_eq!(left, ["r-later-2"]);
        });
        assert!(waiting(cx, &fax).is_none());
    }

    /// The check of a scheduled message of an account ends after a switch of the
    /// account. It changes nothing in the account of now.
    #[gpui_kit::test]
    fn a_scheduled_check_of_an_old_session_does_nothing(cx: &mut TestAppContext) {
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
                let old: std::sync::Arc<dyn crate::autosave::Store + Send + Sync> =
                    std::sync::Arc::new(crate::gmail::Gmail::offline());
                // Gmail has no such draft: for the account of the check, it was sent.
                fax.scheduled_read(&old, "r-later-1".into(), Ok(None), cx);
                assert!(fax.notice.is_none());
                assert!(fax.scheduled.schedule.get("r-later-1").is_some());
            })
        });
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
            assert!(matches!(fax.smart.sync.view, Some(crate::ui::smart_sync::SyncView::Review { .. })));
        });
    }
}
