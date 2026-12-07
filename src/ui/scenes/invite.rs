//! The invite card of the open thread (`invite.rs`). Demo mode has the scope of
//! the answers and finds each event in the calendar. Steps take the scope or
//! the event away.

use super::*;
use crate::calendar::{Failure, Found};
use crate::ui::invite::Lookup;

/// Add the thread of this function of `demo.rs` to the inbox, and sync it.
struct Add(fn() -> crate::gmail::Thread);

impl Act for Add {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if let Some(fixture) = &mut fax.fixture {
            fixture.push((self.0)());
        }
        fax.sync(cx);
    }
}

/// A sign-in from before Fax asked for the scope of the answers.
struct NoScope;

impl Act for NoScope {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.invites.scope = Some(false);
        cx.notify();
    }
}

/// The calendar of the user does not have the event of the open invite.
struct NotInCalendar;

impl Act for NotInCalendar {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for lookup in fax.invites.events.values_mut() {
            *lookup = Lookup::Found(Found::Missing);
        }
        cx.notify();
    }
}

/// The Google Cloud project of the client does not have the Calendar API: the
/// search of the open invite failed with HTTP 403 `accessNotConfigured`.
struct ApiOff;

impl Act for ApiOff {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for lookup in fax.invites.events.values_mut() {
            *lookup = Lookup::Failed(Failure::Http(403, "accessNotConfigured".into()));
        }
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "invite",
        about: "An invite open: the card below the subject with the event, the time, the place, the participants and Accept, Maybe, Decline",
        steps: &[Do(&Add(demo::invite)), Open("invite")],
    },
    Scene {
        name: "invite-accepted",
        about: "The invite after `⇧A`: Accept marked, and the status line",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Press("shift-a")],
    },
    Scene {
        name: "invite-sign-in",
        about: "The invite with a sign-in without the calendar scope: the event, no buttons, and the note to sign in again",
        steps: &[Do(&NoScope), Do(&Add(demo::invite)), Open("invite")],
    },
    Scene {
        name: "invite-missing",
        about: "An invite whose event is not in Google Calendar: the event, no buttons, and a note",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&NotInCalendar)],
    },
    Scene {
        name: "invite-api-off",
        about: "An invite whose search failed because the Google Calendar API is off for the client: the event, no buttons, and the note to turn it on",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&ApiOff)],
    },
    Scene {
        name: "invite-other-zone",
        about: "An invite in Eastern Standard Time with a Windows VTIMEZONE: the local time first, the time of the event zone in brackets",
        steps: &[Do(&Add(demo::invite_other_zone)), Open("invite-other-zone")],
    },
    Scene {
        name: "invite-cancelled",
        about: "A cancelled event (`METHOD:CANCEL`): the title struck through, no buttons, and a note",
        steps: &[Do(&Add(demo::cancelled_invite)), Open("invite-cancelled")],
    },
    Scene {
        name: "invite-files",
        about: "The file list (`v`) of an invite that Gmail sent with the inline calendar part and `invite.ics`: one row",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Press("v")],
    },
    Scene {
        name: "invite-files-other",
        about: "The file list (`v`) of an invite with a second `.ics` file with other content: two rows",
        steps: &[Do(&Add(demo::invite_with_agenda)), Open("invite-agenda"), Press("v")],
    },
    Scene {
        name: "invite-settings",
        about: "The row Answers to invites in General for a sign-in without the calendar scope: Off, sign in again",
        steps: &[Do(&NoScope), Open("contract"), Press("cmd-,")],
    },
];
