//! Schedule Send and the Scheduled view. In a scene and in a test, the
//! schedule stays in memory and writes no file.

use super::from::Aliases;
use super::*;

/// Set the clock of Schedule Send to today at 09:30 in the local time zone
/// plus this many seconds, and check the scheduled messages. A scheduled
/// message whose time comes goes to the outbox of demo mode, as `Mail`
/// checks it. Demo mode starts with the real clock.
struct Clock(i64);

impl Act for Clock {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_clock(self.0, cx);
    }
}

/// Put the two scheduled drafts of `demo::scheduled` into Gmail of demo mode
/// and into the schedule, relative to the clock.
struct Scheduled;

impl Act for Scheduled {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_scheduled(cx);
    }
}

/// A different client changes the draft with this id.
struct Changes(&'static str);

impl Act for Changes {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.demo_change_draft(self.0);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "schedule-picker",
        about: "The Send later picker (`⌘⇧↵`) of a new message, with a date and time typed: the quick choices, the zone and the line about the limits",
        steps: &[
            Do(&Clock(0)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-shift-enter"),
            Type("2026-12-24 09:00"),
        ],
    },
    Scene {
        name: "schedule-reply-picker",
        about: "The Send later picker of the reply box, in a dialog",
        steps: &[
            Do(&Clock(0)),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Press("cmd-shift-enter"),
        ],
    },
    Scene {
        name: "schedule-notice",
        about: "A new message after Send later with \"Tomorrow morning\": the notice \"Scheduled for\" with Undo",
        steps: &[
            Do(&Clock(0)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-shift-enter"),
            Press("enter"),
        ],
    },
    Scene {
        name: "scheduled",
        about: "The Scheduled view with two scheduled messages, one with another From address",
        steps: &[Do(&Clock(0)), Do(&Scheduled), View("SCHEDULED")],
    },
    Scene {
        name: "scheduled-time",
        about: "The picker of a new time (`t`) in the Scheduled view",
        steps: &[Do(&Clock(0)), Do(&Scheduled), View("SCHEDULED"), Press("t")],
    },
    Scene {
        name: "schedule-late",
        about: "The start three hours after the time of a scheduled message: the question \"Send now, change the time, or keep as a draft\"",
        steps: &[Do(&Clock(0)), Do(&Scheduled), Do(&Clock(3 * 3600))],
    },
    Scene {
        name: "schedule-changed",
        about: "A scheduled draft that changed in another app, at its time: the notice with Open",
        steps: &[Do(&Clock(0)), Do(&Scheduled), Do(&Changes("r-later-1")), Do(&Clock(90 * 60))],
    },
    // A scheduled reply goes as the draft in Gmail, in its thread, from the address
    // that got the message, without the header of Fax.
    Scene {
        name: "check-schedule",
        about: "A reply sent later goes at its time with its `From` address, in its thread, with its `In-Reply-To` header, and without the `X-Fax-Draft` header",
        steps: &[
            Do(&Clock(0)),
            Do(&Aliases),
            Open("invoice"),
            Press("r"),
            Type("Corrected invoice attached."),
            Native("cmd-shift-enter"),
            Press("enter"),
            Mail(&[
                "threadId: invoice\r\n",
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: Lena Fischer <lena.fischer@example.com>\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\n",
                "!X-Fax-Draft",
            ]),
            Do(&Clock(22 * 3600 + 30 * 60)),
        ],
    },
];
