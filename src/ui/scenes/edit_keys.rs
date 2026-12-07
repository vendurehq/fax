//! The keys and the actions of the Edit menu (`menu.rs`), as real key
//! events, in the composer body, in the reply box, in the mail view and on
//! the list. A capture has no menu bar: the `Native` step does what the menu
//! does with its key (`edit_action`), and `Menu` sends an action as the menu
//! does. A capture copies and pastes through a private pasteboard
//! (`capture_pasteboard.rs`). `scripts/check-editor` runs these scenes.
//! As `Native`, the steps of this file do nothing outside a capture.

use gpui_kit::component::input::{Redo, Undo};

use super::*;
use crate::capture_pasteboard;
use crate::menu::PasteAndMatchStyle;

/// Give the keys to the mail view, as a click into the mail does. AppKit
/// makes the web view the first responder, and GPUI's focus stays on the
/// list.
struct MailHasKeys;

impl Act for MailHasKeys {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        if !crate::focus_guard::in_capture() {
            return;
        }
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyObject, Bool};
        use wry::WebViewExtMacOS as _;

        let web = fax.web.as_ref().expect("the thread has a mail view");
        let view = web.read(cx).raw().webview();
        let view: *const AnyObject = Retained::as_ptr(&view).cast();
        let ns_window = super::ns_window(window).expect("an AppKit window");
        // SAFETY: the live window and its web view, on the main thread.
        let made: Bool = unsafe { msg_send![ns_window, makeFirstResponder: view] };
        assert!(made.as_bool(), "fax: the mail view did not take the keys");
    }
}

/// The number of selected rows must give `true`.
struct Rows(fn(usize) -> bool);

impl Act for Rows {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        if !crate::focus_guard::in_capture() {
            return;
        }
        let rows = fax.selection.len();
        assert!((self.0)(rows), "fax: {rows} rows are selected");
    }
}

/// An action of the Edit menu, sent to the focused element as the menu
/// sends it.
struct Menu(fn() -> Box<dyn Action>);

impl Act for Menu {
    fn play(&self, _: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        if !crate::focus_guard::in_capture() {
            return;
        }
        window.dispatch_action((self.0)(), cx);
    }
}

fn string(s: &str) -> *mut objc2::runtime::AnyObject {
    let s = std::ffi::CString::new(s).expect("no NUL");
    // SAFETY: a new autoreleased `NSString`, on the main thread.
    unsafe { objc2::msg_send![objc2::class!(NSString), stringWithUTF8String: s.as_ptr()] }
}

fn board() -> *mut objc2::runtime::AnyObject {
    assert!(capture_pasteboard::installed(), "fax: the capture has no private pasteboard");
    // SAFETY: a class method of AppKit, on the main thread.
    unsafe { objc2::msg_send![objc2::class!(NSPasteboard), generalPasteboard] }
}

/// Put this HTML and this text on the pasteboard of the capture.
struct OnBoard(&'static str, &'static str);

impl Act for OnBoard {
    fn play(&self, _: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        if !crate::focus_guard::in_capture() {
            return;
        }
        use objc2::msg_send;
        use objc2::runtime::Bool;

        let board = board();
        // SAFETY: AppKit calls on the private pasteboard, on the main thread.
        unsafe {
            let _: isize = msg_send![board, clearContents];
            for (value, kind) in [(self.0, "public.html"), (self.1, "public.utf8-plain-text")] {
                if !value.is_empty() {
                    let _: Bool = msg_send![board, setString: string(value), forType: string(kind)];
                }
            }
        }
    }
}

/// The text on the pasteboard of the capture must contain this. The
/// general pasteboard of the developer must not have changed.
struct Copied(&'static str);

impl Act for Copied {
    fn play(&self, _: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        if !crate::focus_guard::in_capture() {
            return;
        }
        use objc2::msg_send;
        use objc2::runtime::AnyObject;

        let board = board();
        // SAFETY: AppKit calls on the private pasteboard, on the main thread.
        let text = unsafe {
            let text: *mut AnyObject =
                msg_send![board, stringForType: string("public.utf8-plain-text")];
            assert!(!text.is_null(), "fax: the pasteboard has no text");
            let utf8: *const std::ffi::c_char = msg_send![text, UTF8String];
            std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
        };
        assert!(text.contains(self.0), "fax: the pasteboard has no `{}`", self.0);
        assert!(
            capture_pasteboard::general_untouched(),
            "fax: the general pasteboard changed during the capture"
        );
    }
}

/// HTML from a web page with styles and hostile parts.
const HOSTILE_HTML: &str = "<div style=\"font-family:Comic Sans MS;color:red\"><b>Bold</b> \
    <a href=\"javascript:window.faxHostile=1\" onclick=\"window.faxHostile=2\">pasted</a> \
    <img src=x onerror=\"window.faxHostile=3\"><script>window.faxHostile=4</script></div>";

/// The paragraph of the pasted `HOSTILE_HTML` has no style, font or span.
const PASTE_PLAIN: &str = "(() => { const p = [...document.getElementById('doc').children] \
    .find((n) => n.textContent.includes('Bold pasted')); \
    return !!p && !p.hasAttribute('style') && !p.querySelector('[style], font, span, script') \
      || document.getElementById('doc').innerHTML; })()";

/// The keys of the Edit menu in an editor, after the steps that open it:
/// `⌘A`, `⌘C`, `⌘X` and `⌘V` as real key events, Undo and Redo, a paste of
/// hostile HTML, and Paste and Match Style.
macro_rules! edit_keys {
    ($($open:expr),* $(,)?) => {
        &[
            $($open,)*
            // Without the signature, `⌘A` selects the typed text only.
            Press("cmd-shift-s"),
            Native("text:Copy me"),
            Native("cmd-a"),
            Expect("getSelection().toString().startsWith('Copy me') || getSelection().toString()"),
            Native("cmd-c"),
            Do(&Copied("Copy me")),
            Native("cmd-x"),
            Expect("!fax.output().text.includes('Copy me') || fax.output().text"),
            Native("cmd-v"),
            Expect("fax.output().text.includes('Copy me') || fax.output().text"),
            Native("text:!"),
            Do(&Menu(|| Box::new(Undo))),
            Expect("!fax.output().text.includes('Copy me!') || fax.output().text"),
            Do(&Menu(|| Box::new(Redo))),
            Expect("fax.output().text.includes('Copy me!') || fax.output().text"),
            Do(&OnBoard(HOSTILE_HTML, "Bold pasted")),
            Native("cmd-v"),
            Expect(CLEAN),
            Expect(PASTE_PLAIN),
            Expect("fax.output().html.includes('<strong>Bold</strong> pasted') || fax.output().html"),
            Do(&OnBoard("<b>Strong</b> words", "Plain words")),
            Do(&Menu(|| Box::new(PasteAndMatchStyle))),
            Expect("fax.output().text.includes('Plain words') && !fax.output().html.includes('Strong') \
                    || fax.output().html"),
            Do(&Copied("Plain words")),
        ]
    };
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "check-edit-keys",
        about: "Real `⌘A`, `⌘C`, `⌘X` and `⌘V`, Undo, Redo and Paste and Match Style of the Edit menu in the composer body. A paste of HTML goes through the clean step",
        steps: edit_keys![
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Edit keys"),
            Press("tab"),
        ],
    },
    Scene {
        name: "check-edit-keys-reply",
        about: "Real `⌘A`, `⌘C`, `⌘X` and `⌘V`, Undo, Redo and Paste and Match Style of the Edit menu in the reply box",
        steps: edit_keys![Open("contract"), Press("r")],
    },
    Scene {
        name: "check-edit-keys-mail",
        about: "Real `⌘A` and `⌘C` in the mail view of an open thread select and copy the text of the mail, not the rows of the list. `⌘V` changes nothing",
        steps: &[
            Open("contract"),
            Do(&MailHasKeys),
            Native("cmd-a"),
            Page("getSelection().toString().includes('payment terms') || getSelection().toString().slice(0, 200)"),
            Do(&Rows(|rows| rows == 0)),
            Native("cmd-c"),
            Do(&Copied("Section 7 has the new payment terms")),
            Do(&OnBoard("", "Pasted text")),
            Native("cmd-v"),
            Page("!document.body.innerText.includes('Pasted text')"),
        ],
    },
    Scene {
        name: "check-edit-keys-list",
        about: "Real `⌘A` on the list selects each loaded row",
        steps: &[Open("contract"), Native("cmd-a"), Do(&Rows(|rows| rows > 1))],
    },
];
