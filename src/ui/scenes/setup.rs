//! Setup: the screen without a Google client, the Jev key and the setup
//! file. In demo mode, `⌘O` and a drop read no file and show the setup file
//! of `ui/setup_file.rs`, and an export or an import saves nothing.

use super::*;
use super::settings::End;

/// Show the setup screen, as a start without a Google client does.
struct Setup;

impl Act for Setup {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        fax.gmail = None;
        fax.config = Err("No Google OAuth client".into());
        fax.open_setup(window, cx);
    }
}

/// Remove the Jev key of demo mode. Demo mode starts with a key in the
/// keychain. The settings page (`⌘,`) adds or removes the key without the
/// keychain.
pub(super) struct JevOff;

impl Act for JevOff {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.setup.demo_key = None;
        cx.notify();
    }
}

/// Import a setup file with this text, through the parse of `setup_file.rs`.
struct SetupFile(&'static str);

impl Act for SetupFile {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        fax.import_text(self.0, window, cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "setup",
        about: "The setup screen without a Google client: the steps and the empty fields",
        steps: &[Do(&Setup)],
    },
    Scene {
        name: "setup-filled",
        about: "The setup screen with a client ID and a masked secret typed",
        steps: &[
            Do(&Setup),
            // Not the suffix of a Google client ID. The release workflow stops
            // when the binary contains that suffix.
            Type("123456789012-demo.apps.example.com"),
            Press("tab"),
            Type("demo-secret"),
        ],
    },
    Scene {
        name: "jev-off",
        about: "The inbox without a Jev key: \"Jev is off. Add key\" in the sidebar",
        steps: &[Do(&JevOff)],
    },
    Scene {
        name: "jev-key",
        about: "The settings page (`⌘,`) without a Jev key, with a masked key typed in the row Jev key",
        steps: &[Do(&JevOff), Press("cmd-,"), Type("ts_demo_0000000000")],
    },
    Scene {
        name: "jev-key-saved",
        about: "The settings page with a Jev key in the keychain: Remove key",
        steps: &[Open("contract"), Press("cmd-,")],
    },
    Scene {
        name: "setup-file-settings",
        about: "The settings page scrolled to its end, with the Google client (Sign out, Remove) and the setup file (Import, Export)",
        steps: &[Open("contract"), Press("cmd-,"), Do(&End)],
    },
    Scene {
        name: "setup-file-export",
        about: "The export of a setup file (`⌘S`): the parts to choose and the warning about the secrets",
        steps: &[Open("contract"), Press("cmd-,"), Press("cmd-s")],
    },
    Scene {
        name: "setup-file-import",
        about: "The confirmation of an import (`⌘O`) above the settings page: the client ID, the masked secret and key, what it replaces",
        steps: &[Open("contract"), Press("cmd-,"), Press("cmd-o")],
    },
    Scene {
        name: "setup-file-import-setup",
        about: "The confirmation of an import on the setup screen: it adds the Google client",
        steps: &[Do(&Setup), Press("cmd-o")],
    },
    Scene {
        name: "setup-file-error",
        about: "An import of a file with an unknown field: the error",
        steps: &[
            Do(&Setup),
            Do(&SetupFile(r#"{ "version": 1, "jev_key": "ts_demo_0000", "refresh_token": "demo" }"#)),
        ],
    },
];
