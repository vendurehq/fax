//! Selection and bulk actions.

use super::search::AllMail;
use super::*;

pub const SCENES: &[Scene] = &[
    Scene {
        name: "select-one",
        about: "One row selected with `x`: the panel for one conversation",
        steps: &[Open("contract"), Press("x")],
    },
    Scene {
        name: "select",
        about: "Three rows selected with `x` and `⇧J`: the checkboxes, the tint and the panel with the actions",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("shift-j")],
    },
    Scene {
        name: "select-labels",
        about: "The label picker (`l`) for two selected threads",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("l")],
    },
    Scene {
        name: "select-archive",
        about: "Two selected threads archived with `e`, and the notice with Undo",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("e")],
    },
    Scene {
        name: "select-delete",
        about: "Four selected threads in two sections moved to Trash with `#`, and the notice with Undo",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("shift-j"), Press("shift-j"), Press("#")],
    },
    Scene {
        name: "select-all-mail",
        about: "All Mail with each row selected with `⌘A`, and actions off with their reason",
        steps: &[Do(&AllMail), Press("cmd-a")],
    },
];
