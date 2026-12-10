//! The offline queue. When the request of an action fails without an answer of Gmail
//! (no network, see `net::not_reached`), the change stays in the app and its requests
//! go into the queue in the local mail store. A later action on a thread that waits in
//! the queue goes into the queue too, so that Gmail gets the changes in their order.
//!
//! The queue goes to Gmail when the connection is back: after a check for new mail or
//! a sync that worked, after an action that Gmail accepted, and after a wake from sleep
//! (it starts a check). It sends one action after the other with the budget of bulk
//! actions (`Gmail::bulk_wait`), and holds background work while it runs. Each action
//! that Gmail accepted leaves the queue.
//!
//! Until then, the queued changes show on the threads: each list and each thread that
//! loads gets them again (`overlay`), so a sync does not show the old state of Gmail.

use std::sync::Arc;

use gpui_kit::*;

use super::actions::{in_view, undo_of};
use super::{Fax, ThreadMeta, bulk, icon};
use crate::gmail::{Fetched, Gmail, INBOX, Op, TRASH, Thread, ThreadRef};
use crate::mail_store::{self, Queued};
use crate::net;
use crate::theme::{self, Palette};

/// How long the second click of a click that drops the queue can come.
const WARNING_TIME: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Offline {
    /// The account of `queue`. Empty while no queue is loaded.
    account: String,
    /// The actions that wait for Gmail, in their order. The store has the same rows.
    pub(super) queue: Vec<Queued>,
    /// The id of the next action.
    next: i64,
    /// The queue goes to Gmail now.
    pub(super) sending: bool,
    /// The action whose requests go now, and whether the user undid it meanwhile.
    flight: Option<(i64, bool)>,
    /// The size of the queue and the outbox when the last click that drops them
    /// warned about them.
    pub(super) warned: Option<usize>,
    /// Ends the warning after `WARNING_TIME`.
    warning: Option<Task<()>>,
    report: Report,
}

/// The counts of one replay, for the status line and the log.
#[derive(Default)]
struct Report {
    sent: usize,
    gone: usize,
    failed: usize,
    error: Option<String>,
}

impl Offline {
    /// The thread has actions in the queue.
    pub(super) fn waits(&self, thread: &str) -> bool {
        self.queue.iter().any(|queued| queued.thread == thread)
    }

    /// Give the thread the changes of its queued actions.
    pub(super) fn overlay_one(&self, thread: &mut Thread) {
        let id = thread.id.clone();
        for queued in self.queue.iter().filter(|queued| queued.thread == id) {
            queued.ops.iter().for_each(|op| thread.apply(op));
        }
    }
}

/// The label ids of each message of `thread`, sorted. Gmail gives the labels in any
/// order, so two actions that cancel each other compare these sets.
fn labels_of(thread: &Thread) -> Vec<(String, Vec<String>)> {
    let sorted = |labels: &[String]| {
        let mut labels = labels.to_vec();
        labels.sort();
        labels
    };
    thread.messages.iter().map(|m| (m.id.clone(), sorted(&m.label_ids))).collect()
}

/// Do `op` on the label sets of `labels_of`, as `Thread::apply` does on a thread.
fn apply_labels(labels: &mut [(String, Vec<String>)], op: &Op) {
    let trash = [TRASH.to_string()];
    for (id, ids) in labels {
        let (add, remove): (&[String], &[String]) = match op {
            Op::Labels { add, remove } => (add, remove),
            Op::Message { id: message, add, remove } if message == id => (add, remove),
            Op::Message { .. } => continue,
            Op::Trash => (&trash, &[]),
            Op::Untrash => (&[], &trash),
        };
        ids.retain(|label| !remove.contains(label));
        ids.extend(add.iter().cloned());
        ids.sort();
        ids.dedup();
    }
}

/// The request puts the label INBOX on a thread or a message.
fn adds_inbox(op: &Op) -> bool {
    match op {
        Op::Labels { add, .. } | Op::Message { add, .. } => add.iter().any(|label| label == INBOX),
        Op::Trash | Op::Untrash => false,
    }
}

/// What a sign-out would drop, for the first click: "2 changes not in Gmail yet",
/// "1 message not sent" or both counts.
fn waiting_text(changes_count: usize, messages_count: usize) -> String {
    match (changes_count, messages_count) {
        (_, 0) => format!("{} not in Gmail yet", changes(changes_count)),
        (0, _) => format!("{} not sent", super::outbox::messages(messages_count)),
        _ => format!(
            "{} and {} not in Gmail yet",
            changes(changes_count),
            super::outbox::messages(messages_count)
        ),
    }
}

/// "1 change" or "3 changes".
fn changes(count: usize) -> String {
    if count == 1 { "1 change".into() } else { format!("{count} changes") }
}

impl Fax {
    /// The account whose queue the app uses: the account of the session, or of the
    /// stored list that shows before Gmail gives the address.
    pub(super) fn queue_account(&self) -> Option<String> {
        let account = if self.me.is_empty() { self.local.shown.clone()? } else { self.me.clone() };
        (!account.is_empty()).then_some(account)
    }

    /// Load the queue of the account from the store, and show its changes.
    pub(super) fn load_queue(&mut self, cx: &mut Context<Self>) {
        self.load_outbox();
        let Some(account) = self.queue_account() else {
            return;
        };
        if account == self.offline.account {
            return;
        }
        let queue = self.local.store.queue(&account);
        let next = queue.iter().map(|queued| queued.action + 1).max().unwrap_or(0);
        self.offline = Offline {
            account,
            queue,
            next,
            ..Offline::default()
        };
        if !self.offline.queue.is_empty() {
            let threads = std::mem::take(&mut self.threads);
            self.set_threads(threads, cx);
        }
    }

    /// Put the requests `ops` of the thread `id` at the end of the queue. `before` is
    /// the thread before the action. When the action reverses the last queued action of
    /// the thread, that action leaves the queue and nothing goes to Gmail. The result is
    /// the id of the action, or `None` when the app has no account for the queue.
    pub(super) fn enqueue(&mut self, id: &str, ops: &[Op], before: Option<&Thread>) -> Option<i64> {
        let account = self.queue_account()?;
        if account != self.offline.account {
            let queue = self.local.store.queue(&account);
            let next = queue.iter().map(|queued| queued.action + 1).max().unwrap_or(0);
            self.offline = Offline {
                account: account.clone(),
                queue,
                next: next.max(self.offline.next),
                ..Offline::default()
            };
        }
        let action = self.offline.next.max(1);
        self.offline.next = action + 1;
        let last = self.offline.queue.iter().rev().find(|queued| queued.thread == id);
        let flight = self.offline.flight.map(|(action, _)| action);
        if let Some(last) = last.filter(|last| Some(last.action) != flight && !last.before.is_empty()) {
            let mut after = last.before.clone();
            last.ops.iter().chain(ops).for_each(|op| apply_labels(&mut after, op));
            if after == last.before {
                let cancelled = last.action;
                self.drop_queued(cancelled);
                return Some(action);
            }
        }
        let queued = Queued {
            action,
            thread: id.to_string(),
            ops: ops.to_vec(),
            at: mail_store::now(),
            before: before.map(labels_of).unwrap_or_default(),
        };
        self.local.store.enqueue(&account, &queued);
        self.offline.queue.push(queued);
        Some(action)
    }

    /// Queue the requests of an action whose request failed with `error`, when Gmail
    /// was not reached. The result is the id of the action in the queue.
    pub(super) fn queue_failed(
        &mut self,
        error: &anyhow::Error,
        id: &str,
        ops: &[Op],
        before: Option<&Thread>,
    ) -> Option<i64> {
        if !net::not_reached(error) {
            return None;
        }
        let action = self.enqueue(id, ops, before)?;
        eprintln!("fax: offline queued actions={}", self.offline.queue.len());
        Some(action)
    }

    /// A label change that is not an action of the notice, for example the read mark of
    /// a thread that opens. When the thread waits in the queue, the change goes to the end
    /// of the queue and shows at once. True when it did.
    pub(super) fn queue_change(&mut self, id: &str, change: &super::Change, cx: &mut Context<Self>) -> bool {
        if !self.offline.waits(id) {
            return false;
        }
        let ops = [Op::Labels { add: change.add.clone(), remove: change.remove.clone() }];
        if self.enqueue(id, &ops, None).is_none() {
            return false;
        }
        self.changed(id, change);
        self.replay(cx);
        true
    }

    /// The result of the request of `modify`. A change that did not reach Gmail waits in
    /// the queue and shows at once.
    pub(super) fn modified(
        &mut self,
        session: &Arc<Gmail>,
        id: &str,
        change: &super::Change,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        // After a sign-out, the answer belongs to the old account.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        let error = match result {
            Ok(()) => {
                self.changed(id, change);
                return self.replay(cx);
            }
            Err(error) => error,
        };
        let ops = [Op::Labels { add: change.add.clone(), remove: change.remove.clone() }];
        if self.queue_failed(&error, id, &ops, None).is_some() {
            self.changed(id, change);
            return cx.notify();
        }
        self.set_status(error.to_string(), cx);
    }

    /// Take an action out of the queue for an undo. True when its requests did not
    /// go: nothing must go to Gmail then. An action whose requests go now sends its
    /// inverse when Gmail accepted them.
    pub(super) fn unqueue(&mut self, action: i64) -> bool {
        if let Some((flight, undone)) = &mut self.offline.flight
            && *flight == action
        {
            *undone = true;
            return true;
        }
        let queued = self.offline.queue.iter().any(|queued| queued.action == action);
        if queued {
            self.drop_queued(action);
        }
        queued
    }

    fn drop_queued(&mut self, action: i64) {
        self.offline.queue.retain(|queued| queued.action != action);
        let account = self.offline.account.clone();
        self.local.store.dequeue(&account, action);
    }

    /// Write the queue into a new store after "Clear local mail". It has no mail content.
    /// The outbox also stays: its messages are not in Gmail yet.
    pub(super) fn keep_queue(&mut self) {
        let account = self.offline.account.clone();
        for queued in &self.offline.queue {
            self.local.store.enqueue(&account, queued);
        }
        self.keep_outbox();
    }

    /// The changes in the queue and the messages in the outbox that a sign-out would drop.
    fn waiting(&self) -> (usize, usize) {
        if self.gmail.is_some() {
            (self.offline.queue.len(), self.unsent.list.len())
        } else {
            (mail_store::queued_in_file(), mail_store::unsent_in_file())
        }
    }

    /// The warning that a click to drop the queue shows in a dialog, while its second
    /// click can come. `None` when no warning shows.
    pub(super) fn drop_warning(&self) -> Option<String> {
        self.offline.warned?;
        let (changes_count, messages_count) = self.waiting();
        Some(format!("{}. Import again to drop them.", waiting_text(changes_count, messages_count)))
    }

    /// Give the threads the changes of the queue. A thread that a queued change took out
    /// of the open view leaves the list.
    pub(super) fn overlay(&mut self, threads: Vec<Thread>) -> Vec<Thread> {
        if self.offline.queue.is_empty() {
            return threads;
        }
        let mut shown = Vec::with_capacity(threads.len());
        for mut thread in threads {
            if !self.offline.waits(&thread.id) {
                shown.push(thread);
                continue;
            }
            self.offline.overlay_one(&mut thread);
            if in_view(&thread, &self.loaded) {
                shown.push(thread);
            } else {
                self.listed.retain(|r| r.id != thread.id);
                let meta = self.meta.remove(&thread.id);
                self.stow(thread, meta);
            }
        }
        self.list_moved_in(&mut shown);
        shown
    }

    /// Show in the inbox list each thread that a queued action moves there. Gmail does
    /// not list it until it has the change, and a sync would remove it. The thread goes
    /// above the first thread with an older newest message, as `put_back` does.
    fn list_moved_in(&mut self, shown: &mut Vec<Thread>) {
        if self.loaded != INBOX {
            return;
        }
        let account = self.offline.account.clone();
        let mut moved: Vec<String> = Vec::new();
        for queued in self.offline.queue.iter().filter(|queued| queued.ops.iter().any(adds_inbox)) {
            if !moved.contains(&queued.thread) && !self.listed.iter().any(|r| r.id == queued.thread) {
                moved.push(queued.thread.clone());
            }
        }
        for id in moved {
            let (mut thread, meta) = match self.store.get(&id) {
                Some(stored) => (stored.thread.clone(), ThreadMeta { history_id: stored.meta.history_id.clone(), bodies: stored.meta.bodies }),
                None => {
                    let r = ThreadRef { id: id.clone(), history_id: String::new() };
                    let Some((thread, history_id)) = self.local.store.heads(&account, &[r]).pop() else {
                        continue;
                    };
                    (thread, ThreadMeta { history_id, bodies: false })
                }
            };
            self.offline.overlay_one(&mut thread);
            if !in_view(&thread, &self.loaded) {
                continue;
            }
            self.store.remove(&id);
            let date = thread.last().date;
            let older = shown.iter().position(|t| t.last().date < date);
            let at = older
                .and_then(|older| self.listed.iter().position(|r| r.id == shown[older].id))
                .unwrap_or(self.listed.len());
            self.listed.insert(at, ThreadRef { id: id.clone(), history_id: meta.history_id.clone() });
            self.meta.insert(id, meta);
            shown.insert(older.unwrap_or(shown.len()), thread);
        }
    }

    /// A thread of the open view that does not belong there any more leaves it, into the
    /// store: the undo or the refusal of a queued move to the inbox.
    pub(super) fn leave_view(&mut self, id: &str) {
        if self.threads.iter().any(|t| t.id == id && !in_view(t, &self.loaded)) {
            self.take_out(id);
            if self.selected.as_deref() == Some(id) {
                self.selected = None;
            }
        }
    }

    /// A click that would drop the queue and the outbox: sign-out, or "Clear local
    /// mail" while signed out. When changes or messages wait, the first click only says
    /// so, in the status line and in the lines of the sidebar. True when the click can
    /// go on.
    pub(super) fn confirm_drop(&mut self, cx: &mut Context<Self>) -> bool {
        let (changes_count, messages_count) = self.waiting();
        let count = changes_count + messages_count;
        if count == 0 || self.offline.warned == Some(count) {
            self.offline.warned = None;
            self.offline.warning = None;
            return true;
        }
        self.offline.warned = Some(count);
        // The count comes first: the status line cuts a long text.
        let text = format!("{}. Click again to drop them", waiting_text(changes_count, messages_count));
        self.set_status(text.clone(), cx);
        self.offline.warning = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WARNING_TIME).await;
            this.update(cx, |this, cx| {
                this.offline.warned = None;
                if this.status == text {
                    this.set_status("", cx);
                }
                cx.notify();
            })
            .ok();
        }));
        false
    }

    /// Send the queue to Gmail, one action after the other. Demo mode sends nothing.
    pub(super) fn replay(&mut self, cx: &mut Context<Self>) {
        self.send_outbox(cx);
        if self.offline.sending || self.offline.queue.is_empty() {
            return;
        }
        let (Some(gmail), false) = (self.gmail.clone(), self.config.is_err()) else {
            return;
        };
        self.offline.sending = true;
        self.offline.report = Report::default();
        cx.notify();
        let session = gmail.clone();
        cx.spawn(async move |this, cx| {
            // Background work waits while the queue goes.
            let _busy = gmail.busy();
            loop {
                let next = this.update(cx, |this, _| this.next_queued(&session));
                let Ok(Some(queued)) = next else {
                    break;
                };
                let result = loop {
                    if let Some(wait) = gmail.bulk_wait(Op::cost(&queued.ops)) {
                        cx.background_executor().timer(wait).await;
                        continue;
                    }
                    let (gmail, id, ops) = (gmail.clone(), queued.thread.clone(), queued.ops.clone());
                    let result = cx
                        .background_executor()
                        .spawn(async move { bulk::send_checked(&gmail, &id, &ops) })
                        .await;
                    // Gmail did not do a request that it limited, so it goes again.
                    match result.as_ref().err().and_then(|e| e.downcast_ref::<net::Limited>()) {
                        Some(limited) => {
                            let wait = limited.0.unwrap_or(bulk::LIMIT_WAIT);
                            cx.background_executor().timer(wait).await;
                        }
                        None => break result,
                    }
                };
                let go = this.update(cx, |this, cx| this.replayed(&session, queued, result, cx));
                if !go.unwrap_or(false) {
                    break;
                }
            }
            this.update(cx, |this, cx| this.replay_end(&session, cx)).ok();
        })
        .detach();
    }

    /// The first action of the queue, while the session is the one of the replay.
    pub(super) fn next_queued(&mut self, session: &Arc<Gmail>) -> Option<Queued> {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return None;
        }
        let queued = self.offline.queue.first()?.clone();
        self.offline.flight = Some((queued.action, false));
        Some(queued)
    }

    /// Take the result of the requests of one queued action. True when the replay goes
    /// on with the next one.
    pub(super) fn replayed(
        &mut self,
        session: &Arc<Gmail>,
        queued: Queued,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        let undone = self.offline.flight.take() == Some((queued.action, true));
        let id = queued.thread.as_str();
        let error = match result {
            Ok(()) => {
                self.drop_queued(queued.action);
                self.offline.report.sent += 1;
                // A sync can have loaded the thread before Gmail made the change.
                self.stale(id);
                if super::local_mail::throws_away(&queued.ops) {
                    self.thrown_on_disk(id);
                }
                if undone {
                    self.send_ops(id, undo_of(&queued.ops), None, cx);
                }
                return true;
            }
            Err(error) => error,
        };
        // No connection: the action stays in the queue for the next try, unless the user
        // undid it.
        if net::not_reached(&error) {
            if undone {
                self.drop_queued(queued.action);
            }
            return false;
        }
        // Google ended the session. The queue stays for the next sign-in.
        if super::session_end(&error.to_string()).is_some() {
            return false;
        }
        self.drop_queued(queued.action);
        if error.is::<net::NotFound>() {
            // Gmail no longer has the thread. The next sync removes it.
            self.offline.report.gone += 1;
            return true;
        }
        if !undone {
            // Gmail refused the change: the thread shows the state of Gmail again.
            let undo = undo_of(&queued.ops);
            let back = undo.iter().any(|op| match op {
                Op::Labels { add, .. } => add.iter().any(|label| label == INBOX),
                Op::Untrash => true,
                _ => false,
            });
            if back {
                self.removed.lock().unwrap().remove(id);
            }
            self.edit(id, &undo);
            self.leave_view(id);
            self.put_back(id, cx);
        }
        self.offline.report.failed += 1;
        self.offline.report.error.get_or_insert(error.to_string());
        cx.notify();
        true
    }

    /// A thread whose queued change Gmail refused goes back into the open view when it
    /// belongs there again: above the first thread with an older newest message. The
    /// next full sync gives the order of Gmail.
    fn put_back(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.listed.iter().any(|r| r.id == id) {
            return;
        }
        let Some(stored) = self.store.remove(id) else {
            return;
        };
        if !in_view(&stored.thread, &self.loaded) {
            self.store.insert(id.to_string(), stored);
            return;
        }
        let date = stored.thread.last().date;
        let older = self.threads.iter().find(|t| t.last().date < date).map(|t| t.id.clone());
        let at = older
            .and_then(|older| self.listed.iter().position(|r| r.id == older))
            .unwrap_or(self.listed.len());
        let (thread, meta) = (stored.thread, stored.meta);
        self.listed.insert(at, ThreadRef { id: id.to_string(), history_id: String::new() });
        self.place(vec![Fetched { thread, history_id: meta.history_id, full: meta.bodies }]);
        let threads = std::mem::take(&mut self.threads);
        self.set_threads(threads, cx);
    }

    /// The replay stopped: the queue is empty, the connection is gone, or the session
    /// ended. A change that Gmail refused shows in the status line.
    pub(super) fn replay_end(&mut self, session: &Arc<Gmail>, cx: &mut Context<Self>) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        self.offline.sending = false;
        self.offline.flight = None;
        let report = std::mem::take(&mut self.offline.report);
        let left = self.offline.queue.len();
        eprintln!(
            "fax: offline replay sent={} gone={} failed={} left={left}",
            report.sent, report.gone, report.failed
        );
        if let Some(error) = report.error {
            let changes = changes(report.failed);
            self.set_status(format!("{changes} refused by Gmail: {error}"), cx);
        }
        cx.notify();
    }

    /// The line in the sidebar while changes wait for Gmail. Nothing when the queue is
    /// empty.
    pub(super) fn render_offline(&self, p: Palette) -> Option<Div> {
        let count = self.offline.queue.len();
        if count == 0 {
            return None;
        }
        let (name, text) = if self.offline.warned.is_some() {
            ("triangle-alert", format!("Click again to drop {}", changes(count)))
        } else if self.offline.sending {
            ("refresh-cw", format!("Sending {} to Gmail…", changes(count)))
        } else {
            let verb = if count == 1 { "waits" } else { "wait" };
            ("cloud-off", format!("Offline. {} {verb}", changes(count)))
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h_8()
                .px_4()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(icon(name, p.text_tertiary))
                .child(div().flex_1().min_w_0().truncate().child(text)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

    use super::super::test_support::{fetched, ids, inbox, open, press, refs};
    use super::super::{Fax, Kind};
    use crate::gmail::{Gmail, INBOX, Op, UNREAD};
    use crate::net;

    const ME: &str = "me@example.com";

    /// A post that did not reach Gmail, as `net::call` gives it.
    fn lost() -> anyhow::Error {
        anyhow::Error::from(ureq::Error::HostNotFound).context(net::Unsure("host not found".into()))
    }

    /// The inbox with "a", "b" and "c", signed in as `ME`. `demo` sends no request.
    fn signed_in(cx: &mut TestAppContext, demo: bool) -> (AnyWindowHandle, Entity<Fax>) {
        let (window, fax) = inbox(cx, demo);
        with(cx, window, &fax, |fax, _, _| fax.me = ME.into());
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

    /// Do `kind` on `id`, and let its request fail without a connection.
    fn act_offline(fax: &mut Fax, id: &str, kind: Kind, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Fax>) {
        let session = fax.gmail.clone().unwrap();
        fax.act(id, kind, window, cx);
        let action = fax.next_action - 1;
        fax.finished(action, &session, Err(lost()), cx);
    }

    fn queued(fax: &Fax) -> Vec<(String, Vec<Op>)> {
        let disk: Vec<_> = fax.local.store.queue(ME).into_iter().map(|q| (q.thread, q.ops)).collect();
        let memory: Vec<_> = fax.offline.queue.iter().map(|q| (q.thread.clone(), q.ops.clone())).collect();
        assert_eq!(disk, memory, "the store has the queue of the app");
        memory
    }

    #[gpui_kit::test]
    fn an_action_without_a_connection_stays_and_waits(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Archive, window, cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert_eq!(queued(fax), [("b".to_string(), vec![Op::labels(&[], &[INBOX])])]);
            assert!(fax.status.is_empty(), "{}", fax.status);
            assert!(fax.notice.as_ref().is_some_and(|n| n.undo.is_some()), "Undo stays");
            assert!(fax.render_offline(crate::theme::palette(cx)).is_some());
            // An answer of Gmail keeps the rule of today: the change goes back.
            let session = fax.gmail.clone().unwrap();
            fax.act("c", Kind::Archive, window, cx);
            let action = fax.next_action - 1;
            fax.finished(action, &session, Err(anyhow::anyhow!("HTTP 400")), cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert_eq!(fax.status, "HTTP 400");
            assert_eq!(queued(fax).len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_sync_and_a_restart_do_not_show_the_old_state(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Archive, window, cx);
            act_offline(fax, "c", Kind::Star, window, cx);
            // Gmail still lists "b" in the inbox, and "c" without its star.
            let gmail = || vec![fetched("a", "2", false), fetched("b", "2", false), fetched("c", "2", false)];
            fax.set_listed(refs(&["a", "b", "c"]), gmail(), cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert!(fax.threads[1].starred());
            // A restart: the queue comes from the store, and shows on the stored list.
            fax.offline = super::Offline::default();
            fax.set_listed(refs(&["a", "b", "c"]), gmail(), cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            fax.load_queue(cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert!(fax.threads[1].starred());
            assert_eq!(queued(fax).len(), 2);
            // A sync while the replay sends the first action keeps both changes.
            let session = fax.gmail.clone().unwrap();
            assert_eq!(fax.next_queued(&session).unwrap().thread, "b");
            fax.set_listed(refs(&["a", "b", "c"]), gmail(), cx);
            assert_eq!(ids(fax), ["a", "c"]);
            assert!(fax.threads[1].starred());
            // A thread that loads its bodies gets the change too.
            let epoch = fax.epoch;
            fax.take_thread(&session, 0, "c".into(), epoch, Ok(Some(fetched("c", "3", true))), cx);
            assert!(fax.threads[1].starred());
        });
    }

    #[gpui_kit::test]
    fn a_star_and_an_unstar_without_a_connection_send_nothing(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        open(cx, window, "b");
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Star, window, cx);
            assert_eq!(queued(fax).len(), 1);
        });
        // The unstar goes to the queue, because the thread waits there, and cancels the star.
        press(cx, window, "s");
        with(cx, window, &fax, |fax, _, _| {
            assert!(queued(fax).is_empty());
            assert!(!fax.threads[1].starred());
        });
        // Archive and Move to inbox cancel each other too. Archive and star do not.
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "a", Kind::Archive, window, cx);
            fax.set_view(super::super::View::All, cx);
            fax.take_page(super::super::test_support::run(fax), &fax.gmail.clone().unwrap(), Ok((refs(&["a", "b", "c"]), None)), cx);
            fax.act("a", Kind::MoveToInbox, window, cx);
            assert!(queued(fax).is_empty());
            fax.act("a", Kind::Archive, window, cx);
            act_offline(fax, "c", Kind::Archive, window, cx);
            fax.act("c", Kind::Star, window, cx);
            assert_eq!(queued(fax).len(), 2, "{:?}", queued(fax));
        });
    }

    #[gpui_kit::test]
    fn actions_that_cancel_compare_label_sets_and_cancel_after_a_restart(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            // Gmail gives the labels in any order. Move to inbox puts INBOX at the end.
            fax.threads[1].messages[0].label_ids = vec![INBOX.into(), "Label_1".into()];
            fax.set_view(super::super::View::All, cx);
            let session = fax.gmail.clone().unwrap();
            fax.take_page(super::super::test_support::run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
            act_offline(fax, "b", Kind::Archive, window, cx);
            fax.act("b", Kind::MoveToInbox, window, cx);
            assert!(queued(fax).is_empty(), "{:?}", queued(fax));
            // A restart: the queue and the state before each action come from the store.
            act_offline(fax, "a", Kind::Star, window, cx);
            fax.offline = super::Offline::default();
            fax.load_queue(cx);
            assert_eq!(queued(fax).len(), 1);
            fax.act("a", Kind::Star, window, cx);
            assert!(queued(fax).is_empty(), "{:?}", queued(fax));
        });
    }

    #[gpui_kit::test]
    fn the_read_mark_of_an_opened_thread_waits_without_a_connection(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, _, cx| {
            let read = super::super::Change { add: Vec::new(), remove: vec![UNREAD.into()] };
            let session = fax.gmail.clone().unwrap();
            fax.modified(&session, "b", &read, Err(lost()), cx);
            assert_eq!(queued(fax), [("b".to_string(), vec![Op::labels(&[], &[UNREAD])])]);
            assert!(fax.status.is_empty(), "{}", fax.status);
            // The next change of a thread that waits goes to the end of the queue.
            fax.modify("b", vec!["L1".into()], Vec::new(), cx);
            assert_eq!(queued(fax).len(), 2);
            assert!(fax.threads[1].has_label("L1"));
        });
    }

    /// The read mark of a thread of another account fails after a switch of the
    /// account. It does not go into the queue of the account of now.
    #[gpui_kit::test]
    fn a_read_mark_of_an_old_session_does_not_wait_in_the_queue(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, _, cx| {
            let read = super::super::Change { add: Vec::new(), remove: vec![UNREAD.into()] };
            let old = Arc::new(Gmail::offline());
            fax.modified(&old, "b", &read, Err(lost()), cx);
            assert!(queued(fax).is_empty(), "{:?}", queued(fax));
            assert!(fax.status.is_empty(), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn undo_of_a_queued_action_takes_it_out_and_sends_nothing(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        open(cx, window, "b");
        with(cx, window, &fax, |fax, window, cx| act_offline(fax, "b", Kind::Archive, window, cx));
        press(cx, window, "z");
        with(cx, window, &fax, |fax, _, _| {
            assert!(queued(fax).is_empty());
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(fax.threads[1].has_label(INBOX));
            assert!(fax.actions.is_empty(), "no inverse request");
        });
        // An undo whose request does not reach Gmail waits in the queue.
        with(cx, window, &fax, |fax, _, cx| {
            let session = fax.gmail.clone().unwrap();
            let undo = [Op::labels(&[INBOX], &[])];
            fax.undo_finished("a", &session, &undo, Err(lost()), cx);
            assert_eq!(queued(fax), [("a".to_string(), undo.to_vec())]);
            assert!(fax.threads[0].has_label(INBOX));
        });
    }

    /// The thread "z" is in All Mail, with no label. It is not in the inbox list of Gmail.
    fn all_mail_with_z(fax: &mut Fax, cx: &mut gpui_kit::Context<Fax>) {
        fax.set_view(super::super::View::All, cx);
        let mut z = fetched("z", "1", true);
        z.thread.messages[0].label_ids.clear();
        let all = vec![fetched("a", "1", true), fetched("b", "1", true), fetched("c", "1", true), z];
        fax.set_listed(refs(&["a", "b", "c", "z"]), all, cx);
    }

    /// The list of the inbox as a sync gives it: Gmail does not have the move yet.
    fn sync_inbox(fax: &mut Fax, cx: &mut gpui_kit::Context<Fax>) {
        let gmail = vec![fetched("a", "1", true), fetched("b", "1", true), fetched("c", "1", true)];
        fax.set_listed(refs(&["a", "b", "c"]), gmail, cx);
    }

    #[gpui_kit::test]
    fn a_queued_move_to_inbox_shows_in_the_inbox_and_a_sync_keeps_it(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            all_mail_with_z(fax, cx);
            act_offline(fax, "z", Kind::MoveToInbox, window, cx);
            assert_eq!(queued(fax).len(), 1);
            // The inbox shows the thread at once, in the place of its date.
            fax.set_view(super::super::View::Inbox, cx);
            assert_eq!(ids(fax), ["a", "b", "c", "z"]);
            assert!(fax.listed.iter().any(|r| r.id == "z"));
            // A sync lists the inbox without it. It stays while its row is in the queue.
            sync_inbox(fax, cx);
            assert_eq!(ids(fax), ["a", "b", "c", "z"]);
            assert!(fax.threads[3].has_label(INBOX));
            // A thread that a sync lists again does not show twice.
            fax.set_listed(refs(&["a", "z", "b", "c"]), Vec::new(), cx);
            assert_eq!(ids(fax).iter().filter(|id| *id == "z").count(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_queued_move_to_inbox_shows_after_a_restart(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            all_mail_with_z(fax, cx);
            act_offline(fax, "z", Kind::MoveToInbox, window, cx);
            // A restart: the app has no data of "z" in memory, only the stored headers.
            let mut z = fetched("z", "1", true).thread;
            z.messages[0].label_ids.clear();
            fax.local.store.put(ME, &[(&z, "1")]);
            fax.store.clear();
            fax.lists.clear();
            fax.offline = super::Offline::default();
            fax.set_view(super::super::View::Inbox, cx);
            sync_inbox(fax, cx);
            fax.load_queue(cx);
            assert_eq!(ids(fax), ["a", "b", "c", "z"]);
            assert!(fax.threads[3].has_label(INBOX));
        });
    }

    #[gpui_kit::test]
    fn undo_of_a_queued_move_to_inbox_takes_the_thread_out_of_the_inbox(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            all_mail_with_z(fax, cx);
            act_offline(fax, "z", Kind::MoveToInbox, window, cx);
            fax.set_view(super::super::View::Inbox, cx);
            sync_inbox(fax, cx);
            assert_eq!(ids(fax), ["a", "b", "c", "z"]);
            fax.undo(window, cx);
            assert!(queued(fax).is_empty());
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(!fax.listed.iter().any(|r| r.id == "z"));
            sync_inbox(fax, cx);
            assert_eq!(ids(fax), ["a", "b", "c"]);
        });
    }

    #[gpui_kit::test]
    fn a_refused_move_to_inbox_leaves_the_inbox(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            all_mail_with_z(fax, cx);
            act_offline(fax, "z", Kind::MoveToInbox, window, cx);
            fax.set_view(super::super::View::Inbox, cx);
            assert_eq!(ids(fax), ["a", "b", "c", "z"]);
            let session = fax.gmail.clone().unwrap();
            let z = fax.next_queued(&session).unwrap();
            let refused = net::Unsure("HTTP 503".into()).into();
            assert!(fax.replayed(&session, z, Err(refused), cx));
            assert_eq!(ids(fax), ["a", "b", "c"]);
        });
    }

    #[gpui_kit::test]
    fn a_bulk_action_without_a_connection_waits_and_undo_takes_it_out(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        open(cx, window, "a");
        press(cx, window, "x");
        press(cx, window, "shift-j");
        press(cx, window, "e");
        with(cx, window, &fax, |fax, _, cx| {
            let session = fax.gmail.clone().unwrap();
            let action = fax.next_action - 1;
            let ops = [Op::labels(&[], &[INBOX])];
            for (index, id) in ["a", "b"].iter().enumerate() {
                fax.bulk_item(action, false, index, id, &ops, &session, Err(lost()), cx);
            }
            assert_eq!(ids(fax), ["c"]);
            assert_eq!(queued(fax).len(), 2);
        });
        press(cx, window, "z");
        with(cx, window, &fax, |fax, _, _| {
            assert!(queued(fax).is_empty());
            assert_eq!(ids(fax), ["a", "b", "c"]);
        });
    }

    #[gpui_kit::test]
    fn the_replay_drops_each_row_that_gmail_answered(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            for id in ["a", "b", "c"] {
                act_offline(fax, id, Kind::Archive, window, cx);
            }
            assert!(fax.threads.is_empty());
            let session = fax.gmail.clone().unwrap();
            let next = |fax: &mut Fax| fax.next_queued(&session).unwrap();
            // Accepted: the row goes.
            let a = next(fax);
            assert!(fax.replayed(&session, a, Ok(()), cx));
            // Still no connection: the row stays, and the replay stops.
            let b = next(fax);
            assert!(!fax.replayed(&session, b, Err(lost()), cx));
            assert_eq!(queued(fax).len(), 2);
            // HTTP 404: the row goes, and the replay goes on.
            let b = next(fax);
            assert!(fax.replayed(&session, b, Err(net::NotFound("HTTP 404".into()).into()), cx));
            // Another answer of Gmail: the row goes, and the change goes back.
            let c = next(fax);
            let refused = net::Unsure("HTTP 503".into()).into();
            assert!(fax.replayed(&session, c, Err(refused), cx));
            assert!(queued(fax).is_empty());
            // "c" is back in the inbox. Gmail did the archive of "a".
            assert_eq!(ids(fax), ["c"]);
            assert!(fax.threads[0].has_label(INBOX));
            assert!(!fax.store["a"].thread.has_label(INBOX));
            fax.offline.sending = true;
            fax.replay_end(&session, cx);
            assert!(!fax.offline.sending);
            assert_eq!(fax.status, "1 change refused by Gmail: HTTP 503");
            assert!(fax.render_offline(crate::theme::palette(cx)).is_none());
        });
    }

    #[gpui_kit::test]
    fn an_undo_while_the_queue_sends_the_action_sends_the_inverse(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        open(cx, window, "b");
        with(cx, window, &fax, |fax, window, cx| act_offline(fax, "b", Kind::Archive, window, cx));
        let session = cx.read(|cx| fax.read(cx).gmail.clone().unwrap());
        let b = with(cx, window, &fax, |fax, _, _| fax.next_queued(&session).unwrap());
        press(cx, window, "z");
        with(cx, window, &fax, |fax, _, cx| {
            assert_eq!(ids(fax), ["a", "b", "c"]);
            // Gmail did the archive. The thread waits in no queue, so the inverse goes at once.
            assert!(fax.replayed(&session, b, Ok(()), cx));
            assert!(queued(fax).is_empty());
            assert!(fax.threads[1].has_label(INBOX));
        });
    }

    #[gpui_kit::test]
    fn a_check_that_works_sends_the_queue(cx: &mut TestAppContext) {
        // Requests fail without network in this account, as an answer of Gmail would.
        let (window, fax) = signed_in(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.enqueue("b", &[Op::labels(&[], &[INBOX])], None);
            let session = fax.gmail.clone().unwrap();
            fax.checked(&session, Ok("5".into()), cx);
            assert!(fax.offline.sending);
        });
        // The queue waits while the sync of the check loads the view.
        cx.executor().advance_clock(std::time::Duration::from_secs(30));
        cx.run_until_parked();
        with(cx, window, &fax, |fax, _, _| {
            assert!(!fax.offline.sending);
            assert!(queued(fax).is_empty());
            assert!(fax.status.contains("1 change refused by Gmail"), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn sign_out_warns_once_and_clear_keeps_the_queue(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Archive, window, cx);
            fax.clear_local_mail(cx);
            assert_eq!(queued(fax).len(), 1, "the queue has no mail content and stays");
            assert!(!fax.confirm_drop(cx));
            assert_eq!(fax.status, "1 change not in Gmail yet. Click again to drop them");
            assert!(fax.render_offline(crate::theme::palette(cx)).is_some());
            assert_eq!(fax.offline.warned, Some(1));
            assert!(fax.confirm_drop(cx));
            fax.sign_out(cx);
            assert!(fax.offline.queue.is_empty());
            // Signed out, no file of the user has a queue in a test build.
            assert!(fax.confirm_drop(cx));
            fax.gmail = Some(Arc::new(Gmail::offline()));
        });
    }

    /// The id of a Google client, put together at run time: the source has no client ID.
    fn other_id() -> String {
        format!("210987654321-other.{}", ["apps", "googleusercontent", "com"].join("."))
    }

    fn import_other(fax: &mut Fax, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Fax>) {
        let text = format!(
            r#"{{ "version": 1, "google_client": {{ "id": "{}", "secret": "demo-secret-0000" }} }}"#,
            other_id()
        );
        fax.import_text(&text, window, cx);
    }

    #[gpui_kit::test]
    fn an_import_that_changes_the_client_needs_a_second_import_while_changes_wait(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, false);
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Archive, window, cx);
            import_other(fax, window, cx);
        });
        press(cx, window, "enter");
        with(cx, window, &fax, |fax, _, _| {
            assert_eq!(fax.status, "1 change not in Gmail yet. Click again to drop them");
            assert_eq!(fax.offline.warned, Some(1));
            assert!(fax.setup_file_is_open(), "the dialog stays");
            assert_eq!(fax.drop_warning().as_deref(), Some("1 change not in Gmail yet. Import again to drop them."));
            assert_eq!(queued(fax).len(), 1);
        });
        // The second import goes on. A test build writes no configuration, so it stops
        // at the error of the save, after the warning.
        press(cx, window, "enter");
        with(cx, window, &fax, |fax, _, _| {
            assert_eq!(fax.offline.warned, None);
            assert!(fax.setup_file_is_open());
        });
    }

    #[gpui_kit::test]
    fn an_import_without_a_new_client_or_without_waiting_changes_needs_no_warning(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, false);
        // The same client: no sign-out, so no warning, also while changes wait.
        with(cx, window, &fax, |fax, window, cx| {
            let mut config = crate::ui::test_support::config();
            config.google_client_id = other_id();
            fax.config = Ok(config);
            act_offline(fax, "b", Kind::Archive, window, cx);
            import_other(fax, window, cx);
        });
        press(cx, window, "enter");
        with(cx, window, &fax, |fax, _, _| {
            assert!(fax.status.is_empty(), "{}", fax.status);
            assert_eq!(fax.offline.warned, None);
        });
        // A new client without waiting changes: no warning either.
        let (window, fax) = signed_in(cx, false);
        with(cx, window, &fax, import_other);
        press(cx, window, "enter");
        with(cx, window, &fax, |fax, _, _| {
            assert!(fax.status.is_empty(), "{}", fax.status);
            assert_eq!(fax.offline.warned, None);
        });
    }

    #[gpui_kit::test]
    fn the_warning_of_a_click_that_drops_the_queue_ends(cx: &mut TestAppContext) {
        let (window, fax) = signed_in(cx, true);
        with(cx, window, &fax, |fax, window, cx| {
            act_offline(fax, "b", Kind::Archive, window, cx);
            assert!(!fax.confirm_drop(cx));
        });
        // A click long after the warning is a first click again.
        cx.executor().advance_clock(super::WARNING_TIME + std::time::Duration::from_secs(1));
        cx.run_until_parked();
        with(cx, window, &fax, |fax, _, cx| {
            assert_eq!(fax.offline.warned, None);
            assert!(fax.status.is_empty(), "{}", fax.status);
            assert!(!fax.confirm_drop(cx));
            assert_eq!(queued(fax).len(), 1);
        });
    }
}
