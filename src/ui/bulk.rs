//! Bulk actions on the selection, with the keys of the single actions. The change shows
//! at once for each thread. The requests go one thread after the other, in the order of
//! the list, at the pace of the quota budget (`Gmail::bulk_wait`). One Undo reverses
//! the set. A thread whose request fails goes back as it was, and only that thread.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::{Done, Kind, kbd, plan};
use super::{Fax, icon};
use crate::gmail::{Gmail, Op, SPAM, Thread};
use crate::net::{self, Tally};
use crate::theme::{self, Palette};

/// The wait after a rate limit when Gmail sends no `Retry-After`.
pub(super) const LIMIT_WAIT: Duration = Duration::from_secs(5);

/// A bulk action whose requests run, or the last one, which the notice can undo.
pub(super) struct Bulk {
    name: &'static str,
    items: Vec<Item>,
    running: bool,
    /// The user undid the action. The requests that did not go yet do not go.
    undone: bool,
    /// The first error, for the status line.
    error: Option<String>,
    /// The text of the notice: what the action did.
    text: String,
    /// The open thread before the action, when the action took it out of the list.
    /// Undo opens it again.
    open: Option<String>,
}

impl Bulk {
    pub(super) fn running(&self) -> bool {
        self.running
    }

    /// The threads of the action, each with `true` while its requests did not go yet.
    pub(super) fn threads(&self) -> impl Iterator<Item = (&str, bool)> {
        let items = self.items.iter();
        items.map(|item| (item.done.thread.as_str(), item.state == State::Waiting))
    }
}

struct Item {
    done: Done,
    ops: Vec<Op>,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Waiting,
    Done,
    Failed,
}

/// The threads of `selected` that `kind` changes. A star and a label go on the threads
/// that do not have them. When each thread has them, the action removes them.
pub(super) fn targets<'a>(kind: &Kind, selected: &[&'a Thread]) -> Vec<&'a Thread> {
    let junk = |t: &Thread| t.in_trash() || t.has_label(SPAM);
    let filter = |keep: &dyn Fn(&Thread) -> bool| -> Vec<&'a Thread> {
        selected.iter().copied().filter(|t| keep(t)).collect()
    };
    match kind {
        Kind::Star if selected.iter().any(|t| !t.starred()) => filter(&|t| !t.starred()),
        Kind::Label(id) if selected.iter().any(|t| !t.has_label(id)) => {
            filter(&|t| !t.has_label(id))
        }
        Kind::Star | Kind::Label(_) => selected.to_vec(),
        Kind::Archive | Kind::MoveToInbox => {
            filter(&|t| !junk(t) && plan(kind, t, "").is_some())
        }
        Kind::Delete => filter(&|t| !t.in_trash()),
        Kind::Restore => filter(&|t| t.in_trash()),
        Kind::Spam => filter(&|t| !t.has_label(SPAM)),
        Kind::NotSpam => filter(&|t| t.has_label(SPAM)),
        Kind::MarkRead | Kind::MarkUnread => filter(&|t| plan(kind, t, "").is_some()),
    }
}

/// The action of `#` and `!` on the selection: when each thread is in the trash, or in
/// spam, they take the threads back out, as on one thread.
fn move_kind(kind: Kind, selected: &[&Thread]) -> Kind {
    let all = |test: &dyn Fn(&Thread) -> bool| !selected.is_empty() && selected.iter().all(|t| test(t));
    match kind {
        Kind::Delete if all(&Thread::in_trash) => Kind::Restore,
        Kind::Spam if all(&|t| t.has_label(SPAM)) => Kind::NotSpam,
        kind => kind,
    }
}

/// Gmail has the change of `ops` on `thread`: they change nothing more.
pub(super) fn applied(thread: &Thread, ops: &[Op]) -> bool {
    let mut after = thread.clone();
    ops.iter().for_each(|op| after.apply(op));
    after == *thread
}

/// The name of the action for the status line, and the notice for `n` threads.
fn texts(kind: &Kind, adds: bool, label: &str, n: usize) -> (&'static str, String) {
    let noun = if n == 1 { "conversation" } else { "conversations" };
    let done = |verb: &str| format!("{n} {noun} {verb}");
    match kind {
        Kind::Archive => ("Archive", done("archived")),
        Kind::MoveToInbox => ("Move to inbox", done("moved to Inbox")),
        Kind::Restore => ("Move to inbox", done("moved to Inbox")),
        Kind::NotSpam => ("Not spam", done("moved to Inbox")),
        Kind::Delete => ("Delete", done("moved to Trash")),
        Kind::Spam => ("Report spam", done("marked as spam")),
        Kind::MarkUnread => ("Mark as unread", done("marked as unread")),
        Kind::MarkRead => ("Mark as read", done("marked as read")),
        Kind::Star if adds => ("Star", done("starred")),
        Kind::Star => ("Remove star", format!("Star removed from {n} {noun}")),
        Kind::Label(_) if adds => ("Label", format!("Label {label} added to {n} {noun}")),
        Kind::Label(_) => ("Label", format!("Label {label} removed from {n} {noun}")),
    }
}

/// A row of the selection panel.
pub(super) struct Choice {
    pub(super) kind: Option<Kind>,
    icon: &'static str,
    name: &'static str,
    key: &'static str,
    /// Why the action is off. It changes none of the selected threads.
    pub(super) off: Option<&'static str>,
}

/// The actions for the selected threads. `labels` says if the user has labels.
pub(super) fn choices(selected: &[&Thread], labels: bool) -> Vec<Choice> {
    let choice = |kind: Kind, icon, name, key, reason| {
        let off = targets(&kind, selected).is_empty().then_some(reason);
        Choice {
            kind: Some(kind),
            icon,
            name,
            key,
            off,
        }
    };
    let starred = selected.iter().all(|t| t.starred());
    vec![
        choice(Kind::Archive, "archive", "Archive", "E", "Not in the Inbox"),
        choice(
            Kind::MoveToInbox,
            "inbox",
            "Move to inbox",
            "⇧E",
            "Not archived",
        ),
        match move_kind(Kind::Spam, selected) {
            Kind::NotSpam => choice(Kind::NotSpam, "shield-check", "Not spam", "!", ""),
            kind => choice(kind, "octagon-alert", "Report spam", "!", "Already spam"),
        },
        match move_kind(Kind::Delete, selected) {
            Kind::Restore => choice(Kind::Restore, "inbox", "Move to inbox", "#", ""),
            kind => choice(kind, "trash", "Delete", "#", "Already in Trash"),
        },
        choice(Kind::MarkRead, "mail-open", "Mark as read", "⇧I", "Already read"),
        choice(Kind::MarkUnread, "mail", "Mark as unread", "⇧U", "Already unread"),
        if starred {
            choice(Kind::Star, "star-fill", "Remove star", "S", "")
        } else {
            choice(Kind::Star, "star", "Star", "S", "")
        },
        Choice {
            kind: None,
            icon: "tag",
            name: "Labels",
            key: "L",
            off: (!labels).then_some("No labels"),
        },
    ]
}

impl Fax {
    /// The action of a key on the selection. The result is false for a key that is not
    /// an action. Keys that answer the open thread do nothing while a selection exists,
    /// because the panel of the selection covers the thread.
    pub(super) fn selection_key(
        &mut self,
        key: &str,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let kind = match (key, shift) {
            ("e", false) => Kind::Archive,
            ("e", true) => Kind::MoveToInbox,
            ("#", false) => Kind::Delete,
            ("!", false) => Kind::Spam,
            ("u", true) => Kind::MarkUnread,
            ("i", true) => Kind::MarkRead,
            ("s", false) => Kind::Star,
            ("l", false) => {
                self.open_labels(window, cx);
                return true;
            }
            ("r" | "a" | "f" | "v", false) => return true,
            _ => return false,
        };
        self.bulk_act(kind, window, cx);
        true
    }

    /// Do `kind` on the selected threads that it changes.
    pub(super) fn bulk_act(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.loaded.clone();
        let label = self.label_name(&kind);
        let selected = self.selected_threads();
        let kind = move_kind(kind, &selected);
        let targets: Vec<Thread> = targets(&kind, &selected).into_iter().cloned().collect();
        let Some(first) = targets.first() else {
            return;
        };
        let adds = match &kind {
            Kind::Star => !first.starred(),
            Kind::Label(id) => !first.has_label(id),
            _ => true,
        };
        let (name, text) = texts(&kind, adds, &label, targets.len());
        let leaves = |t: &Thread| {
            let mut after = t.clone();
            plan(&kind, t, "").into_iter().flat_map(|p| p.ops).for_each(|op| after.apply(&op));
            !super::actions::in_view(&after, &source)
        };
        // The open thread moves to the next row that stays before the threads leave, so
        // that no thread of the set opens on the way. Opening loads bodies and marks read.
        let open = self
            .selected
            .clone()
            .filter(|open| targets.iter().any(|t| t.id == *open && leaves(t)));
        if let Some(open) = open.clone() {
            let gone: Vec<&str> = targets.iter().filter(|t| leaves(t)).map(|t| t.id.as_str()).collect();
            let order = self.order();
            let at = order.iter().position(|id| *id == open).unwrap_or(0);
            let stays = |id: &&String| !gone.contains(&id.as_str());
            let next = order[at..].iter().find(stays).or_else(|| order[..at].iter().rev().find(stays));
            match next.cloned() {
                Some(next) => self.select(&next, window, cx),
                None => self.selected = None,
            }
        }
        // From the bottom up, so that each record has the place of its thread before the
        // action.
        let mut ids: Vec<(usize, String)> = targets
            .iter()
            .map(|t| (self.listed.iter().position(|r| r.id == t.id).unwrap_or(usize::MAX), t.id.clone()))
            .collect();
        ids.sort();
        let mut items = Vec::new();
        for (_, id) in ids.iter().rev() {
            if let Some((done, plan)) = self.begin(id, &kind, window, cx) {
                items.push(Item {
                    done,
                    ops: plan.ops,
                    state: State::Waiting,
                });
            }
        }
        items.reverse();
        let jobs: Vec<(String, Vec<Op>)> = items
            .iter()
            .map(|item| (item.done.thread.clone(), item.ops.clone()))
            .collect();
        let action = self.next_action;
        self.next_action += 1;
        self.actions.retain(|_, done| done.status == super::actions::Status::Running);
        self.bulks.retain(|_, bulk| bulk.running);
        self.bulks.insert(
            action,
            Bulk {
                name,
                items,
                running: true,
                undone: false,
                error: None,
                text: text.clone(),
                open,
            },
        );
        self.show_notice(text, Some(action), cx);
        self.run_bulk(action, jobs, false, cx);
        cx.notify();
    }

    /// Send the requests of `jobs`, one thread after the other. `undo` says that they
    /// undo the bulk action `action`. Demo mode sends nothing.
    fn run_bulk(
        &mut self,
        action: u64,
        jobs: Vec<(String, Vec<Op>)>,
        undo: bool,
        cx: &mut Context<Self>,
    ) {
        let (Some(gmail), false) = (self.gmail.clone(), self.config.is_err()) else {
            if let Some(bulk) = self.bulks.get_mut(&action) {
                bulk.running = false;
                for item in &mut bulk.items {
                    item.state = State::Done;
                }
                if undo {
                    self.bulks.remove(&action);
                }
            }
            return;
        };
        let session = gmail.clone();
        cx.spawn(async move |this, cx| {
            let _busy = gmail.busy();
            let total = jobs.len();
            for (index, (id, ops)) in jobs.into_iter().enumerate() {
                let go = this.update(cx, |this, cx| this.bulk_goes(action, undo, &session, index, total, cx));
                if !go.unwrap_or(false) {
                    break;
                }
                let queued = this.update(cx, |this, cx| this.bulk_queued(action, undo, index, &id, &ops, cx));
                if queued.unwrap_or(false) {
                    continue;
                }
                let result = loop {
                    let wait = gmail.bulk_wait(Op::cost(&ops));
                    let wait = match wait {
                        Some(wait) => wait,
                        None => {
                            let (gmail, job, sent) = (gmail.clone(), id.clone(), ops.clone());
                            let result = cx
                                .background_executor()
                                .spawn(async move { send_checked(&gmail, &job, &sent) })
                                .await;
                            // Gmail did not do a request that it limited, so it goes again.
                            match result.as_ref().err().and_then(|e| e.downcast_ref::<net::Limited>()) {
                                Some(limited) => limited.0.unwrap_or(LIMIT_WAIT),
                                None => break result,
                            }
                        }
                    };
                    this.update(cx, |this, cx| this.bulk_waits(action, undo, index, total, wait, cx))
                        .ok();
                    cx.background_executor().timer(wait).await;
                };
                this.update(cx, |this, cx| this.bulk_item(action, undo, index, &id, &ops, &session, result, cx))
                    .ok();
            }
            this.update(cx, |this, cx| this.bulk_end(action, undo, &session, cx))
                .ok();
        })
        .detach();
    }

    /// The next request of the bulk action can go. It shows the progress.
    fn bulk_goes(
        &mut self,
        action: u64,
        undo: bool,
        session: &Arc<Gmail>,
        index: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return false;
        }
        let Some(bulk) = self.bulks.get(&action) else {
            return false;
        };
        if bulk.undone && !undo {
            return false;
        }
        if total > 1 {
            let name = if undo { "Undo" } else { bulk.name };
            self.set_status(format!("{name}: {index} of {total} done"), cx);
        }
        true
    }

    /// A thread that waits in the offline queue gets the requests at the end of the
    /// queue, so that Gmail gets the changes in their order. True when it did.
    fn bulk_queued(
        &mut self,
        action: u64,
        undo: bool,
        index: usize,
        id: &str,
        ops: &[Op],
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.offline.waits(id) {
            return false;
        }
        let item = self.bulks.get(&action).and_then(|bulk| bulk.items.get(index));
        let before = item.filter(|_| !undo).map(|item| item.done.before.clone());
        let queued = self.enqueue(id, ops, before.as_ref());
        if !undo && let Some(item) = self.bulks.get_mut(&action).and_then(|bulk| bulk.items.get_mut(index)) {
            item.state = State::Done;
            item.done.queued = queued;
        }
        self.replay(cx);
        true
    }

    fn bulk_waits(
        &mut self,
        action: u64,
        undo: bool,
        index: usize,
        total: usize,
        wait: Duration,
        cx: &mut Context<Self>,
    ) {
        // A short wait gives way to a view load. It is not worth a line.
        if wait < Duration::from_secs(1) {
            return;
        }
        if let Some(bulk) = self.bulks.get(&action) {
            let name = if undo { "Undo" } else { bulk.name };
            let seconds = super::seconds(wait);
            self.set_status(
                format!("{name}: {index} of {total} done. Gmail quota: next in {seconds} s"),
                cx,
            );
        }
    }

    /// Take the result of the requests of one thread. A failed thread goes back as it
    /// was, unless the user undid the action.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bulk_item(
        &mut self,
        action: u64,
        undo: bool,
        index: usize,
        id: &str,
        ops: &[Op],
        session: &Arc<Gmail>,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        if undo {
            if result.is_err()
                && let Some(bulk) = self.bulks.get_mut(&action)
            {
                bulk.items[index].state = State::Failed;
            }
            return self.undo_finished(id, session, ops, result, cx);
        }
        // A sync can have loaded the thread before Gmail made the change.
        self.stale(id);
        if result.is_ok() && super::local_mail::throws_away(ops) {
            self.thrown_on_disk(id);
        }
        let Some(bulk) = self.bulks.get_mut(&action) else {
            return;
        };
        let Err(error) = result else {
            bulk.items[index].state = State::Done;
            return;
        };
        // Without a connection, the change stays and waits in the offline queue.
        if !bulk.undone {
            let before = bulk.items[index].done.before.clone();
            if let Some(queued) = self.queue_failed(&error, id, ops, Some(&before)) {
                if let Some(item) = self.bulks.get_mut(&action).and_then(|bulk| bulk.items.get_mut(index)) {
                    item.state = State::Done;
                    item.done.queued = Some(queued);
                }
                return cx.notify();
            }
        }
        let Some(bulk) = self.bulks.get_mut(&action) else {
            return;
        };
        bulk.items[index].state = State::Failed;
        bulk.error.get_or_insert(error.to_string());
        if bulk.undone {
            return;
        }
        // The threads above it that left the list and stay out move its place up.
        let mut done = bulk.items[index].done.clone();
        let listed = |id: &str| self.listed.iter().any(|r| r.id == id);
        let above = bulk
            .items
            .iter()
            .filter(|item| item.done.index < done.index && item.state != State::Failed)
            .filter(|item| !listed(&item.done.thread))
            .count();
        done.index -= above.min(done.index);
        self.revert(&done);
        cx.notify();
    }

    /// All requests of the bulk action went, or it stopped.
    pub(super) fn bulk_end(
        &mut self,
        action: u64,
        undo: bool,
        session: &Arc<Gmail>,
        cx: &mut Context<Self>,
    ) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        let current = self.notice.as_ref().and_then(|n| n.undo) == Some(action);
        let Some(bulk) = self.bulks.get_mut(&action) else {
            return;
        };
        if undo {
            let failed = bulk.items.iter().filter(|i| i.state == State::Failed).count();
            let total = bulk.items.len();
            self.bulks.remove(&action);
            if failed > 0 {
                self.set_status(format!("Undo: {failed} of {total} not undone"), cx);
            } else {
                self.set_status("", cx);
            }
            return cx.notify();
        }
        bulk.running = false;
        if bulk.undone {
            // A thread whose change waits in the offline queue leaves it, and nothing goes.
            let queued: Vec<i64> = bulk
                .items
                .iter()
                .filter(|item| item.state == State::Done)
                .filter_map(|item| item.done.queued)
                .collect();
            let unqueued: Vec<i64> = queued.into_iter().filter(|queued| self.unqueue(*queued)).collect();
            let bulk = self.bulks.get_mut(&action).expect("the action exists");
            // The undo runs for the threads that Gmail changed. The state of each one
            // after the undo is its state before the action.
            let jobs: Vec<(String, Vec<Op>)> = bulk
                .items
                .iter_mut()
                .filter(|item| item.state == State::Done)
                .filter(|item| !item.done.queued.is_some_and(|queued| unqueued.contains(&queued)))
                .map(|item| {
                    item.state = State::Waiting;
                    (item.done.thread.clone(), item.done.undo.clone())
                })
                .collect();
            bulk.items.retain(|item| item.state == State::Waiting);
            bulk.running = true;
            self.set_status("", cx);
            return self.run_bulk(action, jobs, true, cx);
        }
        let failed = bulk.items.iter().filter(|i| i.state == State::Failed).count();
        let total = bulk.items.len();
        if failed == 0 {
            self.set_status("", cx);
        } else {
            let error = bulk.error.clone().unwrap_or_default();
            let text = format!("{}. {failed} failed", bulk.text);
            self.set_status(format!("{failed} of {total} not changed: {error}"), cx);
            if current && failed == total {
                self.notice = None;
            } else if current && let Some(notice) = &mut self.notice {
                notice.text = text.into();
            }
        }
        if !current || failed == total {
            self.bulks.remove(&action);
        }
        cx.notify();
    }

    /// Undo the bulk action `action`: each thread that did not fail goes back at once.
    /// The requests that did not go yet do not go. The inverse requests go for each
    /// thread that Gmail changed, when the last request of the action is done.
    pub(super) fn undo_bulk(&mut self, action: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bulk) = self.bulks.get_mut(&action) else {
            return;
        };
        if bulk.undone {
            return;
        }
        bulk.undone = true;
        let (running, open) = (bulk.running, bulk.open.clone());
        let reverted: Vec<Done> = bulk
            .items
            .iter()
            .filter(|item| item.state != State::Failed)
            .map(|item| item.done.clone())
            .collect();
        // From the top down, so that each thread goes back to its place.
        let mut ordered = reverted.clone();
        ordered.sort_by_key(|done| done.index);
        for done in &ordered {
            self.revert(done);
        }
        if let Some(open) = open
            && self.threads.iter().any(|t| t.id == open)
        {
            self.select(&open, window, cx);
        }
        // A done action sends the inverse requests now. A running one sends them at its end.
        if !running && let Some(gmail) = self.gmail.clone() {
            self.bulk_end(action, false, &gmail, cx);
        }
        self.show_notice("Action undone".into(), None, cx);
        cx.notify();
    }

    /// The panel of the detail pane while a selection exists: the count and the
    /// actions with their keys. An action that changes none of the threads is off and
    /// says why.
    pub(super) fn render_selection(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if self.selection.is_empty() {
            return None;
        }
        let selected = self.selected_threads();
        let count = self.selection.len();
        let noun = if count == 1 { "conversation" } else { "conversations" };
        let more = self.next_page.is_some();
        let rows = choices(&selected, !self.user_labels.is_empty())
            .into_iter()
            .map(|choice| {
                let off = choice.off.is_some();
                let row = div()
                    .id(SharedString::from(format!("bulk-{}", choice.name.to_lowercase().replace(' ', "-"))))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(32.))
                    .px(px(12.))
                    .rounded(theme::RADIUS_6)
                    .child(icon(choice.icon, if off { p.text_quaternary } else { p.text_tertiary }))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if off { p.text_quaternary } else { p.text })
                            .child(choice.name),
                    )
                    .child(div().flex_1())
                    .map(|row| match choice.off {
                        Some(reason) => row.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_quaternary)
                                .child(reason),
                        ),
                        None => row.child(kbd(choice.key, p)),
                    });
                if off {
                    return row.test_support();
                }
                let kind = choice.kind;
                row.cursor_pointer()
                    .hover(|style| style.bg(p.hover))
                    .on_click(cx.listener(move |this, _, window, cx| match kind.clone() {
                        Some(kind) => this.bulk_act(kind, window, cx),
                        None => this.open_labels(window, cx),
                    }))
                    .test_support()
            });
        let clear = div()
            .id("bulk-clear")
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(32.))
            .px(px(12.))
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .hover(|style| style.bg(p.hover))
            .on_click(cx.listener(|this, _, _, cx| this.clear_selection(cx)))
            .child(icon("x", p.text_tertiary))
            .child(div().flex_1().child("Clear selection"))
            .child(kbd("Esc", p))
            .test_support();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(360.))
                        .gap(px(2.))
                        .child(
                            div()
                                .px(px(12.))
                                .text_size(theme::TEXT_REGULAR)
                                .font_weight(theme::WEIGHT_SEMIBOLD)
                                .child(format!("{count} {noun} selected")),
                        )
                        .child(
                            div()
                                .px(px(12.))
                                .pb(px(12.))
                                .text_color(p.text_tertiary)
                                .child(if more {
                                    "Only the loaded rows. The view has more conversations."
                                } else if count == 1 {
                                    "Each key acts on it."
                                } else {
                                    "Each key acts on all of them."
                                }),
                        )
                        .children(rows)
                        .child(div().h_px().my(px(6.)).mx(px(12.)).bg(p.border))
                        .child(clear),
                ),
        )
    }
}

/// Send the requests of one thread. When Gmail may have done them and the answer does
/// not say so, a fresh read of the thread tells it. Nothing goes again blindly.
pub(super) fn send_checked(gmail: &Gmail, id: &str, ops: &[Op]) -> anyhow::Result<()> {
    let error = match gmail.change_bulk(id, ops) {
        Err(error) if error.is::<net::Unsure>() => error,
        result => return result,
    };
    match gmail.thread(id, false, &Tally::default()) {
        Ok(Some(fetched)) if applied(&fetched.thread, ops) => Ok(()),
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, applied, choices, move_kind, targets};
    use crate::gmail::{INBOX, Message, Op, SPAM, STARRED, TRASH, Thread, UNREAD};
    use std::sync::Arc;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::ui::{Fax, View};
    use crate::gmail::Gmail;
    use crate::jev::{Category, Triage};
    use crate::ui::test_support::{self, fetched, inbox, open, press, refs, run, selection};

    fn thread(id: &str, labels: &[&str]) -> Thread {
        Thread {
            id: id.into(),
            messages: vec![Message {
                id: format!("{id}-1"),
                from_name: String::new(),
                from_email: "ann@example.com".into(),
                to: String::new(),
                subject: String::new(),
                date: 0,
                snippet: String::new(),
                body: String::new(),
                html: None,
                unread: labels.contains(&UNREAD),
                label_ids: labels.iter().map(|l| l.to_string()).collect(),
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

    fn ids(threads: Vec<&Thread>) -> Vec<&str> {
        threads.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn a_star_or_a_label_goes_on_the_threads_without_it() {
        let (a, b) = (thread("a", &[INBOX, STARRED, "L1"]), thread("b", &[INBOX]));
        let both = [&a, &b];
        assert_eq!(ids(targets(&Kind::Star, &both)), ["b"]);
        assert_eq!(ids(targets(&Kind::Label("L1".into()), &both)), ["b"]);
        // When each one has it, the action removes it from each one.
        assert_eq!(ids(targets(&Kind::Star, &[&a])), ["a"]);
        assert_eq!(ids(targets(&Kind::Label("L1".into()), &[&a])), ["a"]);
    }

    /// In All Mail and in a search, the selection mixes threads of the inbox, archived
    /// threads and, with `in:anywhere`, spam and trash. Each action takes only the
    /// threads that it changes, and the panel says why an action is off.
    #[test]
    fn the_actions_of_a_mixed_selection_in_all_mail_and_in_a_search() {
        let inbox = thread("inbox", &[INBOX, UNREAD]);
        let archived = thread("archived", &["L1"]);
        let trashed = thread("trashed", &[TRASH]);
        let spam = thread("spam", &[SPAM]);
        let all_mail = [&inbox, &archived];
        assert_eq!(ids(targets(&Kind::Archive, &all_mail)), ["inbox"]);
        assert_eq!(ids(targets(&Kind::MoveToInbox, &all_mail)), ["archived"]);
        assert_eq!(ids(targets(&Kind::MarkRead, &all_mail)), ["inbox"]);
        assert_eq!(ids(targets(&Kind::MarkUnread, &all_mail)), ["archived"]);
        let anywhere = [&inbox, &trashed, &spam];
        assert_eq!(ids(targets(&Kind::Archive, &anywhere)), ["inbox"]);
        assert_eq!(ids(targets(&Kind::MoveToInbox, &anywhere)), Vec::<&str>::new());
        assert_eq!(ids(targets(&Kind::Delete, &anywhere)), ["inbox", "spam"]);
        assert_eq!(ids(targets(&Kind::Spam, &anywhere)), ["inbox", "trashed"]);
        // `#` and `!` take the threads back out when each one is in Trash or in Spam.
        assert_eq!(move_kind(Kind::Delete, &anywhere), Kind::Delete);
        assert_eq!(move_kind(Kind::Delete, &[&trashed]), Kind::Restore);
        assert_eq!(move_kind(Kind::Spam, &[&spam]), Kind::NotSpam);

        let off = |selected: &[&Thread], name: &str| {
            choices(selected, true)
                .into_iter()
                .find(|c| c.name == name)
                .unwrap()
                .off
        };
        assert_eq!(off(&[&archived], "Archive"), Some("Not in the Inbox"));
        assert_eq!(off(&[&archived], "Move to inbox"), None);
        assert_eq!(off(&[&inbox], "Mark as unread"), Some("Already unread"));
        assert_eq!(off(&[&archived], "Mark as unread"), None);
        assert_eq!(off(&[&archived], "Mark as read"), Some("Already read"));
        assert_eq!(off(&[&trashed], "Archive"), Some("Not in the Inbox"));
        assert!(choices(&[&inbox], false).iter().any(|c| c.off == Some("No labels")));
        // In Trash, `#` moves the selection to the inbox.
        let restore = choices(&[&trashed], true);
        assert!(restore.iter().any(|c| c.kind == Some(Kind::Restore) && c.off.is_none()));
    }

    #[test]
    fn a_fresh_read_tells_if_gmail_did_the_change() {
        let archive = [Op::labels(&[], &[INBOX])];
        assert!(applied(&thread("a", &["L1"]), &archive));
        assert!(!applied(&thread("a", &[INBOX]), &archive));
        // A message that came after the change has the inbox again, so it is not done.
        let mut newer = thread("a", &["L1"]);
        newer.messages.push(thread("a2", &[INBOX]).messages.remove(0));
        assert!(!applied(&newer, &archive));
        assert!(applied(&thread("a", &[TRASH]), &[Op::Trash]));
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
            assert_eq!(test_support::ids(fax), ["c"]);
            assert!(fax.selection.is_empty(), "the archived threads left the view");
            assert_eq!(fax.selected.as_deref(), Some("c"), "no thread of the set opened");
            assert!(fax.removed.lock().unwrap().contains("a"));
        });
        assert_eq!(notice(cx, &fax), Some(("2 conversations archived".into(), true)));
        press(cx, window, "z");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(test_support::ids(fax), ["a", "b", "c"]);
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
                fax.bulk_act(crate::ui::Kind::Archive, window, cx);
                assert!(fax.threads.is_empty());
                let action = fax.next_action - 1;
                let session = fax.gmail.clone().unwrap();
                let ops = [crate::gmail::Op::labels(&[], &["INBOX"])];
                let fail = || Err(anyhow::anyhow!("HTTP 404 notFound: Requested entity was not found."));
                fax.bulk_item(action, false, 0, "a", &ops, &session, Ok(()), cx);
                fax.bulk_item(action, false, 1, "b", &ops, &session, fail(), cx);
                fax.bulk_item(action, false, 2, "c", &ops, &session, Ok(()), cx);
                // Only "b" is back, in the place that it had.
                assert_eq!(test_support::ids(fax), ["b"]);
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
                assert_eq!(test_support::ids(fax), ["a", "b", "c"]);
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
        use crate::ui::Kind;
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
            assert_eq!(test_support::ids(fax), ["a", "b", "c"]);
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
        assert_eq!(cx.read(|cx| test_support::ids(fax.read(cx))), ["a", "b", "c"]);
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            // No request went, so none failed and none is undone.
            assert_eq!(test_support::ids(fax), ["a", "b", "c"]);
            assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
            assert!(fax.bulks.is_empty());
            assert_eq!(fax.status, "");
        });
    }

    #[gpui_kit::test]
    fn the_bulk_rules_hold_in_all_mail(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.set_view(View::All, cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                fax.act("a", crate::ui::Kind::Archive, window, cx);
                fax.select_all(cx);
                // Archive changes "b" and "c". All Mail keeps them.
                fax.bulk_act(crate::ui::Kind::Archive, window, cx);
                assert_eq!(test_support::ids(fax), ["a", "b", "c"]);
                assert!(fax.threads.iter().all(|t| !t.has_label("INBOX")));
                assert_eq!(fax.notice.as_ref().unwrap().text, "2 conversations archived");
                assert_eq!(fax.selection.len(), 3);
                // Now none is in the inbox: the panel has Archive off, and the key does nothing.
                let selected = fax.selected_threads();
                let choices = crate::ui::bulk::choices(&selected, true);
                assert!(choices.iter().any(|c| c.kind == Some(crate::ui::Kind::Archive) && c.off.is_some()));
                fax.bulk_act(crate::ui::Kind::MoveToInbox, window, cx);
                assert!(fax.threads.iter().all(|t| t.has_label("INBOX")));
                // Delete takes them out of All Mail and out of the selection.
                fax.bulk_act(crate::ui::Kind::Delete, window, cx);
                assert!(fax.threads.is_empty() && fax.selection.is_empty());
            })
        })
        .unwrap();
    }
}
