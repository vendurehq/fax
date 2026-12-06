//! Instant new mail: the row of the settings page in each state of the IMAP
//! connection. Demo mode opens no connection, so a step sets the state.

use super::*;
use crate::imap_idle::State;

/// The connection is in this state.
struct Shows(State);

impl Act for Shows {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.instant.state = Some(self.0);
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "instant-on",
        about: "The row Instant new mail in General while the IMAP connection runs: On",
        steps: &[Open("contract"), Do(&Shows(State::On)), Press("cmd-,")],
    },
    Scene {
        name: "instant-connecting",
        about: "The row Instant new mail while Fax connects again: Connecting…, and the check each minute",
        steps: &[Open("contract"), Do(&Shows(State::Connecting)), Press("cmd-,")],
    },
    Scene {
        name: "instant-sign-in",
        about: "The row Instant new mail for a sign-in without the IMAP scope: Off, sign in again to turn it on",
        steps: &[Open("contract"), Do(&Shows(State::SignInAgain)), Press("cmd-,")],
    },
    Scene {
        name: "instant-refused",
        about: "The row Instant new mail when Gmail refused IMAP, for example an administrator turned it off: Off",
        steps: &[Open("contract"), Do(&Shows(State::Refused)), Press("cmd-,")],
    },
];
