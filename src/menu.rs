//! The menus "Fax" and "Edit" in the macOS menu bar.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

actions!(
    fax,
    [
        About,
        CheckForUpdates,
        SendFeedback,
        OpenSettings,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        PasteAndMatchStyle
    ]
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
        KeyBinding::new("alt-shift-cmd-v", PasteAndMatchStyle, None),
    ]);
    cx.on_action(|_: &About, _| about());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    let fax = Menu {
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
    };
    cx.set_menus([fax, edit()]);
}

/// The Edit menu. Its keys come from the bindings of the GPUI text fields.
/// A GPUI key handler or text field that uses a key takes it first. Else
/// Cut, Copy, Paste and Select All send `cut:`, `copy:`, `paste:` and
/// `selectAll:` to the first responder: the web view of the composer body,
/// of the reply box or of the mail view, when it has the keys. WebKit then
/// does the command, and a paste goes through the clean step of
/// `editor.js`. GPUI sends Undo, Redo and Paste and Match Style to the
/// focused element as actions: `Editor` does them in its page.
fn edit() -> Menu {
    Menu {
        name: "Edit".into(),
        items: vec![
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::action("Paste and Match Style", PasteAndMatchStyle),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ],
        disabled: false,
    }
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

#[cfg(test)]
mod tests {
    use gpui_kit::{MenuItem, OsAction};

    /// `edit_action` in `ui/scenes.rs` does in a capture what these items do.
    #[test]
    fn the_edit_menu_sends_the_standard_actions() {
        let items: Vec<_> = super::edit()
            .items
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, os_action, .. } => Some((name.to_string(), os_action)),
                _ => None,
            })
            .collect();
        let expected = [
            ("Undo", Some(OsAction::Undo)),
            ("Redo", Some(OsAction::Redo)),
            ("Cut", Some(OsAction::Cut)),
            ("Copy", Some(OsAction::Copy)),
            ("Paste", Some(OsAction::Paste)),
            ("Paste and Match Style", None),
            ("Select All", Some(OsAction::SelectAll)),
        ];
        assert_eq!(items.len(), expected.len());
        for ((name, os_action), (want_name, want)) in items.iter().zip(expected) {
            assert_eq!(name, want_name);
            assert!(*os_action == want, "{name} sends another action");
        }
    }
}
