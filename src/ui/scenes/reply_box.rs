//! The reply box on demand: the row at the end of a thread, the box after `r`, the
//! notice "Sent", Undo into the box and a reply draft in the box.

use super::reply::Link;
use super::*;

/// Gmail accepted the send. Demo mode has no network, so its send fails.
struct Accepted;

impl Act for Accepted {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_status("Sent", cx);
        fax.sent(cx);
    }
}

/// Set the Undo Send hold to this many seconds. Demo mode starts with 0 (off).
struct Hold(u64);

impl Act for Hold {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.drafts.undo_send = self.0;
    }
}

/// Put the drafts of `demo::drafts` into Gmail of demo mode and into their threads.
struct WithDrafts;

impl Act for WithDrafts {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_drafts(true, cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "thread-end",
        about: "A thread without the reply box: the row with Reply, Reply all and Forward at its end",
        steps: &[Open("standup")],
    },
    Scene {
        name: "reply-open",
        about: "The reply box after `r`: empty, with the caret and the signature. The thread has no row at its end",
        steps: &[Open("contract"), Press("r")],
    },
    Scene {
        name: "reply-sent",
        about: "A reply after `⌘↵` and the send: the reply box closed, and the notice \"Sent\"",
        steps: &[Open("contract"), Press("r"), Type("Thanks, I will check."), Press("cmd-enter"), Do(&Accepted)],
    },
    Scene {
        name: "reply-undo",
        about: "A reply after `⌘↵` with an Undo Send time of 10 s, then `z`: the reply box open again with the text",
        steps: &[
            Do(&Hold(10)),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Press("cmd-enter"),
            Press("z"),
        ],
    },
    Scene {
        name: "reply-edit-draft",
        about: "\"Edit draft\" on a reply draft: the draft in the reply box, and not in the thread",
        steps: &[Do(&WithDrafts), Open("contract"), Do(&Link("draft/r-contract-m0"))],
    },
];
