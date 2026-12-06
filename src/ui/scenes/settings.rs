//! The settings page (`⌘,`). It takes the place of the list and the thread.
//! The scenes of each row are in the file of its feature.

use super::*;

/// Scroll the settings page to its end.
pub(super) struct End;

impl Act for End {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.scroll_settings_to_end();
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "settings",
        about: "The settings page over an open thread: the sidebar, the header with Back, and the first sections",
        steps: &[Open("contract"), Press("cmd-,")],
    },
    Scene {
        name: "settings-end",
        about: "The settings page scrolled to its end: Data and Updates",
        steps: &[Open("contract"), Press("cmd-,"), Do(&End)],
    },
];
