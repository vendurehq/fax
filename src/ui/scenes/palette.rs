//! The search palette (`⌘K`): local rows at once, the demo search of Gmail
//! after a pause, and its states.

use super::*;

/// The demo search of Gmail takes a minute, so the capture shows it running.
struct SlowGmail;

impl Act for SlowGmail {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.palette.demo_delay = Duration::from_secs(60);
    }
}

/// The Gmail search of the open palette fails with this error.
struct GmailFails(&'static str);

impl Act for GmailFails {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.palette_failed(anyhow::anyhow!(self.0), cx);
    }
}

/// Add an inbox thread with a long sender and a long subject.
struct LongThread;

impl Act for LongThread {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let mut thread = fax.threads[0].clone();
        thread.id = "long".into();
        thread.messages.truncate(1);
        let message = &mut thread.messages[0];
        message.id = "long-0".into();
        message.from_name = "Facilities and Workplace Operations Team of the Northern Region Office".into();
        message.from_email = "facilities.workplace.operations@example.com".into();
        message.subject = "Quarterly maintenance window for the elevators, the heating system and the parking garage access control in building C".into();
        message.snippet = "The maintenance window starts on Monday at 06:00 and ends on Wednesday at 22:00, with short breaks for the parking garage access control.".into();
        message.body = message.snippet.clone();
        message.unread = true;
        fax.threads.insert(0, thread);
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "palette-empty",
        about: "The search palette (`⌘K`) with no query",
        steps: &[Press("cmd-k")],
    },
    Scene {
        name: "palette-searching",
        about: "Local results at once, while the demo search of Gmail runs",
        steps: &[Do(&SlowGmail), Press("cmd-k"), Type("halden")],
    },
    Scene {
        name: "palette-merged",
        about: "The results after the demo search of Gmail answered: an archived thread added at the end, the second row still highlighted",
        steps: &[Press("cmd-k"), Type("halden"), Press("down")],
    },
    Scene {
        name: "palette-none",
        about: "A query without results, local or from Gmail",
        steps: &[Press("cmd-k"), Type("zebra crossing")],
    },
    Scene {
        name: "palette-error",
        about: "The demo search of Gmail failed: local results and the error in the state line",
        steps: &[
            Do(&SlowGmail),
            Press("cmd-k"),
            Type("halden"),
            Do(&GmailFails("HTTP 429 rateLimitExceeded: User-rate limit exceeded")),
        ],
    },
    Scene {
        name: "palette-gmail-only",
        about: "A query with an operator that local data cannot answer: the note, no local rows",
        steps: &[Do(&SlowGmail), Press("cmd-k"), Type("halden before:2030/01/01")],
    },
    Scene {
        name: "palette-long",
        about: "A row with a long sender, a long subject and a long text line",
        steps: &[Do(&LongThread), Press("cmd-k"), Type("maintenance")],
    },
];
