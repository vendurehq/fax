//! A diagnostic for the keys that edit and move the caret. With the
//! environment variable `FAX_KEY_LOG`, the app writes one line to stderr
//! for each key down of these keys, and one line when a web view gets one
//! of their characters as text. Without the variable, `install` does
//! nothing.
//!
//! A line contains no character of a text key and no text of the editor:
//! only key codes of keys that do not type text, flags, states and class
//! names.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use gpui_kit::{App, KeystrokeEvent};
use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{Encode, Encoding, class, msg_send, sel};

/// The key codes of the keys that do not type text: Return, Tab, Delete,
/// Escape, Enter, Home, Page Up, Forward Delete, End, Page Down and the
/// four arrow keys.
const KEYS: [u16; 14] = [36, 48, 51, 53, 76, 115, 116, 117, 119, 121, 123, 124, 125, 126];

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange(usize, usize);

// SAFETY: the layout of `NSRange`.
unsafe impl Encode for NSRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

type SendEvent = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject);
type PerformKey = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Bool;
type InsertText = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, NSRange);

static SEND_EVENT: OnceLock<SendEvent> = OnceLock::new();
static INSERT_TEXT: OnceLock<InsertText> = OnceLock::new();
static PERFORM_KEY: OnceLock<PerformKey> = OnceLock::new();

thread_local! {
    /// What GPUI did with the key that `send_event` delivers now.
    static GPUI: RefCell<Option<String>> = const { RefCell::new(None) };
    static IN_KEY: Cell<bool> = const { Cell::new(false) };
    /// The result of `performKeyEquivalent:` of the window for this key.
    static EQUIVALENT: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Start the log if `FAX_KEY_LOG` is set. Call it once, on the main thread,
/// after the start of the app.
pub fn install(cx: &mut App) {
    if std::env::var_os("FAX_KEY_LOG").is_none() {
        return;
    }
    // GPUI gives each key that it gets to the interceptors first, and to
    // the observers when no key handler stopped it.
    cx.intercept_keystrokes(|_: &KeystrokeEvent, _, _| note("stopped by a key handler".into()))
        .detach();
    cx.observe_keystrokes(|event: &KeystrokeEvent, _, _| {
        note(match &event.action {
            Some(action) => format!("action {}", action.name()),
            None => "passed on".into(),
        })
    })
    .detach();
    // SAFETY: runtime calls on the main thread. The new functions have the
    // signatures of the methods and call the old implementations.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let class = ffi::object_getClass(app);
        if let Some(old) = replace(class, sel!(sendEvent:), send_event as SendEvent, c"v@:@") {
            let _ = SEND_EVENT.set(std::mem::transmute::<Imp, SendEvent>(old));
        }
        let web = class!(WKWebView) as *const AnyClass;
        let selector = sel!(insertText:replacementRange:);
        if let Some(old) = replace(web, selector, insert_text as InsertText, c"v@:@{_NSRange=QQ}") {
            let _ = INSERT_TEXT.set(std::mem::transmute::<Imp, InsertText>(old));
        }
    }
    eprintln!("fax key: log on");
}

/// Put `new` in place of the method `name` of `class`, and give the
/// implementation that the class had, also when it inherited it.
///
/// # Safety
///
/// `new` has the signature of the method.
unsafe fn replace<F: Copy>(class: *const AnyClass, name: Sel, new: F, types: &std::ffi::CStr) -> Option<Imp> {
    // SAFETY: the caller keeps the signature; a live class on the main thread.
    unsafe {
        let old = (*class).instance_method(name)?.implementation();
        let new: Imp = std::mem::transmute_copy(&new);
        ffi::class_replaceMethod(class.cast_mut(), name, new, types.as_ptr());
        Some(old)
    }
}

fn note(what: String) {
    if IN_KEY.get() {
        // The interceptor comes first. An observer replaces its note: then
        // no key handler stopped the key.
        GPUI.with_borrow_mut(|gpui| *gpui = Some(what));
    }
}

extern "C-unwind" fn send_event(app: &AnyObject, name: Sel, event: *mut AnyObject) {
    let old = SEND_EVENT.get().expect("set before the method changed");
    // SAFETY: a live event on the main thread.
    let line = unsafe { describe(event) };
    if line.is_some() {
        IN_KEY.set(true);
        GPUI.with_borrow_mut(|gpui| *gpui = None);
        EQUIVALENT.set(None);
        // SAFETY: a live event on the main thread.
        unsafe { watch_key_equivalents(event) };
    }
    // SAFETY: the old implementation of this method.
    unsafe { old(app, name, event) };
    if let Some(line) = line {
        IN_KEY.set(false);
        let gpui = GPUI.with_borrow_mut(|gpui| gpui.take()).unwrap_or_else(|| "did not get it".into());
        let equivalent = match EQUIVALENT.get() {
            Some(true) => "yes",
            Some(false) => "no",
            None => "not asked",
        };
        eprintln!("fax key: {line} key-equivalent {equivalent} gpui {gpui}");
    }
}

/// Put `perform_key` in place of `performKeyEquivalent:` of the class of
/// the window of `event`, once. GPUI gives its windows a class of its own.
///
/// # Safety
///
/// `event` is a live `NSEvent`, on the main thread.
unsafe fn watch_key_equivalents(event: *mut AnyObject) {
    if PERFORM_KEY.get().is_some() {
        return;
    }
    // SAFETY: AppKit and runtime calls on live objects. The new function
    // has the signature of the method.
    unsafe {
        let window: *mut AnyObject = msg_send![event, window];
        if window.is_null() {
            return;
        }
        let class = ffi::object_getClass(window);
        let selector = sel!(performKeyEquivalent:);
        if let Some(old) = replace(class, selector, perform_key as PerformKey, c"B@:@") {
            let _ = PERFORM_KEY.set(std::mem::transmute::<Imp, PerformKey>(old));
        }
    }
}

extern "C-unwind" fn perform_key(window: &AnyObject, name: Sel, event: *mut AnyObject) -> Bool {
    let old = PERFORM_KEY.get().expect("set before the method changed");
    // SAFETY: the old implementation of this method.
    let performed = unsafe { old(window, name, event) };
    if IN_KEY.get() {
        EQUIVALENT.set(Some(performed.as_bool()));
    }
    performed
}

/// The key code, the flags, the states and the first responder of a key
/// down of a key in `KEYS`. `None` for each other event.
///
/// # Safety
///
/// `event` is a live `NSEvent`, on the main thread.
unsafe fn describe(event: *mut AnyObject) -> Option<String> {
    // SAFETY: AppKit calls on live objects.
    unsafe {
        let kind: usize = msg_send![event, type];
        if kind != KEY_DOWN {
            return None;
        }
        let code: u16 = msg_send![event, keyCode];
        if !KEYS.contains(&code) {
            return None;
        }
        let flags: usize = msg_send![event, modifierFlags];
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let active: Bool = msg_send![app, isActive];
        let window: *mut AnyObject = msg_send![event, window];
        let (key, responder) = if window.is_null() {
            (false, "no window".to_string())
        } else {
            let key: Bool = msg_send![window, isKeyWindow];
            let responder: *mut AnyObject = msg_send![window, firstResponder];
            (key.as_bool(), class_name(responder))
        };
        Some(format!(
            "code {code} flags {flags:#x} window-key {key} app-active {} first-responder {responder}",
            active.as_bool()
        ))
    }
}

/// # Safety
///
/// `object` is null or a live object.
unsafe fn class_name(object: *mut AnyObject) -> String {
    if object.is_null() {
        return "none".into();
    }
    // SAFETY: a live object; the runtime gives a C string.
    unsafe { std::ffi::CStr::from_ptr(ffi::object_getClassName(object)).to_string_lossy().into_owned() }
}

extern "C-unwind" fn insert_text(view: &AnyObject, name: Sel, text: *mut AnyObject, range: NSRange) {
    let old = INSERT_TEXT.get().expect("set before the method changed");
    // SAFETY: the text is an `NSString` or an `NSAttributedString`, on the
    // main thread.
    if let Some(code) = unsafe { key_character(text) } {
        // SAFETY: a live view.
        let class = unsafe { class_name(view as *const AnyObject as *mut AnyObject) };
        eprintln!("fax key: insertText U+{code:04X} to {class}");
    }
    // SAFETY: the old implementation of this method.
    unsafe { old(view, name, text, range) };
}

/// The code of a text of one character that is a control character, U+007F
/// or a function key character of AppKit (U+F700 to U+F7FF). `None` for
/// each other text, so that the log never shows typed text.
///
/// # Safety
///
/// `text` is a live `NSString` or `NSAttributedString`.
unsafe fn key_character(text: *mut AnyObject) -> Option<u16> {
    // SAFETY: AppKit calls on a live object.
    unsafe {
        let attributed: Bool = msg_send![text, isKindOfClass: class!(NSAttributedString)];
        let string: *mut AnyObject = if attributed.as_bool() { msg_send![text, string] } else { text };
        let length: usize = msg_send![string, length];
        if length != 1 {
            return None;
        }
        let code: u16 = msg_send![string, characterAtIndex: 0usize];
        (code < 0x20 || code == 0x7f || (0xf700..=0xf7ff).contains(&code)).then_some(code)
    }
}
