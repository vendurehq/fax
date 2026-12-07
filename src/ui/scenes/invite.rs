//! The invite card of the open thread (`invite.rs`). Demo mode has the scope of
//! the answers, finds each event in the calendar and shows the events of
//! `demo::agenda`. Steps take the scope, the event or the events away.

use std::sync::Arc;

use super::*;
use crate::calendar::{Failure, Found};
use crate::ui::invite::{Agenda, Lookup};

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
/// search of the open invite and the request for its day failed with HTTP 403
/// `accessNotConfigured`.
struct ApiOff;

impl Act for ApiOff {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for lookup in fax.invites.events.values_mut() {
            *lookup = Lookup::Failed(Failure::Http(403, "accessNotConfigured".into()));
        }
        for agenda in fax.invites.agendas.values_mut() {
            *agenda = Agenda::Failed;
        }
        cx.notify();
    }
}

/// The agenda of the open invite in this state. `None` is a day without
/// other events.
struct DayIs(fn() -> Option<Agenda>);

impl Act for DayIs {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for agenda in fax.invites.agendas.values_mut() {
            *agenda = (self.0)().unwrap_or_else(|| Agenda::Ready(Arc::new(Vec::new())));
        }
        cx.notify();
    }
}

/// The attendance of the user is optional.
struct Optional;

impl Act for Optional {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for lookup in fax.invites.events.values_mut() {
            if let Lookup::Found(Found::Event(event)) = lookup {
                event.optional = true;
            }
        }
        cx.notify();
    }
}

/// Make the window 1060 × 800 points: the card is too narrow for the agenda
/// beside the event. Use it as the first step.
struct Narrow;

impl Act for Narrow {
    fn play(&self, _: &mut Fax, window: &mut Window, _: &mut Context<Fax>) {
        window.resize(size(px(1060.), px(800.)));
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "invite",
        about: "An invite open: the card below the subject with the date tile, the event, the guests with their answers, Yes, Maybe, No, Add note and the agenda of the day",
        steps: &[Do(&Add(demo::invite)), Open("invite")],
    },
    Scene {
        name: "invite-accepted",
        about: "The invite after `⇧A`: Accept marked, and the status line",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Press("shift-a")],
    },
    Scene {
        name: "invite-agenda",
        about: "The agenda of the day of the invite: an event of the whole day on top, an event before, the invite hatched, an overlapping event in red and a free event that is not a conflict",
        steps: &[Do(&Add(demo::invite)), Open("invite")],
    },
    Scene {
        name: "invite-agenda-empty",
        about: "The agenda of a day without other events: the invite and No other events",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&DayIs(|| None))],
    },
    Scene {
        name: "invite-agenda-loading",
        about: "The agenda while the request for the day runs: the heading and a loading row",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&DayIs(|| Some(Agenda::Loading)))],
    },
    Scene {
        name: "invite-agenda-failed",
        about: "The agenda after a failed request for the day: one line, and the rest of the card works",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&DayIs(|| Some(Agenda::Failed)))],
    },
    Scene {
        name: "invite-agenda-narrow",
        about: "The invite in a window of 1060 × 800 points: the agenda below the event part",
        steps: &[Do(&Narrow), Do(&Add(demo::invite)), Open("invite")],
    },
    Scene {
        name: "invite-note",
        about: "The field of the note open after `⇧C`, with text",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Press("shift-c"), Type("I can join after 10:30.")],
    },
    Scene {
        name: "invite-note-sent",
        about: "The invite after Maybe and a note sent with Enter: Maybe marked, the note below the control, Edit note",
        steps: &[
            Do(&Add(demo::invite)),
            Open("invite"),
            Press("shift-t"),
            Press("shift-c"),
            Type("I can join after 10:30."),
            Press("enter"),
        ],
    },
    Scene {
        name: "invite-optional",
        about: "An invite where the attendance of the user is optional: the card says so",
        steps: &[Do(&Add(demo::invite)), Open("invite"), Do(&Optional)],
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
        about: "An invite whose search and day failed because the Google Calendar API is off for the client: the event, no buttons, the note to turn it on, and the agenda line of the failure",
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
