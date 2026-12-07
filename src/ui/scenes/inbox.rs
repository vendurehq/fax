//! The inbox and an open thread: rows, thread actions, notices and the list
//! while a sync loads its threads.

use super::*;

/// Show the hover actions of the row of this thread. A capture has no pointer.
struct Hover(&'static str);

impl Act for Hover {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.hovered = Some(self.0.to_string());
        cx.notify();
    }
}

/// Open an inbox view of one group, as a click in the sidebar does.
struct Section(crate::ui::View);

impl Act for Section {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_view(self.0.clone(), cx);
    }
}

/// Show the open view as a sync shows it while the threads load: the first
/// rows of its list have data, and the other rows load. It sends no
/// requests, so the other rows stay as loading rows.
struct Loading(usize);

impl Act for Loading {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let Some(gmail) = fax.gmail.clone() else {
            return;
        };
        fax.sync(cx);
        let shown = self.0.min(fax.threads.len());
        fax.threads.truncate(shown);
        fax.next_run += 1;
        fax.run = Some(crate::ui::Run {
            id: fax.next_run,
            source: fax.loaded.clone(),
            page: None,
            size: fax.listed.len(),
            fill: false,
            next: None,
            started: std::time::Instant::now(),
            tally: Arc::default(),
            wanted: Some(Vec::new()),
            listed: fax.listed.len(),
            fetched: shown,
            limits: 0,
            ticket: fax.ticket(),
            history: Default::default(),
            _hold: gmail.hold(),
        });
        fax.set_status("Syncing…", cx);
    }
}

/// Archive each inbox thread of the fixture, as in another client, then sync:
/// the sync ends with no inbox thread.
struct Zero;

impl Act for Zero {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for thread in fax.fixture.iter_mut().flatten() {
            for message in &mut thread.messages {
                message.label_ids.retain(|label| label != INBOX);
            }
        }
        fax.sync(cx);
    }
}

/// Make the window 1720 × 900 points, so that the detail pane is wider
/// than the mail column. Use it as the first step.
struct Wide;

impl Act for Wide {
    fn play(&self, _: &mut Fax, window: &mut Window, _: &mut Context<Fax>) {
        window.resize(size(px(1720.), px(900.)));
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "inbox",
        about: "The inbox with both sections, no thread open",
        steps: &[],
    },
    Scene {
        name: "thread",
        about: "An HTML mail open, without the reply box",
        steps: &[Open("weekly")],
    },
    Scene {
        name: "thread-text",
        about: "A plain-text thread with three messages open, without the reply box",
        steps: &[Open("contract")],
    },
    Scene {
        name: "thread-group",
        about: "A mail from a Google group: the name of the sender starts with a quote, and the avatar shows the first letter",
        steps: &[Open("standup")],
    },
    Scene {
        name: "thread-wide",
        about: "The HTML mail open in a window of 1720 × 900 points, with text in the reply box: the parts of the thread view have the same edges",
        steps: &[Do(&Wide), Open("weekly"), Press("r"), Type("Thanks, I will read it tonight.")],
    },
    Scene {
        name: "thread-actions",
        about: "An open thread, with the action buttons in its header",
        steps: &[Open("contract")],
    },
    Scene {
        name: "row-hover",
        about: "The hover actions of one row, with another thread open",
        steps: &[Open("roadmap"), Do(&Hover("standup"))],
    },
    Scene {
        name: "view-action",
        about: "The Action required view: the count is in the header of the list, and no section row repeats the title",
        steps: &[Do(&Section(crate::ui::View::Action))],
    },
    Scene {
        name: "view-rest",
        about: "The Everything else view: the count is in the header of the list, and no section row repeats the title",
        steps: &[Do(&Section(crate::ui::View::Rest))],
    },
    Scene {
        name: "view-category",
        about: "The Notification category view: the count is in the header of the list, and no section row repeats the title",
        steps: &[Do(&Section(crate::ui::View::Category(crate::jev::Category::Notification)))],
    },
    Scene {
        name: "row-hover-attachment",
        about: "The hover actions of a row with a paperclip: they replace the date and the paperclip on one line",
        steps: &[Open("roadmap"), Do(&Hover("invoice"))],
    },
    Scene {
        name: "row-hover-attachment-select",
        about: "The hover actions of a row with a paperclip while rows are selected: the checkboxes show",
        steps: &[Open("contract"), Press("x"), Do(&Hover("invoice"))],
    },
    Scene {
        name: "star",
        about: "A thread starred with `s`: the star in its row and in the header, and the notice with Undo",
        steps: &[Open("contract"), Press("s")],
    },
    Scene {
        name: "notice",
        about: "A thread archived with `e`. The next thread is open, and the notice shows",
        steps: &[Open("roadmap"), Press("e")],
    },
    Scene {
        name: "trash",
        about: "A thread deleted with `#`, then the Trash view with that thread open",
        steps: &[Open("invoice"), Press("#"), View("TRASH"), Open("invoice")],
    },
    Scene {
        name: "spam",
        about: "The Spam view with a spam thread open",
        steps: &[View("SPAM"), Open("prize")],
    },
    // The list while a sync loads its threads.
    Scene {
        name: "loading",
        about: "The inbox while a sync loads it and no thread has data: loading rows only",
        steps: &[Do(&Loading(0))],
    },
    Scene {
        name: "loading-rows",
        about: "The inbox while a sync loads it: four rows with data, the other rows load",
        steps: &[Do(&Loading(4))],
    },
    // The empty inbox.
    Scene {
        name: "inbox-zero",
        about: "The inbox after a sync that listed no thread: \"Inbox zero\" in place of the list",
        steps: &[Do(&Zero)],
    },
];
