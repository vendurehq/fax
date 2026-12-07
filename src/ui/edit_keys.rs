//! The edit keys and the mail view. GPUI does not see a click into the
//! mail: AppKit makes the web view of the mail the first responder, and
//! GPUI's focus stays on the list. Then `⌘A` must go to the Edit menu
//! (`menu.rs`), which selects the text of the mail, and not select the rows
//! of the list.

use std::cell::Cell;

use gpui_kit::App;

use super::Fax;

thread_local! {
    /// Tests have no web view. A test sets this in place of its state.
    static TEST_MAIL_KEYS: Cell<bool> = const { Cell::new(false) };
}

impl Fax {
    /// The web view of the mail, or a view in it, is the first responder of
    /// the window.
    pub(super) fn mail_has_keys(&self, cx: &App) -> bool {
        if cfg!(test) {
            return TEST_MAIL_KEYS.get();
        }
        self.web
            .as_ref()
            .is_some_and(|web| first_responder_in(web.read(cx).raw()))
    }
}

fn first_responder_in(web: &wry::WebView) -> bool {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use wry::WebViewExtMacOS as _;

    let view = web.webview();
    let view: *const AnyObject = Retained::as_ptr(&view).cast();
    let window = web.ns_window();
    // SAFETY: AppKit calls on the live window and its web view, on the main
    // thread. The first responder can be the window, which is not a view.
    unsafe {
        let responder: *mut AnyObject = msg_send![&*window, firstResponder];
        if responder.is_null() {
            return false;
        }
        let is_view: Bool = msg_send![responder, isKindOfClass: class!(NSView)];
        let inside: Bool = if is_view.as_bool() {
            msg_send![responder, isDescendantOf: view]
        } else {
            Bool::NO
        };
        inside.as_bool()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::TEST_MAIL_KEYS;
    use crate::ui::test_support::{inbox, open, press, selection};

    #[gpui_kit::test]
    fn cmd_a_selects_the_rows_while_the_list_has_the_keys(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "cmd-a");
        assert_eq!(selection(cx, &fax), ["a", "b", "c"]);
    }

    #[gpui_kit::test]
    fn cmd_a_goes_to_the_mail_view_while_it_has_the_keys(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        TEST_MAIL_KEYS.set(true);
        press(cx, window, "cmd-a");
        assert!(selection(cx, &fax).is_empty(), "the Edit menu gets the key");
        // The keys of the list still work: the page of the mail has no use
        // for them.
        press(cx, window, "x");
        assert_eq!(selection(cx, &fax), ["a"]);
        TEST_MAIL_KEYS.set(false);
    }
}
