//! Instant new mail: the IMAP IDLE connection of `imap_idle` on a thread of its
//! own. A change in the inbox starts the check of `poll` after `DEBOUNCE`, so that
//! ten messages start one check. While the connection runs, the check each minute
//! runs less often (`poll::INSTANT_TICKS`). The connection lives as long as the
//! session. A test build, a capture and demo mode open no connection.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use gpui_kit::*;

use super::{Fax, settings};
use crate::focus_guard;
use crate::gmail::Gmail;
use crate::imap_idle::{self, Event, State};
use crate::oauth;
use crate::theme::Palette;

/// The wait after a change before the check. More changes in this time start no
/// more checks.
pub(super) const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Instant {
    /// `None` while no connection runs, for example in demo mode.
    pub(super) state: Option<State>,
    /// Ends the thread of the connection.
    stop: Option<Arc<AtomicBool>>,
    /// Changes since the last check.
    changes: u32,
    /// A check waits for `DEBOUNCE`.
    waiting: bool,
}

/// The account of the session for the thread.
struct Session {
    gmail: Arc<Gmail>,
    user: String,
}

impl imap_idle::Account for Session {
    fn user(&self) -> &str {
        &self.user
    }

    fn permitted(&self) -> anyhow::Result<bool> {
        self.gmail.auth()?.permits(oauth::MAIL_SCOPE)
    }

    fn token(&self) -> anyhow::Result<String> {
        self.gmail.auth()?.access_token()
    }

    fn renew(&self, refused: &str) -> anyhow::Result<String> {
        self.gmail.auth()?.renew(refused)
    }
}

impl Fax {
    /// Start the connection of the session when the address of the account is known.
    pub(super) fn start_instant(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) || focus_guard::in_capture() || self.fixture.is_some() {
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if self.instant.stop.is_some() || self.me.is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (send, receive) = gpui_kit::base::async_util::unbounded();
        let account = Session {
            gmail: gmail.clone(),
            user: self.me.clone(),
        };
        let thread_stop = stop.clone();
        let spawned = std::thread::Builder::new()
            .name("imap-idle".into())
            .spawn(move || {
                imap_idle::run(
                    &account,
                    imap_idle::connect,
                    &thread_stop,
                    SystemTime::now,
                    std::thread::sleep,
                    |event| {
                        let _ = send.send_blocking(event);
                    },
                )
            });
        if spawned.is_err() {
            return;
        }
        self.instant = Instant {
            state: Some(State::Connecting),
            stop: Some(stop),
            ..Instant::default()
        };
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receive.recv().await {
                if this
                    .update(cx, |this, cx| this.instant_event(&gmail, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// End the connection at the end of the session.
    pub(super) fn stop_instant(&mut self) {
        if let Some(stop) = self.instant.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.instant = Instant::default();
        self.poll.instant = false;
    }

    /// An event of the connection of `session`.
    pub(super) fn instant_event(&mut self, session: &Arc<Gmail>, event: Event, cx: &mut Context<Self>) {
        // After a sign-out, the event belongs to the old account.
        if !self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session)) {
            return;
        }
        match event {
            Event::State(state) => {
                self.instant.state = Some(state);
                self.poll.instant = state == State::On;
                // Mail can have come while the connection was down.
                if state == State::On {
                    self.instant_signal(cx);
                }
                cx.notify();
            }
            Event::Change => {
                self.instant.changes += 1;
                self.instant_signal(cx);
            }
        }
    }

    /// Start the check after `DEBOUNCE`, unless a check waits already.
    fn instant_signal(&mut self, cx: &mut Context<Self>) {
        if self.instant.waiting {
            return;
        }
        self.instant.waiting = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DEBOUNCE).await;
                if !matches!(this.update(cx, |this, cx| this.instant_due(cx)), Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The wait ended. While a check or a sync runs, it waits once more, because that
    /// check or sync can have started before the change. True when it is done.
    fn instant_due(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.instant.waiting {
            return true;
        }
        if self.run.is_some() || !self.check_now(cx) {
            return false;
        }
        eprintln!("fax: imap signal changes={}", self.instant.changes);
        self.instant.waiting = false;
        self.instant.changes = 0;
        true
    }

    /// The row "Instant new mail" of the settings page.
    pub(super) fn render_instant_settings(&self, p: Palette) -> Div {
        let (value, help) = match self.instant.state {
            Some(State::On) => (
                "On",
                "Gmail tells Fax about new inbox mail at once. Fax also checks each 10 minutes.",
            ),
            Some(State::Connecting) => (
                "Connecting…",
                "Until the connection to Gmail is back, Fax checks for new mail each minute.",
            ),
            Some(State::SignInAgain) => (
                "Off",
                "Sign in again to turn it on. Until then, Fax checks for new mail each minute.",
            ),
            Some(State::Refused) => (
                "Off",
                "Gmail refused the connection. An administrator can turn IMAP off. Fax checks for new mail each minute.",
            ),
            None => ("Off", "Fax checks for new mail each minute."),
        };
        let on = self.instant.state == Some(State::On);
        settings::row(if on { "zap" } else { "zap-off" }, "Instant new mail")
            .help(help)
            .control(div().text_color(if on { p.text } else { p.text_secondary }).child(value))
            .render(p)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use gpui_kit::{Entity, TestAppContext};

    use super::DEBOUNCE;
    use crate::imap_idle::{Event, State};
    use crate::ui::Fax;
    use crate::ui::test_support::inbox;

    fn update<R>(cx: &mut TestAppContext, fax: &Entity<Fax>, change: impl FnOnce(&mut Fax, &mut gpui_kit::Context<Fax>) -> R) -> R {
        cx.update(|cx| fax.update(cx, change))
    }

    /// The checks that ran. Without network, each one fails.
    fn checks(cx: &mut TestAppContext, fax: &Entity<Fax>) -> u32 {
        cx.read(|cx| fax.read(cx).poll.failures)
    }

    fn event(cx: &mut TestAppContext, fax: &Entity<Fax>, event: Event) {
        update(cx, fax, |fax, cx| {
            let session = fax.gmail.clone().unwrap();
            fax.instant_event(&session, event, cx)
        });
    }

    #[gpui_kit::test]
    fn ten_changes_start_one_check_after_the_debounce(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        for _ in 0..10 {
            event(cx, &fax, Event::Change);
        }
        cx.executor().advance_clock(DEBOUNCE - Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 0, "no check before the debounce");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 1);
        cx.executor().advance_clock(DEBOUNCE * 5);
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 1, "one check for the ten changes");
        // A change after the check starts a new one.
        event(cx, &fax, Event::Change);
        cx.executor().advance_clock(DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 2);
    }

    #[gpui_kit::test]
    fn a_change_during_a_sync_checks_after_the_sync(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        update(cx, &fax, |fax, cx| fax.sync(cx));
        event(cx, &fax, Event::Change);
        cx.executor().advance_clock(DEBOUNCE * 3);
        cx.run_until_parked();
        // Without network, the sync fails and ends. Then the check runs once.
        cx.read(|cx| assert!(fax.read(cx).run.is_none()));
        assert_eq!(checks(cx, &fax), 1);
    }

    #[gpui_kit::test]
    fn the_state_on_slows_the_check_and_checks_once(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        event(cx, &fax, Event::State(State::On));
        cx.read(|cx| assert!(fax.read(cx).poll.instant));
        cx.executor().advance_clock(DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 1, "a check for mail from before the connection");
        event(cx, &fax, Event::State(State::Connecting));
        cx.read(|cx| assert!(!fax.read(cx).poll.instant));
        event(cx, &fax, Event::State(State::SignInAgain));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.instant.state, Some(State::SignInAgain));
            assert!(fax.status.is_empty(), "no error shows: {}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn an_event_of_an_old_session_and_a_test_build_change_nothing(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        update(cx, &fax, |fax, cx| {
            // A test build opens no connection.
            fax.start_instant(cx);
            assert!(fax.instant.state.is_none() && fax.instant.stop.is_none());
            let old = Arc::new(crate::gmail::Gmail::offline());
            fax.instant_event(&old, Event::State(State::On), cx);
            fax.instant_event(&old, Event::Change, cx);
            assert!(fax.instant.state.is_none() && !fax.instant.waiting && !fax.poll.instant);
        });
    }

    #[gpui_kit::test]
    fn a_sign_out_stops_the_connection_and_the_waiting_check(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        event(cx, &fax, Event::State(State::On));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        update(cx, &fax, |fax, cx| {
            fax.instant.stop = Some(stop.clone());
            fax.sign_out(cx);
        });
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
        cx.executor().advance_clock(DEBOUNCE * 3);
        cx.run_until_parked();
        assert_eq!(checks(cx, &fax), 0);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.instant.state.is_none() && !fax.poll.instant);
        });
    }
}
