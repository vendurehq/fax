//! Local mail: the row of the settings that shows the size of the local mail
//! store and clears it. In a scene, the store is in memory.

use super::*;

/// Put the fixture threads into the store in memory, as caching runs do.
struct Stored;

impl Act for Stored {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let threads = fax.fixture.clone().unwrap_or_default();
        let threads: Vec<_> = threads.iter().map(|t| (t, "1")).collect();
        fax.local.store.put(demo::ME, &threads);
        cx.notify();
    }
}

/// Click Clear local mail.
struct Clear;

impl Act for Clear {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.clear_local_mail(cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "local-mail-settings",
        about: "The settings dialog (`⌘,`) with the size of the local mail store and Clear local mail",
        steps: &[Do(&Stored), Open("contract"), Press("cmd-,")],
    },
    Scene {
        name: "local-mail-cleared",
        about: "The settings dialog after Clear local mail: the store is empty",
        steps: &[
            Do(&Stored),
            Open("contract"),
            Press("cmd-,"),
            Do(&Clear),
        ],
    },
];
