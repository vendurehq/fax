//! Smart filters.

use super::setup::JevOff;
use super::*;

/// Put in the smart filters of `demo.rs`, with the answers of demo mode.
struct Filters;

impl Act for Filters {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_smart_filters(cx);
        cx.notify();
    }
}

/// Turn on the sync of smart filters with the records in memory, not in
/// Gmail, and put records of another Mac there: `on` (in sync), `remote` (a
/// change waits), `conflict` (both Macs changed "Trips") or `fork` (two
/// newest records after the same record).
struct Synced(&'static str);

impl Act for Synced {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.demo_sync(self.0, cx);
        cx.notify();
    }
}

/// Open the view of the smart filter with this id.
struct Filter(u32);

impl Act for Filter {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_view(crate::ui::View::Smart(self.0), cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "smart-view",
        about: "The view of the smart filter \"Trips\", which is on and adds the label Travel, with the flight open",
        steps: &[Do(&Filters), Do(&Filter(1)), Open("flight")],
    },
    Scene {
        name: "smart-preview",
        about: "The view of the smart filter \"Money\" in preview, with the probabilities of Jev",
        steps: &[Do(&Filters), Do(&Filter(2)), Open("invoice")],
    },
    Scene {
        name: "smart-more",
        about: "\"More like this\" (`m`) on an open thread: the filters and \"New smart filter…\"",
        steps: &[Do(&Filters), Open("contract"), Press("m")],
    },
    Scene {
        name: "smart-new",
        about: "A new smart filter from an open thread, with the suggested description, a name typed and the chip that makes a label with that name",
        steps: &[Open("weekly"), Press("m"), Press("enter"), Type("Newsletters")],
    },
    Scene {
        name: "smart-editor",
        about: "The editor of \"Trips\" (`⇧M`): description, example, mode and label",
        steps: &[Do(&Filters), Do(&Filter(1)), Open("flight"), Press("shift-m")],
    },
    Scene {
        name: "smart-not-this",
        about: "\"Not this\" (`n`) on a wrong match of \"Trips\": the thread leaves, and the notice with Undo",
        steps: &[Do(&Filters), Do(&Filter(1)), Open("club"), Press("n")],
    },
    Scene {
        name: "smart-jev-off",
        about: "The smart filters after the Jev key was removed: the section says that they need Jev",
        steps: &[Do(&Filters), Do(&JevOff)],
    },
    Scene {
        name: "smart-log",
        about: "The action log of smart filters (`⇧H`): a change that hides mail and a label change",
        steps: &[Do(&Filters), Press("shift-h")],
    },
    Scene {
        name: "smart-log-undone",
        about: "The action log after Enter: the first change is undone",
        steps: &[Do(&Filters), Press("shift-h"), Press("enter")],
    },
    Scene {
        name: "smart-hide-editor",
        about: "The editor of \"Builds\", which skips the inbox and marks as read",
        steps: &[Do(&Filters), Do(&Filter(3)), Press("shift-m")],
    },
    Scene {
        name: "smart-gmail-filter",
        about: "The Gmail filter for the sender of \"Builds\" after `⌘⇧G`: the Filters dialog with the new filter",
        steps: &[Do(&Filters), Do(&Filter(3)), Press("shift-m"), Press("cmd-shift-g")],
    },
    // Sync of smart filters across Macs (`⇧Y`).
    Scene {
        name: "smart-sync-off",
        about: "The sync dialog (`⇧Y`) with sync off: where Fax stores the message, and Turn on sync",
        steps: &[Do(&Filters), Press("shift-y")],
    },
    Scene {
        name: "smart-sync-waiting",
        about: "A change from another Mac waits: the line with Review below \"Smart filters\"",
        steps: &[Do(&Filters), Do(&Synced("remote"))],
    },
    Scene {
        name: "smart-sync-review",
        about: "The review of that change: a changed filter and an added filter with a hiding action",
        steps: &[Do(&Filters), Do(&Synced("remote")), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-conflict",
        about: "The review when both Macs changed \"Trips\": both versions and the choice",
        steps: &[Do(&Filters), Do(&Synced("conflict")), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-unclear",
        about: "Two newest sync messages: nothing changed, and the list to review",
        steps: &[Do(&Filters), Do(&Synced("fork")), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-turn-off",
        about: "\"Turn off sync\" (`t`): the message that goes to the Trash, and the label",
        steps: &[Do(&Filters), Do(&Synced("on")), Press("shift-y"), Press("t")],
    },
];
