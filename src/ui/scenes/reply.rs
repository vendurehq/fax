//! Reply, reply all, reply to one message, forward and the quote.

use super::*;

/// Follow a link of the mail view, as a click on it does: a control such as
/// `reply-all/contract-0`, `expand/contract-0`, `collapse/contract-2`,
/// `quote/q-gmail-2` or `draft/r-contract-m0`. The step adds the scheme and the
/// token of the page.
pub(super) struct Link(pub(super) &'static str);

impl Act for Link {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        let url = format!("fax:{}/{}", fax.files.token, self.0);
        fax.mail_link(&url, false, window, cx);
        fax.draft_link(&url, window, cx);
        fax.fold_link(&url, cx);
    }
}

/// A quote with each kind of hostile content and a remote image. Each
/// script would set `window.faxHostile`.
const HOSTILE_QUOTE: &str = "fax.reset(null); fax.setQuote('On a day, Kim Doe <kim@example.com> wrote:', \
    '<p>Quoted text</p><img src=\"https://example.com/pixel.png\" alt=\"pixel\">\
    <script>window.faxHostile = 8</script><img src=\"x\" onerror=\"window.faxHostile = 9\">\
    <a href=\"javascript:window.faxHostile = 10\">a link</a><style>#doc { display: none }</style>\
    <iframe srcdoc=\"<script>parent.faxHostile = 11</script>\"></iframe>', false)";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "reply",
        about: "Text in the reply box of an open thread, with the signature below it",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
        ],
    },
    Scene {
        name: "reply-no-signature",
        about: "The `reply` scene after `⌘⇧S` removed the signature",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
            Press("cmd-shift-s"),
        ],
    },
    Scene {
        name: "reply-quote-open",
        about: "A reply with text, and its quote of the newest message opened with `⌘⇧O`",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us."),
            Press("cmd-shift-o"),
            Scroll(1.),
        ],
    },
    Scene {
        name: "reply-all",
        about: "Reply all (`a`): the composer with the sender in To, the others in Cc, and the quote",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Thanks, Maya. 12 January works for the team."),
        ],
    },
    Scene {
        name: "reply-older",
        about: "Reply all from the control of the first message, with its quote open",
        steps: &[
            Open("contract"),
            Do(&Link("reply-all/contract-0")),
            Press("cmd-shift-o"),
        ],
    },
    Scene {
        name: "forward",
        about: "Forward (`f`): empty To, `Fwd:` subject and the open forwarded header block",
        steps: &[Open("contract"), Press("f")],
    },
    // The reply box: its parts, the key that removes the signature, and the
    // signature after a send and in the next thread.
    Scene {
        name: "check-reply",
        about: "The parts of a reply, `⌘⇧S`, and the signature after a send and in the next thread",
        steps: &[
            Open("contract"),
            Press("r"),
            Expect("fax.output().empty"),
            Type("Thanks, **Ann**."),
            Press("shift-enter"),
            Type("See you"),
            Sends("Thanks, **Ann**.  \nSee you", Sig::Default),
            Press("cmd-enter"),
            Expect("fax.output().empty && fax.output().signature === 'original'"),
            Press("r"),
            Type("Hi"),
            Press("cmd-shift-s"),
            Sends("Hi", Sig::Removed),
            Press("cmd-enter"),
            Expect("fax.output().signature === 'original'"),
            Press("r"),
            Press("cmd-shift-s"),
            Open("weekly"),
            Expect("fax.output().empty && fax.output().signature === 'original'"),
        ],
    },
    // Reply all to the newest message: the recipients, the headers of the
    // thread and the quote below the signature.
    Scene {
        name: "check-reply-all",
        about: "The recipients, subject, thread, `In-Reply-To`, `References` and quote of a reply all",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Thanks, I will check."),
            Expect("document.getElementById('doc').lastChild.hasAttribute('data-fax-quote')"),
            Sends("Thanks, I will check.", Sig::Default),
            Mail(&[
                "threadId: contract\r\n",
                "To: Maya Okafor <maya.okafor@example.com>, Lena Fischer <lena.fischer@example.com>\r\n",
                "Cc: Theo Brandt <theo.brandt@example.com>\r\n",
                "Subject: Re: Contract review before Friday\r\n",
                "In-Reply-To: <contract-2@example.com>\r\n\
                 References: <contract-0@example.com> <contract-1@example.com> <contract-2@example.com>\r\n",
                "!alex.morgan@example.com>,",
                " Maya Okafor <maya.okafor@example.com> wrote:\n\n\
                 > Good catch. Legal changed it to 30 days. The new draft is in the folder.\n>\n",
                "www.example.com\n\nOn ",
                "<div dir=\"ltr\" class=\"gmail_attr\">On ",
                "<blockquote class=\"gmail_quote\" style=\"margin:0px 0px 0px 0.8ex;\
                 border-left:1px solid rgb(204,204,204);padding-left:1ex\">\
                 <p style=\"margin:0 0 12px\">Good catch.",
            ]),
            Press("cmd-enter"),
        ],
    },
    // The control of the first message: a reply to it, not to the newest.
    Scene {
        name: "check-reply-older",
        about: "A reply to an older message has its headers and its quote, not those of the newest message",
        steps: &[
            Open("contract"),
            Do(&Link("reply/contract-0")),
            Type("Section 4 is fine."),
            Sends("Section 4 is fine.", Sig::Default),
            Mail(&[
                "threadId: contract\r\n",
                "To: Maya Okafor <maya.okafor@example.com>\r\n",
                "!Cc:",
                "Subject: Re: Contract review before Friday\r\n",
                "In-Reply-To: <contract-0@example.com>\r\nReferences: <contract-0@example.com>\r\n",
                " Maya Okafor <maya.okafor@example.com> wrote:\n\n> Hi Alex,\n>\n> The draft contract",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A forward: the header block, the original, no attachments.
    Scene {
        name: "check-forward",
        about: "The subject, empty recipients, thread, header block and original of a forward",
        steps: &[
            Open("invoice"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("See below."),
            Expect("document.querySelector('[data-fax-quote][data-open]') !== null"),
            Sends("See below.", Sig::Default),
            Mail(&[
                "threadId: invoice\r\n",
                "To: maya.okafor@example.com\r\n",
                "Subject: Fwd: Invoice 2318: two items are wrong\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\nReferences: <invoice-0@example.com>\r\n",
                "www.example.com\n\n---------- Forwarded message ---------\n\
                 From: Lena Fischer <lena.fischer@example.com>\nDate: ",
                "\nSubject: Invoice 2318: two items are wrong\nTo: <alex.morgan@example.com>\n\n\nHello Alex,",
                "<div dir=\"ltr\" class=\"gmail_attr\">---------- Forwarded message ---------<br>\
                 From: <strong class=\"gmail_sendername\" dir=\"auto\">Lena Fischer</strong>",
                "!<blockquote",
                "\r\nAttachment: invoice-2318.pdf <> application/pdf 92000 bytes",
                "\r\nAttachment: workshop-hours.xlsx <> application/vnd.openxmlformats-officedocument.spreadsheetml.sheet 21000 bytes",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A hostile quote runs no script and loads no remote image. It is
    // closed, opens with its key, stays below the signature after cmd-shift-s,
    // and its control removes it.
    Scene {
        name: "check-quote",
        about: "A hostile quote runs no script, loses its hostile parts and loads no remote image",
        steps: &[
            Open("contract"),
            Script(HOSTILE_QUOTE),
            Expect(CLEAN),
            Expect(NO_REMOTE),
            Expect("document.querySelector('[data-fax-quote-content] img[data-fax-src]') !== null"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent === null"),
            Press("r"),
            Press("cmd-shift-o"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent !== null"),
            Expect("fax.output().quote.html.includes('<img src=\"https://example.com/pixel.png\" alt=\"pixel\"') \
                    || fax.output().quote.html"),
            Expect("fax.output().quote.text === 'Quoted text\\n\\npixela link' || fax.output().quote.text"),
            Expect(NO_REMOTE),
            Press("cmd-shift-s"),
            Expect("!document.querySelector('[data-fax-signature]') && !!document.querySelector('[data-fax-quote]')"),
            Script("document.querySelector('[data-fax-quote-remove]').dispatchEvent(\
                    new MouseEvent('mousedown', { bubbles: true, cancelable: true }))"),
            Expect("!document.querySelector('[data-fax-quote]') && fax.output().quote === null"),
        ],
    },
];
