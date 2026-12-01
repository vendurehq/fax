//! Labels and Gmail filters.

use super::*;

pub const SCENES: &[Scene] = &[
    Scene {
        name: "labels",
        about: "The label picker (`l`) with `i` typed in the filter",
        steps: &[Open("contract"), Press("l"), Type("i")],
    },
    Scene {
        name: "label-create",
        about: "The label picker with a name that no label has: the row \"Create label\"",
        steps: &[Open("contract"), Press("l"), Type("Pending review")],
    },
    Scene {
        name: "label-created",
        about: "That label after Enter: on the thread, in the sidebar, and the notice with Undo",
        steps: &[Open("contract"), Press("l"), Type("Pending review"), Press("enter")],
    },
    Scene {
        name: "label-new",
        about: "The dialog for a new label (`⇧L`) with a nested name and the colors",
        steps: &[Press("shift-l"), Type("Clients/Acme")],
    },
    Scene {
        name: "label-taken",
        about: "The dialog for a new label with the name of a label that exists, and the error",
        steps: &[Press("shift-l"), Type("clients"), Press("enter")],
    },
    Scene {
        name: "label-nested",
        about: "Two nested labels below \"Clients\" in the sidebar, with \"Clients\" open and its controls",
        steps: &[
            Press("shift-l"),
            Type("Clients/Acme"),
            Press("enter"),
            Press("shift-l"),
            Type("Clients/Acme/2026"),
            Press("enter"),
            View("L-clients"),
        ],
    },
    Scene {
        name: "label-rename",
        about: "The dialog to rename the open label (`⇧R`), with its color chosen",
        steps: &[View("L-clients"), Press("shift-r")],
    },
    Scene {
        name: "label-delete",
        about: "The dialog that asks before it deletes the open label (`⇧D`)",
        steps: &[View("L-clients"), Press("shift-d")],
    },
    Scene {
        name: "label-deleted",
        about: "The inbox after the delete of the open label, with the notice",
        steps: &[View("L-clients"), Press("shift-d"), Press("enter")],
    },
    Scene {
        name: "filters",
        about: "The Filters dialog (`⇧F`) with the filters of the fixture",
        steps: &[Press("shift-f")],
    },
];
