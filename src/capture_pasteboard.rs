//! Captures only: a capture never reads or writes the general pasteboard of
//! the developer. `install` makes a private named pasteboard the general
//! pasteboard of the process. WebKit, GPUI and `editor::pasteboard` then
//! copy and paste through the private pasteboard.

use std::sync::OnceLock;

use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{class, msg_send, sel};

/// The name of the private pasteboard.
const NAME: &std::ffi::CStr = c"com.vendure.fax.capture";

/// `NSPasteboardNameGeneral`.
const GENERAL: &std::ffi::CStr = c"Apple CFPasteboard general";

type WithName = unsafe extern "C-unwind" fn(&AnyClass, Sel, *mut AnyObject) -> *mut AnyObject;

/// The original `+[NSPasteboard pasteboardWithName:]`.
static WITH_NAME: OnceLock<WithName> = OnceLock::new();

/// The change count of the general pasteboard at `install`.
static GENERAL_COUNT: OnceLock<isize> = OnceLock::new();

fn string(s: &std::ffi::CStr) -> *mut AnyObject {
    // SAFETY: a new autoreleased `NSString`, on the main thread.
    unsafe { msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()] }
}

fn private(class: &AnyClass) -> *mut AnyObject {
    let original = WITH_NAME.get().expect("`install` keeps the original");
    // SAFETY: the original method, with its arguments.
    unsafe { original(class, sel!(pasteboardWithName:), string(NAME)) }
}

extern "C-unwind" fn general(class: &AnyClass, _: Sel) -> *mut AnyObject {
    private(class)
}

extern "C-unwind" fn with_name(
    class: &AnyClass,
    selector: Sel,
    name: *mut AnyObject,
) -> *mut AnyObject {
    // SAFETY: `name` is an `NSString` or null.
    let general: bool =
        !name.is_null() && unsafe { msg_send![name, isEqualToString: string(GENERAL)] };
    if general {
        return private(class);
    }
    let original = WITH_NAME.get().expect("`install` keeps the original");
    // SAFETY: the original method, with its arguments.
    unsafe { original(class, selector, name) }
}

/// Use the private pasteboard for the rest of the process, and empty it.
/// Call it before the first window and the first web view open.
pub fn install() {
    // SAFETY: runtime calls on the metaclass of `NSPasteboard`, on the main
    // thread. Only a capture process changes the class, and it exits after
    // the capture. The functions have the signatures of the methods.
    unsafe {
        let meta =
            ffi::object_getClass((class!(NSPasteboard) as *const AnyClass).cast()).cast_mut();
        let original = class!(NSPasteboard)
            .class_method(sel!(pasteboardWithName:))
            .expect("NSPasteboard has pasteboardWithName:")
            .implementation();
        let _ = WITH_NAME.set(std::mem::transmute::<Imp, WithName>(original));
        let _ = GENERAL_COUNT.set(general_change_count());
        let with_name: Imp = std::mem::transmute(with_name as WithName);
        let general: Imp =
            std::mem::transmute(general as extern "C-unwind" fn(&AnyClass, Sel) -> *mut AnyObject);
        ffi::class_replaceMethod(meta, sel!(pasteboardWithName:), with_name, c"@@:@".as_ptr());
        ffi::class_replaceMethod(meta, sel!(generalPasteboard), general, c"@@:".as_ptr());
        let board: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![board, clearContents];
    }
}

/// The general pasteboard is the private pasteboard.
pub fn installed() -> bool {
    // SAFETY: AppKit calls on the main thread.
    unsafe {
        let board: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
        let name: *mut AnyObject = msg_send![board, name];
        let same: Bool = msg_send![name, isEqualToString: string(NAME)];
        same.as_bool()
    }
}

/// The general pasteboard of the developer has the change count that it had
/// at `install`: no copy of the capture went there. It reads no content.
pub fn general_untouched() -> bool {
    GENERAL_COUNT.get() == Some(&general_change_count())
}

fn general_change_count() -> isize {
    let original = WITH_NAME.get().expect("`install` keeps the original");
    // SAFETY: the original method, with its arguments, on the main thread.
    unsafe {
        let board = original(class!(NSPasteboard), sel!(pasteboardWithName:), string(GENERAL));
        msg_send![board, changeCount]
    }
}
