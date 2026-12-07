//! Search, All Mail and the pages after the first one.

use super::*;

/// Open All Mail, as a click in the sidebar does.
pub(super) struct AllMail;

impl Act for AllMail {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.set_view(crate::ui::View::All, cx);
    }
}

/// Add this many older threads to the inbox of the fixture, and sync the
/// open view. Jev has sorted those of the first page.
struct Older(usize);

impl Act for Older {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let Some(fixture) = &mut fax.fixture else {
            return;
        };
        fixture.extend(demo::older(self.0));
        let inbox: Vec<&crate::gmail::Thread> = fixture
            .iter()
            .filter(|thread| in_view(thread, &INBOX.into()))
            .take(crate::gmail::PAGE_SIZE)
            .collect();
        for thread in inbox {
            if fax.cache.get(&thread.id, &thread.last().id).is_none() {
                let triage = crate::jev::Triage {
                    action: 0.1,
                    category: crate::jev::Category::Update,
                };
                fax.cache.insert(&thread.id, &thread.last().id, triage);
            }
        }
        fax.sync(cx);
    }
}

/// Scroll the list to its end.
pub(super) struct ListEnd;

impl Act for ListEnd {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.list.scroll_to_end();
        cx.notify();
    }
}

/// Show the open view while its next page loads, scrolled to the end. The
/// run sends no request, so the loading rows stay.
struct More;

impl Act for More {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.start_run(Some("demo".into()), crate::gmail::PAGE_SIZE, cx);
        fax.set_status("Loading older threads…", cx);
        fax.list.scroll_to_end();
    }
}

/// The list of the open view fails with this error, as Gmail answers it.
struct Fail(&'static str);

impl Act for Fail {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.start_run(None, crate::gmail::PAGE_SIZE, cx);
        fax.run_failed(anyhow::anyhow!(self.0.to_string()), cx);
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "search-field",
        about: "The search field (`/`) with a query typed",
        steps: &[Press("/"), Type("from:maya has:attachment")],
    },
    Scene {
        name: "search-run",
        about: "The results of a search, with the field still open",
        steps: &[Press("/"), Type("maya"), Press("enter")],
    },
    Scene {
        name: "search",
        about: "The results of a search after `Esc`: the title with the query, the back button, a thread open",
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
        about: "A search without results",
        steps: &[Press("/"), Type("zebra crossing"), Press("enter")],
    },
    Scene {
        name: "search-refused",
        about: "A query that Gmail refused: the field open, the error in the status line",
        steps: &[
            Press("/"),
            Type("from:(maya"),
            Press("enter"),
            Do(&Fail("HTTP 400 invalidArgument: Invalid query")),
        ],
    },
    Scene {
        name: "search-archive",
        about: "A thread archived with `e` in the results. It stays, and the notice shows",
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
        about: "All Mail with an archived thread open",
        steps: &[Do(&AllMail), Open("kickoff")],
    },
    Scene {
        name: "inbox-older",
        about: "The inbox with 52 threads, scrolled to the end: the section \"Older\"",
        steps: &[Do(&Older(40)), Do(&ListEnd)],
    },
    Scene {
        name: "loading-more",
        about: "The inbox scrolled to the end while its next page loads",
        steps: &[Do(&Older(40)), Do(&More)],
    },
];
