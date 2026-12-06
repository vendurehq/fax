//! New mail: a notification for each inbox thread with a new unread message, and the count of
//! unread inbox threads on the Dock icon. `crate::notifications` makes the calls
//! to macOS. This file decides what to show. See `docs/notifications.md`.

use std::collections::{HashMap, HashSet};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, INBOX, View, icon};
use crate::config;
use crate::gmail::{SPAM, TRASH, Thread};
use crate::notifications::{self, MORE, Note};
use crate::theme::{self, Palette};

/// The label of a message that the user sent.
const SENT: &str = "SENT";
/// A sync shows at most this many notifications for threads, then one with the
/// count of the others.
const SHOWN: usize = 3;

/// What the app knows of the inbox.
#[derive(Default)]
struct Known {
    /// The ids of the messages of the inbox threads that the app had data for.
    messages: HashSet<String>,
    /// The listed inbox threads that had no data, with their history ids.
    listed: HashMap<String, String>,
}

pub(super) struct Notify {
    /// What the app knows of the inbox. `None` until the first inbox sync of
    /// the session ends, so that the mail of the start shows no notification.
    known: Option<Known>,
    /// The setting "Notifications".
    pub(super) on: bool,
    /// The setting "Dock badge".
    pub(super) badge: bool,
    /// The count that the Dock shows. `None` before the first change.
    shown: Option<usize>,
    /// macOS blocks the notifications of Fax. The settings dialog asks macOS.
    pub(super) blocked: bool,
    /// The notes that the app gave to macOS.
    #[cfg(test)]
    pub(super) sent: Vec<Note>,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            known: None,
            on: true,
            badge: true,
            shown: None,
            blocked: false,
            #[cfg(test)]
            sent: Vec::new(),
        }
    }
}

impl Notify {
    /// The settings of `config.json`, for a new session.
    pub(super) fn load() -> Self {
        Self {
            on: config::notifies(),
            badge: config::shows_badge(),
            ..Self::default()
        }
    }

    /// A sign-out: the next account starts with a first sync again.
    pub(super) fn forget(&mut self) {
        self.known = None;
    }
}

/// The threads with new mail: the newest message is not in `known`, is unread,
/// is in the inbox and is not from the user (no `SENT`). The open thread and a
/// thread in Spam or Trash have no new mail.
fn fresh<'a>(
    threads: &'a [Thread],
    known: &HashSet<String>,
    open: Option<&str>,
) -> Vec<&'a Thread> {
    threads
        .iter()
        .filter(|t| open != Some(t.id.as_str()) && !t.has_label(SPAM) && !t.has_label(TRASH))
        .filter(|t| {
            let last = t.last();
            let has = |label: &str| last.label_ids.iter().any(|l| l == label);
            !known.contains(&last.id) && last.unread && has(INBOX) && !has(SENT)
        })
        .collect()
}

/// One note for each of the first `SHOWN` threads: the sender and the subject.
/// One more note counts the others.
fn notes(threads: &[&Thread]) -> Vec<Note> {
    let mut notes: Vec<Note> = threads
        .iter()
        .take(SHOWN)
        .map(|thread| {
            let last = thread.last();
            Note {
                id: thread.id.clone(),
                title: if last.from_name.is_empty() {
                    last.from_email.clone()
                } else {
                    last.from_name.clone()
                },
                body: if last.subject.is_empty() {
                    "(no subject)".into()
                } else {
                    last.subject.clone()
                },
            }
        })
        .collect();
    let more = threads.len().saturating_sub(SHOWN);
    if more > 0 {
        notes.push(Note {
            id: MORE.into(),
            title: "Fax".into(),
            body: format!(
                "{more} more {} with new mail",
                if more == 1 { "thread" } else { "threads" }
            ),
        });
    }
    notes
}

impl Fax {
    /// Show a notification for the new mail in `threads`. `known` has the ids of
    /// the messages that the app knew before. Each sync that finds inbox
    /// threads calls it. There is no notification while the setting is off, or
    /// while the window is active and shows the inbox.
    pub(super) fn notify_new_mail(
        &mut self,
        threads: &[Thread],
        known: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let inbox_seen = self.poll.active() && self.loaded == INBOX;
        if !self.notify.on || inbox_seen {
            return;
        }
        let notes = notes(&fresh(threads, known, self.selected.as_deref()));
        if notes.is_empty() {
            return;
        }
        #[cfg(test)]
        self.notify.sent.extend(notes.iter().cloned());
        // Demo mode shows no notification.
        if self.fixture.is_none() {
            cx.background_spawn(async move { notifications::post(notes) })
                .detach();
        }
    }

    /// New inbox mail that a history sync of another view found (`History::new_inbox`).
    /// After it, the messages of `threads` are known, so that the next inbox sync does
    /// not notify them again. Before the first inbox sync of the session, nothing shows.
    pub(super) fn notify_elsewhere(&mut self, threads: &[Thread], cx: &mut Context<Self>) {
        if self.loaded == INBOX || threads.is_empty() {
            return;
        }
        let Some(mut known) = self.notify.known.take() else {
            return;
        };
        self.notify_new_mail(threads, &known.messages, cx);
        for thread in threads {
            known.messages.extend(thread.messages.iter().map(|m| m.id.clone()));
        }
        self.notify.known = Some(known);
    }

    /// A sync of the inbox ended. `top`: it listed from the top, so a message
    /// that the app did not know is new. A next page only adds known mail.
    pub(super) fn inbox_synced(&mut self, top: bool, cx: &mut Context<Self>) {
        if self.loaded != INBOX {
            return;
        }
        let history: HashMap<String, String> = self
            .listed
            .iter()
            .map(|r| (r.id.clone(), r.history_id.clone()))
            .collect();
        let mut known = match self.notify.known.take() {
            Some(mut known) => {
                // A thread that the list had without data, and that did not change
                // since then, has no new message.
                for thread in &self.threads {
                    if let Some(before) = known.listed.get(&thread.id)
                        && history.get(&thread.id) == Some(before)
                    {
                        known.messages.extend(thread.messages.iter().map(|m| m.id.clone()));
                    }
                }
                if top {
                    let new: Vec<Thread> = self
                        .threads
                        .iter()
                        .filter(|t| !known.messages.contains(&t.last().id))
                        .cloned()
                        .collect();
                    self.notify_new_mail(&new, &known.messages, cx);
                }
                known
            }
            None => Known::default(),
        };
        let have: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        for thread in &self.threads {
            known.messages.extend(thread.messages.iter().map(|m| m.id.clone()));
        }
        known.listed = history
            .into_iter()
            .filter(|(id, _)| !have.contains(id.as_str()))
            .collect();
        self.notify.known = Some(known);
    }

    /// The unread threads of the inbox list that the app has data for.
    fn inbox_unread(&self) -> usize {
        let unread = |t: &Thread| t.unread() && t.has_label(INBOX);
        if self.loaded == INBOX {
            return self.threads.iter().filter(|t| unread(t)).count();
        }
        self.lists
            .iter()
            .filter(|(source, _)| *source == INBOX)
            .flat_map(|(_, list)| list)
            .filter_map(|r| self.store.get(&r.id))
            .filter(|stored| unread(&stored.thread))
            .count()
    }

    /// Show the count of unread inbox threads on the Dock icon, when it changed.
    /// It runs after each change of the app.
    pub(super) fn update_badge(&mut self) {
        let count = if self.notify.badge && self.gmail.is_some() {
            self.inbox_unread()
        } else {
            0
        };
        if self.notify.shown == Some(count) {
            return;
        }
        self.notify.shown = Some(count);
        if self.fixture.is_none() {
            notifications::set_badge(count);
        }
    }

    /// A click on a notification: open the inbox, and the thread when the inbox
    /// has it.
    pub fn open_notified(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != View::Inbox {
            self.set_view(View::Inbox, cx);
        }
        if id != MORE && self.threads.iter().any(|t| t.id == id) {
            self.select(id, window, cx);
        }
        cx.notify();
    }

    /// Ask macOS if it blocks the notifications. The settings row shows the answer.
    pub(super) fn check_blocked(&mut self, cx: &mut Context<Self>) {
        if !notifications::available() || self.fixture.is_some() {
            return;
        }
        let (answer, answered) = gpui_kit::base::async_util::unbounded();
        cx.background_spawn(async move { notifications::blocked(answer) })
            .detach();
        cx.spawn(async move |this, cx| {
            if let Ok(blocked) = answered.recv().await {
                this.update(cx, |this, cx| {
                    this.notify.blocked = blocked;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn set_notify(&mut self, on: bool, cx: &mut Context<Self>) {
        // Demo mode writes no file.
        if self.fixture.is_none()
            && let Err(error) = config::save_notify(on)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        self.notify.on = on;
        cx.notify();
    }

    fn set_badge(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.fixture.is_none()
            && let Err(error) = config::save_badge(on)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        self.notify.badge = on;
        cx.notify();
    }

    /// The row "Notifications" of the settings dialog: one control for the
    /// notifications and one for the Dock badge.
    pub(super) fn render_notify_settings(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let (on, badge) = (self.notify.on, self.notify.badge);
        let control = |id: &'static str, label: &'static str, checked: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_color(p.text_secondary)
                .child(
                    div()
                        .flex()
                        .flex_none()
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
                        }),
                )
                .child(label)
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .p(px(16.))
            .border_t_1()
            .border_color(p.border)
            .child(icon(
                if self.notify.blocked && on { "bell-off" } else { "bell" },
                p.text_tertiary,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child("Notifications"),
                    )
                    .when(self.notify.blocked && on, |row| {
                        row.child(
                            div()
                                .truncate()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_tertiary)
                                .child("Off in macOS"),
                        )
                    }),
            )
            .child(
                control("notify-new-mail", "New mail", on)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_notify(!on, cx))),
            )
            .child(
                control("notify-badge", "Dock badge", badge)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_badge(!badge, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use std::collections::HashSet;

    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

    use super::super::test_support::{inbox, listed as listed_ref, names, run, thread};
    use super::super::{Fax, Kind, View};
    use super::{MORE, Note, fresh, notes};
    use crate::gmail::{Fetched, SPAM, TRASH, Thread};

    fn unread(id: &str) -> Thread {
        let mut thread = thread(id);
        thread.messages[0].unread = true;
        thread
    }

    fn with_label(mut thread: Thread, label: &str) -> Thread {
        thread.messages[0].label_ids.push(label.into());
        thread
    }

    fn ids(threads: &[&Thread]) -> Vec<String> {
        threads.iter().map(|t| t.id.clone()).collect()
    }

    #[test]
    fn only_new_unread_inbox_mail_from_others_that_is_not_open_notifies() {
        let mut sent = unread("sent");
        sent.messages[0].label_ids.push("SENT".into());
        let mut archived = unread("archived");
        archived.messages[0].label_ids.clear();
        let threads = vec![
            unread("new"),
            unread("known"),
            thread("read"),
            unread("open"),
            with_label(unread("spam"), SPAM),
            with_label(unread("trash"), TRASH),
            sent,
            archived,
        ];
        let known: HashSet<String> = ["known-1".to_string()].into();
        assert_eq!(ids(&fresh(&threads, &known, Some("open"))), ["new"]);
    }

    #[test]
    fn a_reply_of_the_user_after_unread_mail_does_not_notify() {
        let mut thread = unread("t");
        let mut reply = thread.messages[0].clone();
        reply.id = "t-2".into();
        reply.unread = false;
        reply.label_ids = vec!["INBOX".into(), "SENT".into()];
        thread.messages.push(reply);
        assert!(fresh(&[thread], &HashSet::new(), None).is_empty());
    }

    #[test]
    fn three_threads_notify_and_one_note_counts_the_others() {
        let threads: Vec<Thread> = (1..=5).map(|n| unread(&format!("t{n}"))).collect();
        let all: Vec<&Thread> = threads.iter().collect();
        let shown = notes(&all);
        assert_eq!(shown.len(), 4);
        assert_eq!(
            shown[0],
            Note {
                id: "t1".into(),
                title: "Ann Lee".into(),
                body: "Subject t1".into()
            }
        );
        assert_eq!(shown[2].id, "t3");
        assert_eq!(shown[3].id, MORE);
        assert_eq!(shown[3].body, "2 more threads with new mail");
        assert_eq!(notes(&all[..4])[3].body, "1 more thread with new mail");
        assert_eq!(notes(&all[..3]).len(), 3);
        assert!(notes(&[]).is_empty());
    }

    #[test]
    fn a_note_without_a_name_or_a_subject_shows_the_address_and_no_subject() {
        let mut thread = unread("t");
        thread.messages[0].from_name.clear();
        thread.messages[0].subject.clear();
        let note = &notes(&[&thread])[0];
        assert_eq!(note.title, "ann@example.com");
        assert_eq!(note.body, "(no subject)");
    }

    /// Change the app in its window.
    fn with(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        fax: &Entity<Fax>,
        change: impl FnOnce(&mut Fax, &mut gpui_kit::Window, &mut gpui_kit::Context<Fax>),
    ) {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| change(fax, window, cx))
        })
        .unwrap();
    }

    /// A sync of the inbox that lists `ids`. The threads in `new` arrive unread.
    fn sync(fax: &mut Fax, listed: &[&str], new: &[&str], cx: &mut gpui_kit::Context<Fax>) {
        let listed: Vec<(&str, &str)> = listed.iter().map(|id| (*id, "1")).collect();
        let arrive = |id: &str| if new.contains(&id) { unread(id) } else { thread(id) };
        sync_with(fax, &listed, &arrive, cx);
    }

    /// A sync of the inbox that lists each `(id, history id)`. A thread that the
    /// app does not have with this history id arrives as `arrive` gives it.
    fn sync_with(
        fax: &mut Fax,
        listed: &[(&str, &str)],
        arrive: &dyn Fn(&str) -> Thread,
        cx: &mut gpui_kit::Context<Fax>,
    ) {
        let session = fax.gmail.clone().unwrap();
        let history: std::collections::HashMap<&str, &str> = listed.iter().copied().collect();
        fax.sync(cx);
        let refs = listed.iter().map(|(id, h)| listed_ref(id, h)).collect();
        fax.take_list(run(fax), &session, Ok(refs), cx);
        while fax.run.as_ref().is_some_and(|run| run.wanted.is_some()) {
            let piece = fax.piece();
            let arrived = piece
                .iter()
                .map(|(id, _)| Fetched {
                    thread: arrive(id),
                    history_id: history[id.as_str()].into(),
                    full: false,
                })
                .collect();
            fax.take_piece(run(fax), &session, piece.len(), arrived, Ok(()), cx);
        }
    }

    /// `thread(id)` with a second message: `from` wrote it. With `SENT`, it is
    /// from the user.
    fn answered(id: &str, label: Option<&str>) -> Thread {
        let mut thread = thread(id);
        let mut reply = thread.messages[0].clone();
        reply.id = format!("{id}-2");
        reply.subject = format!("Re: Subject {id}");
        reply.unread = label.is_none();
        if let Some(label) = label {
            reply.label_ids.push(label.into());
        }
        thread.messages.push(reply);
        thread
    }

    #[gpui_kit::test]
    fn a_reply_in_a_known_thread_notifies(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            sync(fax, &["a", "b", "c"], &[], cx);
            sync_with(fax, &[("a", "2"), ("b", "1"), ("c", "1")], &|id| answered(id, None), cx);
            assert_eq!(sent(fax), ["a"]);
            assert_eq!(fax.notify.sent[0].body, "Re: Subject a");
            // The same reply does not notify again.
            sync_with(fax, &[("a", "3"), ("b", "1"), ("c", "1")], &|id| answered(id, None), cx);
            assert_eq!(sent(fax), ["a"]);
        });
    }

    #[gpui_kit::test]
    fn a_thread_from_below_the_first_page_notifies_only_when_it_changed(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        let all = names(0..60);
        let ids: Vec<&str> = all.iter().map(String::as_str).collect();
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            // The first page has data. The rows below it have none.
            let first: Vec<(&str, &str)> = ids.iter().map(|id| (*id, "1")).collect();
            sync_with(fax, &first, &unread, cx);
            assert!(fax.threads.iter().all(|t| t.id != "t050"));
            // Two threads left the inbox. "t050" and "t051" come into the first
            // page. Only "t051" changed: it has a new message.
            let moved: Vec<(&str, &str)> = ids[2..]
                .iter()
                .map(|id| (*id, if *id == "t051" { "2" } else { "1" }))
                .collect();
            let arrive = |id: &str| if id == "t051" { answered(id, None) } else { unread(id) };
            sync_with(fax, &moved, &arrive, cx);
            assert_eq!(sent(fax), ["t051"]);
        });
    }

    #[gpui_kit::test]
    fn a_known_thread_without_a_new_message_does_not_notify(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            sync(fax, &["u", "a", "b", "c"], &["u"], cx);
            // A label change gives "u" a new history id, with the same unread message.
            sync_with(fax, &[("u", "2"), ("a", "1"), ("b", "1"), ("c", "1")], &unread, cx);
            assert!(sent(fax).is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_known_thread_whose_new_message_is_from_the_user_does_not_notify(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            sync(fax, &["u", "a", "b", "c"], &["u"], cx);
            let reply = |id: &str| {
                let mut thread = answered(id, Some("SENT"));
                thread.messages[0].unread = true;
                thread
            };
            sync_with(fax, &[("u", "2"), ("a", "1"), ("b", "1"), ("c", "1")], &reply, cx);
            assert!(sent(fax).is_empty());
        });
    }

    fn sent(fax: &Fax) -> Vec<String> {
        fax.notify.sent.iter().map(|note| note.id.clone()).collect()
    }

    #[gpui_kit::test]
    fn the_first_sync_shows_nothing_and_a_later_one_shows_the_new_mail(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            // The mail of the start is not new.
            sync(fax, &["x", "a", "b", "c"], &["x"], cx);
            assert!(sent(fax).is_empty());
            sync(fax, &["n", "x", "a", "b", "c"], &["n"], cx);
            assert_eq!(sent(fax), ["n"]);
            assert_eq!(fax.notify.sent[0].body, "Subject n");
            // The same thread does not notify again.
            sync(fax, &["n", "x", "a", "b", "c"], &[], cx);
            assert_eq!(sent(fax), ["n"]);
        });
    }

    #[gpui_kit::test]
    fn an_active_window_with_the_inbox_or_the_setting_off_shows_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(true, cx);
            sync(fax, &["a", "b", "c"], &[], cx);
            sync(fax, &["n", "a", "b", "c"], &["n"], cx);
            fax.window_activated(false, cx);
            fax.notify.on = false;
            sync(fax, &["m", "n", "a", "b", "c"], &["m"], cx);
            assert!(sent(fax).is_empty());
            // Both threads stay known.
            fax.notify.on = true;
            sync(fax, &["m", "n", "a", "b", "c"], &[], cx);
            assert!(sent(fax).is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_sign_out_makes_the_next_sync_a_first_sync(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            sync(fax, &["a", "b", "c"], &[], cx);
            fax.sign_out(cx);
            fax.gmail = Some(std::sync::Arc::new(crate::gmail::Gmail::offline()));
            sync(fax, &["n", "a"], &["n"], cx);
            assert!(sent(fax).is_empty());
        });
    }

    #[gpui_kit::test]
    fn the_badge_follows_the_sync_a_read_and_an_archive(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        let shown = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).notify.shown);
        assert_eq!(shown(cx), Some(0));
        with(cx, window, &fax, |fax, _, cx| {
            sync(fax, &["n", "m", "a", "b", "c"], &["n", "m"], cx)
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(2));
        with(cx, window, &fax, |fax, window, cx| fax.select("n", window, cx));
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(1));
        with(cx, window, &fax, |fax, window, cx| fax.act("m", Kind::Archive, window, cx));
        assert_eq!(shown(cx), Some(0));
        // Without network, the archive fails and the thread comes back.
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(1));
    }

    #[gpui_kit::test]
    fn the_badge_counts_the_inbox_in_another_view_and_shows_nothing_when_off(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, false);
        let shown = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).notify.shown);
        with(cx, window, &fax, |fax, _, cx| sync(fax, &["n", "a", "b", "c"], &["n"], cx));
        with(cx, window, &fax, |fax, _, cx| fax.set_view(View::Label("L1".into()), cx));
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(1));
        with(cx, window, &fax, |fax, _, cx| {
            fax.notify.badge = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(0));
    }

    #[gpui_kit::test]
    fn a_click_on_a_notification_opens_the_inbox_and_the_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, window, cx| {
            sync(fax, &["n", "a", "b", "c"], &["n"], cx);
            fax.set_view(View::Label("L1".into()), cx);
            fax.open_notified("n", window, cx);
            assert!(fax.view == View::Inbox);
            assert_eq!(fax.selected.as_deref(), Some("n"));
            fax.open_notified(MORE, window, cx);
            assert_eq!(fax.selected.as_deref(), Some("n"));
        });
    }

    #[gpui_kit::test]
    fn a_test_build_saves_no_setting(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.set_notify(false, cx);
            fax.set_badge(false, cx);
            assert!(fax.notify.on && fax.notify.badge);
            assert!(fax.status.starts_with("Setting not saved"), "{}", fax.status);
            // Demo mode keeps the change in memory.
            fax.fixture = Some(Vec::new());
            fax.set_notify(false, cx);
            fax.set_badge(false, cx);
            assert!(!fax.notify.on && !fax.notify.badge);
        });
    }
}
