//! Signatures: the signature menu (`⌘⇧L`) of the composer and the reply box, the
//! section "Signatures" of the settings page, the editor of a Fax signature, and
//! the checks of a changed signature in the editor.

use super::*;
use crate::signatures::{Choice, FaxSignature, Signatures, Use};

/// Two Fax signatures. Demo mode starts without one.
fn fixture() -> Vec<FaxSignature> {
    vec![
        FaxSignature {
            id: "formal".into(),
            name: "Formal".into(),
            html: "<p>Kind regards,<br><b>Alex Morgan</b><br>Project lead, Fernhill Studio<br>\
                   <a href=\"https://www.example.com\">www.example.com</a></p>"
                .into(),
        },
        FaxSignature {
            id: "short".into(),
            name: "Short".into(),
            html: "<p>Alex · Fernhill Studio</p>".into(),
        },
    ]
}

/// A Fax signature with each kind of hostile content. Each script would set
/// `window.faxHostile`.
const HOSTILE: &str = "<p>Kim Doe, Example Ltd.</p>\
    <script>window.faxHostile = 1</script>\
    <img src=\"x\" onerror=\"window.faxHostile = 2\">\
    <a href=\"javascript:window.faxHostile = 3\">a link</a>\
    <iframe srcdoc=\"<script>parent.faxHostile = 4</script>\"></iframe>\
    <form action=\"https://example.com/\"><input name=\"a\"><button>Go</button></form>\
    <div data-fax-signature=\"fax:formal\">Forged</div>";

/// The Fax signatures of `fixture`.
struct Fixture;

impl Act for Fixture {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        cx.set_global(Signatures::with(fixture()));
    }
}

/// The Fax signatures of `fixture`, and "Short" as the reply default of the
/// account.
struct ShortReplies;

impl Act for ShortReplies {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let mut store = Signatures::with(fixture());
        // The account without send-as addresses, and with them.
        for email in ["", demo::ME] {
            store.set_default(email, Use::Reply, Choice::Fax("short".into())).ok();
        }
        cx.set_global(store);
    }
}

/// The Fax signatures of `fixture`, with the signature below the quote.
struct Below;

impl Act for Below {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let mut store = Signatures::with(fixture());
        store.set_below_quote(true).ok();
        cx.set_global(store);
    }
}

/// The Fax signatures of `fixture` and "Hostile" with `HOSTILE`.
struct Hostile;

impl Act for Hostile {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let mut items = fixture();
        items.push(FaxSignature {
            id: "hostile".into(),
            name: "Hostile".into(),
            html: HOSTILE.into(),
        });
        cx.set_global(Signatures::with(items));
    }
}

/// Scroll the settings page to the section "Signatures".
struct Section;

/// Scroll the settings page to the defaults of the addresses.
struct Defaults;

impl Act for Defaults {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.scroll_settings_to(760.);
        cx.notify();
    }
}

impl Act for Section {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.scroll_settings_to(330.);
        cx.notify();
    }
}

/// Open the editor of the Fax signature "Formal".
struct EditFormal;

impl Act for EditFormal {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        fax.open_signature_editor(Some("formal".into()), window, cx);
    }
}

/// The `Undo` action of the Edit menu, sent to the focused element as the menu
/// sends it. In the app, the menu can take `⌘Z` before the page gets a key.
/// Captures only: the tests have no web view.
struct UndoAction;

impl Act for UndoAction {
    fn play(&self, _: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        if crate::focus_guard::in_capture() {
            window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx);
        }
    }
}

/// The signature of the document contains this text.
macro_rules! signature_has {
    ($text:literal) => {
        concat!(
            "(document.querySelector('[data-fax-signature]') || {}).textContent?.includes('",
            $text,
            "') || document.getElementById('doc').innerHTML"
        )
    };
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "signatures",
        about: "The section \"Signatures\" of the settings page with three send-as addresses: the Gmail signatures with a link to Gmail, two Fax signatures, and the defaults of each address. \"Short\" is the reply default of the account",
        steps: &[
            Do(&ShortReplies),
            Do(&super::from::Aliases),
            Open("contract"),
            Press("cmd-,"),
            Do(&Defaults),
        ],
    },
    Scene {
        name: "signature-editor",
        about: "The editor of the Fax signature \"Formal\" over the settings page",
        steps: &[Do(&Fixture), Open("contract"), Press("cmd-,"), Do(&Section), Do(&EditFormal)],
    },
    Scene {
        name: "signature-menu",
        about: "The signature menu (`⌘⇧L`) of a new message, with the check at the Gmail signature and \"Formal\" highlighted",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318"),
            Press("tab"),
            Type("Hi Lena,"),
            Press("cmd-shift-l"),
            Press("down"),
        ],
    },
    Scene {
        name: "reply-signature-below",
        about: "A reply with the option \"Put the signature below the quote in replies\" on: the signature is after the closed quote",
        steps: &[
            Do(&Below),
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us."),
        ],
    },
    Scene {
        name: "check-signature-menu",
        about: "The menu replaces only the signature, `⌘Z` gives the old signature back, and the message sends with the chosen Fax signature",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes"),
            Press("tab"),
            Type("Thanks for the notes."),
            Press("cmd-shift-l"),
            Press("down"),
            Press("enter"),
            Expect(signature_has!("Project lead")),
            Expect("document.getElementById('doc').firstChild.textContent === 'Thanks for the notes.'"),
            Expect("document.querySelectorAll('[data-fax-signature]').length === 1"),
            Native("cmd-z"),
            Expect(signature_has!("Best regards")),
            Expect("document.getElementById('doc').firstChild.textContent === 'Thanks for the notes.'"),
            Press("cmd-shift-l"),
            Press("down"),
            Press("enter"),
            Sends("Thanks for the notes.", Sig::Edited("Project lead")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-undo-menu",
        about: "Undo of the Edit menu right after a change in the signature menu gives the old signature back, and the text stays",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("Thanks for the notes."),
            Press("cmd-shift-l"),
            Press("down"),
            Press("enter"),
            Expect(signature_has!("Project lead")),
            Do(&UndoAction),
            Expect(signature_has!("Best regards")),
            Expect("document.getElementById('doc').firstChild.textContent === 'Thanks for the notes.'"),
            Expect("document.querySelectorAll('[data-fax-signature]').length === 1"),
        ],
    },
    Scene {
        name: "check-signature-none",
        about: "\"No signature\" in the menu removes the signature, the message sends without one, and `⌘⇧S` puts the default back",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("No signature"),
            Press("tab"),
            Type("No signature here."),
            Press("cmd-shift-l"),
            Press("up"),
            Press("enter"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Press("cmd-shift-s"),
            Expect(signature_has!("Best regards")),
            Press("cmd-shift-s"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature here.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-below",
        about: "With \"below the quote\" on, the signature of a reply is after the quote in the editor, in the HTML part and in the text part",
        steps: &[
            Do(&Below),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Expect("document.getElementById('doc').lastChild.hasAttribute('data-fax-signature')"),
            Sends("Thanks, I will check.", Sig::Default),
            Mail(&[
                "threadId: contract\r\n",
                "</blockquote></div><br><div class=\"gmail_signature\">",
                "!</div><br><div class=\"gmail_quote\">",
                "\n\n-- \nBest regards,",
            ]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-reply-default",
        about: "The reply default \"Short\" of the account is the signature of the reply box",
        steps: &[
            Do(&ShortReplies),
            Open("contract"),
            Press("r"),
            Type("Short one."),
            Expect(signature_has!("Fernhill Studio")),
            Sends("Short one.", Sig::Edited("Alex · Fernhill Studio")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-hostile",
        about: "A Fax signature with script, `onerror`, a `javascript:` link, an iframe, a form and a forged signature attribute runs no script and keeps its text",
        steps: &[
            Do(&Hostile),
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("A hostile signature."),
            Press("cmd-shift-l"),
            Press("down"),
            Press("down"),
            Press("enter"),
            Expect(CLEAN),
            Expect(signature_has!("Kim Doe")),
            Expect("document.querySelectorAll('[data-fax-signature]').length === 1"),
        ],
    },
];
