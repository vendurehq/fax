//! New mail: a notification for each new unread inbox thread, and the count of
//! unread inbox threads on the Dock icon. `crate::notifications` makes the calls
//! to macOS. This file decides what to show. See `docs/notifications.md`.

use std::collections::HashSet;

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

pub(super) struct Notify {
    /// The inbox threads that the app knows. `None` until the first inbox sync
    /// of the session ends, so that the mail of the start shows no notification.
    known: Option<HashSet<String>>,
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
    sent: Vec<Note>,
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

/// The threads that are new mail: in the inbox, not in `known`, unread, not open,
/// not in Spam or Trash, and the newest message is not from the user.
fn fresh<'a>(
    threads: &'a [Thread],
    known: &HashSet<String>,
    open: Option<&str>,
) -> Vec<&'a Thread> {
    threads
        .iter()
        .filter(|t| !known.contains(&t.id) && open != Some(t.id.as_str()))
        .filter(|t| t.unread() && t.has_label(INBOX))
        .filter(|t| !t.has_label(SPAM) && !t.has_label(TRASH))
        .filter(|t| !t.last().label_ids.iter().any(|l| l == SENT))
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
                "{more} more new {} in the inbox",
                if more == 1 { "thread" } else { "threads" }
            ),
        });
    }
    notes
}

impl Fax {
    /// Show a notification for the new mail in `threads`. `known` has the ids of
    /// the inbox threads that the app knew before. Each sync that finds inbox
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

    /// A sync of the inbox ended. `top`: it listed from the top, so a thread
    /// that the app did not know is new. A next page only adds known threads.
    pub(super) fn inbox_synced(&mut self, top: bool, cx: &mut Context<Self>) {
        if self.loaded != INBOX {
            return;
        }
        let mut known = match self.notify.known.take() {
            Some(known) if top => {
                let new: Vec<Thread> = self
                    .threads
                    .iter()
                    .filter(|t| !known.contains(&t.id))
                    .cloned()
                    .collect();
                self.notify_new_mail(&new, &known, cx);
                known
            }
            known => known.unwrap_or_default(),
        };
        known.extend(self.listed.iter().map(|r| r.id.clone()));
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

    use super::super::test_support::{inbox, refs, run, thread};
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
        let known: HashSet<String> = ["known".to_string()].into();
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
        assert_eq!(shown[3].body, "2 more new threads in the inbox");
        assert_eq!(notes(&all[..4])[3].body, "1 more new thread in the inbox");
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
        let session = fax.gmail.clone().unwrap();
        fax.sync(cx);
        fax.take_list(run(fax), &session, Ok(refs(listed)), cx);
        while fax.run.as_ref().is_some_and(|run| run.wanted.is_some()) {
            let piece = fax.piece();
            let arrived = piece
                .iter()
                .map(|(id, _)| Fetched {
                    thread: if new.contains(&id.as_str()) { unread(id) } else { thread(id) },
                    history_id: "1".into(),
                    full: false,
                })
                .collect();
            fax.take_piece(run(fax), &session, piece.len(), arrived, Ok(()), cx);
        }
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
