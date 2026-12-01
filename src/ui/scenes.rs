//! Scenes: named UI states for screenshots. `fax-mail --demo <scene>` starts
//! the app with the fixture data of `demo.rs` and plays the steps of the
//! scene through the real key handling. With `--screenshot <file>`, it then
//! captures its own window and exits.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui_kit::*;

use super::actions::in_view;
use super::{Fax, INBOX};
use crate::editor::{self, Editor, EditorEvent, Parts};
use crate::gmail::Gmail;
use crate::{demo, markdown, signature};

pub enum Step {
    /// Open the thread with this id, as a click on the row does.
    Open(&'static str),
    /// Press a key, such as `c` or `cmd-shift-c`.
    Press(&'static str),
    /// Type the text into the focused field, one key per character.
    Type(&'static str),
    /// Put Markdown into the body of the open composer.
    Body(&'static str),
    /// Scroll the body of the open composer to this fraction of its range.
    Scroll(f32),
    /// Show the hover actions of the row of this thread.
    Hover(&'static str),
    /// Open the view of this Gmail label id, as a click in the sidebar does.
    View(&'static str),
    /// Show the open view as a sync shows it while the threads load: the first
    /// rows of its list have data, and the other rows load.
    Loading(usize),
    /// Open All Mail, as a click in the sidebar does.
    AllMail,
    /// Add this many older threads to the inbox of the fixture, and sync the open view.
    /// Jev has sorted those of the first page.
    Older(usize),
    /// Add the thread that this function gives to the fixture, and sync the
    /// open view.
    Add(fn() -> crate::gmail::Thread),
    /// Scroll the list to its end.
    ListEnd,
    /// Show the open view while its next page loads, scrolled to the end.
    More,
    /// The list of the open view fails with this error, as Gmail answers it.
    Fail(&'static str),
    /// Set the signature of the account, as its load from Gmail does.
    Signature(Option<&'static str>),
    /// Run script in the open editor: the composer body, or else the reply
    /// box.
    Script(&'static str),
    /// A JavaScript expression in the open editor that must give `true`.
    /// A capture with another result fails.
    Expect(&'static str),
    /// A JavaScript expression in the mail view that must give `true` within
    /// five seconds and then stay `true` for one second. `R` is the shadow
    /// root of the first mail. Captures only: the tests have no web view.
    Page(&'static str),
    /// Click the element of this CSS selector in the mail view once: in the
    /// shadow root of the first mail, or else in the page. Captures only.
    Click(&'static str),
    /// The next parts that the open editor sends must be those of this
    /// Markdown and of the signature. A capture with other parts fails.
    Sends(&'static str, Sig),
    /// A real key event, as AppKit sends it to the window: a key such as
    /// `cmd-b`, or `text:` and the characters. Captures only.
    Native(&'static str),
    /// Follow a link of the mail view, as a click on it does: a control of a
    /// message header, such as `reply-all/contract-0`. The step adds the
    /// scheme and the token of the page.
    Link(&'static str),
    /// The next message that the app sends must contain each of these
    /// texts: its headers, the thread id and the two parts, as
    /// `Draft::readable` gives them. A text that starts with `!` must not
    /// be in it. A capture with another message fails.
    Mail(&'static [&'static str]),
    /// Show the attachment with this name in the open thread as a save that
    /// still loads. In the open composer, show its file with this name as
    /// a forwarded file whose bytes load. No request goes out.
    Busy(&'static str),
    /// Attach a demo file with this name and size to the open composer, or
    /// else to the reply box. Its bytes are invented text.
    Attach(&'static str, u64),
    /// Show the file with this name in the open composer as a forwarded
    /// file whose bytes did not load.
    Fails(&'static str),
    /// Put the drafts of `demo::drafts` into Gmail of demo mode and into their
    /// threads.
    Drafts,
    /// Open the draft with this id in the composer.
    OpenDraft(&'static str),
    /// The open composer, or else the reply box, saves its draft now.
    Save,
    /// The saves of drafts fail with this error, or work again with `None`.
    SaveError(Option<&'static str>),
    /// The draft of the open composer changes in another app. With `true`, the
    /// other app sends or discards it.
    Elsewhere(bool),
    /// Put in the smart filters of the fixture, with the answers of demo mode.
    Filters,
    /// Open the view of the smart filter with this id.
    Filter(u32),
    /// Show the setup screen, as a start without a Google client does.
    Setup,
    /// Remove the Jev key of demo mode. Demo mode starts with a key in the keychain.
    JevOff,
    /// Turn on the sync of smart filters, with records of another Mac in memory:
    /// `on` (in sync), `remote` (a change waits), `conflict` (both Macs changed
    /// "Trips") or `fork` (two records after the same record).
    Sync(&'static str),
    /// Set the name and the address of the account, as the sync and the load of
    /// the send-as addresses do. An empty name is an account without a name.
    Profile(&'static str, &'static str),
    /// Show the invented photo of `demo::photo` as the photo of the account.
    Photo,
    /// Show the update notice in this state: `installing`, `installed`, or `link`
    /// for an update that Fax cannot install. Nothing is downloaded or written.
    Update(&'static str),
    /// Add the send-as addresses of `demo.rs`, and address the thread `invoice` to
    /// billing@example.com. Demo mode starts without send-as addresses.
    Aliases,
    /// Set the Undo Send hold to this many seconds. Demo mode starts with 0 (off).
    UndoSend(u64),
    /// End each Undo Send hold now, as its timer does.
    Release,
    /// Start as after a quit while this many messages were in the hold.
    Unsent(usize),
    /// Import a setup file with this text.
    SetupFile(&'static str),
    /// Make the window 1720 × 900 points, so that the detail pane is wider
    /// than the mail column.
    Wide,
    /// Set the clock of Schedule Send to today at 09:30 plus this many seconds, and
    /// check the scheduled messages. Demo mode starts with the real clock.
    Clock(i64),
    /// Schedule the drafts of `demo::scheduled` after the clock.
    Scheduled,
    /// A different client changes the draft with this id.
    Changes(&'static str),
}

/// The signature that `Sends` expects.
#[derive(Clone, Copy)]
pub enum Sig {
    /// `demo::SIGNATURE`, as the app gave it.
    Default,
    Removed,
    /// An edited signature. Its text and HTML contain this text.
    Edited(&'static str),
}

pub struct Scene {
    pub name: &'static str,
    pub steps: &'static [Step],
}

use Step::*;

const BODY: &str = "## Agenda\n\n\
Thanks for the call. Here is the plan for **Monday**, with one *open* point.\n\n\
- Scope and `milestones`\n\
- Budget for the [Halden project](https://example.com/halden)\n\n\
1. Kickoff at 10:00\n\
2. Workshop after lunch\n\n\
> Legal wants a fixed start date.\n\n\
```\nstart: 2027-01-12\n```\n";

const LONG_BODY: &str = "## Workshop notes\n\n\
We met for three hours and went through each part of the plan.\n\n\
1. Scope: the team keeps the current scope for the first phase.\n\
2. Budget: finance checks the numbers by Friday.\n\
3. Timeline: the kickoff stays on 12 January.\n\n\
Open points for the next call:\n\n\
- Who owns the vendor contract?\n\
- Do we need a second designer in March?\n\
- When does legal send the final draft?\n\n\
The room was booked until noon, so we moved the last topic to the next \
call. Priya sends the slides today. Theo collects the questions from the \
other teams and puts them in the shared folder.\n\n\
## Next steps\n\n\
Please read the notes and add what is missing. I will send the final \
version on Monday morning.\n\n\
Thanks to everyone for the good work.\n";

/// The mail view shows the page that the app loaded, and the first mail in it.
const OWN_PAGE: &str = "location.href.startsWith('data:text/html;charset=utf-8;base64,') \
    && !!R && !!R.getElementById('lead') && !document.body.textContent.includes('HIJACK')";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "inbox",
        steps: &[],
    },
    Scene {
        name: "thread",
        steps: &[Open("weekly")],
    },
    Scene {
        name: "thread-text",
        steps: &[Open("contract")],
    },
    Scene {
        name: "thread-group",
        steps: &[Open("standup")],
    },
    Scene {
        name: "thread-wide",
        steps: &[Wide, Open("weekly"), Press("r"), Type("Thanks, I will read it tonight.")],
    },
    Scene {
        name: "compose-empty",
        steps: &[Press("c")],
    },
    Scene {
        name: "compose-filled",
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
        steps: &[Press("c"), Type("an")],
    },
    Scene {
        name: "compose-discard",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Quick question"),
            Press("cmd-shift-d"),
        ],
    },
    Scene {
        name: "reply",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
        ],
    },
    Scene {
        name: "reply-no-signature",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
            Press("cmd-shift-s"),
        ],
    },
    Scene {
        name: "thread-actions",
        steps: &[Open("contract")],
    },
    Scene {
        name: "row-hover",
        steps: &[Open("roadmap"), Hover("standup")],
    },
    Scene {
        name: "star",
        steps: &[Open("contract"), Press("s")],
    },
    Scene {
        name: "notice",
        steps: &[Open("roadmap"), Press("e")],
    },
    Scene {
        name: "labels",
        steps: &[Open("contract"), Press("l"), Type("i")],
    },
    Scene {
        name: "trash",
        steps: &[Open("invoice"), Press("#"), View("TRASH"), Open("invoice")],
    },
    Scene {
        name: "spam",
        steps: &[View("SPAM"), Open("prize")],
    },
    // The list while a sync loads its threads.
    Scene {
        name: "loading",
        steps: &[Loading(0)],
    },
    Scene {
        name: "loading-rows",
        steps: &[Loading(4)],
    },
    // Search, All Mail and the pages after the first one.
    Scene {
        name: "search-field",
        steps: &[Press("/"), Type("from:maya has:attachment")],
    },
    Scene {
        name: "search-run",
        steps: &[Press("/"), Type("maya"), Press("enter")],
    },
    Scene {
        name: "search",
        steps: &[
            Press("/"),
            Type("contract"),
            Press("enter"),
            Press("escape"),
            Open("contract"),
        ],
    },
    Scene {
        name: "search-empty",
        steps: &[Press("/"), Type("zebra crossing"), Press("enter")],
    },
    Scene {
        name: "search-refused",
        steps: &[
            Press("/"),
            Type("from:(maya"),
            Press("enter"),
            Fail("HTTP 400 invalidArgument: Invalid query"),
        ],
    },
    Scene {
        name: "search-archive",
        steps: &[
            Press("/"),
            Type("halden"),
            Press("enter"),
            Press("escape"),
            Open("contract"),
            Press("e"),
        ],
    },
    Scene {
        name: "all-mail",
        steps: &[AllMail, Open("kickoff")],
    },
    Scene {
        name: "inbox-older",
        steps: &[Older(40), ListEnd],
    },
    Scene {
        name: "loading-more",
        steps: &[Older(40), More],
    },
    // Reply all, reply to one message, forward and the quote.
    Scene {
        name: "reply-quote-open",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us."),
            Press("cmd-shift-o"),
            Scroll(1.),
        ],
    },
    Scene {
        name: "reply-all",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Thanks, Maya. 12 January works for the team."),
        ],
    },
    Scene {
        name: "reply-older",
        steps: &[
            Open("contract"),
            Link("reply-all/contract-0"),
            Press("cmd-shift-o"),
        ],
    },
    Scene {
        name: "forward",
        steps: &[Open("contract"), Press("f")],
    },
    Scene {
        name: "forward-attachments",
        steps: &[Open("invoice"), Press("f")],
    },
    // Files on an outgoing message: the chips in the composer and in the
    // reply box, a forward whose files load, the limit of Gmail, and the
    // inline image of a quote.
    Scene {
        name: "compose-attachments",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden plan"),
            Press("cmd-shift-a"),
            Attach("Halden budget.xlsx", 48_000),
        ],
    },
    Scene {
        name: "compose-attachments-large",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Attach("Studio tour.mov", 18_400_000),
            Attach("Studio tour, second take.mov", 8_200_000),
        ],
    },
    Scene {
        name: "forward-attachments-loading",
        steps: &[
            Open("invoice"),
            Press("f"),
            Busy("invoice-2318.pdf"),
            Fails("workshop-hours.xlsx"),
        ],
    },
    Scene {
        name: "forward-inline",
        steps: &[Open("receipt"), Press("f"), Scroll(1.)],
    },
    Scene {
        name: "reply-attachments",
        steps: &[Open("contract"), Press("r"), Type("The files are attached."), Press("cmd-shift-a")],
    },
    // Attachments: the rows below the mail, the file list (`v`), an inline
    // `cid:` image, a save that loads, and the notice after a save.
    Scene {
        name: "attachments",
        steps: &[Open("roadmap")],
    },
    Scene {
        name: "attachments-list",
        steps: &[Open("roadmap"), Press("v")],
    },
    Scene {
        name: "inline-image",
        steps: &[Open("receipt")],
    },
    Scene {
        name: "attachment-busy",
        steps: &[Open("roadmap"), Press("v"), Busy("brand-assets.zip")],
    },
    Scene {
        name: "attachment-saved",
        steps: &[
            Open("roadmap"),
            Press("v"),
            Type("checklist"),
            Press("cmd-enter"),
            Press("escape"),
        ],
    },
    // Selection and bulk actions.
    Scene {
        name: "select-one",
        steps: &[Open("contract"), Press("x")],
    },
    Scene {
        name: "select",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("shift-j")],
    },
    Scene {
        name: "select-labels",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("l")],
    },
    Scene {
        name: "select-archive",
        steps: &[Open("contract"), Press("x"), Press("shift-j"), Press("e")],
    },
    Scene {
        name: "select-all-mail",
        steps: &[AllMail, Press("cmd-a")],
    },
    // Drafts. See `ui/drafts.rs`.
    Scene {
        name: "drafts",
        steps: &[Drafts, View("DRAFT"), Open("draft-offsite")],
    },
    Scene {
        name: "drafts-discard",
        steps: &[Drafts, View("DRAFT"), Open("draft-offsite"), Press("#")],
    },
    Scene {
        name: "draft-thread",
        steps: &[Drafts, Open("contract")],
    },
    Scene {
        name: "draft-open",
        steps: &[Drafts, OpenDraft("r-contract")],
    },
    Scene {
        name: "draft-foreign",
        steps: &[Drafts, OpenDraft("r-budget")],
    },
    Scene {
        name: "draft-saved",
        steps: &[
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Venue"),
            Press("tab"),
            Body("The venue is booked."),
            Save,
        ],
    },
    Scene {
        name: "draft-retry",
        steps: &[
            SaveError(Some("HTTP 503: Backend Error")),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Venue"),
            Press("tab"),
            Body("The venue is booked."),
            Save,
        ],
    },
    Scene {
        name: "draft-changed",
        steps: &[Drafts, OpenDraft("r-offsite"), Body("A new agenda."), Elsewhere(false), Save],
    },
    Scene {
        name: "draft-gone",
        steps: &[Drafts, OpenDraft("r-offsite"), Body("A new agenda."), Elsewhere(true), Save],
    },
    Scene {
        name: "draft-discard",
        steps: &[Drafts, OpenDraft("r-offsite"), Press("cmd-shift-d")],
    },
    Scene {
        name: "reply-draft",
        steps: &[Open("contract"), Press("r"), Type("I agree with 30 days."), Save],
    },
    // Smart filters.
    Scene {
        name: "smart-view",
        steps: &[Filters, Filter(1), Open("flight")],
    },
    Scene {
        name: "smart-preview",
        steps: &[Filters, Filter(2), Open("invoice")],
    },
    Scene {
        name: "smart-more",
        steps: &[Filters, Open("contract"), Press("m")],
    },
    Scene {
        name: "smart-new",
        steps: &[Open("weekly"), Press("m"), Press("enter"), Type("Newsletters")],
    },
    Scene {
        name: "smart-editor",
        steps: &[Filters, Filter(1), Open("flight"), Press("shift-m")],
    },
    Scene {
        name: "smart-not-this",
        steps: &[Filters, Filter(1), Open("club"), Press("n")],
    },
    Scene {
        name: "smart-jev-off",
        steps: &[Filters, JevOff],
    },
    Scene {
        name: "smart-log",
        steps: &[Filters, Press("shift-h")],
    },
    Scene {
        name: "smart-log-undone",
        steps: &[Filters, Press("shift-h"), Press("enter")],
    },
    Scene {
        name: "smart-hide-editor",
        steps: &[Filters, Filter(3), Press("shift-m")],
    },
    Scene {
        name: "smart-gmail-filter",
        steps: &[Filters, Filter(3), Press("shift-m"), Press("cmd-shift-g")],
    },
    // Sync of smart filters across Macs (`⇧Y`).
    Scene {
        name: "smart-sync-off",
        steps: &[Filters, Press("shift-y")],
    },
    Scene {
        name: "smart-sync-waiting",
        steps: &[Filters, Sync("remote")],
    },
    Scene {
        name: "smart-sync-review",
        steps: &[Filters, Sync("remote"), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-conflict",
        steps: &[Filters, Sync("conflict"), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-unclear",
        steps: &[Filters, Sync("fork"), Press("shift-y"), Press("enter")],
    },
    Scene {
        name: "smart-sync-turn-off",
        steps: &[Filters, Sync("on"), Press("shift-y"), Press("t")],
    },
    // Profile: the account at the top left of the sidebar.
    Scene {
        name: "profile-long",
        steps: &[Profile(
            "Alexandra Montgomery-Fitzgerald",
            "alexandra.montgomery-fitzgerald@sales.example.com",
        )],
    },
    Scene {
        name: "profile-no-name",
        steps: &[Profile("", demo::ME)],
    },
    Scene {
        name: "profile-photo",
        steps: &[Photo],
    },
    // Setup: the screen without a Google client, and the Jev key.
    Scene {
        name: "setup",
        steps: &[Setup],
    },
    Scene {
        name: "setup-filled",
        steps: &[
            Setup,
            // Not the suffix of a Google client ID. The release workflow stops
            // when the binary contains that suffix.
            Type("123456789012-demo.apps.example.com"),
            Press("tab"),
            Type("demo-secret"),
        ],
    },
    Scene {
        name: "jev-off",
        steps: &[JevOff],
    },
    Scene {
        name: "jev-key",
        steps: &[JevOff, Press("cmd-,"), Type("ts_demo_0000000000")],
    },
    Scene {
        name: "jev-key-saved",
        steps: &[Open("contract"), Press("cmd-,")],
    },
    // The setup file. In demo mode, `⌘O` reads no file and shows the setup file of
    // demo mode, and an export or an import saves nothing.
    Scene {
        name: "setup-file-settings",
        steps: &[Open("contract"), Press("cmd-,")],
    },
    Scene {
        name: "setup-file-export",
        steps: &[Open("contract"), Press("cmd-,"), Press("cmd-s")],
    },
    Scene {
        name: "setup-file-import",
        steps: &[Open("contract"), Press("cmd-,"), Press("cmd-o")],
    },
    Scene {
        name: "setup-file-import-setup",
        steps: &[Setup, Press("cmd-o")],
    },
    Scene {
        name: "setup-file-error",
        steps: &[
            Setup,
            SetupFile(r#"{ "version": 1, "jev_key": "ts_demo_0000", "refresh_token": "demo" }"#),
        ],
    },
    // Updates. Demo mode sends no request: a check offers the next minor version.
    Scene {
        name: "update",
        steps: &[Open("contract"), Press("cmd-shift-u")],
    },
    Scene {
        name: "update-settings",
        steps: &[Open("contract"), Press("cmd-shift-u"), Press("cmd-,")],
    },
    Scene {
        name: "update-installing",
        steps: &[Open("contract"), Update("installing")],
    },
    Scene {
        name: "update-installed",
        steps: &[Open("contract"), Update("installed")],
    },
    Scene {
        name: "update-link",
        steps: &[Open("contract"), Update("link")],
    },
    // Labels and filters.
    Scene {
        name: "label-create",
        steps: &[Open("contract"), Press("l"), Type("Pending review")],
    },
    Scene {
        name: "label-created",
        steps: &[Open("contract"), Press("l"), Type("Pending review"), Press("enter")],
    },
    Scene {
        name: "label-new",
        steps: &[Press("shift-l"), Type("Clients/Acme")],
    },
    Scene {
        name: "label-taken",
        steps: &[Press("shift-l"), Type("clients"), Press("enter")],
    },
    Scene {
        name: "label-nested",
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
        steps: &[View("L-clients"), Press("shift-r")],
    },
    Scene {
        name: "label-delete",
        steps: &[View("L-clients"), Press("shift-d")],
    },
    Scene {
        name: "label-deleted",
        steps: &[View("L-clients"), Press("shift-d"), Press("enter")],
    },
    Scene {
        name: "filters",
        steps: &[Press("shift-f")],
    },
    // Undo Send.
    Scene {
        name: "undo-send",
        steps: &[
            UndoSend(10),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "undo-send-reopened",
        steps: &[
            UndoSend(10),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-enter"),
            Press("z"),
        ],
    },
    Scene {
        name: "undo-send-failed",
        steps: &[
            UndoSend(10),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Press("cmd-enter"),
            Release,
        ],
    },
    Scene {
        name: "undo-send-quit",
        steps: &[Unsent(1)],
    },
    Scene {
        name: "schedule-picker",
        steps: &[
            Clock(0),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-shift-enter"),
            Type("2026-12-24 09:00"),
        ],
    },
    Scene {
        name: "schedule-reply-picker",
        steps: &[
            Clock(0),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Press("cmd-shift-enter"),
        ],
    },
    Scene {
        name: "schedule-notice",
        steps: &[
            Clock(0),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden kickoff"),
            Press("tab"),
            Type("See you at 10."),
            Press("cmd-shift-enter"),
            Press("enter"),
        ],
    },
    Scene {
        name: "scheduled",
        steps: &[Clock(0), Scheduled, View("SCHEDULED")],
    },
    Scene {
        name: "scheduled-time",
        steps: &[Clock(0), Scheduled, View("SCHEDULED"), Press("t")],
    },
    Scene {
        name: "schedule-late",
        steps: &[Clock(0), Scheduled, Clock(3 * 3600)],
    },
    Scene {
        name: "schedule-changed",
        steps: &[Clock(0), Scheduled, Changes("r-later-1"), Clock(90 * 60)],
    },
    Scene {
        name: "undo-send-settings",
        steps: &[UndoSend(20), Press("cmd-,")],
    },
    Scene {
        name: "compose-from",
        steps: &[
            Aliases,
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318, corrected"),
            Press("tab"),
            Type("Here is the corrected invoice."),
            Press("cmd-shift-f"),
            Press("down"),
            Press("down"),
            Press("enter"),
        ],
    },
    Scene {
        name: "compose-from-list",
        steps: &[
            Aliases,
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("cmd-shift-f"),
            Press("down"),
        ],
    },
    Scene {
        name: "reply-from",
        steps: &[
            Aliases,
            Open("invoice"),
            Press("r"),
            Type("The corrected invoice is attached."),
        ],
    },
    Scene {
        name: "reply-from-list",
        steps: &[
            Aliases,
            Open("invoice"),
            Press("r"),
            Type("The corrected invoice is attached."),
            Press("cmd-shift-f"),
        ],
    },
    // The open and closed messages of a thread, and the hidden quotes.
    Scene {
        name: "thread-collapsed",
        steps: &[AllMail, Open("q-gmail")],
    },
    Scene {
        name: "thread-expanded",
        steps: &[AllMail, Open("q-gmail"), Press(";")],
    },
    Scene {
        name: "thread-quote-open",
        steps: &[AllMail, Open("q-gmail"), Link("quote/q-gmail-2")],
    },
    Scene {
        name: "thread-quote-apple",
        steps: &[AllMail, Open("q-apple")],
    },
    Scene {
        name: "thread-quote-outlook",
        steps: &[AllMail, Open("q-outlook")],
    },
    Scene {
        name: "thread-quote-text",
        steps: &[AllMail, Open("q-plain"), Press(";")],
    },
    Scene {
        name: "thread-inline-answer",
        steps: &[AllMail, Open("q-inline")],
    },
    Scene {
        name: "thread-forward",
        steps: &[AllMail, Open("q-forward")],
    },
];

/// Put the caret after the name in the signature.
const CARET_IN_SIGNATURE: &str = "(() => { const sig = document.querySelector('[data-fax-signature]'); \
    const walker = document.createTreeWalker(sig, NodeFilter.SHOW_TEXT); let n; \
    while ((n = walker.nextNode()) && !n.data.includes('Alex Morgan')) {} \
    const r = document.createRange(); r.setStart(n, n.data.length); r.collapse(true); \
    getSelection().removeAllRanges(); getSelection().addRange(r); })()";

/// A signature with each kind of hostile content. Each script would set
/// `window.faxHostile`.
const HOSTILE: &str = "<p>Kim Doe, Example Ltd.</p>\
    <script>window.faxHostile = 1</script>\
    <img src=\"x\" onerror=\"window.faxHostile = 2\">\
    <a href=\"javascript:window.faxHostile = 3\">a link</a>\
    <iframe srcdoc=\"<script>parent.faxHostile = 4</script>\"></iframe>\
    <meta http-equiv=\"refresh\" content=\"0; url=https://example.com/\">\
    <form action=\"https://example.com/\"><input name=\"a\"><button>Go</button></form>\
    <p>\"</script><script>window.faxHostile = 5</script></p>";

/// No hostile element or attribute is in the document, no script ran, and
/// the page did not navigate.
const CLEAN: &str = "(() => { const doc = document.getElementById('doc'); \
    const all = [...doc.querySelectorAll('*')]; \
    return !doc.querySelector('script, iframe, meta, form, input, button, style') \
      && !all.some((e) => [...e.attributes].some((a) => a.name.startsWith('on'))) \
      && !all.some((e) => /^\\s*javascript:/i.test(e.getAttribute('href') || '')) \
      && window.faxHostile === undefined && location.href === 'about:blank' \
      || doc.innerHTML; })()";

/// Pasted HTML from a web page, with styles and hostile parts.
const PASTE: &str = "fax.paste('<meta charset=utf-8><div style=\"font-family:Comic Sans MS;color:red;font-size:30px\">\
    <b>Bold</b> from a <a href=\"javascript:window.faxHostile=1\" onclick=\"window.faxHostile=2\">web page</a> \
    <font color=red size=7>big</font> <img src=x onerror=\"window.faxHostile=3\">\
    <img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\" alt=\"dot\"><script>window.faxHostile=4</script></div>\
    <ul><li>one</li><li>two</li></ul><p>A <a href=\"https://example.com\">safe link</a>.</p>', '')";

/// The body of the document, without the signature, has no styles.
const NO_STYLES: &str = "[...document.getElementById('doc').children] \
    .filter((n) => !n.hasAttribute('data-fax-signature')) \
    .every((n) => !n.hasAttribute('style') && !n.querySelector('[style], font, span, script'))";

/// A quote with each kind of hostile content and a remote image. Each
/// script would set `window.faxHostile`.
const HOSTILE_QUOTE: &str = "fax.reset(null); fax.setQuote('On a day, Kim Doe <kim@example.com> wrote:', \
    '<p>Quoted text</p><img src=\"https://example.com/pixel.png\" alt=\"pixel\">\
    <script>window.faxHostile = 8</script><img src=\"x\" onerror=\"window.faxHostile = 9\">\
    <a href=\"javascript:window.faxHostile = 10\">a link</a><style>#doc { display: none }</style>\
    <iframe srcdoc=\"<script>parent.faxHostile = 11</script>\"></iframe>', false)";

/// The editor loaded no remote resource.
const NO_REMOTE: &str = "performance.getEntriesByType('resource').every((e) => !/^https?:/.test(e.name)) \
    && !document.querySelector('#doc img[src^=\"http\"]')";

/// Scenes that check the editor script: its input rules, its keys, its
/// serializer and its clean step. Each `Expect` and `Sends` step fails the
/// capture when the result is wrong. `scripts/check-editor` runs them.
pub const CHECKS: &[Scene] = &[
    // Each input rule, typed key by key.
    Scene {
        name: "check-rules",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Rules"),
            Press("tab"),
            Type("# One"),
            Press("enter"),
            Type("## Two"),
            Press("enter"),
            Type("### Three"),
            Press("enter"),
            Type("A **b** and __c__, *d* and _e_, ***g***, `f_g` and [h](https://example.com/h)."),
            Press("enter"),
            Type("snake_case_name and a_b stay."),
            Press("enter"),
            Type("- one"),
            Press("enter"),
            Type("two"),
            Press("enter"),
            Press("enter"),
            Type("* three"),
            Press("enter"),
            Press("enter"),
            Type("1. four"),
            Press("enter"),
            Type("five"),
            Press("enter"),
            Press("enter"),
            Type("> quoted **text** here"),
            Press("enter"),
            Press("enter"),
            Type("``` let a = 1;"),
            Sends(
                "# One\n\n## Two\n\n### Three\n\n\
                 A **b** and **c**, *d* and *e*, ***g***, `f_g` and [h](https://example.com/h).\n\n\
                 snake_case_name and a_b stay.\n\n\
                 - one\n- two\n\n* three\n\n1. four\n2. five\n\n> quoted **text** here\n\n\
                 ```\nlet a = 1;\n```",
                Sig::Default,
            ),
            Press("cmd-enter"),
        ],
    },
    // The keys of the body.
    Scene {
        name: "check-keys",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Keys"),
            Press("tab"),
            Expect("document.activeElement === document.getElementById('doc')"),
            Type("Plain "),
            Press("cmd-b"),
            Type("bold"),
            Press("cmd-b"),
            Type(" and "),
            Press("cmd-i"),
            Type("italic"),
            Press("cmd-i"),
            Type("."),
            Press("enter"),
            // cmd-k with a selection, and with none.
            Type("See the plan"),
            Press("shift-left"),
            Press("shift-left"),
            Press("shift-left"),
            Press("shift-left"),
            Press("cmd-k"),
            Type("https://example.com/plan"),
            Press("enter"),
            Press("right"),
            Type(" or "),
            Press("cmd-k"),
            Type("example.com/b"),
            Press("enter"),
            Type("."),
            Sends(
                "Plain **bold** and *italic*.\n\n\
                 See the [plan](https://example.com/plan) or [example.com/b](example.com/b).",
                Sig::Default,
            ),
            Press("cmd-enter"),
            // Undo and redo.
            Press("enter"),
            Type("Undo me"),
            Press("cmd-z"),
            Expect("!fax.output().text.includes('Undo me')"),
            Press("cmd-shift-z"),
            Expect("fax.output().text.includes('Undo me') || fax.output().text"),
            // Select all.
            Press("cmd-a"),
            Expect("getSelection().toString().includes('Plain bold')"),
            Press("right"),
            // Shift-Tab goes to the subject, and Tab back to the body.
            Press("shift-tab"),
            Type(" and more"),
            Press("tab"),
            Expect("!fax.output().text.includes('and more') || fax.output().text"),
            Expect("document.activeElement === document.getElementById('doc')"),
            // Escape asks before it discards the message.
            Press("escape"),
        ],
    },
    // The output of a document with each format.
    Scene {
        name: "check-output",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Output"),
            Press("tab"),
            Body(BODY),
            Sends(BODY, Sig::Default),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-output-long",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Output"),
            Press("tab"),
            Body(LONG_BODY),
            Sends(LONG_BODY, Sig::Default),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-edited",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Out of office"),
            Press("tab"),
            Type("I am away until Monday."),
            Script(CARET_IN_SIGNATURE),
            Type(" (away)"),
            Expect("fax.output().signature.edited.includes('Alex Morgan (away)')"),
            Sends("I am away until Monday.", Sig::Edited("Alex Morgan (away)")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-signature-removed",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("No signature"),
            Press("tab"),
            Type("No signature on this one."),
            Press("cmd-shift-s"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature on this one.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // Select the signature and delete it.
    Scene {
        name: "check-signature-deleted",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("No signature"),
            Press("tab"),
            Type("Deleted by hand."),
            Script("(() => { const r = document.createRange(); \
                    r.selectNodeContents(document.querySelector('[data-fax-signature]')); \
                    getSelection().removeAllRanges(); getSelection().addRange(r); })()"),
            Press("backspace"),
            Expect("fax.output().signature === null"),
            Expect("!document.querySelector('[data-fax-signature]') || document.getElementById('doc').innerHTML"),
            Sends("Deleted by hand.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // A signature that arrives after the composer opened.
    Scene {
        name: "check-signature-late",
        steps: &[
            Signature(None),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Late"),
            Press("tab"),
            Type("The signature comes later."),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Signature(Some(demo::SIGNATURE)),
            Expect("document.getElementById('doc').lastChild.hasAttribute('data-fax-signature')"),
            Sends("The signature comes later.", Sig::Default),
            Press("cmd-enter"),
        ],
    },
    // A signature that arrives after the user removed it does not go in.
    Scene {
        name: "check-signature-late-removed",
        steps: &[
            Signature(None),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Late"),
            Press("tab"),
            Type("No signature, please."),
            Press("cmd-shift-s"),
            Signature(Some(demo::SIGNATURE)),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature, please.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-hostile-signature",
        steps: &[
            Signature(Some(HOSTILE)),
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("A hostile signature."),
            Expect(CLEAN),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Kim Doe')"),
        ],
    },
    // The CSP blocks script also where the clean step is not in the way,
    // and the page cannot navigate or open a window.
    Scene {
        name: "check-csp",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("Script stays off."),
            Script("document.getElementById('doc').insertAdjacentHTML('beforeend', \
                    '<p><img src=\"data:image/gif;base64,AAAA\" onerror=\"window.faxHostile = 6\"></p>'); \
                    const s = document.createElement('script'); s.textContent = 'window.faxHostile = 7'; \
                    document.body.appendChild(s); \
                    window.open('https://example.com/'); location.href = 'https://example.com/';"),
            Expect("window.faxHostile === undefined && location.href === 'about:blank' \
                    && document.getElementById('doc').textContent.includes('Script stays off.')"),
        ],
    },
    Scene {
        name: "check-paste",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Type("Pasted: "),
            Script(PASTE),
            Script("fax.paste('', 'Plain line one\\nPlain line two')"),
            Expect(CLEAN),
            Expect(NO_STYLES),
            Expect("fax.output().html.includes('<strong>Bold</strong> from a web page big') \
                    || fax.output().html"),
            Expect("fax.output().html.includes('<li>one</li><li>two</li>') || fax.output().html"),
            Expect("fax.output().html.includes('<a href=\"https://example.com\">safe link</a>') \
                    || fax.output().html"),
            Expect("fax.output().html.includes('<img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\" alt=\"dot\"') \
                    && !fax.output().html.includes('src=\"x\"') || fax.output().html"),
            Expect("/Plain line one\\n+Plain line two/.test(fax.output().text) || fax.output().text"),
        ],
    },
    // The reply box: its parts, the key that removes the signature, and the
    // signature after a send and in the next thread.
    Scene {
        name: "check-reply",
        steps: &[
            Open("contract"),
            Press("r"),
            Expect("fax.output().empty"),
            Type("Thanks, **Ann**."),
            Press("shift-enter"),
            Type("See you"),
            Sends("Thanks, **Ann**.  \nSee you", Sig::Default),
            Press("cmd-enter"),
            Expect("fax.output().empty && fax.output().signature === 'original'"),
            Press("r"),
            Type("Hi"),
            Press("cmd-shift-s"),
            Sends("Hi", Sig::Removed),
            Press("cmd-enter"),
            Expect("fax.output().signature === 'original'"),
            Press("r"),
            Press("cmd-shift-s"),
            Open("weekly"),
            Expect("fax.output().empty && fax.output().signature === 'original'"),
        ],
    },
    // Reply all to the newest message: the recipients, the headers of the
    // thread and the quote below the signature.
    Scene {
        name: "check-reply-all",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Thanks, I will check."),
            Expect("document.getElementById('doc').lastChild.hasAttribute('data-fax-quote')"),
            Sends("Thanks, I will check.", Sig::Default),
            Mail(&[
                "threadId: contract\r\n",
                "To: Maya Okafor <maya.okafor@example.com>, Lena Fischer <lena.fischer@example.com>\r\n",
                "Cc: Theo Brandt <theo.brandt@example.com>\r\n",
                "Subject: Re: Contract review before Friday\r\n",
                "In-Reply-To: <contract-2@example.com>\r\n\
                 References: <contract-0@example.com> <contract-1@example.com> <contract-2@example.com>\r\n",
                "!alex.morgan@example.com>,",
                " Maya Okafor <maya.okafor@example.com> wrote:\n\n\
                 > Good catch. Legal changed it to 30 days. The new draft is in the folder.\n>\n",
                "www.example.com\n\nOn ",
                "<div dir=\"ltr\" class=\"gmail_attr\">On ",
                "<blockquote class=\"gmail_quote\" style=\"margin:0px 0px 0px 0.8ex;\
                 border-left:1px solid rgb(204,204,204);padding-left:1ex\">\
                 <p style=\"margin:0 0 12px\">Good catch.",
            ]),
            Press("cmd-enter"),
        ],
    },
    // The control of the first message: a reply to it, not to the newest.
    Scene {
        name: "check-reply-older",
        steps: &[
            Open("contract"),
            Link("reply/contract-0"),
            Type("Section 4 is fine."),
            Sends("Section 4 is fine.", Sig::Default),
            Mail(&[
                "threadId: contract\r\n",
                "To: Maya Okafor <maya.okafor@example.com>\r\n",
                "!Cc:",
                "Subject: Re: Contract review before Friday\r\n",
                "In-Reply-To: <contract-0@example.com>\r\nReferences: <contract-0@example.com>\r\n",
                " Maya Okafor <maya.okafor@example.com> wrote:\n\n> Hi Alex,\n>\n> The draft contract",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A forward: the header block, the original, no attachments.
    Scene {
        name: "check-forward",
        steps: &[
            Open("invoice"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("See below."),
            Expect("document.querySelector('[data-fax-quote][data-open]') !== null"),
            Sends("See below.", Sig::Default),
            Mail(&[
                "threadId: invoice\r\n",
                "To: maya.okafor@example.com\r\n",
                "Subject: Fwd: Invoice 2318: two items are wrong\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\nReferences: <invoice-0@example.com>\r\n",
                "www.example.com\n\n---------- Forwarded message ---------\n\
                 From: Lena Fischer <lena.fischer@example.com>\nDate: ",
                "\nSubject: Invoice 2318: two items are wrong\nTo: <alex.morgan@example.com>\n\n\nHello Alex,",
                "<div dir=\"ltr\" class=\"gmail_attr\">---------- Forwarded message ---------<br>\
                 From: <strong class=\"gmail_sendername\" dir=\"auto\">Lena Fischer</strong>",
                "!<blockquote",
                "\r\nAttachment: invoice-2318.pdf <> application/pdf 92000 bytes",
                "\r\nAttachment: workshop-hours.xlsx <> application/vnd.openxmlformats-officedocument.spreadsheetml.sheet 21000 bytes",
            ]),
            Press("cmd-enter"),
        ],
    },
    // The files of a new message go with it, the names as they are.
    Scene {
        name: "check-attachments",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden plan"),
            Press("cmd-shift-a"),
            Press("tab"),
            Type("See the files."),
            Mail(&[
                "To: maya.okafor@example.com\r\n",
                "\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes",
                "\r\nAttachment: Übersicht März 2026, Zeitplan, Budget und Personal für das Halden-Projekt.png <> image/png",
                "!Inline:",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A reply sends the files of the reply box. A reply does not carry the
    // files of the original.
    Scene {
        name: "check-reply-attachments",
        steps: &[
            Open("roadmap"),
            Press("r"),
            Type("Signed."),
            Press("cmd-shift-a"),
            Mail(&[
                "threadId: roadmap\r\n",
                "\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes",
                "!Q4 roadmap.pdf",
                "!brand-assets.zip",
            ]),
            Press("cmd-enter"),
        ],
    },
    // The inline image of the original stays in the quote of a forward,
    // as a part with its Content-ID. The editor shows it from a `data:` URL.
    Scene {
        name: "check-quote-image",
        steps: &[
            Open("receipt"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("For the expenses."),
            Expect("document.querySelector('[data-fax-quote] img[src^=\"data:image/png;base64,\"]') !== null"),
            Mail(&[
                "\r\nInline: logo.png <logo@cobalt.example.com> image/png",
                "src=\"cid:logo@cobalt.example.com\"",
                "\r\nAttachment: receipt-4471.pdf <> application/pdf 48000 bytes",
                "!data:image/png",
            ]),
            Press("cmd-enter"),
        ],
    },
    // Without the quote, the image of the original is not sent.
    Scene {
        name: "check-quote-image-removed",
        steps: &[
            Open("receipt"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("Only the receipt."),
            Script("fax.removeQuote()"),
            Mail(&["!Inline:", "!cid:logo", "\r\nAttachment: receipt-4471.pdf"]),
            Press("cmd-enter"),
        ],
    },
    // A dropped file never goes into the page, also not as its `file:`
    // URL. The app takes dropped files before the page sees them. This
    // checks the page rule for a drop that reaches it.
    Scene {
        name: "check-drop",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Script(
                "(() => { const d = document.getElementById('doc');\
                 const drop = (fill) => { const t = new DataTransfer(); fill(t);\
                 d.dispatchEvent(new DragEvent('drop', { dataTransfer: t, bubbles: true, cancelable: true })); };\
                 drop((t) => t.items.add(new File(['x'], 'fax-secret.txt', { type: 'text/plain' })));\
                 drop((t) => { t.setData('text/uri-list', 'file:///tmp/fax-secret.txt');\
                 t.setData('text/plain', 'file:///tmp/fax-secret.txt'); });\
                 drop((t) => t.setData('text/html', '<img src=\"file:///tmp/fax-secret.png\"><a href=\"file:///tmp/x\">link</a>'));\
                 drop((t) => t.setData('text/plain', 'dropped text')); })()",
            ),
            Expect(
                "(() => { const h = document.getElementById('doc').innerHTML;\
                 return (h.includes('dropped text') && !h.includes('file:') && !h.includes('fax-secret')\
                 && location.protocol !== 'file:') || h; })()",
            ),
        ],
    },
    // A hostile quote runs no script and loads no remote image. It is
    // closed, opens with its key, stays below the signature after cmd-shift-s,
    // and its control removes it.
    Scene {
        name: "check-quote",
        steps: &[
            Open("contract"),
            Script(HOSTILE_QUOTE),
            Expect(CLEAN),
            Expect(NO_REMOTE),
            Expect("document.querySelector('[data-fax-quote-content] img[data-fax-src]') !== null"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent === null"),
            Press("r"),
            Press("cmd-shift-o"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent !== null"),
            Expect("fax.output().quote.html.includes('<img src=\"https://example.com/pixel.png\" alt=\"pixel\"') \
                    || fax.output().quote.html"),
            Expect("fax.output().quote.text === 'Quoted text\\n\\npixela link' || fax.output().quote.text"),
            Expect(NO_REMOTE),
            Press("cmd-shift-s"),
            Expect("!document.querySelector('[data-fax-signature]') && !!document.querySelector('[data-fax-quote]')"),
            Script("document.querySelector('[data-fax-quote-remove]').dispatchEvent(\
                    new MouseEvent('mousedown', { bubbles: true, cancelable: true }))"),
            Expect("!document.querySelector('[data-fax-quote]') && fax.output().quote === null"),
        ],
    },
    // Real key events: text, cmd-b, an input rule, Enter, cmd-k with a
    // selection, and cmd-enter.
    Scene {
        name: "check-native-keys",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Native keys"),
            Press("tab"),
            Native("text:Typed with real "),
            Native("cmd-b"),
            Native("text:key events"),
            Native("cmd-b"),
            Native("text:. *Italic* via a rule"),
            Native("enter"),
            Native("text:Second line"),
            Native("shift-left"),
            Native("shift-left"),
            Native("shift-left"),
            Native("shift-left"),
            Native("cmd-k"),
            Type("https://example.com/line"),
            Press("enter"),
            Sends(
                "Typed with real **key events**. *Italic* via a rule\n\n\
                 Second [line](https://example.com/line)",
                Sig::Default,
            ),
            Native("cmd-enter"),
        ],
    },
    // Drafts: a save and an open give the same message, with each part.
    Scene {
        name: "check-draft-round-trip",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Round trip"),
            Press("tab"),
            Body(BODY),
            Save,
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!!document.querySelector('[data-fax-signature]')"),
            Sends(BODY, Sig::Default),
            Mail(&["To: maya.okafor@example.com\r\n", "Subject: Round trip\r\n", "!X-Fax-Draft"]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-draft-signature-edited",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Edited"),
            Press("tab"),
            Type("Back on Monday."),
            Script(CARET_IN_SIGNATURE),
            Type(" (away)"),
            Save,
            Press("escape"),
            OpenDraft("r-new-1"),
            Sends("Back on Monday.", Sig::Edited("Alex Morgan (away)")),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-draft-signature-removed",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Removed"),
            Press("tab"),
            Type("No signature."),
            Press("cmd-shift-s"),
            Save,
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("No signature.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // A signature that the user selected and deleted: a draft without
    // signature, as after cmd-shift-s.
    Scene {
        name: "check-draft-signature-deleted",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Deleted"),
            Press("tab"),
            Type("No signature."),
            Script("(() => { const r = document.createRange(); \
                    r.selectNodeContents(document.querySelector('[data-fax-signature]')); \
                    getSelection().removeAllRanges(); getSelection().addRange(r); })()"),
            Press("backspace"),
            Expect("!document.querySelector('[data-fax-signature]') || document.getElementById('doc').innerHTML"),
            Save,
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Expect("fax.output().signature === null"),
            Sends("No signature.", Sig::Removed),
            Press("cmd-enter"),
        ],
    },
    // The quote of a reply all: open after a save, and the headers of the answer.
    Scene {
        name: "check-draft-quote",
        steps: &[
            Open("contract"),
            Press("a"),
            Type("Agreed."),
            Press("cmd-shift-o"),
            Save,
            Press("escape"),
            OpenDraft("r-new-1"),
            Expect("document.querySelector('[data-fax-quote-content]').offsetParent !== null"),
            Expect("fax.output().quote.open === true"),
            Mail(&[
                "threadId: contract\r\n",
                "In-Reply-To: <contract-2@example.com>\r\n\
                 References: <contract-0@example.com> <contract-1@example.com> <contract-2@example.com>\r\n",
                "Subject: Re: Contract review before Friday\r\n",
                "<div dir=\"ltr\" class=\"gmail_attr\">On ",
                "!X-Fax-Draft",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A draft of Gmail web goes through the clean step of a paste.
    Scene {
        name: "check-draft-import",
        steps: &[
            Drafts,
            OpenDraft("r-budget"),
            Expect(NO_STYLES),
            Expect("!document.querySelector('#doc table') || document.getElementById('doc').innerHTML"),
            Expect("fax.output().text.includes('Q1') || fax.output().text"),
        ],
    },
    // A hostile draft of another app runs no script.
    Scene {
        name: "check-draft-hostile",
        steps: &[Drafts, OpenDraft("r-invoice"), Expect(CLEAN), Expect(NO_REMOTE)],
    },
    // Undo Send: Undo brings the message back with each part, and the send after
    // the hold has them.
    // A change of the From address: its signature replaces the one that the user
    // did not edit, also with none. The headers have the address and its Reply-To.
    Scene {
        name: "check-from",
        steps: &[
            Aliases,
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Workshop hours"),
            Press("tab"),
            Body(BODY),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Alex Morgan')"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Invoices and payments')"),
            Sends(BODY, Sig::Edited("Invoices and payments")),
            Mail(&[
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: lena.fischer@example.com\r\n",
                "!\r\nReply-To:",
                "!Alex Morgan",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A reply goes from the address that got the message, with its signature. A
    // signature that the user removed does not come back with another address.
    Scene {
        name: "check-from-reply",
        steps: &[
            Aliases,
            Open("invoice"),
            Press("r"),
            Type("Corrected invoice attached."),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Invoices and payments')"),
            Sends("Corrected invoice attached.", Sig::Edited("Invoices and payments")),
            Mail(&[
                "threadId: invoice\r\n",
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: Lena Fischer <lena.fischer@example.com>\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\n",
                "!\r\nReply-To:",
            ]),
            Press("cmd-enter"),
            Press("r"),
            Type("Hi"),
            Press("cmd-shift-s"),
            Press("cmd-shift-f"),
            Press("up"),
            Press("up"),
            Press("enter"),
            Expect("!document.querySelector('[data-fax-signature]')"),
            Sends("Hi", Sig::Removed),
            Mail(&["threadId: invoice\r\n", "From: Alex Morgan <alex.morgan@example.com>\r\n"]),
            Press("cmd-enter"),
        ],
    },
    // A scheduled reply goes as the draft in Gmail, in its thread, from the address
    // that got the message, without the header of Fax.
    Scene {
        name: "check-schedule",
        steps: &[
            Clock(0),
            Aliases,
            Open("invoice"),
            Press("r"),
            Type("Corrected invoice attached."),
            Native("cmd-shift-enter"),
            Press("enter"),
            Mail(&[
                "threadId: invoice\r\n",
                "From: Fernhill Billing <billing@example.com>\r\n",
                "To: Lena Fischer <lena.fischer@example.com>\r\n",
                "In-Reply-To: <invoice-0@example.com>\r\n",
                "!X-Fax-Draft",
            ]),
            Clock(22 * 3600 + 30 * 60),
        ],
    },
    // The mail view shows only the page that the app loaded. A mail cannot
    // navigate it, load a remote image or a style, or run script.
    Scene {
        name: "check-mail-view",
        steps: &[
            AllMail,
            Add(demo::hostile),
            Open("hostile"),
            Page(OWN_PAGE),
            Page("location.hash === '#m-hostile-0' || location.hash"),
            Page(
                "document.querySelector('meta[http-equiv=Content-Security-Policy]').content \
                 === \"default-src 'none'; style-src 'unsafe-inline'; img-src data:\"",
            ),
            Page("getComputedStyle(R.getElementById('csp')).color !== 'rgb(255, 0, 0)'"),
            Page("R.getElementById('remote').complete && R.getElementById('remote').naturalWidth === 0"),
            Page("R.getElementById('cid').src.startsWith('data:image/png') && R.getElementById('cid').naturalWidth > 0"),
            Page("document.title !== 'HIJACK'"),
            Click("#data-link"),
            Page(OWN_PAGE),
            Click("#blank-link"),
            Page(OWN_PAGE),
            Click("#file-link"),
            Page(OWN_PAGE),
            // A `fax:` control of the page goes to the app: the quote opens.
            Click("a.dots"),
            Page(
                "location.hash === '#q-hostile-0' && [...document.querySelectorAll('.html > div')] \
                 .some(div => div.shadowRoot.textContent.includes('Earlier text')) || location.hash",
            ),
            Page("document.title !== 'HIJACK'"),
        ],
    },
    // A page of 12.7 MB as a `data:` URL: a body of 3 MB and an inline image
    // of 4.9 MB.
    Scene {
        name: "check-mail-large",
        steps: &[
            AllMail,
            Add(demo::large),
            Open("large"),
            Page("location.href.length > 12000000 || location.href.length"),
            Page("location.hash === '#m-large-0' || location.hash"),
            Page("!!R.getElementById('end')"),
            Page(
                "[...R.querySelectorAll('img')].filter(i => i.src.startsWith('data:image/png') \
                 && i.complete && i.naturalWidth > 0).length === 1",
            ),
        ],
    },
    // A page that is too large for a `data:` URL: a body of 3 MB and four
    // inline images of 4.9 MB. It loads with `load_html`, at its top.
    Scene {
        name: "check-mail-huge",
        steps: &[
            AllMail,
            Add(demo::huge),
            Open("huge"),
            Page("location.href === 'about:blank' || location.href.slice(0, 40)"),
            Page("!!R.getElementById('end')"),
            Page(
                "[...R.querySelectorAll('img')].filter(i => i.src.startsWith('data:image/png') \
                 && i.complete && i.naturalWidth > 0).length === 4",
            ),
        ],
    },
    // A signature that the user edited stays with another From address.
    Scene {
        name: "check-from-signature",
        steps: &[
            Aliases,
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Workshop hours"),
            Press("tab"),
            Body(BODY),
            Script(CARET_IN_SIGNATURE),
            Type(" Jr"),
            Press("cmd-shift-f"),
            Press("down"),
            Press("enter"),
            Expect("document.querySelector('[data-fax-signature]').textContent.includes('Alex Morgan Jr')"),
            Sends(BODY, Sig::Edited("Alex Morgan Jr")),
            Mail(&["From: Fernhill Team <team@example.com>\r\n", "Reply-To: hello@example.com\r\n"]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-undo-send",
        steps: &[
            UndoSend(10),
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Held"),
            Press("tab"),
            Body(BODY),
            Press("cmd-enter"),
            Press("z"),
            Expect("!!document.querySelector('[data-fax-signature]')"),
            Sends(BODY, Sig::Default),
            Mail(&["To: maya.okafor@example.com\r\n", "Subject: Held\r\n", "!X-Fax-Draft"]),
            Press("cmd-enter"),
            Release,
        ],
    },
    // A reply in the hold: the send after the hold goes into the thread.
    Scene {
        name: "check-undo-send-reply",
        steps: &[
            UndoSend(5),
            Open("contract"),
            Press("r"),
            Type("Thanks, I will check."),
            Mail(&["threadId: contract\r\n", "Subject: Re: Contract review before Friday\r\n", "In-Reply-To: <contract-2@example.com>\r\n"]),
            Press("cmd-enter"),
            Release,
        ],
    },
];

pub fn find(name: &str) -> Option<&'static Scene> {
    SCENES
        .iter()
        .chain(CHECKS)
        .find(|scene| scene.name == name)
}

/// Time for a frame between two steps. Focus changes need a frame before
/// the next keys reach the new field.
const STEP_PAUSE: Duration = Duration::from_millis(150);
/// Time for the web view to load the mail and for the last frame to draw.
const SETTLE: Duration = Duration::from_millis(1500);
/// Time between two frames of a capture while it settles.
const FRAME: Duration = Duration::from_millis(100);

impl Fax {
    /// The app with the fixture data. It makes no network calls and reads
    /// no credentials. A Gmail call fails with a status message.
    pub fn demo(
        scene: &'static Scene,
        screenshot: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before the first editor opens. See `editor::keep_painting`.
        if screenshot.is_some() {
            editor::set_capture();
        }
        let mut fax = Fax::new(Err("Demo mode".into()), None, window, cx);
        let fixture = demo::fixture();
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.me = demo::ME.into();
        fax.me_name = demo::NAME.into();
        fax.set_labels(fixture.labels);
        fax.threads = fixture
            .threads
            .iter()
            .filter(|thread| in_view(thread, &INBOX.into()))
            .cloned()
            .collect();
        fax.listed = fax
            .threads
            .iter()
            .map(|t| crate::gmail::ThreadRef {
                id: t.id.clone(),
                history_id: String::new(),
            })
            .collect();
        // A view change filters the fixture, and the triage comes from the cache.
        for thread in &fax.threads {
            if let Some(triage) = fixture.triage.get(&thread.id) {
                fax.cache.insert(&thread.id, &thread.last().id, *triage);
            }
        }
        fax.fixture = Some(fixture.threads);
        fax.triage = fixture.triage;
        fax.contacts = Rc::new(fixture.contacts.into());
        fax.set_signature(Some(demo::SIGNATURE.into()), cx);
        // Drafts stay in memory. The step `Drafts` adds those of the fixture.
        fax.demo_drafts(false, cx);
        fax.status = "Demo data".into();
        fax.setup.demo_key = Some(crate::config::KeySource::Keychain);

        let progress = Arc::new(AtomicUsize::new(0));
        if screenshot.is_some() {
            watchdog(scene, progress.clone());
        }
        cx.spawn_in(window, async move |this, cx| {
            // A capture draws its frames itself: see `draw`.
            let view = match screenshot {
                Some(_) => Some(cx.update(|window, _| hide(window).and(ns_view(window)))??),
                None => None,
            };
            // After each frame: stop at once when the capture has the focus.
            let draw = || {
                if let Some(view) = view {
                    draw(view);
                    crate::focus_guard::check(view, progress.load(Ordering::Relaxed));
                }
            };
            draw();
            let checks = Checks::default();
            let mut reported = false;
            for (index, step) in scene.steps.iter().enumerate() {
                cx.background_executor().timer(STEP_PAUSE).await;
                // The page of an editor takes keys only when it is ready.
                while this.read_with(cx, |fax, cx| active(fax, cx).read(cx).loading())? {
                    cx.background_executor().timer(FRAME).await;
                    draw();
                }
                let load_time = this.read_with(cx, |fax, cx| {
                    let compose = fax.compose.as_ref()?;
                    compose.view.read(cx).editor().read(cx).load_time()
                })?;
                if let (Some(time), false, true) = (load_time, reported, view.is_some()) {
                    eprintln!("{}: body ready {} ms after the composer opened", scene.name, time.as_millis());
                    reported = true;
                }
                progress.fetch_add(1, Ordering::Relaxed);
                match step {
                    // Outside of all GPUI updates, as AppKit sends it.
                    Native(spec) => {
                        if let Some(view) = view {
                            native(view, spec)?;
                        }
                    }
                    Expect(script) => {
                        if let Some(result) = expect(&this, script, &draw, cx).await?
                            && result != "true"
                        {
                            checks.fail(format!("step {}: `{script}` gave {result}", index + 1));
                        }
                    }
                    Click(selector) => this.read_with(cx, |fax, cx| {
                        let script = format!(
                            "{{ const R = document.querySelector('.html > div')?.shadowRoot; \
                             (R?.querySelector('{selector}') ?? document.querySelector('{selector}')).click(); }}"
                        );
                        if let Some(web) = &fax.web {
                            web.read(cx).raw().evaluate_script(&script).ok();
                        }
                    })?,
                    Page(script) => {
                        if let Some(result) = page(&this, script, &draw, cx).await?
                            && result != "true"
                        {
                            checks.fail(format!("step {}: `{script}` gave {result}", index + 1));
                        }
                    }
                    // A composer that closes saves first. The draft opens after a request.
                    OpenDraft(_) => {
                        while this.read_with(cx, |fax, _| fax.compose.is_some())? {
                            cx.background_executor().timer(FRAME).await;
                            draw();
                        }
                        cx.update(|window, cx| play(&this, step, &checks, window, cx))??;
                        while this.read_with(cx, |fax, _| fax.compose.is_none())? {
                            cx.background_executor().timer(FRAME).await;
                            draw();
                        }
                    }
                    // Outside of a `Fax` update: a key event can update `Fax`.
                    step => cx.update(|window, cx| play(&this, step, &checks, window, cx))??,
                }
                draw();
            }
            let Some(path) = screenshot else {
                return anyhow::Ok(());
            };
            // Draw while the web view and the async work settle.
            for _ in 0..SETTLE.as_millis() / FRAME.as_millis() {
                cx.background_executor().timer(FRAME).await;
                draw();
            }
            progress.fetch_add(1, Ordering::Relaxed);
            let captured = this.update_in(cx, |_, window, _| capture(window, &path))?;
            let outbox = this.read_with(cx, |fax, _| fax.outbox.clone())?;
            let failures = checks.finish(&outbox);
            for failure in &failures {
                eprintln!("{}: check failed: {failure}", scene.name);
            }
            match captured {
                Ok(()) => std::process::exit(if failures.is_empty() { 0 } else { 1 }),
                Err(error) => {
                    eprintln!("screenshot {}: {error}", path.display());
                    std::process::exit(1)
                }
            }
        })
        .detach();
        fax
    }
}

/// Exit with an error when the scene does not finish in time. It runs on
/// its own thread, so it also works when the main thread hangs.
fn watchdog(scene: &'static Scene, progress: Arc<AtomicUsize>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        let done = progress.load(Ordering::Relaxed);
        let phase = match done.checked_sub(1) {
            None => "the start".to_string(),
            Some(step) if step < scene.steps.len() => format!("step {}", step + 1),
            Some(_) => "the capture".to_string(),
        };
        eprintln!("scene {} hung at {phase}", scene.name);
        std::process::exit(1);
    });
}

impl Fax {
    /// A sync of the open view that has the data of its first `shown` threads. It
    /// sends no requests, so the other rows stay as loading rows.
    fn show_loading(&mut self, shown: usize, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.sync(cx);
        let shown = shown.min(self.threads.len());
        self.threads.truncate(shown);
        self.next_run += 1;
        self.run = Some(super::Run {
            id: self.next_run,
            source: self.loaded.clone(),
            page: None,
            size: self.listed.len(),
            fill: false,
            next: None,
            started: std::time::Instant::now(),
            tally: Arc::default(),
            wanted: Some(Vec::new()),
            listed: self.listed.len(),
            fetched: shown,
            limits: 0,
            _hold: gmail.hold(),
        });
        self.set_status("Syncing…", cx);
    }
}

impl Fax {
    fn show_older(&mut self, count: usize, cx: &mut Context<Self>) {
        let Some(fixture) = &mut self.fixture else {
            return;
        };
        fixture.extend(demo::older(count));
        let inbox: Vec<&crate::gmail::Thread> = fixture
            .iter()
            .filter(|thread| in_view(thread, &INBOX.into()))
            .take(crate::gmail::PAGE_SIZE)
            .collect();
        for thread in inbox {
            if self.cache.get(&thread.id, &thread.last().id).is_none() {
                let triage = crate::jev::Triage {
                    action: 0.1,
                    category: crate::jev::Category::Update,
                };
                self.cache.insert(&thread.id, &thread.last().id, triage);
            }
        }
        self.sync(cx);
    }

    /// A run that lists the next page. It sends no request, so the loading rows stay.
    fn show_more(&mut self, cx: &mut Context<Self>) {
        self.start_run(Some("demo".into()), crate::gmail::PAGE_SIZE, cx);
        self.set_status("Loading older threads…", cx);
        self.list.scroll_to_end();
    }

    /// A sync of the open view whose list fails with `error`.
    fn show_failure(&mut self, error: &str, cx: &mut Context<Self>) {
        self.start_run(None, crate::gmail::PAGE_SIZE, cx);
        self.run_failed(anyhow::anyhow!(error.to_string()), cx);
    }
}

fn play(
    this: &WeakEntity<Fax>,
    step: &Step,
    checks: &Checks,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let editor = this.read_with(cx, active)?;
    // A capture window never has the keyboard, so keys for the page go in
    // through the key handler of the editor script.
    let page = editor.read(cx).page_focused(window);
    match step {
        Open(id) => this.update(cx, |fax, cx| fax.select(id, window, cx))?,
        Press(key) if page => {
            // AppKit gives a key with Command to GPUI first, and the keys
            // that GPUI does not use to the page.
            let keystroke = Keystroke::parse(key).expect("a scene key is valid");
            if !(keystroke.modifiers.platform && window.dispatch_keystroke(keystroke, cx)) {
                let (mods, key) = key.rsplit_once('-').unwrap_or(("", key));
                let script = format!("fax.key({}, {})", js(mods), js(key));
                editor.update(cx, |editor, cx| editor.script(&script, cx));
            }
        }
        Type(text) if page => {
            let script = format!("fax.typeText({})", js(text));
            editor.update(cx, |editor, cx| editor.script(&script, cx));
        }
        Press(key) => {
            let keystroke = Keystroke::parse(key).expect("a scene key is valid");
            window.dispatch_keystroke(keystroke, cx);
        }
        Type(text) => {
            for character in text.chars() {
                let text = character.to_string();
                let mut keystroke = Keystroke::parse_with_os(&text, cx.platform_info().os)
                    .expect("a character is a valid keystroke");
                keystroke.key_char = Some(text);
                window.dispatch_keystroke(keystroke, cx);
            }
        }
        Body(markdown) => editor.update(cx, |editor, cx| editor.set_body(markdown, window, cx)),
        Scroll(fraction) => editor.update(cx, |editor, cx| {
            editor.script(&format!("fax.scroll({fraction})"), cx)
        }),
        Hover(id) => this.update(cx, |fax, cx| {
            fax.hovered = Some(id.to_string());
            cx.notify();
        })?,
        View(id) => this.update(cx, |fax, cx| {
            let view = match *id {
                "SCHEDULED" => super::View::Scheduled,
                id => super::View::Label(id.to_string()),
            };
            fax.set_view(view, cx)
        })?,
        Loading(shown) => this.update(cx, |fax, cx| fax.show_loading(*shown, cx))?,
        AllMail => this.update(cx, |fax, cx| fax.set_view(super::View::All, cx))?,
        Filters => this.update(cx, |fax, cx| {
            fax.demo_smart_filters(cx);
            cx.notify();
        })?,
        Filter(id) => this.update(cx, |fax, cx| fax.set_view(super::View::Smart(*id), cx))?,
        Older(count) => this.update(cx, |fax, cx| fax.show_older(*count, cx))?,
        Add(thread) => this.update(cx, |fax, cx| {
            if let Some(fixture) = &mut fax.fixture {
                fixture.push(thread());
            }
            fax.sync(cx);
        })?,
        ListEnd => this.update(cx, |fax, cx| {
            fax.list.scroll_to_end();
            cx.notify();
        })?,
        More => this.update(cx, |fax, cx| fax.show_more(cx))?,
        Fail(error) => this.update(cx, |fax, cx| fax.show_failure(error, cx))?,
        Signature(html) => this.update(cx, |fax, cx| fax.set_signature(html.map(Into::into), cx))?,
        Script(script) => editor.update(cx, |editor, cx| editor.script(script, cx)),
        Sends(body, sig) => checks.expect(&editor, body, *sig, cx),
        Link(path) => this.update(cx, |fax, cx| {
            let url = format!("fax:{}/{path}", fax.files.token);
            fax.mail_link(&url, window, cx);
            fax.fold_link(&url, cx);
        })?,
        Mail(texts) => {
            let next = this.read_with(cx, |fax, _| fax.outbox.len())?;
            checks.mails.borrow_mut().push((next, texts));
        }
        Busy(name) => this.update(cx, |fax, cx| match &fax.compose {
            Some(compose) => compose.view.update(cx, |composer, cx| {
                let source = crate::attach::Source::Loading {
                    message: "demo".into(),
                    part: (*name).into(),
                };
                composer.file_list().show(name, source);
                cx.notify();
            }),
            None => fax.show_busy(name, cx),
        })?,
        Attach(name, size) => this.update(cx, |fax, cx| {
            let file = crate::attach::Attached::bytes(
                name,
                crate::mime::type_of(name),
                demo::file_bytes(*size),
            );
            match &fax.compose {
                Some(compose) => compose
                    .view
                    .update(cx, |composer, cx| composer.add_files(vec![file], cx)),
                None => {
                    fax.reply_files.add(vec![file], cx);
                    cx.notify();
                }
            }
        })?,
        Fails(name) => this.update(cx, |fax, cx| {
            if let Some(compose) = &fax.compose {
                compose.view.update(cx, |composer, cx| {
                    let source = crate::attach::Source::Failed("demo".into());
                    composer.file_list().show(name, source);
                    cx.notify();
                });
            }
        })?,
        Drafts => this.update(cx, |fax, cx| fax.demo_drafts(true, cx))?,
        OpenDraft(id) => this.update(cx, |fax, cx| fax.open_draft(Some((*id).into()), None, window, cx))?,
        Save => this.update(cx, |fax, cx| fax.save_now(cx))?,
        SaveError(error) => this.update(cx, |fax, _| fax.demo_save_error(*error))?,
        Elsewhere(gone) => this.update(cx, |fax, _| fax.demo_draft_elsewhere(*gone))?,
        Setup => this.update(cx, |fax, cx| {
            fax.gmail = None;
            fax.config = Err("No Google OAuth client".into());
            fax.open_setup(window, cx);
        })?,
        JevOff => this.update(cx, |fax, cx| {
            fax.setup.demo_key = None;
            cx.notify();
        })?,
        Sync(kind) => this.update(cx, |fax, cx| {
            fax.demo_sync(kind, cx);
            cx.notify();
        })?,
        Profile(name, me) => this.update(cx, |fax, cx| {
            fax.me_name = name.to_string();
            fax.me = me.to_string();
            cx.notify();
        })?,
        Photo => this.update(cx, |fax, cx| {
            fax.photo = Some(Arc::new(demo::photo()));
            cx.notify();
        })?,
        Update(state) => this.update(cx, |fax, cx| fax.demo_update(state, cx))?,
        Aliases => this.update(cx, |fax, cx| {
            let billing = |thread: &mut crate::gmail::Thread| {
                if thread.id == "invoice" {
                    thread.messages[0].to = "Fernhill Billing <billing@example.com>".into();
                }
            };
            fax.threads.iter_mut().for_each(billing);
            fax.fixture.iter_mut().flatten().for_each(billing);
            fax.set_aliases(demo::aliases(), cx);
        })?,
        UndoSend(seconds) => this.update(cx, |fax, _| fax.drafts.undo_send = *seconds)?,
        Release => this.update(cx, |fax, cx| fax.release_holds(cx))?,
        Unsent(count) => this.update(cx, |fax, cx| {
            for n in 0..*count {
                fax.drafts.held.add(&format!("r-held-{n}"), 0);
            }
            fax.unsent_at_start(cx);
        })?,
        SetupFile(text) => this.update(cx, |fax, cx| fax.import_text(text, window, cx))?,
        Wide => window.resize(size(px(1720.), px(900.))),
        Clock(seconds) => this.update(cx, |fax, cx| fax.demo_clock(*seconds, cx))?,
        Scheduled => this.update(cx, |fax, cx| fax.demo_scheduled(cx))?,
        Changes(id) => this.update(cx, |fax, _| fax.demo_change_draft(id))?,
        Native(_) | Expect(_) | Page(_) | Click(_) => unreachable!("the scene loop plays it"),
    }
    Ok(())
}

/// The editor of the composer, or else the reply box.
fn active(fax: &Fax, cx: &App) -> Entity<Editor> {
    match &fax.compose {
        Some(compose) => compose.view.read(cx).editor().clone(),
        None => fax.reply.clone(),
    }
}

fn js(s: &str) -> String {
    editor::js_string(s)
}

/// Send a key down and a key up as `NSApplication` does for the key
/// window: first `performKeyEquivalent:` for a key with Command, then
/// `sendEvent:`. The first responder gets it, also when it is a web view.
fn native(view: *mut objc2::runtime::AnyObject, spec: &str) -> Result<()> {
    // SAFETY: the live view of the window, on the main thread.
    let ns_window: *mut objc2::runtime::AnyObject = unsafe { objc2::msg_send![view, window] };
    match spec.strip_prefix("text:") {
        Some(text) => {
            for c in text.chars() {
                native_key(ns_window, "", &c.to_string())?;
            }
        }
        None => {
            let (mods, key) = spec.rsplit_once('-').unwrap_or(("", spec));
            native_key(ns_window, mods, key)?;
        }
    }
    Ok(())
}

fn native_key(ns_window: *mut objc2::runtime::AnyObject, mods: &str, key: &str) -> Result<()> {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{Encode, Encoding, class, msg_send};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint(f64, f64);
    // SAFETY: the layout of `CGPoint`.
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    /// `NSEventModifierFlagCommand` and `NSEventModifierFlagShift`.
    const COMMAND: usize = 1 << 20;
    const SHIFT: usize = 1 << 17;
    /// `NSEventTypeKeyDown` and `NSEventTypeKeyUp`.
    const KEY_DOWN: usize = 10;
    const KEY_UP: usize = 11;
    let (characters, code): (&str, u16) = match key {
        "enter" => ("\r", 36),
        "escape" => ("\u{1b}", 53),
        "tab" => ("\t", 48),
        "b" => ("b", 11),
        "i" => ("i", 34),
        "k" => ("k", 40),
        // NSLeftArrowFunctionKey and NSRightArrowFunctionKey.
        "left" => ("\u{f702}", 123),
        "right" => ("\u{f703}", 124),
        key => (key, 0),
    };
    let mut flags = 0;
    if mods.contains("cmd") {
        flags |= COMMAND;
    }
    if mods.contains("shift") {
        flags |= SHIFT;
    }
    let string = |s: &str| -> *mut AnyObject {
        let s = std::ffi::CString::new(s).expect("no NUL in a key");
        // SAFETY: a new autoreleased `NSString`, on the main thread.
        unsafe { msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()] }
    };
    // SAFETY: AppKit calls on the live window, on the main thread.
    unsafe {
        let number: isize = msg_send![ns_window, windowNumber];
        for kind in [KEY_DOWN, KEY_UP] {
            let event: *mut AnyObject = msg_send![class!(NSEvent),
                keyEventWithType: kind,
                location: CGPoint(0., 0.),
                modifierFlags: flags,
                timestamp: 0f64,
                windowNumber: number,
                context: std::ptr::null_mut::<AnyObject>(),
                characters: string(characters),
                charactersIgnoringModifiers: string(characters),
                isARepeat: false,
                keyCode: code];
            anyhow::ensure!(!event.is_null(), "AppKit gave no key event");
            let handled: Bool = if kind == KEY_DOWN && flags & COMMAND != 0 {
                msg_send![ns_window, performKeyEquivalent: event]
            } else {
                Bool::NO
            };
            if !handled.as_bool() {
                let _: () = msg_send![ns_window, sendEvent: event];
            }
        }
    }
    Ok(())
}

/// Run `script` in the open editor and wait for its result. `None` without
/// a page, such as in headless tests.
async fn expect(
    this: &WeakEntity<Fax>,
    script: &str,
    draw: &impl Fn(),
    cx: &mut AsyncWindowContext,
) -> Result<Option<String>> {
    let result = Arc::new(Mutex::new(None));
    let started = this.read_with(cx, |fax, cx| {
        let result = result.clone();
        active(fax, cx)
            .read(cx)
            .check(script, move |value| *result.lock().unwrap() = Some(value), cx)
    })?;
    if started.is_none() {
        return Ok(None);
    }
    let start = Instant::now();
    loop {
        if let Some(value) = result.lock().unwrap().take() {
            return Ok(Some(value));
        }
        if start.elapsed() > Duration::from_secs(5) {
            return Ok(Some("no result".into()));
        }
        cx.background_executor().timer(FRAME).await;
        draw();
    }
}

/// Evaluate `script` in the mail view until it gives `true`, and then for one
/// second more. The result is `true`, the first other result after a `true`,
/// or the last result after five seconds. `None` without a mail view.
async fn page(
    this: &WeakEntity<Fax>,
    script: &str,
    draw: &impl Fn(),
    cx: &mut AsyncWindowContext,
) -> Result<Option<String>> {
    let script = format!(
        "(() => {{ const R = document.querySelector('.html > div')?.shadowRoot; return ({script}); }})()"
    );
    let start = Instant::now();
    let mut held: Option<Instant> = None;
    let mut last;
    loop {
        let result = Arc::new(Mutex::new(None));
        let started = this.read_with(cx, |fax, cx| {
            let result = result.clone();
            let web = fax.web.as_ref()?;
            web.read(cx)
                .raw()
                .evaluate_script_with_callback(&script, move |value| {
                    *result.lock().unwrap() = Some(value)
                })
                .ok()
        })?;
        if started.is_none() {
            return Ok(None);
        }
        // A page that loads can drop a script. Then the next one goes.
        let asked = Instant::now();
        last = "no result".into();
        while asked.elapsed() < Duration::from_secs(1) {
            if let Some(value) = result.lock().unwrap().take() {
                last = value;
                break;
            }
            cx.background_executor().timer(FRAME).await;
            draw();
        }
        match (last == "true", held) {
            (true, None) => held = Some(Instant::now()),
            (true, Some(since)) if since.elapsed() > Duration::from_secs(1) => {
                return Ok(Some(last));
            }
            (false, Some(_)) => return Ok(Some(last)),
            (false, None) if start.elapsed() > Duration::from_secs(5) => return Ok(Some(last)),
            _ => {}
        }
        cx.background_executor().timer(FRAME).await;
        draw();
    }
}

/// The failed checks of a scene, and the sends that it waits for.
#[derive(Default)]
struct Checks {
    failures: RefCell<Vec<String>>,
    sends: RefCell<Vec<Send>>,
    /// The index in the outbox of each message that a `Mail` step waits
    /// for, and its texts.
    mails: RefCell<Vec<(usize, &'static [&'static str])>>,
}

struct Send {
    body: &'static str,
    sig: Sig,
    got: Rc<RefCell<Option<Parts>>>,
    _output: Subscription,
}

impl Checks {
    fn fail(&self, failure: String) {
        self.failures.borrow_mut().push(failure);
    }

    fn expect(&self, editor: &Entity<Editor>, body: &'static str, sig: Sig, cx: &mut App) {
        let got: Rc<RefCell<Option<Parts>>> = Rc::default();
        let output = cx.subscribe(editor, {
            let got = got.clone();
            move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(parts) = event {
                    got.borrow_mut().get_or_insert_with(|| parts.clone());
                }
            }
        });
        self.sends.borrow_mut().push(Send {
            body,
            sig,
            got,
            _output: output,
        });
    }

    /// Compare each send with the parts of `markdown.rs` and `signature.rs`,
    /// and each message of the outbox with its `Mail` step.
    fn finish(&self, outbox: &[String]) -> Vec<String> {
        for (index, texts) in self.mails.take() {
            let Some(mail) = outbox.get(index) else {
                self.fail(format!("no message {} was sent", index + 1));
                continue;
            };
            for text in texts {
                let found = match text.strip_prefix('!') {
                    Some(absent) => !mail.contains(absent),
                    None => mail.contains(text),
                };
                if !found {
                    self.fail(format!("message {}: {text:?} fails in {mail:?}", index + 1));
                }
            }
        }
        for send in self.sends.take() {
            let Some(got) = send.got.take() else {
                self.fail(format!("no send for {:?}", send.body));
                continue;
            };
            let mut want = Parts {
                text: markdown::to_text(send.body),
                html: markdown::to_html(send.body),
                empty: send.body.trim().is_empty(),
                quote: None,
                open: false,
            };
            let (mut text, mut html) = (got.text.as_str(), got.html.as_str());
            match send.sig {
                Sig::Default => signature::append(
                    &mut want,
                    &signature::to_text(demo::SIGNATURE),
                    demo::SIGNATURE,
                ),
                Sig::Removed => {}
                Sig::Edited(edit) => {
                    let (Some((t, sig_text)), Some((h, sig_html))) =
                        (text.split_once("\n\n-- \n"), html.split_once(crate::drafts::SIGNATURE_START))
                    else {
                        self.fail(format!("no signature in {got:?}"));
                        continue;
                    };
                    if !sig_text.contains(edit) || !sig_html.contains(edit) {
                        self.fail(format!("no {edit:?} in the signature: {sig_text:?} {sig_html:?}"));
                    }
                    (text, html) = (t, h);
                }
            }
            if text != want.text || html != want.html || got.empty != want.empty {
                self.fail(format!(
                    "the parts differ.\n  text: {text:?}\n  want: {:?}\n  html: {html:?}\n  want: {:?}",
                    want.text, want.html
                ));
            }
        }
        self.failures.take()
    }
}

fn ns_view(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("not an AppKit window");
    };
    Ok(handle.ns_view.as_ptr().cast())
}

pub(crate) fn ns_window(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
    let view = ns_view(window)?;
    // SAFETY: the live view of this window, on the main thread.
    Ok(unsafe { objc2::msg_send![view, window] })
}

/// Put the window outside all displays, before it is shown. The capture
/// shows nothing on the screen, and the window server still keeps the
/// pixels of the window. `main.rs` opens the window hidden and without focus.
fn hide(window: &Window) -> Result<()> {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{Encode, Encoding, ffi, msg_send, sel};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect([f64; 4]);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint(f64, f64);
    // SAFETY: the layout of `CGPoint`.
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    /// AppKit moves a titled window back onto a display. This keeps the
    /// frame as the app sets it.
    extern "C-unwind" fn keep_frame(_: &AnyObject, _: Sel, frame: Rect, _: *mut AnyObject) -> Rect {
        frame
    }

    let ns_window = ns_window(window)?;
    // SAFETY: AppKit and runtime calls on the live window, on the main
    // thread. The method has the signature of `constrainFrameRect:toScreen:`.
    // Only a capture process changes the class, and it exits after the capture.
    unsafe {
        let class = ffi::object_getClass(ns_window).cast_mut();
        let keep_frame: Imp = std::mem::transmute(
            keep_frame as extern "C-unwind" fn(&AnyObject, Sel, Rect, *mut AnyObject) -> Rect,
        );
        ffi::class_replaceMethod(
            class,
            sel!(constrainFrameRect:toScreen:),
            keep_frame,
            c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@".as_ptr(),
        );
        let _: () = msg_send![ns_window, setFrameOrigin: CGPoint(-30000., -30000.)];
        let _: () = msg_send![ns_window, orderFrontRegardless];
    }
    Ok(())
}

/// Draw a frame now. GPUI draws on the display link only while macOS counts
/// the window as visible, and a window outside all displays is not visible.
/// GPUI's `displayLayer:` draws at any time. The frame also registers the
/// input handler that typed keys need. Call it outside of an app update:
/// GPUI updates the app to draw.
fn draw(view: *mut objc2::runtime::AnyObject) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    // SAFETY: GPUI's own handler on its live view, on the main thread. It
    // does not read the layer argument.
    unsafe {
        let _: () = msg_send![view, displayLayer: std::ptr::null_mut::<AnyObject>()];
    }
}

/// Write the window, as the window server shows it, to a PNG file. macOS
/// lets a process capture its own windows without the Screen Recording
/// permission. The image includes the web view and the traffic lights.
fn capture(window: &Window, path: &Path) -> Result<()> {
    use std::ffi::c_void;

    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    #[repr(C)]
    struct CGRect([f64; 4]);
    /// `kCGWindowListOptionIncludingWindow`.
    const ONE_WINDOW: u32 = 1 << 3;
    /// `kCGWindowImageBoundsIgnoreFraming`: no shadow.
    const NO_SHADOW: u32 = 1 << 0;
    /// `NSBitmapImageFileTypePNG`.
    const PNG: usize = 4;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        // Deprecated since macOS 14, but it still works for the own window.
        fn CGWindowListCreateImage(
            bounds: CGRect,
            list: u32,
            window: u32,
            image: u32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
    }

    let ns_window = ns_window(window)?;
    // SAFETY: AppKit and Core Graphics calls on the live window, on the
    // main thread. Null results are checked.
    unsafe {
        let number: isize = msg_send![ns_window, windowNumber];
        // `CGRectNull`: the bounds of the window.
        let null = CGRect([f64::INFINITY, f64::INFINITY, 0., 0.]);
        let image = CGWindowListCreateImage(null, ONE_WINDOW, number as u32, NO_SHADOW);
        anyhow::ensure!(!image.is_null(), "macOS gave no image of window {number}");
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: *mut AnyObject = msg_send![rep, initWithCGImage: image];
        CGImageRelease(image);
        let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
        let data: *mut AnyObject =
            msg_send![rep, representationUsingType: PNG, properties: properties];
        anyhow::ensure!(!data.is_null(), "the image has no PNG form");
        let length: usize = msg_send![data, length];
        let bytes: *const u8 = msg_send![data, bytes];
        std::fs::write(path, std::slice::from_raw_parts(bytes, length))?;
        let _: () = msg_send![rep, release];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // No `use super::*`: see the tests of `ui.rs`.
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions,
    };

    use super::{CHECKS, SCENES};
    use crate::ui::Fax;
    use crate::theme;

    const IDS: [&str; 5] = [
        "compose-send",
        "compose-show-cc",
        "compose-suggestion-list",
        "compose-discard",
        "reply-editor",
    ];

    #[gpui_kit::test]
    fn plays_each_scene(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
        });
        for scene in SCENES.iter().chain(CHECKS) {
            let (window, fax) = cx.update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Fax::demo(scene, None, window, cx))
                })
                .unwrap()
            });
            // Time for each step to play, so that the scene ends before
            // the next one starts.
            for _ in 0..scene.steps.len() * 2 + 10 {
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
                cx.update_window(window, |_, window, _| window.refresh())
                    .ok();
            }
            let shown: Vec<&str> = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    IDS.into_iter()
                        .filter(|id| window.try_find(SharedString::from(*id)).is_some())
                        .collect()
                })
                .unwrap();
            let (selected, reply) = cx.read(|cx| {
                let fax = fax.read(cx);
                (fax.selected.clone(), !fax.reply.read(cx).is_empty(cx))
            });
            eprintln!(
                "{}: selected {selected:?}, reply {reply}, shown {shown:?}",
                scene.name
            );
            // A window that stays open keeps its timers, and each later
            // scene runs them too.
            cx.update_window(window, |_, window, _| window.remove_window())
                .unwrap();
        }
    }
}
