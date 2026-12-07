//! Drafts. See `ui/drafts.rs`. In demo mode, drafts stay in memory.

use super::*;

/// Put the drafts of `demo::drafts` into Gmail of demo mode and into their
/// threads.
struct Drafts;

impl Act for Drafts {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_drafts(true, cx);
    }
}

/// The open composer, or else the reply box, saves its draft now.
struct Save;

impl Act for Save {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.save_now(cx);
    }
}

/// The next saves of drafts fail with this error, or work again with `None`.
struct SaveError(Option<&'static str>);

impl Act for SaveError {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.demo_save_error(self.0);
    }
}

/// The draft of the open composer changes in another app. With `true`, the
/// other app sends or discards it.
struct Elsewhere(bool);

impl Act for Elsewhere {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.demo_draft_elsewhere(self.0);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "drafts",
        about: "The Drafts view with its count, a draft open",
        steps: &[Do(&Drafts), View("DRAFT"), Open("draft-offsite")],
    },
    Scene {
        name: "drafts-discard",
        about: "The prompt of `#` in the Drafts view",
        steps: &[Do(&Drafts), View("DRAFT"), Open("draft-offsite"), Press("#")],
    },
    Scene {
        name: "draft-thread",
        about: "A thread with a draft of a reply: the draft in red, with \"Edit draft\", and no reply box",
        steps: &[Do(&Drafts), Open("contract")],
    },
    Scene {
        name: "draft-open",
        about: "A reply draft opened from Drafts in the composer, with its quote closed",
        steps: &[Do(&Drafts), OpenDraft("r-contract")],
    },
    Scene {
        name: "draft-foreign",
        about: "A draft from Gmail web with a table and a color, and the warning of the lost formats",
        steps: &[Do(&Drafts), OpenDraft("r-budget")],
    },
    Scene {
        name: "draft-saved",
        about: "A new message after a save: \"Saved\" in the footer",
        steps: &[
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Venue"),
            Press("tab"),
            Body("The venue is booked."),
            Do(&Save),
        ],
    },
    Scene {
        name: "draft-retry",
        about: "A new message after a failed save: \"Not saved. Retry in N s\"",
        steps: &[
            Do(&SaveError(Some("HTTP 503: Backend Error"))),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Venue"),
            Press("tab"),
            Body("The venue is booked."),
            Do(&Save),
        ],
    },
    Scene {
        name: "draft-changed",
        about: "The prompt for a draft that changed in another app",
        steps: &[Do(&Drafts), OpenDraft("r-offsite"), Body("A new agenda."), Do(&Elsewhere(false)), Do(&Save)],
    },
    Scene {
        name: "draft-gone",
        about: "The prompt for a draft that another app sent or discarded",
        steps: &[Do(&Drafts), OpenDraft("r-offsite"), Body("A new agenda."), Do(&Elsewhere(true)), Do(&Save)],
    },
    Scene {
        name: "draft-discard",
        about: "The prompt of `⌘⇧D` for a saved draft: Gmail deletes it permanently",
        steps: &[Do(&Drafts), OpenDraft("r-offsite"), Press("cmd-shift-d")],
    },
    Scene {
        name: "reply-draft",
        about: "Text in the reply box after a save",
        steps: &[Open("contract"), Press("r"), Type("I agree with 30 days."), Do(&Save)],
    },
    // Drafts: a save and an open give the same message, with each part.
    Scene {
        name: "check-draft-round-trip",
        about: "A saved draft opens again with each format of the editor, its recipients, its subject and its signature. The sent mail has no `X-Fax-Draft` header",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Round trip"),
            Press("tab"),
            Body(BODY),
            Do(&Save),
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!!document.querySelector('[data-fax-signature]')"),
            Sends(BODY, Sig::Default),
            Mail(&["To: maya.okafor@example.com\r\n", "Subject: Round trip\r\n", "!X-Fax-Draft"]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-draft-signature-edited",
        about: "An edited signature stays edited after a save and an open",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Edited"),
            Press("tab"),
            Type("Back on Monday."),
            Script(CARET_IN_SIGNATURE),
            Type(" (away)"),
            Do(&Save),
            Press("escape"),
            OpenDraft("r-new-1"),
            Sends("Back on Monday.", Sig::Edited("Alex Morgan (away)")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-draft-signature-removed",
        about: "A draft without signature opens without signature",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Removed"),
            Press("tab"),
            Type("No signature."),
            Press("cmd-shift-s"),
            Do(&Save),
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // A signature that the user selected and deleted: a draft without
    // signature, as after cmd-shift-s.
    Scene {
        name: "check-draft-signature-deleted",
        about: "A signature that the user selected and deleted leaves no empty card, and the draft has no signature, as after `⌘⇧S`",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Deleted"),
            Press("tab"),
            Type("No signature."),
            Script("(() => { const r = document.createRange(); \
                    r.selectNodeContents(document.querySelector('[data-fax-signature]')); \
                    getSelection().removeAllRanges(); getSelection().addRange(r); })()"),
            Press("backspace"),
            Expect("!document.querySelector('[data-fax-signature]') || document.getElementById('doc').innerHTML"),
            Do(&Save),
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Expect("fax.output().signature === null"),
            Sends("No signature.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // The quote of a reply all: open after a save, and the headers of the answer.
    Scene {
        name: "check-draft-quote",
        about: "A reply all draft keeps its quote and the open state of the quote",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Agreed."),
            Press("cmd-shift-o"),
            Do(&Save),
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent !== null"),
            Expect("fax.output().quote.open === true"),
            Mail(&[
                "threadId: contract\r\n",
                "In-Reply-To: <contract-2@example.com>\r\n\
                 References: <contract-0@example.com> <contract-1@example.com> <contract-2@example.com>\r\n",
                "Subject: Re: Contract review before Friday\r\n",
                "<div dir=\"ltr\" class=\"gmail_attr\">On ",
                "!X-Fax-Draft",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A draft of Gmail web goes through the clean step of a paste.
    Scene {
        name: "check-draft-import",
        about: "A draft from Gmail web goes through the clean step of pasted HTML",
        steps: &[
            Do(&Drafts),
            OpenDraft("r-budget"),
            Expect(NO_STYLES),
            Expect("!document.querySelector('#doc table') || document.getElementById('doc').innerHTML"),
            Expect("fax.output().text.includes('Q1') || fax.output().text"),
        ],
    },
    // A hostile draft of another app runs no script.
    Scene {
        name: "check-draft-hostile",
        about: "A hostile draft runs no script, loses its hostile parts and loads no remote image",
        steps: &[Do(&Drafts), OpenDraft("r-invoice"), Expect(CLEAN), Expect(NO_REMOTE)],
    },
];
