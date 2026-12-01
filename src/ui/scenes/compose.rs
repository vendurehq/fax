//! The composer of a new message.

use super::*;

pub const SCENES: &[Scene] = &[
    Scene {
        name: "compose-empty",
        about: "A new, empty message",
        steps: &[Press("c")],
    },
    Scene {
        name: "compose-filled",
        about: "Chips in To and Cc, a subject, a body with each Markdown format, the signature",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com, Theo Brandt <theo.brandt@example.com>,"),
            Press("cmd-shift-c"),
            Type("priya.nair@example.com,"),
            Press("tab"),
            Type("Halden kickoff: agenda and open points"),
            Press("tab"),
            Body(BODY),
        ],
    },
    Scene {
        name: "compose-chips",
        about: "Six chips on four lines in To, one with a long address that truncates, and an invalid address in red",
        steps: &[
            Press("c"),
            Type(
                "maya.okafor@example.com, Theo Brandt <theo.brandt@example.com>, \
                 priya.nair@example.com, lena.fischer@example.com, \
                 procurement.and.vendor.relations.department.team.lead@subsidiary.northwind-outfitters.example.com, \
                 sam.ortiz@example.com,",
            ),
            // The comma ends the address, so the field marks it as invalid.
            Type("not-an-address,"),
        ],
    },
    Scene {
        name: "compose-long",
        about: "A long body and the signature, scrolled to the end, between the fixed header and footer",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Press("cmd-down"),
            // The caret is at the end of the text. The signature is below it.
            Scroll(1.),
        ],
    },
    Scene {
        name: "compose-long-top",
        about: "A long body at the top of its scroll range. The signature is below the visible part",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Press("cmd-up"),
        ],
    },
    Scene {
        name: "compose-long-middle",
        about: "A long body in the middle of its scroll range. The footer cuts the signature",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Scroll(0.5),
        ],
    },
    Scene {
        name: "compose-link",
        about: "The link field (`⌘K`) open below the body, with a URL typed",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Body("Budget for the Halden project"),
            Press("cmd-k"),
            Type("https://example.com/halden"),
        ],
    },
    // Markdown typed key by key, as a person types it, with the shortcuts.
    Scene {
        name: "compose-markdown",
        about: "Markdown typed key by key, with `⌘I`, with `⌘K` and no selection, and with `_italic_` and `__bold__`",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden notes"),
            Press("tab"),
            Type("# Plan"),
            Press("enter"),
            Type("We keep *one* date and **two** rooms, see [the plan](https://example.com/plan)."),
            Press("enter"),
            Type("Run `cargo test` first, then "),
            Press("cmd-i"),
            Type("ask Theo"),
            Press("cmd-i"),
            Type(" for the "),
            Press("cmd-k"),
            Type("https://example.com/budget"),
            Press("enter"),
            Type("."),
            Press("enter"),
            Type("Use _italic_"),
            Type(" or __bold__"),
            Type(" with underscores, but snake_case_name stays."),
            Press("enter"),
            Type("- Rooms"),
            Press("enter"),
            Type("Catering"),
            Press("enter"),
            Press("enter"),
            Type("> Maya asked for a ***final*** list."),
        ],
    },
    Scene {
        name: "compose-suggestions",
        about: "`an` typed in To, with the suggestions open",
        steps: &[Press("c"), Type("an")],
    },
    Scene {
        name: "compose-discard",
        about: "The prompt to discard the message, after `⌘⇧D`",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Quick question"),
            Press("cmd-shift-d"),
        ],
    },
];
