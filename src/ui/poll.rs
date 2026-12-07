//! The check for new mail. Gmail push needs Cloud Pub/Sub and a server, and Fax has
//! no server. So Fax asks Gmail at each tick for the history id of the mailbox
//! (`users.getProfile`, 1 quota unit). A new id starts the sync of the open view, the
//! same sync as the refresh button: a history sync when it can (see `history_sync`).
//! While the IMAP signal of `instant` runs, the check runs less often.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use gpui_kit::*;

use super::{Fax, session_end};
use crate::focus_guard;
use crate::gmail::Gmail;

/// The time between two ticks. While the window is active, a check runs at each tick.
pub(super) const TICK: Duration = Duration::from_secs(60);
/// While the window is not active, a check runs at each 5th tick.
const IDLE_TICKS: u32 = 5;
/// While the IMAP signal runs, a check runs at each 10th tick. It finds the changes
/// that the signal of the inbox does not see, such as mail that skips the inbox.
const INSTANT_TICKS: u32 = 10;
/// After failed checks, the ticks between two checks double, up to this many.
const MAX_TICKS: u32 = 16;

struct CheckTime {
    started: SystemTime,
    elapsed: Option<Duration>,
    active: bool,
}

#[derive(Default)]
pub(super) struct Poll {
    /// A loop runs for the session.
    started: bool,
    /// The window is the active window.
    active: bool,
    /// Keep background checks and the IMAP signal responsive while the window is inactive.
    activity: Option<ActivityGuard>,
    /// The history id of the mailbox at the last check that started a sync.
    pub(super) history_id: String,
    /// Ticks since the last check.
    ticks: u32,
    /// A check waits for Gmail.
    checking: bool,
    /// The start of the most recent check and its distance from the previous one.
    check_time: Option<CheckTime>,
    /// Failed checks in a row.
    pub(super) failures: u32,
    /// The wall clock time of the last tick. The monotonic clock stops while the Mac
    /// sleeps, the wall clock does not.
    last_tick: Option<SystemTime>,
    /// The IMAP signal runs. See `instant`.
    pub(super) instant: bool,
}

impl Poll {
    /// A poll that does not run, for a window that is active or not.
    pub(super) fn new(active: bool) -> Self {
        Self {
            active,
            ..Self::default()
        }
    }

    /// Stop at a sign-out. The loop ends at its next tick.
    pub(super) fn stop(&mut self) {
        *self = Self::new(self.active);
    }

    /// The window is the active window.
    pub(super) fn active(&self) -> bool {
        self.active
    }

    fn update_activity(&mut self, begin: impl FnOnce() -> Option<ActivityGuard>) {
        if self.active || !self.started {
            self.activity = None;
        } else if self.activity.is_none() {
            self.activity = begin();
        }
    }

    /// The ticks from one check to the next.
    fn every(&self) -> u32 {
        let pace = if self.instant {
            INSTANT_TICKS
        } else if self.active {
            1
        } else {
            IDLE_TICKS
        };
        pace.max((1 << self.failures.min(4)).min(MAX_TICKS))
    }

    /// A tick at `now`. True when a check must start. After a wake from sleep, it must
    /// start at once.
    fn tick(&mut self, now: SystemTime) -> bool {
        let woke = self
            .last_tick
            .and_then(|last| now.duration_since(last).ok())
            .is_some_and(|gap| gap > 2 * TICK);
        self.last_tick = Some(now);
        self.ticks += 1;
        !self.checking && (woke || self.ticks >= self.every())
    }

    /// The window became active or not. True when a check must start: a tick passed
    /// since the last check.
    fn activated(&mut self, active: bool, begin: impl FnOnce() -> Option<ActivityGuard>) -> bool {
        self.active = active;
        self.update_activity(begin);
        self.started && active && !self.checking && self.ticks > 0
    }

    fn start_check(&mut self, now: SystemTime) {
        self.check_time = Some(CheckTime {
            started: now,
            elapsed: self
                .check_time
                .as_ref()
                .and_then(|last| now.duration_since(last.started).ok()),
            active: self.active,
        });
        self.checking = true;
        self.ticks = 0;
    }

    fn log_check(&self, outcome: &str) {
        let Some(time) = &self.check_time else {
            return;
        };
        let elapsed = time.elapsed.map_or_else(|| "-".into(), |d| format!("{}s", d.as_secs()));
        eprintln!(
            "fax: check outcome={outcome} elapsed={elapsed} active={} failures={} next={}s",
            time.active,
            self.failures,
            self.every() as u64 * TICK.as_secs()
        );
    }
}

/// GPUI uses an NSProcessInfo activity that allows idle system sleep.
fn begin_mail_activity(demo: bool, cx: &App) -> Option<ActivityGuard> {
    if cfg!(test) || demo || focus_guard::in_capture() {
        return None;
    }
    let activity = cx.background_executor().prevent_app_nap("Fax checks for new mail");
    eprintln!("fax: mail activity=begin");
    Some(ActivityGuard::new(move || {
        drop(activity);
        eprintln!("fax: mail activity=end");
    }))
}

impl Fax {
    /// Start the check for new mail of the session. A test build, a capture and demo
    /// mode make no request and have no timer.
    pub(super) fn start_poll(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) || focus_guard::in_capture() || self.fixture.is_some() {
            return;
        }
        self.poll_loop(cx);
    }

    /// The loop of ticks. It stops when the session ends.
    pub(super) fn poll_loop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.gmail.clone() else {
            return;
        };
        self.poll = Poll {
            started: true,
            ..Poll::new(self.poll.active)
        };
        self.poll.update_activity(|| begin_mail_activity(self.fixture.is_some(), cx));
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this.update(cx, |this, cx| {
                    let current = this
                        .gmail
                        .as_ref()
                        .is_some_and(|g| Arc::ptr_eq(g, &session));
                    if current && this.poll.tick(SystemTime::now()) {
                        this.check(cx);
                    }
                    current
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The window became active or not. An active window checks at once.
    pub(super) fn window_activated(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.poll.activated(active, || begin_mail_activity(self.fixture.is_some(), cx)) {
            self.check(cx);
        }
    }

    /// Start a check now, unless one runs. True when one starts.
    pub(super) fn check_now(&mut self, cx: &mut Context<Self>) -> bool {
        if self.poll.checking {
            return false;
        }
        self.check(cx);
        true
    }

    /// Ask Gmail for the history id of the mailbox.
    fn check(&mut self, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.poll.start_check(SystemTime::now());
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.history_id() })
                .await;
            this.update(cx, |this, cx| this.checked(&session, result, cx))
                .ok();
        })
        .detach();
    }

    /// Take the answer of a check. A new history id starts the sync of the open view,
    /// unless a sync runs. Then the next check finds the change again. A failure shows
    /// nothing and makes the next check wait longer.
    pub(super) fn checked(
        &mut self,
        session: &Arc<Gmail>,
        result: Result<String>,
        cx: &mut Context<Self>,
    ) {
        // After a sign-out, the answer belongs to the old account.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        self.poll.checking = false;
        match result {
            Ok(id) => {
                self.poll.failures = 0;
                self.replay(cx);
                self.history.known = id.clone();
                if id == self.poll.history_id {
                    self.poll.log_check("same");
                    return;
                }
                if self.run.is_some() {
                    self.poll.log_check("busy");
                    return;
                }
                self.poll.log_check("changed");
                self.poll.history_id = id;
                self.sync(cx);
            }
            Err(error) if let Some(end) = session_end(&error.to_string()) => {
                self.poll.log_check("session_ended");
                self.end_session(end, cx);
                self.set_status(error.to_string(), cx);
            }
            Err(_) => {
                self.poll.failures += 1;
                self.poll.log_check("failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Poll, TICK};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use gpui_kit::{ActivityGuard, AnyWindowHandle, AppContext as _, Entity, TestAppContext};

    use super::super::test_support::{fetch_all, fetched, ids, inbox, listed, names, refs, refs_of, run};
    use super::super::{Fax, Kind, Row};
    use crate::gmail::Gmail;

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

    /// Let the test clock go on by `time`, and run what is due.
    fn wait(cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// The checks that ran. Without network, each one fails.
    fn failures(cx: &mut TestAppContext, fax: &Entity<Fax>) -> u32 {
        cx.read(|cx| fax.read(cx).poll.failures)
    }

    #[gpui_kit::test]
    fn the_check_runs_at_each_tick_and_backs_off_after_a_failure(cx: &mut TestAppContext) {
        // A configured account without network: each request fails.
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.poll.active = true;
            fax.poll_loop(cx);
        });
        wait(cx, TICK - Duration::from_secs(1));
        assert_eq!(failures(cx, &fax), 0, "no check before the first tick");
        wait(cx, Duration::from_secs(1));
        assert_eq!(failures(cx, &fax), 1, "a check at the first tick");
        // After one failure, a check runs at each 2nd tick, after two at each 4th.
        wait(cx, TICK);
        assert_eq!(failures(cx, &fax), 1);
        wait(cx, TICK);
        assert_eq!(failures(cx, &fax), 2);
        wait(cx, TICK * 3);
        assert_eq!(failures(cx, &fax), 2);
        wait(cx, TICK);
        assert_eq!(failures(cx, &fax), 3);
        // A failure shows nothing and starts no sync.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.run.is_none() && fax.status.is_empty(), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn a_test_build_starts_no_check(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| fax.start_poll(cx));
        wait(cx, TICK * 10);
        cx.read(|cx| assert!(!fax.read(cx).poll.started));
        assert_eq!(failures(cx, &fax), 0);
    }

    #[gpui_kit::test]
    fn an_idle_window_checks_less_often_and_at_once_when_it_becomes_active(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            fax.poll_loop(cx);
        });
        wait(cx, TICK * 4);
        assert_eq!(failures(cx, &fax), 0);
        wait(cx, TICK);
        assert_eq!(failures(cx, &fax), 1, "a check at the 5th tick");
        wait(cx, TICK);
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(true, cx)
        });
        cx.run_until_parked();
        assert_eq!(failures(cx, &fax), 2, "a check at once");
        // At once again, with no tick in between, there is no check.
        with(cx, window, &fax, |fax, _, cx| {
            fax.window_activated(false, cx);
            fax.window_activated(true, cx);
        });
        cx.run_until_parked();
        assert_eq!(failures(cx, &fax), 2);
    }

    #[gpui_kit::test]
    fn a_sign_out_stops_the_check(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        let session = cx.read(|cx| fax.read(cx).gmail.clone().unwrap());
        with(cx, window, &fax, |fax, _, cx| {
            fax.poll.active = true;
            fax.poll_loop(cx);
            fax.sign_out(cx);
            // A new session that is not the one of the loop.
            fax.gmail = Some(Arc::new(Gmail::offline()));
        });
        wait(cx, TICK * 3);
        cx.read(|cx| {
            let poll = &fax.read(cx).poll;
            assert!(!poll.started && poll.ticks == 0 && poll.failures == 0);
        });
        // A late answer of the old session changes nothing.
        with(cx, window, &fax, |fax, _, cx| {
            fax.checked(&session, Ok("9".into()), cx);
            assert!(fax.run.is_none() && fax.poll.history_id.is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_new_history_id_starts_one_sync_and_the_same_one_none(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, _, cx| {
            let session = fax.gmail.clone().unwrap();
            // The first check after the start syncs once: mail can have come after the
            // list of the start.
            fax.checked(&session, Ok("5".into()), cx);
            let first = run(fax);
            fax.take_list(first, &session, Ok(refs(&["n", "a", "b", "c"])), cx);
            fetch_all(fax, &session, cx);
            assert!(fax.run.is_none());
            assert_eq!(ids(fax), ["n", "a", "b", "c"]);
            // No change: no sync.
            fax.checked(&session, Ok("5".into()), cx);
            assert!(fax.run.is_none());
            // A change while a sync runs starts no second one, and the next check
            // finds it again.
            fax.sync(cx);
            let manual = run(fax);
            fax.checked(&session, Ok("6".into()), cx);
            assert_eq!(run(fax), manual);
            assert_eq!(fax.poll.history_id, "5");
            fax.take_list(manual, &session, Ok(refs(&["n", "a", "b", "c"])), cx);
            assert!(fax.run.is_none());
            fax.checked(&session, Ok("6".into()), cx);
            assert!(fax.run.is_some());
            assert_eq!(fax.poll.history_id, "6");
        });
    }

    #[gpui_kit::test]
    fn a_new_thread_above_keeps_the_place_of_the_user(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, window, cx| {
            let session = fax.gmail.clone().unwrap();
            let all = names(0..40);
            let arrived = all.iter().map(|id| fetched(id, "1", false)).collect();
            fax.set_listed(refs_of(&all), arrived, cx);
            fax.selected = Some("t020".into());
            fax.toggle_row("t005", cx);
            fax.reply
                .update(cx, |reply, cx| reply.set_body("A reply", window, cx));
            let top_row = |fax: &mut Fax| {
                let rows = fax.rows();
                fax.show_rows(&rows, 0);
                match rows[fax.list.logical_scroll_top().item_ix] {
                    Row::Thread(at, _) => fax.listed[at].id.clone(),
                    Row::Header(..) => "header".into(),
                }
            };
            top_row(fax);
            let rows = fax.rows();
            let at = rows
                .iter()
                .position(|row| matches!(row, Row::Thread(at, _) if fax.listed[*at].id == "t020"))
                .unwrap();
            fax.list.scroll_to(gpui_kit::ListOffset {
                item_ix: at,
                offset_in_item: gpui_kit::px(0.),
            });
            assert_eq!(top_row(fax), "t020");
            // A check finds a new thread. It goes in above the place of the user.
            fax.checked(&session, Ok("7".into()), cx);
            let mut now = vec!["new".to_string()];
            now.extend(all);
            fax.take_list(run(fax), &session, Ok(refs_of(&now)), cx);
            fetch_all(fax, &session, cx);
            assert_eq!(fax.listed[0].id, "new");
            assert_eq!(top_row(fax), "t020", "the list keeps its place");
            assert_eq!(fax.selected.as_deref(), Some("t020"));
            assert!(fax.selection.contains("t005") && fax.selection.len() == 1);
            assert!(
                !fax.reply.read(cx).is_empty(cx),
                "the reply box keeps its text"
            );
        });
    }

    /// A list that arrives while an action waits for Gmail does not put the thread back.
    #[gpui_kit::test]
    fn a_thread_that_an_action_took_out_does_not_come_back_with_a_check(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        with(cx, window, &fax, |fax, window, cx| {
            let session = fax.gmail.clone().unwrap();
            fax.act("a", Kind::Archive, window, cx);
            assert_eq!(ids(fax), ["b", "c"]);
            // Gmail did not do the archive yet, so its list still has "a".
            fax.checked(&session, Ok("8".into()), cx);
            fax.take_list(
                run(fax),
                &session,
                Ok(vec![listed("a", "2"), listed("b", "1"), listed("c", "1")]),
                cx,
            );
            fetch_all(fax, &session, cx);
            assert_eq!(ids(fax), ["b", "c"]);
        });
    }

    #[test]
    fn the_pace_follows_the_window_and_the_failures() {
        let mut poll = Poll {
            active: true,
            ..Poll::default()
        };
        assert_eq!(poll.every(), 1);
        poll.active = false;
        assert_eq!(poll.every(), 5);
        poll.active = true;
        let backoff: Vec<u32> = (1..=6)
            .map(|failures| {
                poll.failures = failures;
                poll.every()
            })
            .collect();
        assert_eq!(backoff, [2, 4, 8, 16, 16, 16]);
        poll.failures = 0;
        poll.instant = true;
        assert_eq!(poll.every(), 10, "the IMAP signal runs");
        poll.active = false;
        assert_eq!(poll.every(), 10);
    }

    #[test]
    fn an_idle_window_checks_at_each_fifth_tick_and_at_once_after_a_wake() {
        let mut poll = Poll::default();
        let start = SystemTime::UNIX_EPOCH;
        let due: Vec<bool> = (1..=5).map(|n| poll.tick(start + TICK * n)).collect();
        assert_eq!(due, [false, false, false, false, true]);
        poll.ticks = 0;
        // The Mac slept for an hour. The next tick checks at once.
        assert!(poll.tick(start + TICK * 65));
    }

    #[test]
    fn only_a_running_inactive_session_holds_the_mail_activity() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let begin = || {
            events.lock().unwrap().push("begin");
            let events = events.clone();
            Some(ActivityGuard::new(move || events.lock().unwrap().push("end")))
        };
        let mut poll = Poll::new(false);
        poll.update_activity(begin);
        assert!(events.lock().unwrap().is_empty());

        poll.started = true;
        poll.update_activity(begin);
        poll.activated(false, begin);
        assert_eq!(*events.lock().unwrap(), ["begin"]);
        poll.activated(true, begin);
        poll.activated(false, begin);
        poll.stop();
        assert_eq!(*events.lock().unwrap(), ["begin", "end", "begin", "end"]);
    }

    #[test]
    fn an_activation_checks_only_after_a_tick() {
        let mut poll = Poll {
            started: true,
            ..Poll::default()
        };
        assert!(!poll.activated(true, || None), "no tick since the last check");
        poll.ticks = 1;
        assert!(!poll.activated(false, || None));
        assert!(poll.activated(true, || None));
        poll.checking = true;
        assert!(!poll.activated(true, || None), "a check runs");
        assert!(
            !Poll {
                ticks: 1,
                ..Poll::default()
            }
            .activated(true, || None),
            "no loop runs"
        );
    }
}
