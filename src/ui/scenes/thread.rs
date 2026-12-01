//! The conversation view: the open and closed messages of a thread, the
//! hidden quotes, the image setting, and the checks of the mail view.

use super::reply::Link;
use super::search::AllMail;
use super::*;

/// Add the thread that this function of `demo.rs` gives to the fixture, such
/// as `demo::hostile`, and sync the open view.
struct Add(fn() -> crate::gmail::Thread);

impl Act for Add {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if let Some(fixture) = &mut fax.fixture {
            fixture.push((self.0)());
        }
        fax.sync(cx);
    }
}

/// Set "Show images in mails". Demo mode writes no file.
struct ShowImages(bool);

impl Act for ShowImages {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_show_images(self.0, cx);
    }
}

/// The page of a capture permits no remote image, with each state of the
/// setting, and the remote image of the mail did not load.
const NO_REMOTE_IMAGE: &str = "document.querySelector('meta[http-equiv=Content-Security-Policy]').content \
    === \"default-src 'none'; style-src 'unsafe-inline'; img-src data:\" \
    && document.querySelector('meta[name=referrer]').content === 'no-referrer' \
    && R.getElementById('remote').complete && R.getElementById('remote').naturalWidth === 0 \
    && performance.getEntriesByType('resource').every((e) => !/^https?:/.test(e.name))";

/// Click the element of this CSS selector in the mail view once: in the
/// shadow root of the first mail, or else in the page. Captures only.
struct Click(&'static str);

impl Act for Click {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let selector = self.0;
        let script = format!(
            "{{ const R = document.querySelector('.html > div')?.shadowRoot; \
             (R?.querySelector('{selector}') ?? document.querySelector('{selector}')).click(); }}"
        );
        if let Some(web) = &fax.web {
            web.read(cx).raw().evaluate_script(&script).ok();
        }
    }
}

/// The mail view shows the page that the app loaded, and the first mail in it.
const OWN_PAGE: &str = "location.href.startsWith('data:text/html;charset=utf-8;base64,') \
    && !!R && !!R.getElementById('lead') && !document.body.textContent.includes('HIJACK')";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "thread-collapsed",
        about: "A Gmail thread of three messages in All Mail: two closed rows, the newest message open, its quote hidden behind `•••`",
        steps: &[Do(&AllMail), Open("q-gmail")],
    },
    Scene {
        name: "thread-expanded",
        about: "That thread after `;`: each message open, each quote hidden",
        steps: &[Do(&AllMail), Open("q-gmail"), Press(";")],
    },
    Scene {
        name: "thread-quote-open",
        about: "That thread after a click on `•••` of the newest message: the quote below the control, at the top of the view",
        steps: &[Do(&AllMail), Open("q-gmail"), Do(&Link("quote/q-gmail-2"))],
    },
    Scene {
        name: "thread-quote-apple",
        about: "A reply from Apple Mail (`blockquote type=cite`) with its quote hidden",
        steps: &[Do(&AllMail), Open("q-apple")],
    },
    Scene {
        name: "thread-quote-outlook",
        about: "A reply from Outlook (`#divRplyFwdMsg`) with its quote hidden",
        steps: &[Do(&AllMail), Open("q-outlook")],
    },
    Scene {
        name: "thread-quote-text",
        about: "A plain-text thread with `>` quotes after `;`: each quote hidden",
        steps: &[Do(&AllMail), Open("q-plain"), Press(";")],
    },
    Scene {
        name: "thread-inline-answer",
        about: "A plain-text inline answer: the quoted lines and the answers show",
        steps: &[Do(&AllMail), Open("q-inline")],
    },
    Scene {
        name: "thread-forward",
        about: "A forward: the forwarded message shows",
        steps: &[Do(&AllMail), Open("q-forward")],
    },
    Scene {
        name: "thread-recipients",
        about: "A forward that the account sent without a display name: the name of the profile one time, and the line `to …, cc …, bcc …` below it. Above it a closed row of a sender without a display name",
        steps: &[Do(&AllMail), Open("q-office")],
    },
    Scene {
        name: "thread-recipients-many",
        about: "That thread after `;`: the mail to many recipients shows the names that fit, then `+N`. A very long name truncates",
        // The link of an open message only moves the view to it.
        steps: &[Do(&AllMail), Open("q-office"), Press(";"), Do(&Link("expand/q-office-0"))],
    },
    Scene {
        name: "thread-recipients-all",
        about: "That thread after `;` and a click on the recipients line of the first mail: below it each recipient with the address, a group and an encoded name decoded",
        steps: &[
            Do(&AllMail),
            Open("q-office"),
            Press(";"),
            Do(&Link("recipients/q-office-0")),
            Page("document.querySelectorAll('.to.shown .all').length === 1"),
        ],
    },
    Scene {
        name: "thread-images-off",
        about: "An HTML mail with \"Show images in mails\" off: the image button of the header shows the images of this thread",
        steps: &[Do(&ShowImages(false)), Open("weekly")],
    },
    Scene {
        name: "settings-images-off",
        about: "The settings dialog (`⌘,`) with \"Show images in mails\" off",
        steps: &[Do(&ShowImages(false)), Open("weekly"), Press("cmd-,")],
    },
    // The mail view shows only the page that the app loaded. A mail cannot
    // navigate it, load a remote image or a style, or run script.
    Scene {
        name: "check-mail-view",
        about: "A mail cannot move the mail view to another page with a `data:`, `about:blank` or `file:` link or a meta refresh. In a capture, the CSP blocks a remote image with \"Show images in mails\" on and off, and blocks a style from a `data:` URL. A `cid:` image shows, script does not run, and the `•••` control works",
        steps: &[
            Do(&AllMail),
            Do(&Add(demo::hostile)),
            Open("hostile"),
            Page(OWN_PAGE),
            Page("location.hash === '#m-hostile-0' || location.hash"),
            // The setting is on.
            Page(NO_REMOTE_IMAGE),
            Page("getComputedStyle(R.getElementById('csp')).color !== 'rgb(255, 0, 0)'"),
            Page("R.getElementById('cid').src.startsWith('data:image/png') && R.getElementById('cid').naturalWidth > 0"),
            Page("document.title !== 'HIJACK'"),
            Do(&Click("#data-link")),
            Page(OWN_PAGE),
            Do(&Click("#blank-link")),
            Page(OWN_PAGE),
            Do(&Click("#file-link")),
            Page(OWN_PAGE),
            // A `fax:` control of the page goes to the app: the quote opens.
            Do(&Click("a.dots")),
            Page(
                "location.hash === '#q-hostile-0' && [...document.querySelectorAll('.html > div')] \
                 .some(div => div.shadowRoot.textContent.includes('Earlier text')) || location.hash",
            ),
            Page("document.title !== 'HIJACK'"),
            Do(&ShowImages(false)),
            Page(NO_REMOTE_IMAGE),
        ],
    },
    // A page of 12.7 MB as a `data:` URL: a body of 3 MB and an inline image
    // of 4.9 MB.
    Scene {
        name: "check-mail-large",
        about: "A page of 12.7 MB loads as a `data:` URL at its anchor, with its inline image",
        steps: &[
            Do(&AllMail),
            Do(&Add(demo::large)),
            Open("large"),
            Page("location.href.length > 12000000 || location.href.length"),
            Page("location.hash === '#m-large-0' || location.hash"),
            Page("!!R.getElementById('end')"),
            Page(
                "[...R.querySelectorAll('img')].filter(i => i.src.startsWith('data:image/png') \
                 && i.complete && i.naturalWidth > 0).length === 1",
            ),
        ],
    },
    // A page that is too large for a `data:` URL: a body of 3 MB and four
    // inline images of 4.9 MB. It loads with `load_html`, at its top.
    Scene {
        name: "check-mail-huge",
        about: "A page of 38.9 MB, too large for a `data:` URL, loads with `load_html` at its top, with its four inline images",
        steps: &[
            Do(&AllMail),
            Do(&Add(demo::huge)),
            Open("huge"),
            Page("location.href === 'about:blank' || location.href.slice(0, 40)"),
            Page("!!R.getElementById('end')"),
            Page(
                "[...R.querySelectorAll('img')].filter(i => i.src.startsWith('data:image/png') \
                 && i.complete && i.naturalWidth > 0).length === 4",
            ),
        ],
    },
];
