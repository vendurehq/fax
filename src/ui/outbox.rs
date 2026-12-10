//! The outbox. When a send fails because the request did not reach Gmail (no
//! network, see `waits`), the message goes into the outbox in the local mail store:
//! its complete RFC 5322 text with its files and inline images, its thread and the
//! id of its Gmail draft. The composer or the reply box closes.
//!
//! The outbox goes to Gmail with the trigger of the offline queue (`Fax::replay`).
//! It sends one message after the other, in their order, always through a Gmail
//! draft: a message without a known draft first gets one. Fax looks for a draft with
//! the `X-Fax-Draft` token of the message before it makes one, so a create that Gmail
//! may have done does not make a second draft. Then `drafts.send` sends the draft.
//! Gmail deletes a draft that it sent, so a second `drafts.send` of the same draft
//! cannot send the message again.
//!
//! No double send: a message is marked as sending in the store before its request.
//! When Fax does not know the result (the connection broke, or Gmail failed), the
//! message stays, and the next try sends the draft again. HTTP 404 for the draft
//! then means that Gmail sent it. This is the rule of scheduled send.
//!
//! A message that Gmail refused stays in the outbox, is not sent again, and shows
//! its error. `⇧O` lists the messages. Enter or Edit opens a message in the composer
//! and marks it as edited: it is not sent from the outbox again. It leaves the outbox
//! when the composer saved it as a draft, sent it, or discarded it. Until then, also
//! after a close or a quit, it stays in the outbox.

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::smart::overlay;
use super::{Fax, icon, short_date};
use crate::drafts::Marker;
use crate::gmail::Gmail;
use crate::gmail::drafts::{DraftRef, MARKER, without_marker};
use crate::mail_store::{self, Unsent};
use crate::net;
use crate::theme::{self, Palette};

const ROW_HEIGHT: Pixels = px(52.);
/// The quota units of one message: the create of its draft and the send.
const UNITS: u32 = 110;
/// The error of a message whose draft went away before Fax sent it.
const GONE: &str = "the draft changed in another app";

#[derive(Default)]
pub(super) struct Outbox {
    /// The account of `list`. Empty while no outbox is loaded.
    account: String,
    /// The messages, in their order. The store has the same rows.
    pub(super) list: Vec<Unsent>,
    /// The outbox goes to Gmail now.
    pub(super) sending: bool,
    /// The id of the message whose requests go now.
    flight: Option<i64>,
    /// The message that is open in the composer, and the job of that composer.
    editing: Option<(i64, u64)>,
    /// The highlighted row of the list (`⇧O`), while it is open.
    pub(super) view: Option<usize>,
    report: Report,
}

/// The counts of one send of the outbox, for the status line and the log.
#[derive(Default)]
struct Report {
    sent: usize,
    refused: usize,
    error: Option<String>,
}

/// The requests of the outbox. `Gmail` sends them. The tests count them.
pub(super) trait Post {
    /// The draft whose `X-Fax-Draft` header has `token`.
    fn find(&self, token: &str) -> anyhow::Result<Option<DraftRef>>;
    /// The draft `id` with the id of its message now. `None` when it is gone.
    fn current(&self, id: &str) -> anyhow::Result<Option<DraftRef>>;
    /// `drafts.create` with the raw message.
    fn create(&self, raw: &str, thread: Option<&str>) -> anyhow::Result<DraftRef>;
    /// `drafts.send` of the draft with the raw message.
    fn send(&self, draft: &str, raw: &str, thread: Option<&str>) -> anyhow::Result<()>;
}

impl Post for Gmail {
    fn find(&self, token: &str) -> anyhow::Result<Option<DraftRef>> {
        self.find_draft(token, false)
    }
    fn current(&self, id: &str) -> anyhow::Result<Option<DraftRef>> {
        self.draft_ref(id, false)
    }
    fn create(&self, raw: &str, thread: Option<&str>) -> anyhow::Result<DraftRef> {
        self.create_raw_draft(raw, thread)
    }
    fn send(&self, draft: &str, raw: &str, thread: Option<&str>) -> anyhow::Result<()> {
        self.send_raw_draft(draft, raw, thread)
    }
}

/// The result of one try to send a message of the outbox.
pub(super) struct Attempt {
    /// The draft of the message, when Fax knew, found or made it. Then the error is
    /// the error of the send.
    pub(super) draft: Option<String>,
    pub(super) result: anyhow::Result<()>,
}

/// The token of the `X-Fax-Draft` header of a raw message.
fn token_of(raw: &str) -> Option<String> {
    Marker::token_of(&header(raw, MARKER)).map(str::to_string)
}

/// The value of the header `name` of a raw message, with its encoded words decoded.
fn header(raw: &str, name: &str) -> String {
    let head = raw.split("\r\n\r\n").next().unwrap_or_default().replace("\r\n ", " ");
    head.split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| crate::attachments::decode_words(value.trim()))
        .unwrap_or_default()
}

/// The id of the draft of a message. A message without a known draft gets one: the
/// draft with its token, or else a new draft. A known draft whose message changed in
/// another app is an error: the send would replace that change. It blocks, so run it
/// on a background thread.
pub(super) fn draft_of(post: &dyn Post, unsent: &Unsent) -> anyhow::Result<String> {
    if let Some(id) = &unsent.draft {
        if let Some(expect) = &unsent.expect
            && post.current(id)?.is_some_and(|now| now.message_id != *expect)
        {
            anyhow::bail!(GONE);
        }
        return Ok(id.clone());
    }
    let found = match token_of(&unsent.raw) {
        Some(token) => post.find(&token)?,
        None => None,
    };
    match found {
        Some(draft) => Ok(draft.id),
        None => Ok(post.create(&unsent.raw, unsent.thread.as_deref())?.id),
    }
}

/// Send a message through its draft `draft`. It blocks, so run it on a background
/// thread.
pub(super) fn send_draft(post: &dyn Post, unsent: &Unsent, draft: String) -> Attempt {
    // A sent mail has no `X-Fax-Draft` header.
    let result = post.send(&draft, &without_marker(&unsent.raw), unsent.thread.as_deref());
    Attempt { draft: Some(draft), result }
}

/// The request did not leave the Mac: the name of the host did not resolve, or the
/// connection did not open. So Gmail does not have the message.
fn not_sent(error: &anyhow::Error) -> bool {
    use ureq::Timeout::{Connect, Resolve};
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Timeout(Resolve | Connect))
        )
    })
}

/// Gmail cannot take a request now: a limit, or a server error after the retries.
fn later(error: &anyhow::Error) -> bool {
    let text = error.to_string();
    error.is::<net::Limited>() || text.starts_with("HTTP 5") || text.contains("Gmail asks to wait")
}

/// Whether the message of a failed send waits in the outbox, and whether Gmail may
/// have sent it. A send that did not leave the Mac waits. A send that may have reached
/// Gmail waits only when it went through a known draft (`draft`): a second
/// `drafts.send` of that draft cannot send it again. An answer of Gmail does not
/// wait: the send fails as before.
pub(super) fn waits(error: &anyhow::Error, draft: bool) -> Option<bool> {
    if not_sent(error) {
        Some(false)
    } else if draft && net::not_reached(error) {
        Some(true)
    } else {
        None
    }
}

/// The outbox sends this message: Gmail did not refuse it, and the user did not take
/// it back to edit it.
fn due(unsent: &Unsent) -> bool {
    unsent.refused.is_none() && !unsent.edited
}

/// "1 message" or "3 messages".
pub(super) fn messages(count: usize) -> String {
    if count == 1 { "1 message".into() } else { format!("{count} messages") }
}

impl Fax {
    /// Load the outbox of the account from the store.
    pub(super) fn load_outbox(&mut self) {
        let Some(account) = self.queue_account() else {
            return;
        };
        if account == self.unsent.account {
            return;
        }
        let list = self.local.store.unsent(&account);
        self.unsent = Outbox {
            account,
            list,
            ..Outbox::default()
        };
    }

    /// Put a message at the end of the outbox. `draft` is the id of its Gmail draft,
    /// `expect` the id of the message of the draft after the last save of Fax, and
    /// `sending` says that Gmail may have sent it. False when the outbox did not take
    /// it, such as without an account or when the store did not write it.
    pub(super) fn add_unsent(
        &mut self,
        draft: Option<String>,
        expect: Option<String>,
        thread: Option<String>,
        raw: String,
        sending: bool,
    ) -> bool {
        self.load_outbox();
        if self.queue_account().is_none_or(|account| account != self.unsent.account) {
            return false;
        }
        let mut unsent = Unsent {
            id: 0,
            draft,
            thread,
            raw,
            at: mail_store::now(),
            sending,
            refused: None,
            edited: false,
            expect,
        };
        let account = self.unsent.account.clone();
        let Some(id) = self.local.store.put_unsent(&account, &unsent) else {
            return false;
        };
        unsent.id = id;
        self.unsent.list.push(unsent);
        eprintln!("fax: outbox queued messages={}", self.unsent.list.len());
        true
    }

    fn drop_unsent(&mut self, id: i64) {
        self.unsent.list.retain(|unsent| unsent.id != id);
        let account = self.unsent.account.clone();
        self.local.store.remove_unsent(&account, id);
        if let Some(view) = self.unsent.view {
            self.unsent.view = Some(view.min(self.unsent.list.len().saturating_sub(1)));
        }
    }

    fn write_unsent(&mut self, id: i64) {
        let account = self.unsent.account.clone();
        if let Some(unsent) = self.unsent.list.iter().find(|unsent| unsent.id == id) {
            self.local.store.update_unsent(&account, unsent);
        }
    }

    /// Write the outbox into a new store after "Clear local mail". The messages are
    /// not in Gmail yet, so they stay.
    pub(super) fn keep_outbox(&mut self) {
        let account = self.unsent.account.clone();
        for unsent in &self.unsent.list {
            self.local.store.put_unsent(&account, unsent);
        }
    }

    /// Send the outbox to Gmail, one message after the other. Demo mode sends nothing.
    pub(super) fn send_outbox(&mut self, cx: &mut Context<Self>) {
        self.load_outbox();
        let due = self.unsent.list.iter().any(due);
        if self.unsent.sending || !due {
            return;
        }
        let (Some(gmail), false) = (self.gmail.clone(), self.config.is_err()) else {
            return;
        };
        self.unsent.sending = true;
        self.unsent.report = Report::default();
        cx.notify();
        let session = gmail.clone();
        cx.spawn(async move |this, cx| {
            // Background work waits while the outbox goes.
            let _busy = gmail.busy();
            loop {
                let next = this.update(cx, |this, _| this.next_unsent(&session));
                let Ok(Some(unsent)) = next else {
                    break;
                };
                while let Some(wait) = gmail.bulk_wait(UNITS) {
                    cx.background_executor().timer(wait).await;
                }
                let (post, message) = (gmail.clone(), unsent.clone());
                let draft = cx
                    .background_executor()
                    .spawn(async move { draft_of(post.as_ref(), &message) })
                    .await;
                let attempt = match draft {
                    Err(error) => Attempt { draft: None, result: Err(error) },
                    Ok(draft) => {
                        // The store has the draft before the send. After a quit during
                        // the send, the next try sends this draft again, and Gmail
                        // answers 404 when it sent it. It does not make a second draft.
                        let kept = this.update(cx, |this, _| this.keep_draft(&session, unsent.id, &draft));
                        if !kept.unwrap_or(false) {
                            break;
                        }
                        let (post, message) = (gmail.clone(), unsent.clone());
                        cx.background_executor()
                            .spawn(async move { send_draft(post.as_ref(), &message, draft) })
                            .await
                    }
                };
                let go = this.update(cx, |this, cx| this.attempted(&session, unsent, attempt, cx));
                if !go.unwrap_or(false) {
                    break;
                }
            }
            this.update(cx, |this, cx| this.outbox_end(&session, cx)).ok();
        })
        .detach();
    }

    /// The first message of the outbox that Gmail did not refuse and the user did not
    /// edit, as it was before this try, while the session is the one of the send. The store marks it as
    /// sending before its requests go.
    pub(super) fn next_unsent(&mut self, session: &Arc<Gmail>) -> Option<Unsent> {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return None;
        }
        let unsent = self.unsent.list.iter_mut().find(|unsent| due(unsent))?;
        let before = unsent.clone();
        unsent.sending = true;
        self.unsent.flight = Some(before.id);
        self.write_unsent(before.id);
        Some(before)
    }

    /// Write the draft `draft` of the message `id` into the store, before its send.
    /// False when the session is not the one of the send.
    pub(super) fn keep_draft(&mut self, session: &Arc<Gmail>, id: i64, draft: &str) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        if let Some(unsent) = self.unsent.list.iter_mut().find(|unsent| unsent.id == id) {
            unsent.draft = Some(draft.to_string());
            self.write_unsent(id);
        }
        true
    }

    /// Take the result of one try. `before` is the message before the try. True when
    /// the send goes on with the next message.
    pub(super) fn attempted(&mut self, session: &Arc<Gmail>, before: Unsent, attempt: Attempt, cx: &mut Context<Self>) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        self.unsent.flight = None;
        let id = before.id;
        let error = match attempt.result {
            Ok(()) => {
                self.drop_unsent(id);
                self.unsent.report.sent += 1;
                return true;
            }
            Err(error) => error,
        };
        // After a send that Gmail may have done, a draft that is gone was sent.
        let gone = attempt.draft.is_some() && error.is::<net::NotFound>();
        if gone && before.sending {
            self.drop_unsent(id);
            self.unsent.report.sent += 1;
            return true;
        }
        let Some(unsent) = self.unsent.list.iter_mut().find(|unsent| unsent.id == id) else {
            return true;
        };
        let sent_draft = attempt.draft.is_some();
        if sent_draft {
            unsent.draft = attempt.draft;
        }
        let unsure = net::not_reached(&error) || error.is::<net::Unsure>();
        // The send of the draft may have reached Gmail. The message stays marked as
        // sending, and waits for the next try.
        if sent_draft && unsure && !not_sent(&error) {
            self.write_unsent(id);
            return false;
        }
        // Gmail did not send it: no request left the Mac, Google ended the session, or
        // Gmail asks to wait. The message waits for the next try.
        if unsure || later(&error) || super::session_end(&error.to_string()).is_some() {
            unsent.sending = before.sending;
            self.write_unsent(id);
            return false;
        }
        // Gmail refused the message. It stays, and is not sent again.
        let text = if gone { GONE.to_string() } else { error.to_string() };
        unsent.sending = false;
        unsent.refused = Some(text.clone());
        self.write_unsent(id);
        self.unsent.report.refused += 1;
        self.unsent.report.error.get_or_insert(text);
        cx.notify();
        true
    }

    /// The send of the outbox stopped: the outbox has no message to send, the
    /// connection is gone, or the session ended.
    pub(super) fn outbox_end(&mut self, session: &Arc<Gmail>, cx: &mut Context<Self>) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        self.unsent.sending = false;
        self.unsent.flight = None;
        let report = std::mem::take(&mut self.unsent.report);
        eprintln!(
            "fax: outbox send sent={} refused={} left={}",
            report.sent,
            report.refused,
            self.unsent.list.len()
        );
        if report.sent > 0 {
            self.play(super::sound::Sound::Sent);
            // One message gives the notice of a direct send.
            match report.sent {
                1 => self.sent(cx),
                count => self.show_notice(format!("{} sent", messages(count)), None, cx),
            }
            self.load_draft_count(cx);
            self.sync(cx);
        }
        if let Some(error) = report.error {
            let count = messages(report.refused);
            self.set_status(format!("{count} refused by Gmail: {error}"), cx);
        }
        cx.notify();
    }

    /// `⇧O`: the list of the outbox.
    pub(super) fn open_outbox(&mut self, cx: &mut Context<Self>) {
        self.load_outbox();
        self.unsent.view = Some(0);
        cx.notify();
    }

    pub(super) fn close_outbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsent.view = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// `j` and `k` move, Enter edits the highlighted message.
    pub(super) fn outbox_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(highlight) = self.unsent.view else {
            return;
        };
        let last = self.unsent.list.len().saturating_sub(1);
        let highlight = match key {
            "j" | "down" => (highlight + 1).min(last),
            "k" | "up" => highlight.saturating_sub(1),
            "enter" => return self.edit_unsent(highlight, window, cx),
            _ => return,
        };
        self.unsent.view = Some(highlight);
        cx.notify();
    }

    /// Open a message of the outbox in the composer, with its draft. The message is
    /// marked as edited, so the outbox does not send it. It stays in the outbox until
    /// the composer saves, sends or discards it (`edit_done`). Not while its requests go.
    pub(super) fn edit_unsent(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unsent) = self.unsent.list.get(index).cloned() else {
            return;
        };
        if self.unsent.flight == Some(unsent.id) {
            return self.set_status("This message is sending now", cx);
        }
        if self.compose.is_some() {
            return self.set_status("Close the open message first", cx);
        }
        self.unsent.view = None;
        let Some(job) = self.open_unsent(&unsent.raw, unsent.draft.clone(), unsent.thread.clone(), window, cx) else {
            return;
        };
        if let Some(row) = self.unsent.list.iter_mut().find(|row| row.id == unsent.id) {
            row.edited = true;
        }
        self.write_unsent(unsent.id);
        self.unsent.editing = Some((unsent.id, job));
        if unsent.sending {
            self.set_status(
                "Gmail may have sent this message. Check the Sent folder before you send it again",
                cx,
            );
        }
        cx.notify();
    }

    /// The message that the job `job` edits is safe: a draft save of its composer
    /// worked, or the composer sent it, put it into the outbox again, or the user
    /// discarded it. The message leaves the outbox.
    pub(super) fn edit_done(&mut self, job: u64) {
        if let Some((id, _)) = self.unsent.editing.filter(|(_, edits)| *edits == job) {
            self.unsent.editing = None;
            self.drop_unsent(id);
        }
    }

    /// The message is open in a composer now.
    fn open_now(&self, id: i64) -> bool {
        self.unsent.editing.is_some_and(|(edited, job)| edited == id && self.has_job(job))
    }

    /// The line in the sidebar while messages are in the outbox. A click opens the
    /// list. Nothing when the outbox is empty.
    pub(super) fn render_outbox_line(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let count = self.unsent.list.len();
        if count == 0 {
            return None;
        }
        let waiting = self.unsent.list.iter().filter(|unsent| due(unsent)).count();
        let refused = count - waiting;
        let verb = if waiting == 1 { "waits" } else { "wait" };
        let warned = self.offline.warned.is_some();
        let (name, text) = if warned {
            ("triangle-alert", format!("Click again to drop {}", messages(count)))
        } else if self.unsent.sending && waiting > 0 {
            ("refresh-cw", format!("Sending {}…", messages(waiting)))
        } else if refused == 0 {
            ("send-horizontal", format!("Outbox: {} {verb}", messages(waiting)))
        } else if waiting == 0 {
            ("mail-warning", format!("Outbox: {} not sent", messages(refused)))
        } else {
            ("mail-warning", format!("Outbox: {waiting} {verb}, {refused} not sent"))
        };
        Some(
            div()
                .id("outbox-open")
                .flex()
                .items_center()
                .gap_2()
                .h_8()
                .mx_2()
                .px_2()
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .on_click(cx.listener(|this, _, _, cx| this.open_outbox(cx)))
                .child(icon(name, p.text_tertiary))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(!warned, |line| line.child(div().flex_none().child("⇧O"))),
        )
    }

    /// The list of the outbox (`⇧O`).
    pub(super) fn render_outbox(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let highlight = self.unsent.view?;
        let rows = self.unsent.list.iter().enumerate().map(|(index, unsent)| {
            let subject = header(&unsent.raw, "Subject");
            let subject = if subject.is_empty() { "No subject".to_string() } else { subject };
            let to: Vec<String> = crate::reply::addresses(&header(&unsent.raw, "To"))
                .into_iter()
                .map(|r| if r.name.is_empty() { r.email } else { r.name })
                .collect();
            let to = if to.is_empty() { "No recipients".to_string() } else { to.join(", ") };
            let flight = self.unsent.flight == Some(unsent.id);
            let (name, state, color) = match &unsent.refused {
                Some(error) => ("mail-warning", format!("Not sent: {error}"), p.destructive_text),
                None if self.open_now(unsent.id) => ("square-pen", "Open in the composer".to_string(), p.text_secondary),
                None if unsent.edited => ("square-pen", "Not sent: opened to edit".to_string(), p.text_secondary),
                None if flight => ("refresh-cw", "Sending…".to_string(), p.text_secondary),
                None => ("send-horizontal", "Waits for the connection".to_string(), p.text_secondary),
            };
            div()
                .id(SharedString::from(format!("outbox-{index}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .when(index == highlight, |row| row.bg(p.selected))
                .child(icon(name, p.text_tertiary))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(subject))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .min_w_0()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_secondary)
                                .child(div().flex_none().max_w(px(200.)).truncate().child(format!("To {to}")))
                                .child(div().flex_none().child("·"))
                                .child(div().min_w_0().truncate().text_color(color).child(state)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(short_date(unsent.at * 1000)),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("outbox-edit-{index}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h_7()
                        .px_2()
                        .rounded(theme::RADIUS_6)
                        .cursor_pointer()
                        .text_color(p.text_secondary)
                        .hover(|s| s.bg(p.hover))
                        .on_click(cx.listener(move |this, _, window, cx| this.edit_unsent(index, window, cx)))
                        .child(icon("square-pen", p.text_secondary))
                        .child("Edit"),
                )
        });
        let empty = self.unsent.list.is_empty();
        let dialog = div()
            .id("outbox")
            .flex()
            .flex_col()
            .w(px(560.))
            .max_h(px(520.))
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("send-horizontal", p.text_tertiary))
                    .child(div().flex_1().child("Outbox"))
                    .child(
                        div()
                            .text_color(p.text_tertiary)
                            .text_size(theme::TEXT_MINI)
                            .child("↵ takes the message back to edit it"),
                    ),
            )
            .child(
                div()
                    .id("outbox-rows")
                    .flex()
                    .flex_col()
                    .py(px(4.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_color(p.text_tertiary)
                                .child("No message waits. A message that you send without a connection waits here."),
                        )
                    }),
            );
        Some(overlay("outbox-overlay", p, cx, |this, window, cx| this.close_outbox(window, cx)).child(dialog))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, SharedString, TestAppContext};

    use super::super::Fax;
    use super::super::test_support::{inbox, input, press};
    use super::{Attempt, Post, draft_of, send_draft};
    use crate::gmail::drafts::DraftRef;
    use crate::mail_store::Unsent;
    use crate::net;

    const ME: &str = "me@example.com";
    /// A message as the send writes it into the outbox, with the token `00ff`.
    fn raw() -> String {
        let to = ["Ann Lee <ann@example.com>".to_string()];
        crate::gmail::Draft {
            from: None,
            reply_address: None,
            marker: Some("v=1; token=00ff"),
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Plan",
            body: "Hello",
            html: None,
            reply_to: None,
            inline: &[],
            files: &[],
        }
        .rfc822()
    }

    /// A post that did not leave the Mac, as `net::call` gives it without a network.
    fn lost() -> anyhow::Error {
        anyhow::Error::from(ureq::Error::HostNotFound).context(net::Unsure("host not found".into()))
    }

    /// A post that broke after the request: Gmail may have done it.
    fn broken() -> anyhow::Error {
        let io = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        anyhow::Error::from(ureq::Error::Io(io)).context(net::Unsure("connection reset".into()))
    }

    /// The requests of the outbox in memory: the drafts and each call.
    #[derive(Default)]
    struct Fake {
        drafts: RefCell<Vec<(String, String)>>,
        calls: RefCell<Vec<String>>,
        /// The next create makes the draft and then fails, as a broken connection does.
        break_create: RefCell<bool>,
        /// The drafts whose message changed in another app. The others have `m-1`.
        changed: RefCell<Vec<String>>,
    }

    impl Post for Fake {
        fn find(&self, token: &str) -> anyhow::Result<Option<DraftRef>> {
            self.calls.borrow_mut().push("find".into());
            let drafts = self.drafts.borrow();
            let found = drafts.iter().find(|(_, raw)| raw.contains(&format!("token={token}")));
            Ok(found.map(|(id, _)| DraftRef { id: id.clone(), message_id: String::new(), thread_id: String::new() }))
        }
        fn current(&self, id: &str) -> anyhow::Result<Option<DraftRef>> {
            self.calls.borrow_mut().push(format!("get {id}"));
            let message_id = if self.changed.borrow().iter().any(|c| c == id) { "m-2" } else { "m-1" };
            let found = self.drafts.borrow().iter().any(|(d, _)| d == id);
            Ok(found.then(|| DraftRef { id: id.into(), message_id: message_id.into(), thread_id: String::new() }))
        }
        fn create(&self, raw: &str, _: Option<&str>) -> anyhow::Result<DraftRef> {
            self.calls.borrow_mut().push("create".into());
            let id = format!("r-{}", self.drafts.borrow().len() + 1);
            self.drafts.borrow_mut().push((id.clone(), raw.into()));
            if self.break_create.replace(false) {
                return Err(broken());
            }
            Ok(DraftRef { id, message_id: String::new(), thread_id: String::new() })
        }
        fn send(&self, draft: &str, raw: &str, _: Option<&str>) -> anyhow::Result<()> {
            self.calls.borrow_mut().push(format!("send {draft}"));
            assert!(!raw.contains("X-Fax-Draft"), "a sent mail has no header of Fax");
            let mut drafts = self.drafts.borrow_mut();
            let before = drafts.len();
            drafts.retain(|(id, _)| id != draft);
            if drafts.len() == before {
                return Err(net::NotFound("HTTP 404 notFound: Requested entity was not found.".into()).into());
            }
            Ok(())
        }
    }

    /// One try of the outbox without the app: the draft, then its send.
    fn attempt(post: &dyn Post, unsent: &Unsent) -> Attempt {
        match draft_of(post, unsent) {
            Ok(draft) => send_draft(post, unsent, draft),
            Err(error) => Attempt { draft: None, result: Err(error) },
        }
    }

    fn unsent(draft: Option<&str>) -> Unsent {
        Unsent {
            id: 0,
            draft: draft.map(str::to_string),
            thread: None,
            raw: raw(),
            at: 1_700_000_000,
            sending: false,
            refused: None,
            edited: false,
            expect: None,
        }
    }

    #[test]
    fn a_message_whose_draft_exists_goes_out_with_drafts_send_only() {
        let fake = Fake::default();
        fake.drafts.borrow_mut().push(("r-7".into(), raw()));
        let done = attempt(&fake, &unsent(Some("r-7")));
        assert!(done.result.is_ok());
        assert_eq!(done.draft.as_deref(), Some("r-7"));
        assert_eq!(*fake.calls.borrow(), ["send r-7"]);
    }

    #[test]
    fn a_draft_that_changed_in_another_app_is_not_sent() {
        let fake = Fake::default();
        fake.drafts.borrow_mut().push(("r-7".into(), raw()));
        let queued = Unsent { expect: Some("m-1".into()), ..unsent(Some("r-7")) };
        // Unchanged: it goes.
        assert!(attempt(&fake, &queued).result.is_ok());
        fake.drafts.borrow_mut().push(("r-7".into(), raw()));
        fake.changed.borrow_mut().push("r-7".into());
        let done = attempt(&fake, &queued);
        assert_eq!(done.result.unwrap_err().to_string(), super::GONE);
        assert_eq!(*fake.calls.borrow(), ["get r-7", "send r-7", "get r-7"]);
    }

    #[test]
    fn a_message_without_a_draft_gets_one_and_an_uncertain_create_makes_no_second_draft() {
        let fake = Fake::default();
        *fake.break_create.borrow_mut() = true;
        // The create breaks after Gmail made the draft.
        let first = attempt(&fake, &unsent(None));
        assert!(first.draft.is_none() && first.result.is_err());
        // The next try finds that draft with its token, and sends it.
        let second = attempt(&fake, &unsent(None));
        assert!(second.result.is_ok());
        assert_eq!(*fake.calls.borrow(), ["find", "create", "find", "send r-1"]);
        assert!(fake.drafts.borrow().is_empty(), "one draft, and Gmail sent it");
    }

    #[test]
    fn only_a_send_that_did_not_leave_the_mac_or_went_through_a_draft_waits() {
        assert_eq!(super::waits(&lost(), false), Some(false));
        assert_eq!(super::waits(&broken(), true), Some(true));
        // Without a draft, a second send could send the message two times.
        assert_eq!(super::waits(&broken(), false), None);
        // An answer of Gmail keeps the behavior of today.
        assert_eq!(super::waits(&anyhow::anyhow!("HTTP 400 invalidArgument"), true), None);
        assert_eq!(super::waits(&net::Unsure("HTTP 503".into()).into(), true), None);
    }

    /// The inbox, signed in as `ME`, with the drafts of demo mode in memory.
    fn signed_in(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Fax>) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        (window, fax)
    }

    fn with<R>(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        fax: &Entity<Fax>,
        change: impl FnOnce(&mut Fax, &mut gpui_kit::Window, &mut gpui_kit::Context<Fax>) -> R,
    ) -> R {
        cx.update_window(window, |_, window, cx| fax.update(cx, |fax, cx| change(fax, window, cx)))
            .unwrap()
    }

    fn send(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-send"), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// The outbox of the app, and the check that the store has the same rows.
    fn outbox(fax: &Fax) -> Vec<Unsent> {
        assert_eq!(fax.local.store.unsent(ME), fax.unsent.list, "the store has the outbox of the app");
        fax.unsent.list.clone()
    }

    fn waiting(cx: &mut TestAppContext, fax: &Entity<Fax>) -> Vec<Unsent> {
        cx.read(|cx| outbox(fax.read(cx)))
    }

    #[gpui_kit::test]
    fn a_send_without_a_connection_waits_in_the_outbox_with_its_files(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, _| fax.demo_send_lost(true));
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        press(cx, window, "cmd-shift-a");
        send(cx, window);
        let list = waiting(cx, &fax);
        assert_eq!(list.len(), 1);
        let raw = &list[0].raw;
        assert!(raw.contains("To: ann@example.com"), "{raw}");
        assert!(raw.contains("X-Fax-Draft: v=1; token="), "the draft can be found again");
        assert!(raw.contains("Content-Disposition: attachment"), "the files are in the message");
        assert!(!list[0].sending, "the request did not leave the Mac");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none(), "the composer closed");
            assert!(fax.notice.as_ref().is_some_and(|n| n.text.contains("Outbox")));
        });
    }

    #[gpui_kit::test]
    fn an_answer_of_gmail_keeps_the_composer_open(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        send(cx, window);
        assert!(waiting(cx, &fax).is_empty());
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_some());
            assert_eq!(fax.status, "Not sent: Demo mode has no network");
        });
    }

    #[gpui_kit::test]
    fn a_forward_keeps_its_inline_images_and_files_in_the_outbox(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, _| fax.demo_send_lost(true));
        press(cx, window, "c");
        with(cx, window, &fax, |fax, _, cx| {
            let message = crate::compose::Outgoing {
                from: None,
                reply_address: None,
                to: vec!["ann@example.com".into()],
                cc: Vec::new(),
                bcc: Vec::new(),
                subject: "Fwd: Receipt".into(),
                text: "See below".into(),
                html: "<p>See below</p><img src=\"cid:logo\">".into(),
                inline: vec![crate::mime::File {
                    name: "logo.png".into(),
                    mime_type: "image/png".into(),
                    content_id: Some("logo".into()),
                    data: Arc::new(vec![1, 2, 3]),
                }],
                files: vec![crate::attach::Attached::bytes("receipt.pdf", "application/pdf", vec![4, 5])],
                quote: Some(true),
            };
            fax.send_composer(message, None, cx);
        });
        cx.run_until_parked();
        let list = waiting(cx, &fax);
        assert_eq!(list.len(), 1);
        let parsed = crate::gmail::parse_rfc822(&list[0].raw);
        let names: Vec<(&str, Option<&str>)> =
            parsed.attachments.iter().map(|a| (a.name.as_str(), a.content_id.as_deref())).collect();
        assert!(names.contains(&("logo.png", Some("logo"))), "{names:?}");
        assert!(names.contains(&("receipt.pdf", None)), "{names:?}");
    }

    #[gpui_kit::test]
    fn a_send_after_the_undo_send_hold_waits_in_the_outbox(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, _| {
            fax.drafts.undo_send = 5;
            fax.demo_send_lost(true);
        });
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        send(cx, window);
        cx.executor().advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        let list = waiting(cx, &fax);
        assert_eq!(list.len(), 1);
        // The hold saved the draft, so the send went through it, and the send of the
        // draft is the one that broke.
        assert!(list[0].draft.is_some(), "{list:?}");
        cx.read(|cx| assert!(fax.read(cx).drafts.held.entries().is_empty()));
    }

    fn add(fax: &mut Fax, draft: Option<&str>, sending: bool) -> i64 {
        assert!(fax.add_unsent(draft.map(str::to_string), None, None, raw(), sending));
        fax.unsent.list.last().unwrap().id
    }

    #[gpui_kit::test]
    fn the_outbox_goes_in_order_one_message_at_a_time(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, cx| {
            let ids: Vec<i64> = (0..4).map(|_| add(fax, Some("r-1"), false)).collect();
            let session = fax.gmail.clone().unwrap();
            let done = |result| Attempt { draft: Some("r-1".into()), result };
            // The first message is marked as sending before its request.
            let first = fax.next_unsent(&session).unwrap();
            assert_eq!(first.id, ids[0]);
            assert!(!first.sending);
            assert!(outbox(fax)[0].sending);
            // Accepted: it leaves the outbox.
            assert!(fax.attempted(&session, first, done(Ok(())), cx));
            // Refused: it stays with its error, and the send goes on.
            let second = fax.next_unsent(&session).unwrap();
            assert_eq!(second.id, ids[1]);
            assert!(fax.attempted(&session, second, done(Err(anyhow::anyhow!("HTTP 400 invalidArgument"))), cx));
            // No connection: it waits, as it was, and the send stops.
            let third = fax.next_unsent(&session).unwrap();
            assert_eq!(third.id, ids[2], "the refused message is not sent again");
            assert!(!fax.attempted(&session, third, Attempt { draft: None, result: Err(lost()) }, cx));
            let list = outbox(fax);
            assert_eq!(list.iter().map(|u| u.id).collect::<Vec<_>>(), ids[1..]);
            assert_eq!(list[0].refused.as_deref(), Some("HTTP 400 invalidArgument"));
            assert!(!list[1].sending, "nothing left the Mac");
            // Gmail asks to wait: the message waits, and is not refused.
            let third = fax.next_unsent(&session).unwrap();
            assert!(!fax.attempted(&session, third, done(Err(net::Limited(None).into())), cx));
            assert!(!outbox(fax)[1].sending && outbox(fax)[1].refused.is_none());
            // A create that broke: no send went, so Gmail did not send it.
            let third = fax.next_unsent(&session).unwrap();
            assert!(!fax.attempted(&session, third, Attempt { draft: None, result: Err(broken()) }, cx));
            assert!(!outbox(fax)[1].sending);
            // The connection broke after the send: Gmail may have sent it.
            let third = fax.next_unsent(&session).unwrap();
            assert!(!fax.attempted(&session, third, done(Err(broken())), cx));
            assert!(outbox(fax)[1].sending);
            fax.unsent.sending = true;
            fax.outbox_end(&session, cx);
            assert_eq!(fax.status, "1 message refused by Gmail: HTTP 400 invalidArgument");
            assert!(fax.notice.as_ref().is_some_and(|n| n.text == "Sent"));
        });
    }

    /// Fax quits after Gmail sent the new draft of a message, before the result
    /// came. The store has the draft, so the next try makes no second draft and
    /// counts the message as sent.
    #[gpui_kit::test]
    fn a_quit_during_the_send_of_a_new_draft_sends_no_second_message(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        let fake = Fake::default();
        with(cx, window, &fax, |fax, _, cx| {
            let id = add(fax, None, false);
            let session = fax.gmail.clone().unwrap();
            let before = fax.next_unsent(&session).unwrap();
            let draft = draft_of(&fake, &before).unwrap();
            assert!(fax.keep_draft(&session, id, &draft));
            assert!(send_draft(&fake, &before, draft).result.is_ok());
            // The quit: the app loads the outbox from the store again.
            let stored = fax.local.store.unsent(ME);
            assert_eq!(stored[0].draft.as_deref(), Some("r-1"));
            assert!(stored[0].sending);
            fax.unsent.list = stored;
            let before = fax.next_unsent(&session).unwrap();
            let again = attempt(&fake, &before);
            assert!(fax.attempted(&session, before, again, cx));
            assert!(outbox(fax).is_empty(), "Gmail sent the draft");
        });
        assert_eq!(*fake.calls.borrow(), ["find", "create", "send r-1", "send r-1"]);
    }

    #[gpui_kit::test]
    fn a_reply_from_the_outbox_gives_the_notice_of_a_direct_send(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, cx| {
            assert!(fax.add_unsent(Some("r-1".into()), None, Some("a".into()), raw(), false));
            let session = fax.gmail.clone().unwrap();
            let reply = fax.next_unsent(&session).unwrap();
            assert!(fax.attempted(&session, reply, Attempt { draft: Some("r-1".into()), result: Ok(()) }, cx));
            fax.unsent.sending = true;
            fax.outbox_end(&session, cx);
            assert!(fax.notice.as_ref().is_some_and(|n| n.text == "Sent"));
            // The reply box closed when the reply went into the outbox, as after a direct send.
            assert!(!fax.reply_open);
        });
    }

    #[gpui_kit::test]
    fn a_404_on_a_retry_counts_as_sent(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, cx| {
            let gone = || net::NotFound("HTTP 404 notFound".into()).into();
            let unsure = add(fax, Some("r-1"), true);
            let session = fax.gmail.clone().unwrap();
            let before = fax.next_unsent(&session).unwrap();
            assert!(before.sending);
            assert!(fax.attempted(&session, before, Attempt { draft: Some("r-1".into()), result: Err(gone()) }, cx));
            assert!(outbox(fax).iter().all(|u| u.id != unsure));
            // Without a send that Gmail may have done, a draft that is gone was not sent
            // by Fax: the message stays and says so.
            add(fax, Some("r-2"), false);
            let before = fax.next_unsent(&session).unwrap();
            assert!(fax.attempted(&session, before, Attempt { draft: Some("r-2".into()), result: Err(gone()) }, cx));
            assert_eq!(outbox(fax)[0].refused.as_deref(), Some(super::GONE));
        });
    }

    #[gpui_kit::test]
    fn edit_takes_a_message_back_into_the_composer(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, _| {
            add(fax, None, false);
            add(fax, None, false);
        });
        press(cx, window, "shift-o");
        cx.read(|cx| assert_eq!(fax.read(cx).unsent.view, Some(0)));
        press(cx, window, "j");
        press(cx, window, "enter");
        // The message stays in the outbox, marked, until its first save worked.
        let list = waiting(cx, &fax);
        assert_eq!(list.len(), 2);
        assert!(!list[0].edited && list[1].edited);
        cx.run_until_parked();
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["Ann Lee <ann@example.com>"]);
        // The message saved as a draft, so it is safe, and it leaves the outbox.
        assert_eq!(super::super::test_support::demo_drafts(cx, &fax).len(), 1);
        assert_eq!(waiting(cx, &fax), list[..1]);
        // With a composer open, a message stays in the outbox.
        with(cx, window, &fax, |fax, window, cx| {
            fax.edit_unsent(0, window, cx);
            assert_eq!(fax.status, "Close the open message first");
            fax.compose = None;
            // Not while its requests go.
            let session = fax.gmail.clone().unwrap();
            fax.next_unsent(&session);
            fax.edit_unsent(0, window, cx);
            assert_eq!(fax.status, "This message is sending now");
            assert_eq!(outbox(fax).len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_refused_message_stays_visible_and_opens_again(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, window, cx| {
            add(fax, None, false);
            let session = fax.gmail.clone().unwrap();
            let before = fax.next_unsent(&session).unwrap();
            // Gmail refused the create of the draft.
            let refused = Attempt { draft: None, result: Err(anyhow::anyhow!("HTTP 400 invalidArgument")) };
            fax.attempted(&session, before, refused, cx);
            assert!(fax.next_unsent(&session).is_none(), "it is not sent again");
            fax.unsent.flight = None;
            fax.edit_unsent(0, window, cx);
            assert!(fax.compose.is_some());
        });
        cx.run_until_parked();
        assert!(waiting(cx, &fax).is_empty(), "the save took it out of the outbox");
    }

    #[gpui_kit::test]
    fn an_edit_without_a_save_keeps_the_message_and_the_outbox_skips_it(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, _| {
            add(fax, None, false);
            add(fax, None, false);
            fax.demo_save_error(Some("HTTP 503 backendError"));
        });
        press(cx, window, "shift-o");
        press(cx, window, "enter");
        cx.run_until_parked();
        // The save failed: the message stays, and the outbox sends only the other one.
        let list = waiting(cx, &fax);
        assert_eq!(list.len(), 2);
        assert!(list[0].edited);
        let next = with(cx, window, &fax, |fax, _, _| {
            let session = fax.gmail.clone().unwrap();
            let next = fax.next_unsent(&session).map(|unsent| unsent.id);
            fax.unsent.flight = None;
            next
        });
        assert_eq!(next, Some(list[1].id));
        // The composer closes before a save worked: the message stays.
        press(cx, window, "escape");
        cx.run_until_parked();
        assert!(waiting(cx, &fax)[0].edited);
        // After a quit, the message is still there, and still not sent.
        let next = with(cx, window, &fax, |fax, _, _| {
            fax.compose = None;
            fax.unsent = super::Outbox::default();
            fax.load_outbox();
            assert_eq!(outbox(fax).len(), 2);
            assert!(outbox(fax)[0].edited);
            let session = fax.gmail.clone().unwrap();
            let next = fax.next_unsent(&session).map(|unsent| unsent.id);
            fax.unsent.flight = None;
            next
        });
        assert_eq!(next, Some(list[1].id));
        // A next edit whose save works takes it out of the outbox.
        with(cx, window, &fax, |fax, window, cx| {
            fax.demo_save_error(None);
            fax.open_outbox(cx);
            fax.outbox_key("enter", window, cx);
        });
        cx.run_until_parked();
        let ids: Vec<i64> = waiting(cx, &fax).iter().map(|unsent| unsent.id).collect();
        assert_eq!(ids, [list[1].id]);
    }

    #[gpui_kit::test]
    fn sign_out_with_waiting_messages_needs_two_clicks(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, cx| {
            add(fax, None, false);
            add(fax, None, false);
            assert!(!fax.confirm_drop(cx));
            assert_eq!(fax.status, "2 messages not sent. Click again to drop them");
            assert_eq!(fax.drop_warning().as_deref(), Some("2 messages not sent. Import again to drop them."));
            assert!(fax.confirm_drop(cx));
            fax.sign_out(cx);
            assert!(fax.unsent.list.is_empty());
            // Signed out, no file of the user has an outbox in a test build.
            assert!(fax.confirm_drop(cx));
        });
    }

    #[gpui_kit::test]
    fn clear_local_mail_keeps_the_outbox(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx);
        with(cx, window, &fax, |fax, _, cx| {
            add(fax, Some("r-1"), true);
            add(fax, None, false);
            let before = outbox(fax);
            fax.clear_local_mail(cx);
            assert_eq!(outbox(fax), before);
        });
    }
}
