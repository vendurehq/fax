//! The application menu "Fax" in the macOS menu bar.

use gpui_kit::*;

actions!(
    fax,
    [About, CheckForUpdates, SendFeedback, OpenSettings, Hide, HideOthers, ShowAll, Quit]
);

/// Set the menu bar. `main.rs` calls it for the app with a visible window,
/// not for a capture. `ui::Fax` handles `CheckForUpdates`, `SendFeedback` and
/// `OpenSettings`.
pub fn set(cx: &mut App) {
    cx.bind_keys([
        // `Fax::key_down` keeps `⌘⇧U`, `⌘⇧I` and `⌘,`, and stops them, so that
        // AppKit does not also give them to the menu. No element has the
        // context "menu", so these three bindings only show the keys in the menu.
        KeyBinding::new("cmd-shift-u", CheckForUpdates, Some("menu")),
        KeyBinding::new("cmd-shift-i", SendFeedback, Some("menu")),
        KeyBinding::new("cmd-,", OpenSettings, Some("menu")),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.on_action(|_: &About, _| about());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus([Menu {
        name: "Fax".into(),
        items: vec![
            MenuItem::action("About Fax", About),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::action("Send Feedback…", SendFeedback),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Hide Fax", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Fax", Quit),
        ],
        disabled: false,
    }]);
}

/// The standard About panel of AppKit, with the name and the version from
/// the bundle.
fn about() {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // SAFETY: the shared application, on the main thread of a menu action.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, orderFrontStandardAboutPanel: std::ptr::null_mut::<AnyObject>()];
    }
}
