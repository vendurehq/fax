//! Scenes that check the editor script: its input rules, its keys, its
//! serializer and its clean step. Each `Expect` and `Sends` step fails the
//! capture when the result is wrong. `scripts/check-editor` runs them.

use super::*;

/// Set the signature of the account, or `None` for no signature, as its load
/// from Gmail does.
struct Signature(Option<&'static str>);

impl Act for Signature {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_signature(self.0.map(Into::into), cx);
    }
}

/// A signature with each kind of hostile content. Each script would set
/// `window.faxHostile`.
const HOSTILE: &str = "<p>Kim Doe, Example Ltd.</p>\
    <script>window.faxHostile = 1</script>\
    <img src=\"x\" onerror=\"window.faxHostile = 2\">\
    <a href=\"javascript:window.faxHostile = 3\">a link</a>\
    <iframe srcdoc=\"<script>parent.faxHostile = 4</script>\"></iframe>\
    <meta http-equiv=\"refresh\" content=\"0; url=https://example.com/\">\
    <form action=\"https://example.com/\"><input name=\"a\"><button>Go</button></form>\
    <p>\"</script><script>window.faxHostile = 5</script></p>";

/// A signature that tries to change or leave the dark layer of the
/// signature: a `style` value that closes the attribute, a `url(` in a
/// style, a page style and a forged signature attribute.
const HOSTILE_COLORS: &str = "<p style=\"color:#000&quot; onmouseover=&quot;window.faxHostile = 6\">Kim Doe</p>\
    <p style=\"background:url(https://example.com/track.png);color:#111\">Example Ltd.</p>\
    <style>[data-fax-signature]::after { display: none !important }</style>\
    <div data-fax-signature style=\"filter:none\">Forged</div>";

/// The dark layer of the signature is on a dark page and off on a light
/// page. No style of the signature has a `url(`.
const SIGNATURE_LAYER: &str = "(() => { const sig = document.querySelector('[data-fax-signature]'); \
    const after = getComputedStyle(sig, '::after'); \
    const filter = after.backdropFilter || after.webkitBackdropFilter; \
    const dark = document.documentElement.classList.contains('dark'); \
    return (dark ? filter === 'invert(0.92) hue-rotate(180deg)' : after.content === 'none') \
      && document.querySelectorAll('[data-fax-signature]').length === 1 \
      && ![...sig.querySelectorAll('[style]')].some((e) => /url\\s*\\(/i.test(e.getAttribute('style'))) \
      || [dark, filter, after.content, sig.innerHTML].join(); })()";

/// An edit in the signature copies no display color into it: WebKit writes
/// such a color as `rgb(`, the signature of `demo.rs` has only hex colors.
const NO_DISPLAY_COLOR: &str = "!document.querySelector('[data-fax-signature]').innerHTML.includes('rgb(') \
    || document.querySelector('[data-fax-signature]').innerHTML";

/// Pasted HTML from a web page, with styles and hostile parts.
const PASTE: &str = "fax.paste('<meta charset=utf-8><div style=\"font-family:Comic Sans MS;color:red;font-size:30px\">\
    <b>Bold</b> from a <a href=\"javascript:window.faxHostile=1\" onclick=\"window.faxHostile=2\">web page</a> \
    <font color=red size=7>big</font> <img src=x onerror=\"window.faxHostile=3\">\
    <img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\" alt=\"dot\"><script>window.faxHostile=4</script></div>\
    <ul><li>one</li><li>two</li></ul><p>A <a href=\"https://example.com\">safe link</a>.</p>', '')";

/// Real key events of the keys that edit or move the caret, after the
/// steps that open an editor. Each key must do its function and put no
/// character into the text: the AppKit value of Delete is U+007F and the
/// values of the arrow keys, Forward Delete, Home and End are in U+F700 to
/// U+F8FF.
macro_rules! control_keys {
    ($($open:expr),* $(,)?) => {
        &[
            $($open,)*
            Native("text:Hi thanks"),
            Native("backspace"),
            Native("left"),
            Native("left"),
            Native("delete"),
            Native("right"),
            Native("home"),
            Native("end"),
            Native("alt-left"),
            Native("text:X"),
            Native("shift-left"),
            Native("backspace"),
            Native("down"),
            Native("up"),
            Native("up"),
            Native("text:A"),
            Expect(
                "(() => { const t = document.getElementById('doc').textContent;\
                 return (fax.output().text === 'AHi thak'\
                 && !/[\\u0000-\\u0009\\u000b-\\u001f\\u007f\\ue000-\\uf8ff]/.test(t))\
                 || JSON.stringify(fax.output().text) + ' ' + JSON.stringify(t); })()",
            ),
        ]
    };
}

const KEYDOWN_SHIFT_LEFT: &str =
    "document.getElementById('doc').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', shiftKey: true }))";

/// The characters of keys as `insertText:` without a key event, after the
/// steps that open an editor. AppKit sends this for a key that it cannot
/// interpret. The script must do the function of the key and put no
/// character into the text.
macro_rules! inserted_keys {
    ($($open:expr),* $(,)?) => {
        &[
            $($open,)*
            Native("text:Hi thanks"),
            // Delete, two times left, forward delete, right.
            Native("insert:7f"),
            Native("insert:f702"),
            Native("insert:f702"),
            Native("insert:f728"),
            Native("insert:f703"),
            // Backspace as U+0008, then Home.
            Native("insert:8"),
            Native("insert:f729"),
            Native("text:A"),
            // End, then Page Up, a control character and the last function
            // key character, which change nothing.
            Native("insert:f72b"),
            Native("insert:f72c"),
            Native("insert:1"),
            Native("insert:f747"),
            Native("text:Z"),
            // With the modifiers of a keydown before the text: Shift selects
            // "aZ", Option moves to the start of the word, Command to the
            // end of the line. Page Down changes no text.
            Script(KEYDOWN_SHIFT_LEFT),
            Native("insert:f702"),
            Script(KEYDOWN_SHIFT_LEFT),
            Native("insert:f702"),
            Native("text:Q"),
            Script("document.getElementById('doc').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', altKey: true }))"),
            Native("insert:f702"),
            Native("text:W"),
            Script("document.getElementById('doc').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', metaKey: true }))"),
            Native("insert:f703"),
            Native("insert:f72d"),
            // The Apple logo, which Option-Shift-K types, stays.
            Native("insert:f8ff"),
            Expect(
                "(() => { const t = document.getElementById('doc').textContent;\
                 return (fax.output().text === 'AHi WthQ\\uf8ff'\
                 && !/[\\u0000-\\u0009\\u000b-\\u001f\\u007f\\ue000-\\uf7ff]/.test(t))\
                 || JSON.stringify(fax.output().text) + ' ' + JSON.stringify(t); })()",
            ),
        ]
    };
}

pub const SCENES: &[Scene] = &[
    // Each input rule, typed key by key.
    Scene {
        name: "check-rules",
        about: "Each Markdown input rule, typed key by key, and its output",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Rules"),
            Press("tab"),
            Type("# One"),
            Press("enter"),
            Type("## Two"),
            Press("enter"),
            Type("### Three"),
            Press("enter"),
            Type("A **b** and __c__, *d* and _e_, ***g***, `f_g` and [h](https://example.com/h)."),
            Press("enter"),
            Type("snake_case_name and a_b stay."),
            Press("enter"),
            Type("- one"),
            Press("enter"),
            Type("two"),
            Press("enter"),
            Press("enter"),
            Type("* three"),
            Press("enter"),
            Press("enter"),
            Type("1. four"),
            Press("enter"),
            Type("five"),
            Press("enter"),
            Press("enter"),
            Type("> quoted **text** here"),
            Press("enter"),
            Press("enter"),
            Type("``` let a = 1;"),
            Sends(
                "# One\n\n## Two\n\n### Three\n\n\
                 A **b** and **c**, *d* and *e*, ***g***, `f_g` and [h](https://example.com/h).\n\n\
                 snake_case_name and a_b stay.\n\n\
                 - one\n- two\n\n* three\n\n1. four\n2. five\n\n> quoted **text** here\n\n\
                 ```\nlet a = 1;\n```",
                Sig::Default,
            ),
            Press("cmd-enter"),
        ],
    },
    // The keys of the body.
    Scene {
        name: "check-keys",
        about: "`⌘B`, `⌘I`, `⌘K` with and without a selection, `⌘Z`, `⌘⇧Z`, `⌘A`, Tab, Shift-Tab and Escape",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Keys"),
            Press("tab"),
            Expect("document.activeElement === document.getElementById('doc')"),
            Type("Plain "),
            Press("cmd-b"),
            Type("bold"),
            Press("cmd-b"),
            Type(" and "),
            Press("cmd-i"),
            Type("italic"),
            Press("cmd-i"),
            Type("."),
            Press("enter"),
            // cmd-k with a selection, and with none.
            Type("See the plan"),
            Press("shift-left"),
            Press("shift-left"),
            Press("shift-left"),
            Press("shift-left"),
            Press("cmd-k"),
            Type("https://example.com/plan"),
            Press("enter"),
            Press("right"),
            Type(" or "),
            Press("cmd-k"),
            Type("example.com/b"),
            Press("enter"),
            Type("."),
            Sends(
                "Plain **bold** and *italic*.\n\n\
                 See the [plan](https://example.com/plan) or [example.com/b](example.com/b).",
                Sig::Default,
            ),
            Press("cmd-enter"),
            // Undo and redo.
            Press("enter"),
            Type("Undo me"),
            Press("cmd-z"),
            Expect("!fax.output().text.includes('Undo me')"),
            Press("cmd-shift-z"),
            Expect("fax.output().text.includes('Undo me') || fax.output().text"),
            // Select all.
            Press("cmd-a"),
            Expect("getSelection().toString().includes('Plain bold')"),
            Press("right"),
            // Shift-Tab goes to the subject, and Tab back to the body.
            Press("shift-tab"),
            Type(" and more"),
            Press("tab"),
            Expect("!fax.output().text.includes('and more') || fax.output().text"),
            Expect("document.activeElement === document.getElementById('doc')"),
            // Escape asks before it discards the message.
            Press("escape"),
        ],
    },
    // The output of a document with each format.
    Scene {
        name: "check-output",
        about: "The output of a body with each format",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Output"),
            Press("tab"),
            Body(BODY),
            Sends(BODY, Sig::Default),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-output-long",
        about: "The output of a long body",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Output"),
            Press("tab"),
            Body(LONG_BODY),
            Sends(LONG_BODY, Sig::Default),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-edited",
        about: "A signature that the user edited is sent as edited",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Out of office"),
            Press("tab"),
            Type("I am away until Monday."),
            Script(CARET_IN_SIGNATURE),
            Type(" (away)"),
            Expect("fax.output().signature.edited.includes('Alex Morgan (away)')"),
            Sends("I am away until Monday.", Sig::Edited("Alex Morgan (away)")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-removed",
        about: "`⌘⇧S` removes the signature, and the mail has none",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("No signature"),
            Press("tab"),
            Type("No signature on this one."),
            Press("cmd-shift-s"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature on this one.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // Select the signature and delete it.
    Scene {
        name: "check-signature-deleted",
        about: "A signature that the user selected and deleted is not sent, and its empty card goes away",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("No signature"),
            Press("tab"),
            Type("Deleted by hand."),
            Script("(() => { const r = document.createRange(); \
                    r.selectNodeContents(document.querySelector('[data-fax-signature]')); \
                    getSelection().removeAllRanges(); getSelection().addRange(r); })()"),
            Press("backspace"),
            Expect("fax.output().signature === null"),
            Expect("!document.querySelector('[data-fax-signature]') || document.getElementById('doc').innerHTML"),
            Sends("Deleted by hand.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // A signature that arrives after the composer opened.
    Scene {
        name: "check-signature-late",
        about: "A signature that arrives after the composer opened goes at the end",
        steps: &[
            Do(&Signature(None)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Late"),
            Press("tab"),
            Type("The signature comes later."),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Do(&Signature(Some(demo::SIGNATURE))),
            Expect("document.getElementById('doc').lastChild.hasAttribute('data-fax-signature')"),
            Sends("The signature comes later.", Sig::Default),
            Press("cmd-enter"),
        ],
    },
    // A signature that arrives after the user removed it does not go in.
    Scene {
        name: "check-signature-late-removed",
        about: "A late signature does not go in after `⌘⇧S`",
        steps: &[
            Do(&Signature(None)),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Late"),
            Press("tab"),
            Type("No signature, please."),
            Press("cmd-shift-s"),
            Do(&Signature(Some(demo::SIGNATURE))),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature, please.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-hostile-signature",
        about: "A signature with script, `onerror`, a `javascript:` link, an iframe, a meta refresh, a form and `</script>` runs no script and keeps its text",
        steps: &[
            Do(&Signature(Some(HOSTILE))),
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("A hostile signature."),
            Expect(CLEAN),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Kim Doe')"),
        ],
    },
    Scene {
        name: "check-signature-dark-hostile",
        about: "A signature with a `style` value that closes the attribute, a `url(` in a style, a page style against the dark layer and a forged signature attribute: no script runs, the style with `url(` goes away, and the dark layer of the signature stays",
        steps: &[
            Do(&Signature(Some(HOSTILE_COLORS))),
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("A hostile signature."),
            Expect(CLEAN),
            Expect(SIGNATURE_LAYER),
        ],
    },
    // The display of the dark theme never goes into the mail.
    Scene {
        name: "check-send-theme",
        about: "A message with the signature, edited in the dark theme (or the light theme with `--light`), gives the same parts after the appearance changed to the other mode, and an edit copies no display color into the signature",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Theme"),
            Press("tab"),
            Body(BODY),
            Script(CARET_IN_SIGNATURE),
            Type(" Jr."),
            Expect(NO_DISPLAY_COLOR),
            Expect(SIGNATURE_LAYER),
            Script("window.faxParts = JSON.stringify(fax.output()); \
                    window.faxDark = document.documentElement.classList.contains('dark')"),
            Do(&super::thread::OtherAppearance),
            Expect("document.documentElement.classList.contains('dark') !== window.faxDark"),
            Expect(SIGNATURE_LAYER),
            Expect("JSON.stringify(fax.output()) === window.faxParts || JSON.stringify(fax.output())"),
            Expect(NO_DISPLAY_COLOR),
            Sends(BODY, Sig::Edited("Alex Morgan Jr.")),
            Press("cmd-enter"),
        ],
    },
    // The CSP blocks script also where the clean step is not in the way,
    // and the page cannot navigate or open a window.
    Scene {
        name: "check-csp",
        about: "The page runs no injected script and cannot navigate or open a window",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("Script stays off."),
            Script("document.getElementById('doc').insertAdjacentHTML('beforeend', \
                    '<p><img src=\"data:image/gif;base64,AAAA\" onerror=\"window.faxHostile = 6\"></p>'); \
                    const s = document.createElement('script'); s.textContent = 'window.faxHostile = 7'; \
                    document.body.appendChild(s); \
                    window.open('https://example.com/'); location.href = 'https://example.com/';"),
            Expect("window.faxHostile === undefined && location.href === 'about:blank' \
                    && document.getElementById('doc').textContent.includes('Script stays off.')"),
        ],
    },
    Scene {
        name: "check-paste",
        about: "Pasted HTML loses its styles and hostile parts. Pasted text keeps its lines",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("Pasted: "),
            Script(PASTE),
            Script("fax.paste('', 'Plain line one\\nPlain line two')"),
            Expect(CLEAN),
            Expect(NO_STYLES),
            Expect("fax.output().html.includes('<strong>Bold</strong> from a web page big') \
                    || fax.output().html"),
            Expect("fax.output().html.includes('<li>one</li><li>two</li>') || fax.output().html"),
            Expect("fax.output().html.includes('<a href=\"https://example.com\">safe link</a>') \
                    || fax.output().html"),
            Expect("fax.output().html.includes('<img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\" alt=\"dot\"') \
                    && !fax.output().html.includes('src=\"x\"') || fax.output().html"),
            Expect("/Plain line one\\n+Plain line two/.test(fax.output().text) || fax.output().text"),
        ],
    },
    // A dropped file never goes into the page, also not as its `file:`
    // URL. The app takes dropped files before the page sees them. This
    // checks the page rule for a drop that reaches it.
    Scene {
        name: "check-drop",
        about: "A dropped file, a `file:` URL in text and a `file:` URL in HTML do not go into the page. Dropped text does",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Script(
                "(() => { const d = document.getElementById('doc');\
                 const drop = (fill) => { const t = new DataTransfer(); fill(t);\
                 d.dispatchEvent(new DragEvent('drop', { dataTransfer: t, bubbles: true, cancelable: true })); };\
                 drop((t) => t.items.add(new File(['x'], 'fax-secret.txt', { type: 'text/plain' })));\
                 drop((t) => { t.setData('text/uri-list', 'file:///tmp/fax-secret.txt');\
                 t.setData('text/plain', 'file:///tmp/fax-secret.txt'); });\
                 drop((t) => t.setData('text/html', '<img src=\"file:///tmp/fax-secret.png\"><a href=\"file:///tmp/x\">link</a>'));\
                 drop((t) => t.setData('text/plain', 'dropped text')); })()",
            ),
            Expect(
                "(() => { const h = document.getElementById('doc').innerHTML;\
                 return (h.includes('dropped text') && !h.includes('file:') && !h.includes('fax-secret')\
                 && location.protocol !== 'file:') || h; })()",
            ),
        ],
    },
    // Real key events: text, cmd-b, an input rule, Enter, cmd-k with a
    // selection, and cmd-enter.
    Scene {
        name: "check-native-keys",
        about: "Real key events: text, `⌘B`, an input rule, Enter, `⌘K` and `⌘↵`",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Native keys"),
            Press("tab"),
            Native("text:Typed with real "),
            Native("cmd-b"),
            Native("text:key events"),
            Native("cmd-b"),
            Native("text:. *Italic* via a rule"),
            Native("enter"),
            Native("text:Second line"),
            Native("shift-left"),
            Native("shift-left"),
            Native("shift-left"),
            Native("shift-left"),
            Native("cmd-k"),
            Type("https://example.com/line"),
            Press("enter"),
            Sends(
                "Typed with real **key events**. *Italic* via a rule\n\n\
                 Second [line](https://example.com/line)",
                Sig::Default,
            ),
            Native("cmd-enter"),
        ],
    },
    // Delete, Forward Delete, the arrow keys, Home and End as real key
    // events, in the composer and in the reply box, each with the signature.
    Scene {
        name: "check-control-keys",
        about: "Real Delete, Forward Delete, arrow, Home and End keys in the composer body: no character in the text",
        steps: control_keys![
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Control keys"),
            Press("tab"),
        ],
    },
    Scene {
        name: "check-control-keys-reply",
        about: "Real Delete, Forward Delete, arrow, Home and End keys in the reply box: no character in the text",
        steps: control_keys![Open("contract"), Press("r")],
    },
    Scene {
        name: "check-inserted-keys",
        about: "The characters of Delete, arrow, Forward Delete, Home and End keys as `insertText:` in the composer body: the key's function, no character",
        steps: inserted_keys![
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Inserted keys"),
            Press("tab"),
        ],
    },
    Scene {
        name: "check-inserted-keys-reply",
        about: "The characters of Delete, arrow, Forward Delete, Home and End keys as `insertText:` in the reply box: the key's function, no character",
        steps: inserted_keys![Open("contract"), Press("r")],
    },
];
