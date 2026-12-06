//! The Quick Look panel of macOS (`QLPreviewPanel`) for one file.
//!
//! The panel shows the items of a controller. It finds the controller in the
//! responder chain of the key window: the first object that answers YES to
//! `acceptsPreviewPanelControl:`. GPUI has no such object, so `install` adds
//! the three controller methods to the class of the app and of the key
//! window. They accept only while this module shows a file. After the panel
//! opens, `show` also sets the data source when the panel has none, so the
//! panel has its item also when it found no controller.
//!
//! Quick Look draws the file in a process of its own. This module never opens
//! the file with an app. A test build and a capture show no panel, because
//! the panel takes the focus.
//!
//! With the environment variable `FAX_PREVIEW_LOG`, each step writes one line
//! to stderr: the step and counts only, never a name or a path.

use std::cell::RefCell;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::{Once, OnceLock};

use gpui_kit::base::async_util::Sender;
use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel};
use objc2::{class, msg_send, sel};

// `QLPreviewPanel` is in Quartz (QuickLookUI).
#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

/// A key of the panel, or the end of the panel. The panel gets keys when it is
/// the key window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Up,
    Down,
    /// Space or Escape.
    Close,
    /// The panel closed, for example with its close button.
    Closed,
}

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;
/// `NSEventModifierFlagCommand`.
const COMMAND: usize = 1 << 20;

/// The file that the panel shows, and where its events go.
struct Shown {
    /// The file URL. The panel gets this object, and it lives while the
    /// panel shows it.
    url: Retained<AnyObject>,
    events: Sender<Event>,
}

thread_local! {
    // AppKit calls the panel methods on the main thread only.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static SOURCE: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

fn is_shown() -> bool {
    SHOWN.with_borrow(Option::is_some)
}

fn send(event: Event) {
    SHOWN.with_borrow(|shown| {
        if let Some(shown) = shown {
            let _ = shown.events.try_send(event);
        }
    });
}

/// One line for each step, with `FAX_PREVIEW_LOG` only.
fn log(step: &str) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("FAX_PREVIEW_LOG").is_some()) {
        eprintln!("fax preview: {step}");
    }
}

/// A test build and a capture show no panel.
pub fn may_show() -> bool {
    !cfg!(test) && !crate::focus_guard::in_capture()
}

/// The Command key is down now. The mail page has no script, so a click on
/// its links gives no modifiers. A test build says no.
pub fn command_down() -> bool {
    if cfg!(test) {
        return false;
    }
    // SAFETY: a class method of AppKit without arguments.
    let flags: usize = unsafe { msg_send![class!(NSEvent), modifierFlags] };
    flags & COMMAND != 0
}

/// Show `path` in the panel. Call it when the file is written. When the panel
/// is open, it shows the new file.
pub fn show(path: &Path, events: Sender<Event>) {
    if !may_show() {
        return;
    }
    set_file(path, events);
    let Some(class) = AnyClass::get(c"QLPreviewPanel") else {
        log("no QLPreviewPanel class");
        return;
    };
    // SAFETY: AppKit calls on the main thread, on the shared panel. The
    // source lives until the app quits.
    unsafe {
        install();
        let panel: *mut AnyObject = msg_send![class, sharedPreviewPanel];
        let visible: Bool = msg_send![panel, isVisible];
        if !visible.as_bool() {
            log("open");
            let _: () = msg_send![panel, makeKeyAndOrderFront: null_mut::<AnyObject>()];
        }
        let current: *mut AnyObject = msg_send![panel, dataSource];
        if current.is_null() {
            log("no controller: set the data source");
            let source = source();
            let _: () = msg_send![panel, setDataSource: source];
            let _: () = msg_send![panel, setDelegate: source];
        }
        log("reload");
        let _: () = msg_send![panel, reloadData];
        let _: () = msg_send![panel, setCurrentPreviewItemIndex: 0isize];
    }
}

/// Keep the URL of `path` for the data source.
fn set_file(path: &Path, events: Sender<Event>) {
    let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: `text` ends with a zero byte and lives for the call.
    let url: Option<Retained<AnyObject>> = unsafe {
        let string: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
        msg_send![class!(NSURL), fileURLWithPath: string]
    };
    if let Some(url) = url {
        SHOWN.set(Some(Shown { url, events }));
    }
}

/// Close the panel. It sends no `Closed`.
pub fn close() {
    if SHOWN.take().is_none() || !may_show() {
        return;
    }
    let Some(class) = AnyClass::get(c"QLPreviewPanel") else {
        return;
    };
    log("close");
    // SAFETY: AppKit calls on the main thread. `sharedPreviewPanel` makes no
    // panel, because the panel exists.
    unsafe {
        let exists: Bool = msg_send![class, sharedPreviewPanelExists];
        if exists.as_bool() {
            let panel: *mut AnyObject = msg_send![class, sharedPreviewPanel];
            let _: () = msg_send![panel, orderOut: null_mut::<AnyObject>()];
        }
    }
}

/// The event of a key code of the panel: the arrows up and down, Space and
/// Escape. The panel handles all other keys.
fn key_event(code: u16) -> Option<Event> {
    match code {
        126 => Some(Event::Up),
        125 => Some(Event::Down),
        49 | 53 => Some(Event::Close),
        _ => None,
    }
}

// ---- the controller ----

extern "C-unwind" fn accepts(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
    let shown = is_shown();
    log(if shown { "accepts: yes" } else { "accepts: no" });
    Bool::new(shown)
}

extern "C-unwind" fn begin(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    log("begin");
    let source = source();
    // SAFETY: the panel calls it on the main thread. `source` lives forever.
    unsafe {
        let _: () = msg_send![panel, setDataSource: source];
        let _: () = msg_send![panel, setDelegate: source];
    }
}

extern "C-unwind" fn end(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    log("end");
    // SAFETY: the panel calls it on the main thread.
    unsafe {
        let _: () = msg_send![panel, setDataSource: null_mut::<AnyObject>()];
        let _: () = msg_send![panel, setDelegate: null_mut::<AnyObject>()];
    }
    send(Event::Closed);
    SHOWN.take();
}

/// Add the controller methods to the class of the app and of the key window,
/// once. A class that has a method of its own keeps it.
///
/// # Safety
///
/// Call it on the main thread.
unsafe fn install() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // SAFETY: runtime calls on live AppKit objects. The functions have
        // the signatures of the methods.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let window: *mut AnyObject = msg_send![app, keyWindow];
            let accepts: Imp = std::mem::transmute(
                accepts as extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Bool,
            );
            let begin: Imp =
                std::mem::transmute(begin as extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject));
            let end: Imp =
                std::mem::transmute(end as extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject));
            let mut added = 0;
            for object in [app, window] {
                if object.is_null() {
                    continue;
                }
                let class = ffi::object_getClass(object).cast_mut();
                added += [
                    ffi::class_addMethod(class, sel!(acceptsPreviewPanelControl:), accepts, c"B@:@".as_ptr()),
                    ffi::class_addMethod(class, sel!(beginPreviewPanelControl:), begin, c"v@:@".as_ptr()),
                    ffi::class_addMethod(class, sel!(endPreviewPanelControl:), end, c"v@:@".as_ptr()),
                ]
                .iter()
                .filter(|added| added.as_bool())
                .count();
            }
            log(&format!("install: {added} methods"));
        }
    });
}

// ---- the data source and the delegate ----

extern "C-unwind" fn count(_: &AnyObject, _: Sel, _: *mut AnyObject) -> isize {
    let count = isize::from(is_shown());
    log(&format!("count asked: {count}"));
    count
}

extern "C-unwind" fn item(_: &AnyObject, _: Sel, _: *mut AnyObject, index: isize) -> *mut AnyObject {
    log(&format!("item asked: {index}"));
    // `Shown` keeps the URL while the panel shows it.
    SHOWN.with_borrow(|shown| match shown {
        Some(shown) if index == 0 => Retained::as_ptr(&shown.url).cast_mut(),
        _ => null_mut(),
    })
}

extern "C-unwind" fn handle(_: &AnyObject, _: Sel, _: *mut AnyObject, event: *mut AnyObject) -> Bool {
    // SAFETY: the panel gives a live NSEvent, on the main thread. Only a key
    // event has a key code: for other events, `keyCode` raises an exception.
    let code: Option<u16> = unsafe {
        let kind: usize = msg_send![event, type];
        (kind == KEY_DOWN).then(|| msg_send![event, keyCode])
    };
    let Some(key) = code.and_then(key_event) else {
        return Bool::NO;
    };
    send(key);
    Bool::YES
}

/// The data source and delegate of the panel. The class registers once, and
/// the object lives until the app quits.
fn source() -> *mut AnyObject {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    let class = *CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"FaxPreviewSource", class!(NSObject)).expect("a new class");
        // SAFETY: the functions have the signatures of the methods.
        unsafe {
            builder.add_method(
                sel!(numberOfPreviewItemsInPreviewPanel:),
                count as extern "C-unwind" fn(_, _, _) -> _,
            );
            builder.add_method(
                sel!(previewPanel:previewItemAtIndex:),
                item as extern "C-unwind" fn(_, _, _, _) -> _,
            );
            builder.add_method(
                sel!(previewPanel:handleEvent:),
                handle as extern "C-unwind" fn(_, _, _, _) -> _,
            );
        }
        builder.register()
    });
    SOURCE.with_borrow_mut(|source| {
        // SAFETY: a new object of a registered NSObject subclass.
        let object = source.get_or_insert_with(|| unsafe { msg_send![class, new] });
        Retained::as_ptr(object).cast_mut()
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    #[test]
    fn a_test_build_shows_no_panel() {
        assert!(!may_show());
        assert!(!command_down());
        let (events, _received) = gpui_kit::base::async_util::unbounded();
        show(Path::new("/tmp/report.pdf"), events);
        assert!(!is_shown());
    }

    #[test]
    fn the_source_gives_the_file_url_of_the_shown_file() {
        let source = source();
        let none = null_mut::<AnyObject>();
        // The calls go through the runtime, as from the panel.
        // SAFETY: the methods of the registered class, on this thread.
        let count = || -> isize { unsafe { msg_send![source, numberOfPreviewItemsInPreviewPanel: none] } };
        let item = |index: isize| -> *mut AnyObject {
            unsafe { msg_send![source, previewPanel: none, previewItemAtIndex: index] }
        };
        assert_eq!(count(), 0);
        assert!(item(0).is_null());
        let (events, received) = gpui_kit::base::async_util::unbounded();
        set_file(Path::new("/tmp/fax test/Quartalsbericht März.pdf"), events);
        assert_eq!(count(), 1);
        let url = item(0);
        assert!(!url.is_null());
        assert!(item(1).is_null());
        // SAFETY: `url` is the live NSURL that `SHOWN` keeps.
        unsafe {
            let file: Bool = msg_send![url, isFileURL];
            assert!(file.as_bool());
            // A Quick Look item: QuickLookUI gives NSURL `previewItemURL`.
            let item_url: *mut AnyObject = msg_send![url, previewItemURL];
            assert_eq!(item_url, url);
            let path: *mut AnyObject = msg_send![url, path];
            let text: *const std::ffi::c_char = msg_send![path, UTF8String];
            // A file URL has the decomposed form of the name (NFD).
            assert_eq!(CStr::from_ptr(text).to_str().unwrap(), "/tmp/fax test/Quartalsbericht Ma\u{308}rz.pdf");
        }
        // The keys of the panel go to the channel.
        send(Event::Down);
        assert_eq!(received.try_recv().ok(), Some(Event::Down));
        SHOWN.take();
        assert_eq!(count(), 0);
    }

    #[test]
    fn the_arrows_space_and_escape_of_the_panel_are_events() {
        assert_eq!(key_event(126), Some(Event::Up));
        assert_eq!(key_event(125), Some(Event::Down));
        assert_eq!(key_event(49), Some(Event::Close));
        assert_eq!(key_event(53), Some(Event::Close));
        // Left and right, and letters, stay with the panel.
        assert_eq!(key_event(123), None);
        assert_eq!(key_event(0), None);
    }
}
