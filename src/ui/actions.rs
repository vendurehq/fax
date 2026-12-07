//! The thread actions: archive, delete, spam, read marks, star and labels. Each one
//! changes the local data at once and sends its requests in the background. The
//! notice at the bottom of the window can undo the last one.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Fax;
use crate::gmail::{self, Fetched, INBOX, Op, SPAM, STARRED, Source, TRASH, Thread, ThreadRef, UNREAD};
use crate::theme::{self, Palette};

/// How long a notice shows.
const NOTICE_TIME: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Archive,
    MoveToInbox,
    Delete,
    /// Out of the trash and into the inbox.
    Restore,
    Spam,
    NotSpam,
    MarkUnread,
    MarkRead,
    /// Star or unstar.
    Star,
    /// Add or remove this label.
    Label(String),
}

/// The requests of an action, the requests that undo it, and its notice.
pub(super) struct Plan {
    pub(super) ops: Vec<Op>,
    undo: Vec<Op>,
    pub(super) text: String,
    /// The user took the thread out of the inbox. Jev must not label it again.
    leaves_inbox: bool,
}

/// The plan of `kind` for `thread`. `None` when the action changes nothing.
pub(super) fn plan(kind: &Kind, thread: &Thread, label_name: &str) -> Option<Plan> {
    let inbox = thread.has_label(INBOX);
    let plan = |ops, undo, text: &str| Plan {
        ops,
        undo,
        text: text.into(),
        leaves_inbox: false,
    };
    let labels = |add: &[&str], remove: &[&str]| vec![Op::labels(add, remove)];
    Some(match kind {
        Kind::Archive if inbox => Plan {
            leaves_inbox: true,
            ..plan(labels(&[], &[INBOX]), labels(&[INBOX], &[]), "Conversation archived")
        },
        Kind::MoveToInbox if !inbox => plan(
            labels(&[INBOX], &[]),
            labels(&[], &[INBOX]),
            "Conversation moved to Inbox",
        ),
        Kind::Delete => Plan {
            leaves_inbox: true,
            ..plan(vec![Op::Trash], vec![Op::Untrash], "Conversation moved to Trash")
        },
        Kind::Restore => {
            let mut ops = vec![Op::Untrash];
            let mut undo = vec![Op::Trash];
            // Untrash gives the messages back the labels that they had. A thread
            // that was not in the inbox goes there, as "Move to inbox" says.
            if !inbox {
                ops.push(Op::labels(&[INBOX], &[]));
                undo.insert(0, Op::labels(&[], &[INBOX]));
            }
            plan(ops, undo, "Conversation moved to Inbox")
        }
        Kind::Spam => {
            let had: &[&str] = if inbox { &[INBOX] } else { &[] };
            Plan {
                leaves_inbox: true,
                ..plan(
                    labels(&[SPAM], had),
                    labels(had, &[SPAM]),
                    "Conversation marked as spam",
                )
            }
        }
        Kind::NotSpam => plan(
            labels(&[INBOX], &[SPAM]),
            labels(&[SPAM], &[INBOX]),
            "Conversation moved to Inbox",
        ),
        Kind::MarkUnread if !thread.unread() => plan(
            labels(&[UNREAD], &[]),
            labels(&[], &[UNREAD]),
            "Conversation marked as unread",
        ),
        Kind::MarkRead if thread.unread() => plan(
            labels(&[], &[UNREAD]),
            labels(&[UNREAD], &[]),
            "Conversation marked as read",
        ),
        // As in Gmail: a star goes on the newest message, and unstar removes
        // the star from each message. Undo puts back each star that it removed.
        Kind::Star if !thread.starred() => {
            let star = |add: bool| {
                let label = vec![STARRED.to_string()];
                let (add, remove) = if add {
                    (label, Vec::new())
                } else {
                    (Vec::new(), label)
                };
                Op::Message {
                    id: thread.last().id.clone(),
                    add,
                    remove,
                }
            };
            plan(vec![star(true)], vec![star(false)], "Conversation starred")
        }
        Kind::Star => {
            let restars = thread
                .messages
                .iter()
                .filter(|m| m.label_ids.iter().any(|l| l == STARRED))
                .map(|m| Op::Message {
                    id: m.id.clone(),
                    add: vec![STARRED.into()],
                    remove: Vec::new(),
                })
                .collect();
            plan(labels(&[], &[STARRED]), restars, "Star removed")
        }
        Kind::Label(id) => {
            let on = vec![Op::Labels {
                add: vec![id.clone()],
                remove: Vec::new(),
            }];
            let off = vec![Op::Labels {
                add: Vec::new(),
                remove: vec![id.clone()],
            }];
            if thread.has_label(id) {
                plan(off, on, &format!("Label {label_name} removed"))
            } else {
                plan(on, off, &format!("Label {label_name} added"))
            }
        }
        _ => return None,
    })
}

/// The thread belongs in the list of `source`. `threads.list` leaves out spam and trash,
/// except in their own views and in a search that names them. All Mail keeps each other
/// thread. A search cannot be checked here, so a thread stays in its results until the
/// next sync, except when it goes to spam or trash, or a simple query with `in:inbox`
/// loses its inbox.
pub(super) fn in_view(thread: &Thread, source: &Source) -> bool {
    let junk = thread.has_label(SPAM) || thread.has_label(TRASH);
    match source {
        Source::Label(id) => {
            thread.has_label(id) && ([SPAM, TRASH].contains(&id.as_str()) || !junk)
        }
        Source::All => !junk,
        Source::Search(query) => {
            let places = gmail::query_places(query);
            let names = |place: &str| places.iter().any(|p| p == place);
            let scope = if names("anywhere") {
                true
            } else if names("spam") || names("trash") {
                (names("spam") && thread.has_label(SPAM))
                    || (names("trash") && thread.has_label(TRASH))
            } else {
                !junk
            };
            // With OR or a group, `in:inbox` can be one choice of several.
            let simple = !query.contains(" OR ") && !query.contains(['(', '{']);
            scope && !(simple && names("inbox") && !thread.has_label(INBOX))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Status {
    Running,
    Done,
}

/// An action whose request runs, or the last action, which the notice can undo.
#[derive(Clone)]
pub(super) struct Done {
    pub(super) thread: String,
    pub(super) ops: Vec<Op>,
    pub(super) undo: Vec<Op>,
    /// The position in the list and the data of the thread before the action.
    pub(super) index: usize,
    pub(super) before: Thread,
    /// The meta entry before the action: `Some(bodies)`, or `None` for no entry.
    bodies: Option<bool>,
    /// The view in which the action took the thread out of the list.
    source: Source,
    pub(super) status: Status,
    /// The user undid the action. The inverse requests go when the action is done.
    undone: bool,
    leaves_inbox: bool,
    selected: bool,
    /// The action moves the thread to Trash or Spam.
    throws_away: bool,
    /// The id of the action in the offline queue, after its request did not reach Gmail.
    pub(super) queued: Option<i64>,
}

pub(super) struct Notice {
    id: u64,
    pub(super) text: SharedString,
    /// The action that "Undo" reverses.
    pub(super) undo: Option<u64>,
    /// The saved file that "Show in Finder" shows.
    pub(super) reveal: Option<std::path::PathBuf>,
    /// A message of Undo Send that the notice can take back or open.
    pub(super) reopen: Option<Reopen>,
    _hide: Task<()>,
}

/// What the button of a notice about a sent message does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reopen {
    /// Stop the send of this job in the hold (`z`).
    Undo(u64),
    /// Open the message of this job, whose send failed (`o`).
    Open(u64),
    /// Open the Drafts view, after a hold that the app did not finish (`o`).
    Drafts,
    /// Cancel the schedule of the message of the notice and open it (`z`).
    Unschedule,
    /// Open the scheduled message of the notice, which changed in a different client (`o`).
    Scheduled,
}

impl Fax {
    /// Do `kind` on the thread `id`: the change shows at once, the requests run in
    /// the background, and a notice offers to undo it.
    pub(super) fn act(&mut self, id: &str, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some((done, plan)) = self.begin(id, &kind, window, cx) else {
            return;
        };
        let action = self.next_action;
        self.next_action += 1;
        // A notice replaces the last one, and its action can no longer be undone.
        self.actions.retain(|_, done| done.status == Status::Running);
        self.bulks.retain(|_, bulk| bulk.running());
        self.actions.insert(action, done);
        self.show_notice(plan.text, Some(action), cx);
        self.send_ops(id, plan.ops, Some(action), cx);
        cx.notify();
    }

    /// Make the change of `kind` on the thread `id` in the local data. The result is the
    /// record that reverts it and the plan with the requests. `None` when the action
    /// changes nothing.
    pub(super) fn begin(
        &mut self,
        id: &str,
        kind: &Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Done, Plan)> {
        let index = self.threads.iter().position(|t| t.id == id)?;
        let name = self.label_name(kind);
        let plan = plan(kind, &self.threads[index], &name)?;
        let at = self.listed.iter().position(|r| r.id == id).unwrap_or(index);
        let done = Done {
            thread: id.to_string(),
            ops: plan.ops.clone(),
            undo: plan.undo.clone(),
            index: at,
            before: self.threads[index].clone(),
            bodies: self.meta.get(id).map(|meta| meta.bodies),
            source: self.loaded.clone(),
            status: Status::Running,
            undone: false,
            leaves_inbox: plan.leaves_inbox,
            selected: self.selected.as_deref() == Some(id),
            throws_away: super::local_mail::throws_away(&plan.ops),
            queued: None,
        };
        if plan.leaves_inbox {
            self.removed.lock().unwrap().insert(id.to_string());
        }
        self.edit(id, &plan.ops);
        if !in_view(&self.threads[index], &self.loaded) {
            self.drop_thread(id, window, cx);
        }
        Some((done, plan))
    }

    /// The name of the label of `kind`, for its notice.
    pub(super) fn label_name(&self, kind: &Kind) -> String {
        match kind {
            Kind::Label(label) => self.label(label).map(|l| l.name.clone()).unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Remove from a new list of the open view each thread that an action took out of
    /// the view while Gmail has not done the action yet. Gmail lists such a thread until
    /// its request goes, and a sync holds the requests of a bulk action.
    pub(super) fn hold_out(&self, listed: Vec<ThreadRef>) -> Vec<ThreadRef> {
        let running = self
            .actions
            .values()
            .filter(|done| done.status == Status::Running)
            .map(|done| done.thread.as_str());
        let bulks = self.bulks.values().flat_map(|bulk| bulk.threads());
        let waiting: HashSet<&str> = running
            .chain(bulks.filter(|(_, waiting)| *waiting).map(|(id, _)| id))
            .collect();
        let out = |id: &str| {
            let stored = self.store.get(id).map(|stored| &stored.thread);
            let thread = self.threads.iter().find(|t| t.id == id).or(stored);
            waiting.contains(id) && thread.is_some_and(|t| !in_view(t, &self.loaded))
        };
        listed.into_iter().filter(|r| !out(&r.id)).collect()
    }

    /// The threads of the actions that run, and of the action that the notice can undo.
    pub(super) fn acted(&self) -> Vec<String> {
        let single = self.actions.values().map(|done| done.thread.as_str());
        let bulks = self.bulks.values().flat_map(|bulk| bulk.threads()).map(|(id, _)| id);
        single.chain(bulks).map(str::to_string).collect()
    }

    /// Change the local data of a thread, in the view and in the store, and mark it as
    /// stale so that the next sync loads it again. In demo mode, the fixture takes the
    /// change too.
    pub(super) fn edit(&mut self, id: &str, ops: &[Op]) {
        let stored = self.store.values_mut().map(|stored| &mut stored.thread);
        let threads = self
            .threads
            .iter_mut()
            .chain(stored)
            .chain(self.fixture.iter_mut().flatten());
        for thread in threads.filter(|t| t.id == id) {
            for op in ops {
                thread.apply(op);
            }
        }
        self.stale(id);
    }

    /// Take a thread out of the list, into the store. The selection moves to the next
    /// thread first, so that the list keeps its place.
    fn drop_thread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) {
            self.step(1, window, cx);
            if self.selected.as_deref() == Some(id) {
                self.step(-1, window, cx);
            }
            if self.selected.as_deref() == Some(id) {
                self.selected = None;
            }
        }
        self.take_out(id);
    }

    /// Send the requests. `action` is the action that they do, or `None` for an undo.
    /// Demo mode sends nothing and keeps the change in the fixture data. A thread that
    /// waits in the offline queue gets the requests at the end of the queue, so that
    /// Gmail gets the changes in their order.
    pub(super) fn send_ops(&mut self, id: &str, ops: Vec<Op>, action: Option<u64>, cx: &mut Context<Self>) {
        if self.offline.waits(id) {
            let before = action.and_then(|action| self.actions.get(&action)).map(|done| done.before.clone());
            let queued = self.enqueue(id, &ops, before.as_ref());
            if let Some(done) = action.and_then(|action| self.actions.get_mut(&action)) {
                done.status = Status::Done;
                done.queued = queued;
            }
            return self.replay(cx);
        }
        let (Some(gmail), false) = (self.gmail.clone(), self.config.is_err()) else {
            if let Some(done) = action.and_then(|action| self.actions.get_mut(&action)) {
                done.status = Status::Done;
            }
            return;
        };
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let (job, sent) = (id.clone(), ops.clone());
            let result = cx
                .background_executor()
                .spawn(async move { gmail.change_thread(&job, &sent) })
                .await;
            this.update(cx, |this, cx| match action {
                Some(action) => this.finished(action, &session, result, cx),
                None => this.undo_finished(&id, &session, &ops, result, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Take the result of the requests of an action.
    pub(super) fn finished(
        &mut self,
        action: u64,
        session: &Arc<crate::gmail::Gmail>,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        // After a sign-out, the result belongs to the old account.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        let Some(done) = self.actions.get_mut(&action) else {
            return;
        };
        done.status = Status::Done;
        let current = self.notice.as_ref().and_then(|n| n.undo) == Some(action);
        match result {
            Ok(()) => {
                let (id, undo, undone) = (done.thread.clone(), done.undo.clone(), done.undone);
                if done.throws_away {
                    self.thrown_on_disk(&id);
                }
                if undone {
                    self.actions.remove(&action);
                    self.send_ops(&id, undo, None, cx);
                } else {
                    // A sync can have loaded the thread before Gmail made the change.
                    self.stale(&id);
                    if !current {
                        self.actions.remove(&action);
                    }
                }
                // The connection works: send the changes that wait.
                self.replay(cx);
            }
            Err(error) => {
                let (id, ops, before) = (done.thread.clone(), done.ops.clone(), done.before.clone());
                // Without a connection, the change stays and waits in the queue.
                if !done.undone
                    && let Some(queued) = self.queue_failed(&error, &id, &ops, Some(&before))
                {
                    if current && let Some(done) = self.actions.get_mut(&action) {
                        done.queued = Some(queued);
                    } else {
                        self.actions.remove(&action);
                    }
                    return cx.notify();
                }
                let done = self.actions.remove(&action).expect("the action exists");
                if !done.undone {
                    self.revert(&done);
                }
                if current {
                    self.notice = None;
                }
                self.set_status(error.to_string(), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn undo_finished(
        &mut self,
        id: &str,
        session: &Arc<crate::gmail::Gmail>,
        ops: &[Op],
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        self.stale(id);
        if let Err(error) = result {
            // Without a connection, the undo waits in the queue.
            if self.queue_failed(&error, id, ops, None).is_some() {
                return cx.notify();
            }
            // Gmail kept the action. Show it again as Gmail has it.
            self.edit(id, &undo_of(ops));
            // A thread without data loads again as Gmail has it.
            let source = self.loaded.clone();
            if self.threads.iter().any(|t| t.id == id && !in_view(t, &source)) {
                self.take_out(id);
                if self.selected.as_deref() == Some(id) {
                    self.selected = None;
                }
            }
            self.set_status(format!("Not undone: {error}"), cx);
        }
    }

    /// Put the thread back as it was before the action. When it left the list, it goes
    /// back to its place, unless the user opened another view since then. A sync while
    /// the action ran did not list it again (`hold_out`).
    pub(super) fn revert(&mut self, done: &Done) {
        if done.leaves_inbox {
            self.removed.lock().unwrap().remove(&done.thread);
        }
        let listed = self.listed.iter().any(|r| r.id == done.thread);
        // The store and the fixture take the change too. They are not lists that a
        // sync replaces. A listed thread whose data went loads again as Gmail has it.
        self.edit(&done.thread, &done.undo);
        if listed {
            // A queued move to the inbox shows in the list until its undo.
            self.leave_view(&done.thread);
        }
        if listed || done.source != self.loaded {
            return;
        }
        self.store.remove(&done.thread);
        let index = done.index.min(self.listed.len());
        let (id, history_id) = (done.thread.clone(), String::new());
        self.listed.insert(index, ThreadRef { id, history_id });
        self.place(vec![Fetched {
            thread: done.before.clone(),
            history_id: String::new(),
            full: done.bodies.unwrap_or(true),
        }]);
        if done.bodies.is_none() {
            self.meta.remove(&done.thread);
        }
        // A sync since the action took the triage of the thread out of the view.
        if let Some(triage) = self.cache.get(&done.thread, &done.before.last().id) {
            self.triage.insert(done.thread.clone(), triage);
        }
    }

    /// Undo the action of the notice.
    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.notice.as_ref().and_then(|notice| notice.undo) else {
            return;
        };
        if self.bulks.contains_key(&action) {
            return self.undo_bulk(action, window, cx);
        }
        let Some(done) = self.actions.get_mut(&action) else {
            return;
        };
        done.undone = true;
        // A running action sends its inverse when Gmail has done it, so the two
        // requests cannot arrive in the wrong order.
        let done = match done.status {
            Status::Running => done.clone(),
            Status::Done => self.actions.remove(&action).expect("the action exists"),
        };
        // An action that waits in the offline queue leaves it, and nothing goes to Gmail.
        let unqueued = done.queued.is_some_and(|queued| self.unqueue(queued));
        self.revert(&done);
        if done.status == Status::Done && !unqueued {
            self.send_ops(&done.thread, done.undo.clone(), None, cx);
        }
        if done.selected && self.threads.iter().any(|t| t.id == done.thread) {
            self.select(&done.thread, window, cx);
        }
        self.show_notice("Action undone".into(), None, cx);
        cx.notify();
    }

    pub(super) fn show_notice(&mut self, text: String, undo: Option<u64>, cx: &mut Context<Self>) {
        self.show_notice_for(text, undo, NOTICE_TIME, cx);
    }

    /// A notice that shows for `time`.
    pub(super) fn show_notice_for(&mut self, text: String, undo: Option<u64>, time: Duration, cx: &mut Context<Self>) {
        let id = self.notice.as_ref().map_or(0, |notice| notice.id + 1);
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|notice| notice.id == id) {
                    this.notice = None;
                    this.actions.retain(|_, done| done.status == Status::Running);
                    this.bulks.retain(|_, bulk| bulk.running());
                    cx.notify();
                }
            })
            .ok();
        });
        self.notice = Some(Notice {
            id,
            text: text.into(),
            undo,
            reveal: None,
            reopen: None,
            _hide: hide,
        });
    }

    /// A notice with "Show in Finder" for the file at `path`.
    pub(super) fn show_reveal(&mut self, text: String, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.show_notice(text, None, cx);
        if let Some(notice) = &mut self.notice {
            notice.reveal = Some(path);
        }
    }

    /// The notice at the bottom of the list column. The list is GPUI content, so the
    /// web view of the mail never covers it.
    pub(super) fn render_notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let notice = self.notice.as_ref()?;
        let content = div()
            .id("notice")
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(36.))
            .pl(px(12.))
            .pr(px(if notice.undo.is_some() || notice.reveal.is_some() || notice.reopen.is_some() { 4. } else { 12. }))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .child(notice.text.clone())
            .when(notice.undo.is_some(), |notice| {
                notice.child(
                    div()
                        .id("notice-undo")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(theme::RADIUS_6)
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .cursor_pointer()
                        .hover(|style| style.bg(p.hover))
                        .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx)))
                        .child("Undo")
                        .child(key_hint("Z", p.text_tertiary)),
                )
            })
            .when_some(notice.reopen, |notice, reopen| {
                let (label, key) = match reopen {
                    Reopen::Undo(_) | Reopen::Unschedule => ("Undo", "Z"),
                    Reopen::Open(_) | Reopen::Drafts | Reopen::Scheduled => ("Open", "O"),
                };
                notice.child(
                    div()
                        .id("notice-reopen")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(theme::RADIUS_6)
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .cursor_pointer()
                        .hover(|style| style.bg(p.hover))
                        .on_click(cx.listener(move |this, _, window, cx| this.reopen(reopen, window, cx)))
                        .child(label)
                        .child(key_hint(key, p.text_tertiary)),
                )
            })
            .when(notice.reveal.is_some(), |notice| {
                notice.child(
                    div()
                        .id("notice-reveal")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(theme::RADIUS_6)
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .cursor_pointer()
                        .hover(|style| style.bg(p.hover))
                        .on_click(cx.listener(|this, _, _, cx| this.reveal_saved(cx)))
                        .child("Show in Finder")
                        .child(key_hint("⌥⌘R", p.text_tertiary)),
                )
            });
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

/// The requests that reverse `ops`, as far as the local data needs it.
pub(super) fn undo_of(ops: &[Op]) -> Vec<Op> {
    ops.iter()
        .rev()
        .map(|op| match op {
            Op::Labels { add, remove } => Op::Labels {
                add: remove.clone(),
                remove: add.clone(),
            },
            Op::Message { id, add, remove } => Op::Message {
                id: id.clone(),
                add: remove.clone(),
                remove: add.clone(),
            },
            Op::Trash => Op::Untrash,
            Op::Untrash => Op::Trash,
        })
        .collect()
}

/// A key hint inside a control, such as a button or a field: the key as text in
/// `color`, without a box. The control has the same padding on both sides, so
/// the space after the hint is the space before the label. Use `kbd` for a
/// hint that is not in a control, such as in a menu row, a footer or a tooltip.
pub(super) fn key_hint(key: &'static str, color: Hsla) -> Div {
    div()
        .flex_none()
        .text_size(theme::TEXT_MINI)
        .font_weight(theme::WEIGHT_MEDIUM)
        .text_color(color)
        .child(key)
}

/// A key hint: the `Kbd` of Vendure.
pub(super) fn kbd(key: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.border)
        .bg(p.selected)
        .text_size(theme::TEXT_MINI)
        .font_weight(theme::WEIGHT_MEDIUM)
        .text_color(p.text_tertiary)
        .child(key)
}

/// The tooltip of an action button: its name and its key.
pub(super) struct Tip {
    pub(super) text: &'static str,
    pub(super) key: &'static str,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .px(px(8.))
            .rounded(theme::RADIUS_6)
            // The tooltip of Vendure: `bg-foreground text-background`.
            .bg(p.text)
            .font_family(theme::FONT)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_MINI)
            .font_weight(theme::WEIGHT_MEDIUM)
            .text_color(p.bg)
            .child(self.text)
            .when(!self.key.is_empty(), |tip| {
                tip.child(
                    kbd(self.key, p)
                        .bg(p.bg.opacity(0.2))
                        .border_color(gpui_kit::transparent_black())
                        .text_color(p.bg),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, in_view, plan, undo_of};
    use crate::gmail::{INBOX, Message, Op, SPAM, STARRED, Source, TRASH, Thread};
    use std::sync::Arc;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::ui::{Fax, View};
    use crate::gmail::Gmail;
    use crate::ui::test_support::{fetch_all, fetched, ids, inbox, listed_ids, names, open, order, press, refs, refs_of, run, scroll};

    fn thread(labels: &[&str]) -> Thread {
        let message = |id: &str| Message {
            id: id.into(),
            from_name: String::new(),
            from_email: "ann@example.com".into(),
            to: String::new(),
            subject: String::new(),
            date: 0,
            snippet: String::new(),
            body: String::new(),
            html: None,
            unread: false,
            label_ids: labels.iter().map(|l| l.to_string()).collect(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        };
        Thread {
            id: "t".into(),
            messages: vec![message("m1"), message("m2")],
        }
    }

    /// Each action, then its undo, gives the thread back as it was.
    #[test]
    fn each_undo_reverses_its_action() {
        let mut starred = thread(&[INBOX]);
        starred.messages[0].label_ids.push(STARRED.into());
        let cases = [
            (Kind::Archive, thread(&[INBOX])),
            (Kind::MoveToInbox, thread(&["L1"])),
            (Kind::Delete, thread(&[INBOX])),
            (Kind::Restore, thread(&[TRASH])),
            (Kind::Spam, thread(&[INBOX])),
            (Kind::NotSpam, thread(&[SPAM])),
            (Kind::MarkUnread, thread(&[INBOX])),
            (Kind::Star, thread(&[INBOX])),
            (Kind::Star, starred),
            (Kind::Label("L1".into()), thread(&[INBOX])),
            (Kind::Label("L1".into()), thread(&[INBOX, "L1"])),
        ];
        for (kind, before) in cases {
            let plan = plan(&kind, &before, "L").unwrap();
            let mut after = before.clone();
            plan.ops.iter().for_each(|op| after.apply(op));
            assert_ne!(after, before, "{kind:?} changes the thread");
            plan.undo.iter().for_each(|op| after.apply(op));
            assert_eq!(after, before, "{kind:?} is undone");
        }
        // A read mark sets `unread` on each message. Undo makes all of them unread.
        let mut unread = thread(&[INBOX]);
        unread.messages.iter_mut().for_each(|m| m.unread = true);
        let plan = plan(&Kind::MarkRead, &unread, "").unwrap();
        let mut after = unread.clone();
        plan.ops.iter().chain(&plan.undo).for_each(|op| after.apply(op));
        assert!(after.messages.iter().all(|m| m.unread));
    }

    #[test]
    fn a_star_goes_on_the_newest_message() {
        let plan = plan(&Kind::Star, &thread(&[INBOX]), "").unwrap();
        assert_eq!(
            plan.ops,
            [Op::Message {
                id: "m2".into(),
                add: vec![STARRED.into()],
                remove: Vec::new()
            }]
        );
        assert_eq!(plan.text, "Conversation starred");
    }

    #[test]
    fn an_action_that_changes_nothing_has_no_plan() {
        assert!(plan(&Kind::Archive, &thread(&["L1"]), "").is_none());
        assert!(plan(&Kind::MoveToInbox, &thread(&[INBOX]), "").is_none());
        assert!(plan(&Kind::MarkRead, &thread(&[INBOX]), "").is_none());
    }

    #[test]
    fn only_archive_delete_and_spam_take_a_thread_out_of_the_inbox() {
        for kind in [Kind::Archive, Kind::Delete, Kind::Spam] {
            assert!(plan(&kind, &thread(&[INBOX]), "").unwrap().leaves_inbox);
        }
        for kind in [Kind::MarkUnread, Kind::Star, Kind::Label("L1".into())] {
            assert!(!plan(&kind, &thread(&[INBOX]), "").unwrap().leaves_inbox);
        }
    }

    #[test]
    fn spam_and_trash_show_only_in_their_views() {
        let trashed = thread(&[INBOX, TRASH]);
        assert!(!in_view(&trashed, &INBOX.into()));
        assert!(in_view(&trashed, &TRASH.into()));
        assert!(in_view(&thread(&[INBOX, "L1"]), &"L1".into()));
        assert!(!in_view(&thread(&[SPAM, "L1"]), &"L1".into()));
        assert!(in_view(&thread(&[SPAM]), &SPAM.into()));
        assert!(!in_view(&trashed, &Source::All));
        assert!(!in_view(&thread(&[SPAM]), &Source::All));
    }

    /// The thread after `kind`, and whether it stays in the list of `source`.
    fn stays(kind: Kind, labels: &[&str], source: &Source) -> bool {
        let mut after = thread(labels);
        let plan = plan(&kind, &after, "").unwrap();
        plan.ops.iter().for_each(|op| after.apply(op));
        in_view(&after, source)
    }

    #[test]
    fn an_archived_thread_stays_in_all_mail_and_in_a_search() {
        let search = |q: &str| Source::Search(q.into());
        assert!(!stays(Kind::Archive, &[INBOX], &INBOX.into()));
        assert!(stays(Kind::Archive, &[INBOX], &Source::All));
        assert!(stays(Kind::Archive, &[INBOX], &search("from:maya")));
        assert!(!stays(Kind::Archive, &[INBOX], &search("in:inbox from:maya")));
        assert!(stays(Kind::Archive, &[INBOX], &search("in:inbox OR label:work")));
        // Spam and trash leave All Mail and a search, as in Gmail.
        for kind in [Kind::Delete, Kind::Spam] {
            assert!(!stays(kind.clone(), &[INBOX], &Source::All));
            assert!(!stays(kind.clone(), &[INBOX], &search("invoice")));
            assert!(stays(kind, &[INBOX], &search("in:anywhere invoice")));
        }
        assert!(stays(Kind::Delete, &[INBOX], &search("in:trash")));
        assert!(!stays(Kind::Restore, &[TRASH], &search("in:trash")));
        assert!(stays(Kind::Restore, &[TRASH], &Source::All));
        // Other changes keep the thread.
        for kind in [Kind::MarkUnread, Kind::Star, Kind::Label("L1".into())] {
            assert!(stays(kind.clone(), &[INBOX], &Source::All));
            assert!(stays(kind, &[INBOX], &search("is:unread")));
        }
    }

    #[test]
    fn undo_of_a_failed_undo_reverses_it() {
        let ops = [Op::Untrash, Op::labels(&[INBOX], &[])];
        assert_eq!(undo_of(&ops), [Op::labels(&[], &[INBOX]), Op::Trash]);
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
            assert_eq!(done.status, crate::ui::actions::Status::Running);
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
    fn an_action_and_its_undo_work_far_down_a_long_list(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                let all = names(0..600);
                let arrived = all.iter().map(|id| fetched(id, "1", false)).collect();
                fax.set_listed(refs_of(&all), arrived, cx);
                assert_eq!(fax.threads.len(), crate::ui::LOADED_THREADS);
                let shows = |fax: &Fax, id: &str| fax.threads.iter().any(|t| t.id == id);
                // "t400" has no data. Near it, it loads again.
                assert!(!shows(fax, "t400"));
                assert_eq!(order(fax)[400 + 2], "loading t400");
                scroll(fax, 390, cx);
                fetch_all(fax, &session, cx);
                assert!(shows(fax, "t400"));
                // Archive takes it out of the inbox. Undo puts it back in its place, also
                // after the user went far up the list.
                fax.act("t400", crate::ui::Kind::Archive, window, cx);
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
                fax.act("t450", crate::ui::Kind::Delete, window, cx);
                let mut rest = names(0..600);
                rest.retain(|id| id != "t450");
                assert_eq!(listed_ids(fax), rest);
                assert!(fax.threads.len() <= crate::ui::LOADED_THREADS);
            })
        })
        .unwrap();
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
                    fax.act("a", crate::ui::Kind::Archive, window, cx);
                    assert_eq!(ids(fax), ["a", "b", "c"]);
                    assert!(!fax.threads[0].has_label("INBOX"));
                    fax.undo(window, cx);
                    assert!(fax.threads[0].has_label("INBOX"));
                    // Delete takes it out, and Undo puts it back in its place.
                    fax.act("b", crate::ui::Kind::Delete, window, cx);
                    assert_eq!(ids(fax), ["a", "c"]);
                    fax.undo(window, cx);
                    assert_eq!(ids(fax), ["a", "b", "c"]);
                }
                // A search for the inbox loses the archived thread.
                fax.set_view(View::Search("in:inbox subject".into()), cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                fax.act("c", crate::ui::Kind::Archive, window, cx);
                assert_eq!(ids(fax), ["a", "b"]);
            })
        })
        .unwrap();
    }
}
