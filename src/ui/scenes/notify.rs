//! Notifications for new mail, the Dock badge and the sounds. Demo mode, a
//! capture and a test build show no notification, set no badge and play no
//! sound, so the scenes show the rows "Notifications" and "Sounds" of the
//! settings page only.

use super::setup::JevOff;
use super::*;

/// "Only for Action required" on.
struct ActionOnly;

impl Act for ActionOnly {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.notify.action_only = true;
        cx.notify();
    }
}

/// Both sounds on. It plays no sound, as a click does.
struct SoundsOn;

impl Act for SoundsOn {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.notify.sounds.new_mail = true;
        fax.notify.sounds.sent = true;
        cx.notify();
    }
}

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
    Scene {
        name: "notify-action-only",
        about: "The row Notifications with \"Only for Action required\" on, and the row Sounds with both sounds on",
        steps: &[Open("contract"), Do(&ActionOnly), Do(&SoundsOn), Press("cmd-,")],
    },
    Scene {
        name: "notify-action-only-jev-off",
        about: "\"Only for Action required\" on without a Jev key: the note that all new mail notifies",
        steps: &[Open("contract"), Do(&JevOff), Do(&ActionOnly), Press("cmd-,")],
    },
];
