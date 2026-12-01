//! The From address of the composer and the reply box.

use super::*;

/// Add the send-as addresses of `demo.rs`, and address the thread `invoice`
/// to billing@example.com. Demo mode starts without send-as addresses.
pub(super) struct Aliases;

impl Act for Aliases {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let billing = |thread: &mut crate::gmail::Thread| {
            if thread.id == "invoice" {
                thread.messages[0].to = "Fernhill Billing <billing@example.com>".into();
            }
        };
        fax.threads.iter_mut().for_each(billing);
        fax.fixture.iter_mut().flatten().for_each(billing);
        fax.set_aliases(demo::aliases(), cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "compose-from",
        about: "A new message after `⌘⇧F` chose billing@example.com: the From row and the signature of that address",
        steps: &[
            Do(&Aliases),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318, corrected"),
            Press("tab"),
            Type("Here is the corrected invoice."),
            Press("cmd-shift-f"),
            Press("down"),
            Press("down"),
            Press("enter"),
        ],
    },
    Scene {
        name: "compose-from-list",
        about: "The list of the From addresses (`⌘⇧F`) in a new message, with the second address highlighted",
        steps: &[
            Do(&Aliases),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("cmd-shift-f"),
            Press("down"),
        ],
    },
    Scene {
        name: "reply-from",
        about: "Text in the reply box of a mail to billing@example.com: the From address and its signature",
        steps: &[
            Do(&Aliases),
            Open("invoice"),
            Press("r"),
            Type("The corrected invoice is attached."),
        ],
    },
    Scene {
        name: "reply-from-list",
        about: "The list of the From addresses (`⌘⇧F`) of the reply box",
        steps: &[
            Do(&Aliases),
            Open("invoice"),
            Press("r"),
            Type("The corrected invoice is attached."),
            Press("cmd-shift-f"),
        ],
    },
    // A change of the From address: its signature replaces the one that the user
    // did not edit, also with none. The headers have the address and its Reply-To.
    Scene {
        name: "check-from",
        about: "A change of the From address replaces a signature that the user did not edit, also with none. The mail has `From` and no `Reply-To`",
        steps: &[
            Do(&Aliases),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Workshop hours"),
            Press("tab"),
            Body(BODY),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Alex Morgan')"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Invoices and payments')"),
            Sends(BODY, Sig::Edited("Invoices and payments")),
            Mail(&[
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: lena.fischer@example.com\r\n",
                "!\r\nReply-To:",
                "!Alex Morgan",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A reply goes from the address that got the message, with its signature. A
    // signature that the user removed does not come back with another address.
    Scene {
        name: "check-from-reply",
        about: "A reply goes from the address that got the message, with its signature, in its thread. A removed signature does not come back with another address",
        steps: &[
            Do(&Aliases),
            Open("invoice"),
            Press("r"),
            Type("Corrected invoice attached."),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Invoices and payments')"),
            Sends("Corrected invoice attached.", Sig::Edited("Invoices and payments")),
            Mail(&[
                "threadId: invoice\r\n",
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: Lena Fischer <lena.fischer@example.com>\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\n",
                "!\r\nReply-To:",
            ]),
            Press("cmd-enter"),
            Press("r"),
            Type("Hi"),
            Press("cmd-shift-s"),
            Press("cmd-shift-f"),
            Press("up"),
            Press("up"),
            Press("enter"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("Hi", Sig::Removed),
            Mail(&["threadId: invoice\r\n", "From: Alex Morgan <alex.morgan@example.com>\r\n"]),
            Press("cmd-enter"),
        ],
    },
    // A signature that the user edited stays with another From address.
    Scene {
        name: "check-from-signature",
        about: "An edited signature stays with another From address. The mail has `From` and `Reply-To` of that address",
        steps: &[
            Do(&Aliases),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Workshop hours"),
            Press("tab"),
            Body(BODY),
            Script(CARET_IN_SIGNATURE),
            Type(" Jr"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Alex Morgan Jr')"),
            Sends(BODY, Sig::Edited("Alex Morgan Jr")),
            Mail(&["From: Fernhill Team <team@example.com>\r\n", "Reply-To: hello@example.com\r\n"]),
            Press("cmd-enter"),
        ],
    },
];
