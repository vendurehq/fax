// No `use super::*`: it would bring in GPUI's `test` macro, which
// shadows the `#[test]` that `#[gpui_kit::test]` expands to.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions, px};
use super::{Fax, Row, View, own_page};
use crate::config::Config;
use crate::gmail::{Fetched, Gmail};
use crate::jev::{Category, Triage};
use crate::net;
use crate::oauth::Auth;
use crate::theme;
use super::test_support::{config, fetch_all, fetched, ids, inbox, label, listed, listed_ids, names, open, order, press, refs, refs_of, run, scroll, thread};

#[gpui_kit::test]
fn groups_the_inbox_and_follows_the_keyboard(cx: &mut TestAppContext) {
    let (window, fax) = cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        theme::apply(WindowAppearance::Dark, cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
        })
        .unwrap()
    });

    cx.update_window(window, |_, window, cx| {
        // The welcome screen renders while signed out.
        window.render_frame(cx);

        fax.update(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::new(Auth::new(config(), "token".into()))));
            fax.me = "me@example.com".into();
            fax.threads = vec![thread("news"), thread("todo"), thread("new")];
            fax.listed = refs(&["news", "todo", "new"]);
            let news = Triage {
                action: 0.02,
                category: Category::Newsletter,
            };
            let todo = Triage {
                action: 0.97,
                category: Category::Update,
            };
            fax.triage.insert("news".into(), news);
            fax.triage.insert("todo".into(), todo);
            cx.notify();
        });
        window.render_frame(cx);

        assert_eq!(
            order(fax.read(cx)),
            [
                "Action required 1",
                "todo",
                "Everything else 1",
                "news",
                "Unsorted 1",
                "new"
            ]
        );
        assert_eq!(fax.read(cx).count(&View::Category(Category::Newsletter)), 1);
        assert_eq!(fax.read(cx).count(&View::Category(Category::Update)), 0);

        // j and k walk the visible order, across the sections.
        window.press("j", cx);
        assert_eq!(fax.read(cx).selected.as_deref(), Some("todo"));
        window.press("j", cx);
        assert_eq!(fax.read(cx).selected.as_deref(), Some("news"));
        window.press("k", cx);
        assert_eq!(fax.read(cx).selected.as_deref(), Some("todo"));

        // A click on a row opens the thread.
        window.click(SharedString::from("thread-new"), cx);
        assert_eq!(fax.read(cx).selected.as_deref(), Some("new"));
    })
    .unwrap();

    // Each key in its own update, so the events of the composer reach
    // Fax before the test looks.
    let press = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap()
    };
    let selected = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).selected.clone());

    // c opens the composer. While a text field has the focus,
    // letters are text and not shortcuts.
    press(cx, "c");
    assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
    press(cx, "k");
    assert_eq!(selected(cx).as_deref(), Some("new"));
    press(cx, "backspace");

    // Escape closes the empty composer, and letters are shortcuts again.
    press(cx, "escape");
    assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
    press(cx, "k");
    assert_eq!(selected(cx).as_deref(), Some("news"));

    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            fax.view = View::Rest;
            cx.notify();
        });
        window.render_frame(cx);
        // A view with one group shows no header row. The header of the list has the count.
        assert_eq!(order(fax.read(cx)), ["news"]);
        assert_eq!(fax.read(cx).list_count(), Some(1));
        for (view, rows) in [
            (View::Action, ["todo"]),
            (View::Category(Category::Newsletter), ["news"]),
        ] {
            fax.update(cx, |fax, _| fax.view = view);
            assert_eq!(order(fax.read(cx)), rows);
            assert_eq!(fax.read(cx).list_count(), Some(1));
        }
        fax.update(cx, |fax, _| fax.view = View::Category(Category::Update));
        assert!(order(fax.read(cx)).is_empty(), "todo needs action");
        assert_eq!(fax.read(cx).list_count(), None);

        // A Gmail label of the user shows its threads as one group,
        // and its pill shows on a thread that carries the label.
        fax.update(cx, |fax, cx| {
            fax.set_labels(vec![
                label("INBOX", "INBOX", false),
                label("L1", "To Do", true),
                label("L0", "Fax/Newsletter", true),
                label("L2", "Accounts", true),
            ]);
            fax.threads[0].messages[0].label_ids.push("L1".into());
            fax.view = View::Label("L1".into());
            fax.loaded = "L1".into();
            fax.selected = Some("news".into());
            cx.notify();
        });
        window.render_frame(cx);
        let fax = fax.read(cx);
        let names: Vec<&str> = fax.user_labels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Accounts", "To Do"]);
        assert_eq!(
            fax.labels.get("Fax/Newsletter").map(String::as_str),
            Some("L0")
        );
        // The list has one group: no header row, and the header of the list has the count.
        assert_eq!(order(fax), ["news", "todo", "new"]);
        assert_eq!(fax.list_count(), Some(3));
        assert_eq!(fax.count(&View::Inbox), 0);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sync_keeps_the_threads_that_did_not_change(cx: &mut TestAppContext) {
    let (window, fax) = cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        theme::apply(WindowAppearance::Dark, cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
        })
        .unwrap()
    });
    cx.update_window(window, |_, _, cx| {
        fax.update(cx, |fax, cx| {
            // The first sync loads the headers of three threads.
            fax.set_listed(
                vec![listed("a", "1"), listed("b", "1"), listed("c", "1")],
                vec![
                    fetched("a", "1", false),
                    fetched("b", "1", false),
                    fetched("c", "1", false),
                ],
                cx,
            );
            assert!(["a", "b", "c"].iter().all(|id| fax.partial(id)));

            // The bodies of "a" load when the user opens it.
            fax.thread_loaded(fetched("a", "1", true), fax.epoch, cx);
            assert!(!fax.partial("a"));
            assert_eq!(
                fax.threads
                    .iter()
                    .find(|t| t.id == "a")
                    .unwrap()
                    .last()
                    .body,
                "First line\nSecond line"
            );

            // A sync lists the same history ids except for "c", and a new thread "d".
            // Only those two arrive. "a" keeps its bodies.
            let have: Vec<&str> = fax.meta.keys().map(String::as_str).collect();
            assert_eq!(have.len(), 3);
            fax.set_listed(
                vec![
                    listed("a", "1"),
                    listed("b", "1"),
                    listed("c", "2"),
                    listed("d", "1"),
                ],
                vec![fetched("c", "2", false), fetched("d", "1", false)],
                cx,
            );
            let ids: Vec<&str> = fax.threads.iter().map(|t| t.id.as_str()).collect();
            assert_eq!(ids.len(), 4);
            assert!(!fax.partial("a"), "an unchanged thread keeps its bodies");
            assert!(fax.partial("b") && fax.partial("c") && fax.partial("d"));
            assert_eq!(fax.meta["c"].history_id, "2");

            // A thread that Gmail does not list any more goes.
            fax.set_listed(vec![listed("a", "1")], Vec::new(), cx);
            assert_eq!(fax.threads.len(), 1);
            assert_eq!(fax.meta.len(), 1);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_label_change_loads_the_thread_at_the_next_sync(cx: &mut TestAppContext) {
    let (window, fax) = cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        theme::apply(WindowAppearance::Dark, cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
        })
        .unwrap()
    });
    cx.update_window(window, |_, _, cx| {
        fax.update(cx, |fax, cx| {
            fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", true)], cx);
            // Gmail answers a label change with a history id. A message that
            // arrived before the change has that id too, so the app cannot
            // tell from it whether its messages are complete.
            fax.changed(
                "a",
                &super::Change {
                    add: vec!["L1".into()],
                    remove: vec!["INBOX".into()],
                },
            );
            let thread = &fax.threads[0];
            assert!(thread.has_label("L1") && !thread.has_label("INBOX"));
            let have: std::collections::HashMap<String, String> = fax
                .meta
                .iter()
                .map(|(id, meta)| (id.clone(), meta.history_id.clone()))
                .collect();
            for history_id in ["1", "2"] {
                let listed = [listed("a", history_id)];
                assert_eq!(
                    crate::gmail::changed(&listed, &have).len(),
                    1,
                    "{history_id}"
                );
            }
        });
    })
    .unwrap();
}

fn asked(triage: Triage, change: super::Change) -> super::Asked {
    super::Asked {
        triage,
        revisions: Default::default(),
        answers: Default::default(),
        acted: Default::default(),
        done: Default::default(),
        change,
    }
}

fn with_fax(
    cx: &mut TestAppContext,
    check: impl FnOnce(&mut Fax, &mut gpui_kit::Context<Fax>) + 'static,
) {
    let (window, fax) = cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        theme::apply(WindowAppearance::Dark, cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Fax::new(Ok(config()), None, window, cx))
        })
        .unwrap()
    });
    cx.update_window(window, |_, _, cx| fax.update(cx, check))
        .unwrap();
}

#[gpui_kit::test]
fn a_late_body_fetch_does_not_replace_newer_data(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", false)], cx);
        // The fetch of the bodies begins here.
        let started = fax.epoch;
        let old = fetched("a", "1", true);
        // A sync finishes first. It brings a newer message and a label.
        let mut newer = fetched("a", "2", false);
        newer.thread.messages[0].id = "a-2".into();
        newer.thread.messages[0].label_ids.push("L1".into());
        fax.set_listed(vec![listed("a", "2")], vec![newer], cx);
        fax.thread_loaded(old, started, cx);
        let thread = &fax.threads[0];
        assert_eq!(thread.last().id, "a-2");
        assert!(thread.has_label("L1"));
        assert!(fax.partial("a"));
        assert_eq!(fax.meta["a"].history_id, "2");
        // A fetch that began after the sync is taken.
        fax.thread_loaded(fetched("a", "2", true), fax.epoch, cx);
        assert!(!fax.partial("a"));
    });
}

#[gpui_kit::test]
fn a_late_jev_answer_is_for_the_message_it_read(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        let job = thread("a");
        let mut newer = thread("a");
        newer.messages[0].id = "a-2".into();
        fax.threads = vec![newer];
        fax.queued.insert("a".into());
        let triage = Triage {
            action: 0.9,
            category: Category::Update,
        };
        let change = super::Change {
            add: Vec::new(),
            remove: Vec::new(),
        };
        // The thread got a newer message while Jev read the older one.
        assert!(fax.triaged(&session, &job, Ok(asked(triage, change)), cx));
        assert!(!fax.triage.contains_key("a"));
        assert!(!fax.queued.contains("a"));
        // The same message takes the answer.
        fax.threads = vec![thread("a")];
        let change = super::Change {
            add: Vec::new(),
            remove: Vec::new(),
        };
        assert!(fax.triaged(&session, &job, Ok(asked(triage, change)), cx));
        assert!(fax.triage.contains_key("a"));
    });
}

#[gpui_kit::test]
fn a_jev_answer_after_a_sign_out_is_dropped(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let old = Arc::new(Gmail::offline());
        fax.gmail = None;
        fax.threads = vec![thread("a")];
        let triage = Triage {
            action: 0.9,
            category: Category::Update,
        };
        let change = super::Change {
            add: Vec::new(),
            remove: Vec::new(),
        };
        let keep_going = fax.triaged(&old, &thread("a"), Ok(asked(triage, change)), cx);
        assert!(!keep_going, "the rest of the jobs stop");
        assert!(fax.triage.is_empty());
    });
}

#[test]
fn the_mail_view_loads_only_its_own_page() {
    let page = "data:text/html;charset=utf-8;base64,PGI+YTwvYj4=";
    assert!(own_page(page, page));
    assert!(own_page(&format!("{page}#m-1"), page), "a jump in the page");
    assert!(own_page("about:blank#q-1", "about:blank"));
    for url in [
        "data:text/html,<b>other</b>",
        "data:text/html;charset=utf-8;base64,PGk+YjwvaT4=",
        "about:blank",
        "file:///etc/hosts",
        "javascript:alert(1)",
    ] {
        assert!(!own_page(url, page), "{url}");
    }
    assert!(!own_page(page, "about:blank"));
    assert!(!own_page("about:blank", ""), "no page loaded yet");
}

#[test]
fn says_when_a_send_may_have_gone_out() {
    let lost = anyhow::Error::new(net::Unsure("Gmail may have sent the message.".into()));
    assert_eq!(super::not_sent(&lost), "Gmail may have sent the message.");
    let refused = anyhow::anyhow!("HTTP 403 insufficientPermissions: Insufficient Permission");
    assert_eq!(
        super::not_sent(&refused),
        "Not sent: HTTP 403 insufficientPermissions: Insufficient Permission"
    );
}

/// The threads that the sync that runs must still fetch.
fn wanted(fax: &Fax) -> Vec<(String, bool)> {
    fax.run.as_ref().unwrap().wanted.clone().unwrap_or_default()
}

#[gpui_kit::test]
fn a_listed_thread_without_data_is_fetched_and_not_dropped(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.set_listed(vec![listed("b", "1")], vec![fetched("b", "1", true)], cx);
        fax.sync(cx);
        // Gmail lists "a" too. The app has no data for it, so the sync fetches it.
        fax.take_list(run(fax), &session, Ok(refs(&["a", "b"])), cx);
        assert_eq!(ids(fax), ["b"]);
        assert_eq!(fax.missing(), 1);
        assert_eq!(wanted(fax), [("a".to_string(), false)]);
        assert!(fax.meta.contains_key("b") && !fax.meta.contains_key("a"));
    });
}

#[gpui_kit::test]
fn a_view_change_keeps_the_stored_threads(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.set_listed(
            refs(&["a", "b", "c"]),
            vec![
                fetched("a", "1", true),
                fetched("b", "1", false),
                fetched("c", "1", false),
            ],
            cx,
        );
        let triage = Triage {
            action: 0.1,
            category: Category::Update,
        };
        fax.cache.insert("a", "a-1", triage);
        // A label that was never open has no list yet.
        fax.set_view(View::Label("L1".into()), cx);
        assert!(fax.threads.is_empty());
        assert_eq!(fax.run.as_ref().unwrap().source, "L1");
        // Its list shows the threads that the app has at once, in the order of
        // Gmail. It fetches only the new thread and the changed one.
        let list = vec![listed("b", "1"), listed("d", "1"), listed("c", "2")];
        fax.take_list(run(fax), &session, Ok(list), cx);
        assert_eq!(ids(fax), ["b", "c"]);
        assert_eq!(fax.missing(), 1);
        assert_eq!(
            wanted(fax),
            [("d".to_string(), false), ("c".to_string(), false)]
        );
        // The inbox, seen before, shows its last list at once.
        fax.set_view(View::Inbox, cx);
        assert_eq!(ids(fax), ["a", "b", "c"]);
        assert!(!fax.partial("a"), "a keeps its bodies");
        assert!(
            fax.triage.contains_key("a"),
            "the triage comes from the cache"
        );
        // The sync of the inbox finds no change, so it fetches nothing and ends.
        fax.take_list(run(fax), &session, Ok(refs(&["a", "b", "c"])), cx);
        assert!(fax.run.is_none());
        assert!(fax.status.starts_with("Synced"), "{}", fax.status);
        // A sign-out forgets all of it. Without a configuration, it leaves the
        // keychain and the files of the user alone.
        fax.config = Err("Demo mode".into());
        fax.sign_out(cx);
        assert!(fax.store.is_empty() && fax.lists.is_empty() && fax.listed.is_empty());
    });
}

/// A sign-out with a configuration. In a test build, the keychain, the contacts file
/// and the triage file are out of reach, so the test can only check the state in
/// memory.
#[gpui_kit::test]
fn a_sign_out_forgets_the_session(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        assert!(fax.config.is_ok());
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.cache = crate::store::TriageStore::load();
        fax.set_listed(refs(&["a"]), vec![fetched("a", "1", true)], cx);
        fax.set_view(View::Label("L1".into()), cx);
        fax.sign_out(cx);
        assert!(fax.gmail.is_none() && fax.run.is_none());
        assert!(fax.threads.is_empty() && fax.store.is_empty() && fax.lists.is_empty());
        assert_eq!(fax.loaded, "INBOX");
        assert_eq!(crate::oauth::stored_refresh_token(), None);
        assert!(crate::contacts::Contacts::load().is_none());
    });
}

#[gpui_kit::test]
fn a_view_change_during_a_sync_starts_the_new_sync_at_once(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.set_listed(refs(&["a"]), vec![fetched("a", "1", true)], cx);
        fax.sync(cx);
        let old = run(fax);
        fax.set_view(View::Label("L1".into()), cx);
        let new = run(fax);
        assert_ne!(old, new);
        assert_eq!(fax.status, "Syncing…");
        // The list of the old sync arrives late. It does not change the new view.
        fax.take_list(old, &session, Ok(refs(&["a", "x"])), cx);
        assert!(fax.threads.is_empty());
        assert_eq!(run(fax), new);
        // Its thread data goes into the store, but never over data that the store has.
        fax.take_piece(old, &session, 2, vec![fetched("x", "1", false)], Ok(()), cx);
        fax.take_piece(old, &session, 2, vec![fetched("a", "0", false)], Ok(()), cx);
        assert!(fax.threads.is_empty());
        assert!(fax.store.contains_key("x"));
        assert!(fax.store["a"].meta.bodies, "the newer data stays");
        // The new list shows "x" from the store and fetches nothing.
        fax.take_list(new, &session, Ok(refs(&["x"])), cx);
        assert_eq!(ids(fax), ["x"]);
        assert!(fax.run.is_none());
    });
}

#[gpui_kit::test]
fn rows_show_in_pieces_in_the_order_of_gmail(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        let names: Vec<String> = (0..15).map(|n| format!("t{n:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        // The inbox has "t05" already.
        fax.set_listed(refs(&["t05"]), vec![fetched("t05", "1", false)], cx);
        fax.set_view(View::Label("L1".into()), cx);
        fax.take_list(run(fax), &session, Ok(refs(&names)), cx);
        assert_eq!(ids(fax), ["t05"]);
        assert_eq!(fax.missing(), 14);
        // The first piece is the top of the list.
        let piece: Vec<String> = fax.piece().into_iter().map(|(id, _)| id).collect();
        let top: Vec<&str> = names.iter().copied().filter(|id| *id != "t05").collect();
        assert_eq!(piece, top[..super::PIECE]);
        // The threads of a piece arrive in any order. They show in the order of Gmail.
        let mut arrived: Vec<Fetched> =
            piece.iter().map(|id| fetched(id, "1", false)).collect();
        arrived.reverse();
        fax.take_piece(run(fax), &session, piece.len(), arrived, Ok(()), cx);
        assert_eq!(ids(fax), names[..13]);
        assert_eq!(fax.missing(), 2);
        let rest = fax.piece();
        assert_eq!(rest.len(), 2);
        let arrived = rest.iter().map(|(id, _)| fetched(id, "1", false)).collect();
        fax.take_piece(run(fax), &session, 2, arrived, Ok(()), cx);
        assert_eq!(ids(fax), names);
        assert!(fax.run.is_none(), "the sync is done");
    });
}

#[gpui_kit::test]
fn a_rate_limit_keeps_the_list_and_says_how_long(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.set_view(View::Label("L1".into()), cx);
        fax.take_list(run(fax), &session, Ok(refs(&["a", "b"])), cx);
        let limited = anyhow::Error::new(net::Limited(Some(std::time::Duration::from_secs(5))));
        fax.take_piece(
            run(fax),
            &session,
            2,
            vec![fetched("a", "1", false)],
            Err(limited),
            cx,
        );
        assert_eq!(ids(fax), ["a"]);
        assert_eq!(fax.status, "Gmail limits the requests. Next try in 5 s");
        assert_eq!(wanted(fax), [("b".to_string(), false)]);
        assert!(fax.run.is_some(), "the sync goes on after the wait");
    });
}

#[gpui_kit::test]
fn a_thread_has_one_body_fetch_at_a_time(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.set_listed(
            vec![listed("a", "1"), listed("b", "1")],
            vec![fetched("a", "1", false), fetched("b", "1", false)],
            cx,
        );
        // Open "a", select "b", open "a" again before the first fetch is over.
        assert!(fax.load_thread("a", cx));
        assert!(fax.load_thread("b", cx));
        assert!(!fax.load_thread("a", cx), "the second fetch does not begin");
        // The answer ends the fetch.
        fax.thread_loaded(fetched("a", "1", true), fax.epoch, cx);
        assert!(!fax.partial("a"));
        assert!(fax.load_thread("a", cx));
    });
}

#[gpui_kit::test]
fn a_scroll_over_the_list_moves_the_place_of_the_user(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    let names: Vec<String> = (0..40).map(|n| format!("t{n:02}")).collect();
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            let listed = names.iter().map(|id| listed(id, "1")).collect();
            let threads = names.iter().map(|id| fetched(id, "1", false)).collect();
            fax.set_listed(listed, threads, cx);
        });
        let delta = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
        window.scroll(SharedString::from("thread-t01"), delta, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(fax.read(cx).seen > 0, "the place of the user moved down"));
}

#[gpui_kit::test]
fn keys_do_nothing_while_a_text_field_has_the_focus(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    open(cx, window, "a");
    press(cx, window, "r");
    for key in ["e", "#", "!", "s", "shift-u", "l", "z"] {
        press(cx, window, key);
    }
    cx.read(|cx| {
        let fax = fax.read(cx);
        assert_eq!(ids(fax), ["a", "b", "c"]);
        assert!(!fax.threads[0].starred() && !fax.threads[0].unread());
        assert!(fax.picker.is_none() && fax.notice.is_none());
    });
}

/// The list lays out a row as wide as its content, unless the row fills the list.
/// A narrow row would have its hover buttons in the middle, under a click.
#[gpui_kit::test]
fn a_row_with_a_short_sender_opens_on_a_click(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            fax.threads[0].messages[0].from_name = "Me".into();
            cx.notify();
        })
    });
    open(cx, window, "a");
    cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("a")));
}

#[gpui_kit::test]
fn jev_does_not_label_a_thread_that_the_user_archived(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            // Under a label, an archived thread stays in the list.
            fax.threads[0].messages[0].label_ids.push("L1".into());
            fax.loaded = "L1".into();
            fax.act("a", super::Kind::Archive, window, cx);
            assert_eq!(fax.threads[0].id, "a");
            let session = fax.gmail.clone().unwrap();
            let triage = Triage {
                action: 0.1,
                category: Category::Newsletter,
            };
            let change = super::Change {
                add: vec!["L-fax".into()],
                remove: Vec::new(),
            };
            fax.triaged(&session, &fax.threads[0].clone(), Ok(asked(triage, change)), cx);
            assert!(!fax.threads[0].has_label("L-fax"));
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_dropped_answer_starts_a_new_fetch_for_the_open_thread(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.set_listed(vec![listed("a", "1")], vec![fetched("a", "1", false)], cx);
        fax.selected = Some("a".into());
        assert!(fax.load_thread("a", cx));
        let began = fax.epoch;
        // A sync brings a newer thread without bodies. Its own reload finds the fetch
        // of "a" still running, so it does not begin another.
        fax.set_listed(vec![listed("a", "2")], vec![fetched("a", "2", false)], cx);
        assert!(fax.loading.contains("a"));
        // The old answer arrives. It is older than the sync, so it is dropped, and
        // the thread, which still has no bodies, loads again.
        fax.thread_loaded(fetched("a", "1", true), began, cx);
        assert!(fax.partial("a"));
        assert_eq!(fax.meta["a"].history_id, "2");
        assert!(fax.loading.contains("a"), "a new fetch began");
    });
}

#[gpui_kit::test]
fn an_archived_thread_leaves_the_stored_inbox_list(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            let session = fax.gmail.clone().unwrap();
            fax.threads[0].messages[0].label_ids.push("L1".into());
            fax.set_view(View::Label("L1".into()), cx);
            fax.take_list(run(fax), &session, Ok(refs(&["a"])), cx);
            // Under the label, the archived thread stays in the list.
            fax.act("a", super::Kind::Archive, window, cx);
            assert_eq!(ids(fax), ["a"]);
            // The inbox shows its last list without it.
            fax.set_view(View::Inbox, cx);
            assert_eq!(ids(fax), ["b", "c"]);
            // Archived from the inbox, a thread keeps its new state in the store.
            fax.act("b", super::Kind::Archive, window, cx);
            assert!(!fax.store["b"].thread.has_label("INBOX"));
            assert_eq!(fax.store["b"].meta.history_id, "", "it loads again");
        })
    })
    .unwrap();
}

/// The rows `range` of the list have data.
fn loaded(fax: &Fax, range: std::ops::Range<usize>) -> bool {
    let shown: std::collections::HashSet<&str> =
        fax.threads.iter().map(|t| t.id.as_str()).collect();
    range.into_iter().all(|at| shown.contains(fax.listed[at].id.as_str()))
}

#[gpui_kit::test]
fn older_threads_load_page_by_page_and_a_sync_keeps_them(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.set_view(View::All, cx);
        assert_eq!(fax.run.as_ref().unwrap().size, 50, "a view lists a page first");
        let first = names(0..50);
        fax.take_page(run(fax), &session, Ok((refs_of(&first), Some("p2".into()))), cx);
        assert_eq!(fax.next_page.as_deref(), Some("p2"));
        // No next page while the sync runs.
        let syncing = run(fax);
        fax.load_more(cx);
        assert_eq!(run(fax), syncing);
        fetch_all(fax, &session, cx);
        assert!(fax.run.is_none());

        // At the top, no page loads. Near the end, the next page loads after the list.
        fax.load_more(cx);
        assert!(fax.run.is_none());
        scroll(fax, 49, cx);
        let paging = fax.run.as_ref().expect("the next page loads");
        assert_eq!((paging.page.as_deref(), paging.size), (Some("p2"), 50));
        assert_eq!(fax.status, "Loading older threads…");
        // Its list has a thread that moved from the first page. It keeps its place.
        let mut second = names(50..60);
        second.insert(0, "t049".into());
        fax.take_page(run(fax), &session, Ok((refs_of(&second), None)), cx);
        assert_eq!(fax.listed.len(), 60);
        assert_eq!(fax.listed[49].id, "t049");
        assert_eq!(wanted(fax).len(), 10, "it fetches only the new threads");
        fetch_all(fax, &session, cx);
        assert_eq!(ids(fax), names(0..60));
        // The end of the list: nothing more loads.
        assert_eq!(fax.next_page, None);
        fax.load_more(cx);
        assert!(fax.run.is_none());

        // A sync lists as many threads as the view has, so the list has no gap, and
        // it fetches only what changed.
        scroll(fax, 0, cx);
        fax.sync(cx);
        assert_eq!(fax.run.as_ref().unwrap().size, 60);
        fax.take_page(run(fax), &session, Ok((refs_of(&names(0..60)), Some("p3".into()))), cx);
        assert!(fax.run.is_none(), "nothing changed");
        assert_eq!(ids(fax), names(0..60));
        assert_eq!(fax.next_page.as_deref(), Some("p3"));

        // A view change drops the token. Back in the view, the sync lists all of its
        // last list again and gives a new token.
        fax.set_view(View::Inbox, cx);
        assert_eq!(fax.next_page, None);
        fax.set_view(View::All, cx);
        assert_eq!(ids(fax), names(0..60));
        assert_eq!(fax.next_page, None);
        assert_eq!(fax.run.as_ref().unwrap().size, 60);
    });
}

#[gpui_kit::test]
fn the_inbox_pages_to_its_end_and_keeps_its_data_bounded(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        fax.config = Ok(Config {
            typesafe_api_key: Some("key".into()),
            ..config()
        });
        fax.me = "me@example.com".into();
        fax.sync(cx);
        let first = Ok((refs_of(&names(0..50)), Some("p1".into())));
        fax.take_page(run(fax), &session, first, cx);
        fetch_all(fax, &session, cx);
        // 13 pages of 50. Each page has a token, but the last. Each page has the last
        // thread of the page before it too, as when a thread moves down.
        let pages = 13;
        for page in 1..pages {
            let end = fax.listed.len();
            scroll(fax, end - 1, cx);
            let paging = fax.run.as_ref().expect("the next page loads");
            assert_eq!(paging.page, Some(format!("p{page}")));
            let mut refs = names(page * 50..page * 50 + 50);
            refs.insert(0, format!("t{:03}", page * 50 - 1));
            let next = (page + 1 < pages).then(|| format!("p{}", page + 1));
            fax.take_page(run(fax), &session, Ok((refs_of(&refs), next)), cx);
            fetch_all(fax, &session, cx);
            assert!(fax.threads.len() <= super::LOADED_THREADS);
        }
        // The last page has no token, so nothing more loads.
        assert_eq!(fax.next_page, None);
        assert!(fax.run.is_none());
        assert_eq!(listed_ids(fax), names(0..650), "in order, once each, no gap");
        assert_eq!(fax.rows().len(), 650 + 2, "with the titles Unsorted and Older");
        // The data has a bound. The first page and the rows near the place keep it.
        assert_eq!(fax.threads.len(), super::LOADED_THREADS);
        assert!(fax.meta.len() <= super::LOADED_THREADS);
        assert!(fax.store.len() <= super::STORED_THREADS);
        assert!(loaded(fax, 0..50) && loaded(fax, 600..650));
        assert!(!loaded(fax, 270..330), "far rows lose their data");
        // Jev sorts the first page only.
        assert_eq!(fax.queued.len(), 50);
        assert!(fax.queued.iter().all(|id| id.as_str() < "t050"));

        // Back up the list, the rows near the place load again, and only those.
        scroll(fax, 300, cx);
        assert!(fax.run.as_ref().is_some_and(|run| run.fill));
        assert_eq!(wanted(fax).len(), 2 * super::NEAR);
        fetch_all(fax, &session, cx);
        assert!(loaded(fax, 270..330));
        assert!(fax.threads.len() <= super::LOADED_THREADS);
        scroll(fax, 0, cx);
        assert!(fax.run.is_none() && loaded(fax, 0..super::NEAR));
        assert_eq!(fax.queued.len(), 50, "a scroll starts no Jev request");

        // A sync of the long list lists the most that one call gives. Two threads
        // are new and one went. The threads after the 500 keep their places, and
        // the open thread and the place stay.
        scroll(fax, 380, cx);
        fetch_all(fax, &session, cx);
        fax.selected = Some("t400".into());
        let rows = fax.rows();
        fax.show_rows(&rows, 0);
        let row = rows
            .iter()
            .position(|row| matches!(row, Row::Thread(at, _) if fax.listed[*at].id == "t400"))
            .unwrap();
        fax.list.scroll_to(gpui_kit::ListOffset {
            item_ix: row,
            offset_in_item: gpui_kit::px(0.),
        });
        fax.sync(cx);
        assert_eq!(fax.run.as_ref().unwrap().size, crate::gmail::MAX_RESULTS);
        let mut top = vec!["n1".to_string(), "n2".to_string()];
        top.extend(names(0..499).into_iter().filter(|id| id != "t010"));
        fax.take_page(run(fax), &session, Ok((refs_of(&top), Some("s1".into()))), cx);
        let mut all = top.clone();
        all.extend(names(499..650));
        assert_eq!(listed_ids(fax), all, "no gap and no thread twice");
        assert_eq!(fax.next_page, None, "the end of the view stays the end");
        // It fetches the new threads, the open thread with its bodies, and a row
        // near the place that moved into it without data.
        let fetch = [("n1", false), ("n2", false), ("t349", false), ("t400", true)];
        assert_eq!(wanted(fax), fetch.map(|(id, full)| (id.to_string(), full)));
        fetch_all(fax, &session, cx);
        assert_eq!(fax.selected.as_deref(), Some("t400"));
        let rows = fax.rows();
        fax.show_rows(&rows, 0);
        let top_row = fax.list.logical_scroll_top().item_ix;
        assert!(matches!(rows[top_row], Row::Thread(at, _) if fax.listed[at].id == "t400"));
        assert!(fax.threads.len() <= super::LOADED_THREADS);
        assert!(fax.store.len() <= super::STORED_THREADS);
    });
}

#[gpui_kit::test]
fn all_mail_and_a_search_show_their_count_in_the_header_of_the_list(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        let session = Arc::new(Gmail::offline());
        fax.gmail = Some(session.clone());
        for view in [View::All, View::Search("subject".into())] {
            fax.set_view(view, cx);
            fax.take_page(run(fax), &session, Ok((refs_of(&names(0..3)), None)), cx);
            fetch_all(fax, &session, cx);
            assert_eq!(order(fax), names(0..3), "no header row");
            assert_eq!(fax.list_count(), Some(3));
        }
        // An empty list has no count.
        fax.set_view(View::Search("nothing".into()), cx);
        fax.take_page(run(fax), &session, Ok((Vec::new(), None)), cx);
        assert!(order(fax).is_empty());
        assert_eq!(fax.list_count(), None);
        // The inbox keeps its sections and has no count in its header.
        fax.set_view(View::Inbox, cx);
        fax.take_page(run(fax), &session, Ok((refs_of(&names(0..2)), None)), cx);
        fetch_all(fax, &session, cx);
        // One section only: its row stays, because the title of the list is "Inbox".
        assert_eq!(order(fax)[0], "Unsorted 2");
        assert_eq!(fax.list_count(), None);
    });
}

#[gpui_kit::test]
fn jev_sorts_the_first_page_of_the_inbox_only(cx: &mut TestAppContext) {
    with_fax(cx, |fax, cx| {
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.config = Ok(Config {
            typesafe_api_key: Some("key".into()),
            ..config()
        });
        fax.me = "me@example.com".into();
        let all = names(0..52);
        let arrived = all.iter().map(|id| fetched(id, "1", false)).collect();
        fax.set_listed(refs_of(&all), arrived, cx);
        assert_eq!(fax.queued.len(), 50);
        assert!(!fax.queued.contains("t050") && !fax.queued.contains("t051"));
        let order = order(fax);
        assert_eq!(order[0], "Unsorted 50");
        assert_eq!(&order[51..], ["Older 2", "t050", "t051"]);
    });
}

/// The GPUI parts of the thread view and the column of the mail page
/// have the same left and right edges in each pane width: narrower than
/// the column, equal to it, and wider. `main` of the mail page has
/// `box-sizing: content-box` and is centered in the room left of its
/// scrollbar.
#[gpui_kit::test]
fn the_mail_row_has_the_edges_of_the_mail_page(cx: &mut TestAppContext) {
    use gpui_kit::{
        Bounds, Context, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
        Window, WindowBounds, canvas, div, point, px, size,
    };

    use crate::mail_html::{COLUMN_PADDING, COLUMN_WIDTH, SCROLLBAR_WIDTH};

    struct Probe(Rc<RefCell<Option<Bounds<Pixels>>>>);
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let seen = self.0.clone();
            div().flex().flex_col().size_full().child(super::mail_row(
                super::mail_column().child(
                    canvas(move |bounds, _, _| *seen.borrow_mut() = Some(bounds), |_, _, _, _| {})
                        .w_full()
                        .h(px(1.)),
                ),
            ))
        }
    }

    cx.update(gpui_kit::init);
    for pane in [600., 824., COLUMN_WIDTH + 2. * COLUMN_PADDING + SCROLLBAR_WIDTH, 1400.] {
        let seen = Rc::new(RefCell::new(None));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(pane), px(400.)),
            ))),
            ..Default::default()
        };
        let probe = seen.clone();
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Probe(probe))))
            .unwrap();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        let bounds = seen.borrow().expect("the probe painted");

        let room = pane - SCROLLBAR_WIDTH;
        let outer = room.min(COLUMN_WIDTH + 2. * COLUMN_PADDING);
        let left = (room - outer) / 2. + COLUMN_PADDING;
        let right = left + outer - 2. * COLUMN_PADDING;
        assert_eq!(
            (f32::from(bounds.left()), f32::from(bounds.right())),
            (left, right),
            "pane {pane}"
        );
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
    }
}

/// Gmail answers 404 for the bodies of the open thread: it was deleted in another
/// app. It leaves the list and closes. A sync piece that finds a thread gone does the
/// same.
#[gpui_kit::test]
fn a_thread_that_gmail_deleted_leaves_the_list_and_closes(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, false);
    open(cx, window, "a");
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            assert_eq!(fax.selected.as_deref(), Some("a"));
            let session = fax.gmail.clone().unwrap();
            let (ticket, epoch) = (fax.ticket(), fax.epoch);
            fax.take_thread(&session, ticket, "a".into(), epoch, Ok(None), cx);
            assert_eq!(fax.selected, None);
            assert_eq!(ids(fax), ["b", "c"]);
            assert_eq!(listed_ids(fax), ["b", "c"]);
            // A sync piece without data for the open thread.
            fax.selected = Some("b".into());
            fax.sync(cx);
            // Both changed since the list before.
            fax.take_list(run(fax), &session, Ok(vec![listed("b", "2"), listed("c", "2")]), cx);
            let piece = fax.piece().len();
            assert_eq!(piece, 2);
            fax.take_piece(run(fax), &session, piece, vec![fetched("c", "2", false)], Ok(()), cx);
            assert_eq!(ids(fax), ["c"]);
            assert!(fax.selected.as_deref() != Some("b"));
        })
    });
}

/// More new threads than one sync lists: the new top has no thread of the old list.
/// Threads can lie between them, so the list goes on from the new top and its token.
#[gpui_kit::test]
fn a_new_top_without_a_thread_of_the_old_list_replaces_it(cx: &mut TestAppContext) {
    with_fax(cx, |fax, _| {
        fax.listed = refs(&["o1", "o2", "o3", "o4", "o5"]);
        fax.next_page = Some("old".into());
        let merged = fax.merge_top(refs(&["n1", "n2", "n3"]), 3, Some("new".into()));
        let merged: Vec<&str> = merged.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(merged, ["n1", "n2", "n3"]);
        assert_eq!(fax.next_page.as_deref(), Some("new"));
        // With a thread of the old list, the old list goes on after it.
        fax.listed = refs(&["o1", "o2", "o3", "o4", "o5"]);
        fax.next_page = Some("old".into());
        let merged = fax.merge_top(refs(&["n1", "o1", "o2"]), 3, Some("new".into()));
        let merged: Vec<&str> = merged.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(merged, ["n1", "o1", "o2", "o3", "o4", "o5"]);
        assert_eq!(fax.next_page.as_deref(), Some("old"));
    });
}
