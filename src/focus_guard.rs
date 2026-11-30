//! Captures only: a capture process must never take the focus of the
//! system, because then it gets the keys that the developer types. Four
//! barriers stop it, and `check` stops the capture when they fail. See
//! "Limits of the capture" in `AGENTS.md`.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{class, msg_send, sel};

/// `NSApplicationActivationPolicyProhibited`: the app cannot become active.
const PROHIBITED: isize = 2;

/// The text that the scripts look for. They stop at the first scene with it.
pub const TOOK_FOCUS: &str = "capture took the focus";

extern "C-unwind" fn ignore(_: &AnyObject, _: Sel) {}
extern "C-unwind" fn ignore_flag(_: &AnyObject, _: Sel, _: Bool) {}
extern "C-unwind" fn refuse(_: &AnyObject, _: Sel) -> Bool {
    Bool::NO
}

/// Set by `forbid_activation`. See `in_capture`.
static CAPTURE: AtomicBool = AtomicBool::new(false);

/// Barrier 4: a capture starts no other app, because the other app then
/// takes the focus. Code that opens a file or a URL with `open` asks this.
pub fn in_capture() -> bool {
    CAPTURE.load(Ordering::Relaxed)
}

/// Barriers 1 and 2. Call it before the first window and the first web view
/// open: wry activates the app each time it makes a web view, also a child.
pub fn forbid_activation() {
    CAPTURE.store(true, Ordering::Relaxed);
    // SAFETY: AppKit and runtime calls on the main thread. Only a capture
    // process changes the class, and it exits after the capture.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: Bool = msg_send![app, setActivationPolicy: PROHIBITED];
        stub_activation(ffi::object_getClass(app).cast_mut());
    }
}

/// Barrier 2: the activate methods of the app do nothing.
///
/// # Safety
///
/// `class` is `NSApplication` or a subclass of it.
unsafe fn stub_activation(class: *mut AnyClass) {
    // SAFETY: the functions have the signatures of the methods.
    unsafe {
        let ignore: Imp = std::mem::transmute(ignore as extern "C-unwind" fn(&AnyObject, Sel));
        let ignore_flag: Imp =
            std::mem::transmute(ignore_flag as extern "C-unwind" fn(&AnyObject, Sel, Bool));
        ffi::class_replaceMethod(class, sel!(activate), ignore, c"v@:".as_ptr());
        ffi::class_replaceMethod(
            class,
            sel!(activateIgnoringOtherApps:),
            ignore_flag,
            c"v@:B".as_ptr(),
        );
    }
}

/// Barrier 3: the window cannot become the key window or the main window.
/// Call it before the first web view opens.
pub fn forbid_key(ns_window: *mut AnyObject) {
    // SAFETY: a runtime call on the class of the live window, on the main
    // thread. Only a capture process changes the class.
    unsafe { refuse_key(ffi::object_getClass(ns_window).cast_mut()) }
}

/// # Safety
///
/// `class` is `NSWindow` or a subclass of it.
unsafe fn refuse_key(class: *mut AnyClass) {
    // SAFETY: the function has the signature of the methods.
    unsafe {
        let refuse: Imp = std::mem::transmute(refuse as extern "C-unwind" fn(&AnyObject, Sel) -> Bool);
        ffi::class_replaceMethod(class, sel!(canBecomeKeyWindow), refuse, c"B@:".as_ptr());
        ffi::class_replaceMethod(class, sel!(canBecomeMainWindow), refuse, c"B@:".as_ptr());
    }
}

/// Stop the capture at once when the app is active or its window is key
/// or main. `step` is the number of the step, 0 before the first step.
pub fn check(ns_view: *mut AnyObject, step: usize) {
    // SAFETY: AppKit calls on the live view and its window, on the main thread.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let window: *mut AnyObject = msg_send![ns_view, window];
        let active: Bool = msg_send![app, isActive];
        let key: Bool = msg_send![window, isKeyWindow];
        let main: Bool = msg_send![window, isMainWindow];
        if active.as_bool() || key.as_bool() || main.as_bool() {
            let _: () = msg_send![app, deactivate];
            let _: () = msg_send![app, hide: std::ptr::null_mut::<AnyObject>()];
            eprintln!("fax: {TOOK_FOCUS} at step {step}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2::runtime::{AnyClass, ClassBuilder, Sel};
    use objc2::sel;

    use super::{refuse_key, stub_activation};

    /// A new subclass, so the test does not change a class of AppKit.
    fn subclass(name: &std::ffi::CStr, of: &std::ffi::CStr) -> *mut AnyClass {
        let superclass = AnyClass::get(of).expect("AppKit is linked");
        let class = ClassBuilder::new(name, superclass).expect("a new class").register();
        (class as *const AnyClass).cast_mut()
    }

    fn method(class: *mut AnyClass, selector: Sel) -> Option<usize> {
        // SAFETY: a registered class that the test never frees.
        let class = unsafe { &*class };
        class
            .instance_method(selector)
            .map(|method| method.implementation() as usize)
    }

    #[test]
    fn the_activate_methods_do_nothing() {
        let class = subclass(c"FaxTestApplication", c"NSApplication");
        let before = method(class, sel!(activate));
        // SAFETY: a subclass of `NSApplication`.
        unsafe { stub_activation(class) };
        let ignore = super::ignore as extern "C-unwind" fn(_, _) as usize;
        let ignore_flag = super::ignore_flag as extern "C-unwind" fn(_, _, _) as usize;
        assert_ne!(before, Some(ignore));
        assert_eq!(method(class, sel!(activate)), Some(ignore));
        assert_eq!(
            method(class, sel!(activateIgnoringOtherApps:)),
            Some(ignore_flag)
        );
    }

    #[test]
    fn the_window_cannot_become_key_or_main() {
        let class = subclass(c"FaxTestWindow", c"NSWindow");
        // SAFETY: a subclass of `NSWindow`.
        unsafe { refuse_key(class) };
        let refuse = super::refuse as extern "C-unwind" fn(_, _) -> _ as usize;
        for selector in [sel!(canBecomeKeyWindow), sel!(canBecomeMainWindow)] {
            assert_eq!(method(class, selector), Some(refuse));
        }
    }
}
