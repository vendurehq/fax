//! The Quick Look panel of macOS (`QLPreviewPanel`) for one file.
//!
//! The panel shows the items of a controller. It finds the controller in the
//! responder chain of the key window: the first object that answers YES to
//! `acceptsPreviewPanelControl:`. GPUI has no such object, so `install` adds
//! the three controller methods to the class of the app and of the key
//! window. They accept only while this module shows a file.
//!
//! Quick Look draws the file in a process of its own. This module never opens
//! the file with an app. A test build and a capture show no panel, because
//! the panel takes the focus.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard, Once, OnceLock};

use gpui_kit::base::async_util::Sender;
use objc2::ffi;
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

/// The file that the panel shows, and where its events go.
struct Shown {
    path: PathBuf,
    events: Sender<Event>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn shown() -> MutexGuard<'static, Option<Shown>> {
    SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A test build and a capture show no panel.
pub fn may_show() -> bool {
    !cfg!(test) && !crate::focus_guard::in_capture()
}

/// Show `path` in the panel. When the panel is open, it shows the new file.
pub fn show(path: &Path, events: Sender<Event>) {
    if !may_show() {
        return;
    }
    *shown() = Some(Shown {
        path: path.to_path_buf(),
        events,
    });
    let Some(class) = AnyClass::get(c"QLPreviewPanel") else {
        return;
    };
    // SAFETY: AppKit calls on the main thread, on the shared panel.
    unsafe {
        install();
        let panel: *mut AnyObject = msg_send![class, sharedPreviewPanel];
        let visible: Bool = msg_send![panel, isVisible];
        if visible.as_bool() {
            let _: () = msg_send![panel, reloadData];
        } else {
            let _: () = msg_send![panel, makeKeyAndOrderFront: null_mut::<AnyObject>()];
        }
    }
}

/// Close the panel. It sends no `Closed`.
pub fn close() {
    if shown().take().is_none() || !may_show() {
        return;
    }
    let Some(class) = AnyClass::get(c"QLPreviewPanel") else {
        return;
    };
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
    Bool::new(shown().is_some())
}

extern "C-unwind" fn begin(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    let source = source();
    // SAFETY: the panel calls it on the main thread. `source` lives forever.
    unsafe {
        let _: () = msg_send![panel, setDataSource: source];
        let _: () = msg_send![panel, setDelegate: source];
    }
}

extern "C-unwind" fn end(_: &AnyObject, _: Sel, panel: *mut AnyObject) {
    // SAFETY: the panel calls it on the main thread.
    unsafe {
        let _: () = msg_send![panel, setDataSource: null_mut::<AnyObject>()];
        let _: () = msg_send![panel, setDelegate: null_mut::<AnyObject>()];
    }
    if let Some(shown) = shown().take() {
        let _ = shown.events.try_send(Event::Closed);
    }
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
            for object in [app, window] {
                if object.is_null() {
                    continue;
                }
                let class = ffi::object_getClass(object).cast_mut();
                ffi::class_addMethod(class, sel!(acceptsPreviewPanelControl:), accepts, c"B@:@".as_ptr());
                ffi::class_addMethod(class, sel!(beginPreviewPanelControl:), begin, c"v@:@".as_ptr());
                ffi::class_addMethod(class, sel!(endPreviewPanelControl:), end, c"v@:@".as_ptr());
            }
        }
    });
}

// ---- the data source and the delegate ----

extern "C-unwind" fn count(_: &AnyObject, _: Sel, _: *mut AnyObject) -> isize {
    isize::from(shown().is_some())
}

extern "C-unwind" fn item(_: &AnyObject, _: Sel, _: *mut AnyObject, _: isize) -> *mut AnyObject {
    let Some(path) = shown().as_ref().map(|shown| shown.path.clone()) else {
        return null_mut();
    };
    let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
        return null_mut();
    };
    // SAFETY: `text` ends with a zero byte and lives for the call. NSURL is a
    // preview item.
    unsafe {
        let string: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()];
        msg_send![class!(NSURL), fileURLWithPath: string]
    }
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
    if let Some(shown) = shown().as_ref() {
        let _ = shown.events.try_send(key);
    }
    Bool::YES
}

/// The one data source and delegate of the panel. It lives until the app quits.
fn source() -> *mut AnyObject {
    static SOURCE: OnceLock<usize> = OnceLock::new();
    *SOURCE.get_or_init(|| {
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
        let class = builder.register();
        // SAFETY: a new object of a registered NSObject subclass.
        let object: *mut AnyObject = unsafe { msg_send![class, new] };
        object as usize
    }) as *mut AnyObject
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_build_shows_no_panel() {
        assert!(!may_show());
        let (events, _received) = gpui_kit::base::async_util::unbounded();
        show(Path::new("/tmp/report.pdf"), events);
        assert!(shown().is_none());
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
