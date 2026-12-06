//! The offline queue: actions whose requests did not reach Gmail, the line in the
//! sidebar, and the replay.

use super::*;
use crate::ui::Kind;

/// A post that did not reach Gmail, as `net::call` gives it without a network.
fn lost() -> anyhow::Error {
    anyhow::Error::from(ureq::Error::HostNotFound).context(crate::net::Unsure("host not found".into()))
}

/// Archive these threads while the connection is lost: each request fails without an
/// answer of Gmail.
struct ArchiveOffline(&'static [&'static str]);

impl Act for ArchiveOffline {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        let Some(session) = fax.gmail.clone() else {
            return;
        };
        for id in self.0 {
            fax.act(id, Kind::Archive, window, cx);
            let action = fax.next_action - 1;
            fax.finished(action, &session, Err(lost()), cx);
        }
    }
}

/// The connection is back, and the queue goes to Gmail.
struct Sending;

impl Act for Sending {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.offline.sending = true;
        cx.notify();
    }
}

/// Click the sign-out button of the sidebar once.
struct SignOut;

impl Act for SignOut {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if fax.confirm_drop(cx) {
            fax.sign_out(cx);
        }
    }
}

/// Click Sign out on the settings page once.
struct SettingsSignOut;

impl Act for SettingsSignOut {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        fax.settings_sign_out(window, cx);
    }
}

/// Click Clear local mail on the settings page while signed in.
struct Clear;

impl Act for Clear {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.clear_local_mail(cx);
    }
}

/// A replay: Gmail refuses the first queued action, and the connection breaks before
/// the second one.
struct Refused;

impl Act for Refused {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let Some(session) = fax.gmail.clone() else {
            return;
        };
        fax.offline.sending = true;
        let refused = anyhow::anyhow!("HTTP 400 invalidArgument: Invalid label");
        for result in [Err(refused), Err(lost())] {
            if let Some(queued) = fax.next_queued(&session) {
                fax.replayed(&session, queued, result, cx);
            }
        }
        fax.replay_end(&session, cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "offline-queue",
        about: "Three threads archived without a connection: they stay out of the list, the sidebar says \"Offline. 3 changes wait\", and the notice offers Undo",
        steps: &[Open("contract"), Do(&ArchiveOffline(&["roadmap", "standup", "invoice"]))],
    },
    Scene {
        name: "offline-sending",
        about: "The connection is back: the sidebar says that the queued changes go to Gmail",
        steps: &[Open("contract"), Do(&ArchiveOffline(&["roadmap", "standup", "invoice"])), Do(&Sending)],
    },
    Scene {
        name: "offline-sign-out",
        about: "Sign-out with queued changes: the first click only says that the changes are not in Gmail yet",
        steps: &[Open("contract"), Do(&ArchiveOffline(&["roadmap", "standup"])), Do(&SignOut)],
    },
    Scene {
        name: "offline-settings-sign-out",
        about: "Sign out on the settings page (`⌘,`) with queued changes: the first click only warns, in the sidebar and in the status line",
        steps: &[
            Open("contract"),
            Do(&ArchiveOffline(&["roadmap", "standup"])),
            Press("cmd-,"),
            Do(&SettingsSignOut),
        ],
    },
    Scene {
        name: "offline-clear",
        about: "Clear local mail on the settings page while signed in: the queued changes stay and still wait",
        steps: &[
            Open("contract"),
            Do(&ArchiveOffline(&["roadmap", "standup"])),
            Press("cmd-,"),
            Do(&super::settings::End),
            Do(&Clear),
        ],
    },
    Scene {
        name: "offline-refused",
        about: "Gmail refused a queued change: the thread is back in the list, the status line has the count and the error, and one change still waits",
        steps: &[Open("contract"), Do(&ArchiveOffline(&["roadmap", "standup"])), Do(&Refused)],
    },
];
