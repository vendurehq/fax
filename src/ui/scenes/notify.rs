//! Notifications for new mail and the Dock badge. Demo mode, a capture and a
//! test build show no notification and set no badge, so the scenes show the
//! row "Notifications" of the settings page only.

use super::*;

/// macOS blocks the notifications of Fax, as after the user denied them.
struct Blocked;

impl Act for Blocked {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.notify.blocked = true;
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "notify-settings",
        about: "The settings page (`⌘,`) with the row Notifications in General: New mail and Dock badge on",
        steps: &[Open("contract"), Press("cmd-,")],
    },
    Scene {
        name: "notify-blocked",
        about: "The row Notifications when macOS blocks the notifications of Fax: \"Off in macOS\"",
        steps: &[Open("contract"), Do(&Blocked), Press("cmd-,")],
    },
];
