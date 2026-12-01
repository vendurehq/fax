//! Undo Send. Demo mode has no network, so the send after a hold fails.

use super::*;

/// Set the Undo Send hold to this many seconds. Demo mode starts with 0 (off).
struct UndoSend(u64);

impl Act for UndoSend {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.drafts.undo_send = self.0;
    }
}

/// End each Undo Send hold now, as its timer does.
struct Release;

impl Act for Release {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.release_holds(cx);
    }
}

/// Start as after a quit while this many messages were in the hold.
struct Unsent(usize);

impl Act for Unsent {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for n in 0..self.0 {
            fax.drafts.held.add(&format!("r-held-{n}"), 0);
        }
        fax.unsent_at_start(cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "undo-send",
        about: "A new message after `⌘↵` with an Undo Send time of 10 s: the composer closed, and the notice \"Sending…\" with Undo",
        steps: &[
            Do(&UndoSend(10)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "undo-send-reopened",
        about: "That message after `z`: the composer open again with its content, and the notice",
        steps: &[
            Do(&UndoSend(10)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-enter"),
            Press("z"),
        ],
    },
    Scene {
        name: "undo-send-failed",
        about: "A reply after the hold, whose send failed: the notice \"Not sent\" with Open",
        steps: &[
            Do(&UndoSend(10)),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Press("cmd-enter"),
            Do(&Release),
        ],
    },
    Scene {
        name: "undo-send-quit",
        about: "The start after a quit while a message was in the hold: the notice with Open",
        steps: &[Do(&Unsent(1))],
    },
    Scene {
        name: "undo-send-settings",
        about: "The settings dialog (`⌘,`) with the Undo Send time 20 s",
        steps: &[Do(&UndoSend(20)), Press("cmd-,")],
    },
    // Undo Send: Undo brings the message back with each part, and the send after
    // the hold has them.
    Scene {
        name: "check-undo-send",
        about: "Undo of a send in the hold brings back each part and the signature, and the send after the hold has them",
        steps: &[
            Do(&UndoSend(10)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Held"),
            Press("tab"),
            Body(BODY),
            Press("cmd-enter"),
            Press("z"),
            Expect("!!document.querySelector('[data-fax-signature]')"),
            Sends(BODY, Sig::Default),
            Mail(&["To: maya.okafor@example.com\r\n", "Subject: Held\r\n", "!X-Fax-Draft"]),
            Press("cmd-enter"),
            Do(&Release),
        ],
    },
    // A reply in the hold: the send after the hold goes into the thread.
    Scene {
        name: "check-undo-send-reply",
        about: "A reply in the hold goes into its thread, with its `In-Reply-To` header",
        steps: &[
            Do(&UndoSend(5)),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Mail(&["threadId: contract\r\n", "Subject: Re: Contract review before Friday\r\n", "In-Reply-To: <contract-2@example.com>\r\n"]),
            Press("cmd-enter"),
            Do(&Release),
        ],
    },
];
