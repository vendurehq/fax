//! Updates. Demo mode sends no request: a check offers the next minor version.
//! Install writes no file, and Restart does not quit.

use super::*;
use super::settings::End;

/// Show the update notice in this state: `installing`, `installed`, or
/// `link` for an update that Fax cannot install. Nothing is downloaded or
/// written.
struct Update(&'static str);

impl Act for Update {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_update(self.0, cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "update",
        about: "A check with `⌘⇧U` found a newer version: the notice in the sidebar",
        steps: &[Open("contract"), Press("cmd-shift-u")],
    },
    Scene {
        name: "update-settings",
        about: "The settings page (`⌘,`) after that check, scrolled to its end: the version, Check now and the automatic check",
        steps: &[Open("contract"), Press("cmd-shift-u"), Press("cmd-,"), Do(&End)],
    },
    Scene {
        name: "update-settings-composer",
        about: "A real `⌘,` key event in the body of a new message reaches Fax. The settings page opens below the composer, as before the app menu",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Settings key"),
            Press("tab"),
            Native("text:Draft"),
            Native("cmd-,"),
        ],
    },
    Scene {
        name: "update-settings-reply",
        about: "A real `⌘,` key event in the reply box opens the settings page, as before the app menu",
        steps: &[Open("contract"), Press("r"), Native("text:Reply"), Native("cmd-,")],
    },
    Scene {
        name: "update-installing",
        about: "The notice while an update downloads and Fax checks it",
        steps: &[Open("contract"), Do(&Update("installing"))],
    },
    Scene {
        name: "update-installed",
        about: "The notice after the install: Restart",
        steps: &[Open("contract"), Do(&Update("installed"))],
    },
    Scene {
        name: "update-link",
        about: "An update that Fax cannot install, for example from a read-only place: the reason and the release page",
        steps: &[Open("contract"), Do(&Update("link"))],
    },
];
