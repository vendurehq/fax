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
use crate::gmail::{Gmail, Op, SPAM, TRASH, Thread};
use crate::net::{self, Tally};
use crate::theme::{self, Palette};

/// The wait after a rate limit when Gmail sends no `Retry-After`.
const LIMIT_WAIT: Duration = Duration::from_secs(5);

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
    let junk = |t: &Thread| t.has_label(TRASH) || t.has_label(SPAM);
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
        Kind::Delete => filter(&|t| !t.has_label(TRASH)),
        Kind::Restore => filter(&|t| t.has_label(TRASH)),
        Kind::Spam => filter(&|t| !t.has_label(SPAM)),
        Kind::NotSpam => filter(&|t| t.has_label(SPAM)),
        Kind::MarkRead | Kind::MarkUnread => filter(&|t| plan(kind, t, "").is_some()),
    }
}

/// The action of `#` and `!` on the selection: when each thread is in the trash, or in
/// spam, they take the threads back out, as on one thread.
fn move_kind(kind: Kind, selected: &[&Thread]) -> Kind {
    let all = |label: &str| !selected.is_empty() && selected.iter().all(|t| t.has_label(label));
    match kind {
        Kind::Delete if all(TRASH) => Kind::Restore,
        Kind::Spam if all(SPAM) => Kind::NotSpam,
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
        let Some(bulk) = self.bulks.get_mut(&action) else {
            return;
        };
        let Err(error) = result else {
            bulk.items[index].state = State::Done;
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
            // The undo runs for the threads that Gmail changed. The state of each one
            // after the undo is its state before the action.
            let jobs: Vec<(String, Vec<Op>)> = bulk
                .items
                .iter_mut()
                .filter(|item| item.state == State::Done)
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
fn send_checked(gmail: &Gmail, id: &str, ops: &[Op]) -> anyhow::Result<()> {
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
}
