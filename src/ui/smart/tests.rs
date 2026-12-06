// No `use super::*`: it would bring in GPUI's `test` macro.
use std::sync::Arc;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, TestAppContext};
use crate::ui::{Fax, SessionEnd, View, session_end};
use crate::oauth;
use std::collections::HashMap;
use crate::jev::{Category, Triage};
use crate::ui::test_support::{inbox, open, press};

/// The thread ids of the rows of the open view.
fn row_ids(fax: &Fax) -> Vec<String> {
    fax.rows()
        .iter()
        .filter_map(|row| match row {
            crate::ui::Row::Thread(at, _) => Some(fax.listed[*at].id.clone()),
            crate::ui::Row::Header(..) => None,
        })
        .collect()
}

/// The inbox of `inbox` with a triage for each thread, and a filter in preview.
fn with_filter(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
    let (window, fax) = inbox(cx, true);
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            let triage = Triage {
                action: 0.1,
                category: Category::Update,
            };
            for thread in fax.threads.clone() {
                fax.cache.insert(&thread.id, &thread.last().id, triage);
                fax.triage.insert(thread.id.clone(), triage);
            }
            let filter = crate::smart::SmartFilter::new(1, "Trips", "Flights and hotels.");
            fax.smart.store.filters.push(filter);
        })
    });
    (window, fax)
}

fn answer(probability: f64, acted: bool) -> crate::smart::Answer {
    crate::smart::Answer {
        revision: 0,
        probability,
        acted,
    }
}

#[gpui_kit::test]
fn more_like_this_makes_a_filter_whose_view_shows_its_matches(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            let triage = Triage {
                action: 0.1,
                category: Category::Update,
            };
            for thread in fax.threads.clone() {
                fax.cache.insert(&thread.id, &thread.last().id, triage);
            }
        })
    });
    open(cx, window, "b");
    press(cx, window, "m");
    // Without filters, the picker has one row: a new filter.
    press(cx, window, "enter");
    cx.update_window(window, |_, window, cx| {
        window.input("Trips", cx);
        fax.update(cx, |fax, cx| {
            let editor = fax.smart.editor.as_ref().unwrap();
            assert_eq!(editor.examples.len(), 1);
            editor.description.update(cx, |input, cx| {
                input.set_value("Flights and hotels.", window, cx)
            });
            fax.save_editor(window, cx);
        });
    })
    .unwrap();
    // The id of a new filter is random.
    let id = cx.read(|cx| fax.read(cx).smart.store.filters[0].id);
    cx.read(|cx| {
        let fax = fax.read(cx);
        let filter = &fax.smart.store.filters[0];
        assert_eq!((filter.name.as_str(), filter.mode), ("Trips", crate::smart::Mode::Preview));
        assert_eq!(filter.examples[0].thread_id, "b");
        assert!(fax.view == View::Smart(id));
        // The example matches at once. The other threads wait for Jev.
        assert_eq!(row_ids(fax), ["b"]);
        assert_eq!(fax.count(&View::Smart(id)), 1);
    });
    // A second thread goes to the filter from the picker, in the inbox.
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| fax.set_view(View::Inbox, cx));
        window.render_frame(cx);
    })
    .unwrap();
    open(cx, window, "c");
    press(cx, window, "m");
    press(cx, window, "enter");
    cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Smart(id), cx)));
    cx.read(|cx| {
        let fax = fax.read(cx);
        assert_eq!(fax.smart.store.filters[0].examples.len(), 2);
        assert_eq!(row_ids(fax), ["b", "c"]);
        // The name of the filter is the title of the list. No header row repeats it.
        assert_eq!(fax.rows().len(), 2);
        assert_eq!(fax.list_count(), Some(2));
        assert_eq!(fax.notice.as_ref().unwrap().text, "Added to Trips as an example");
    });
}

#[gpui_kit::test]
fn not_this_takes_the_thread_out_and_removes_the_label_of_the_filter(cx: &mut TestAppContext) {
    let (window, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            let filter = fax.smart.store.get_mut(1).unwrap();
            filter.mode = crate::smart::Mode::On;
            filter.actions.label = Some("L2".into());
            for (id, p) in [("a", 0.95), ("b", 0.8), ("c", 0.3)] {
                fax.cache.set_answer(id, &format!("{id}-1"), 1, answer(p, true));
            }
            fax.changed("a", &crate::ui::Change { add: vec!["L2".into()], remove: Vec::new() });
            fax.set_view(View::Smart(1), cx);
            assert_eq!(row_ids(fax), ["a", "b"]);
        })
    });
    open(cx, window, "a");
    press(cx, window, "n");
    cx.read(|cx| {
        let fax = fax.read(cx);
        assert_eq!(row_ids(fax), ["b"]);
        let example = &fax.smart.store.filters[0].examples[0];
        assert_eq!((example.thread_id.as_str(), example.matches), ("a", false));
        let thread = fax.threads.iter().find(|t| t.id == "a").unwrap();
        assert!(!thread.has_label("L2"));
        assert_eq!(fax.notice.as_ref().unwrap().text, "Not Trips. Label Travel removed");
        assert_eq!(fax.selected.as_deref(), Some("b"));
    });
}

#[gpui_kit::test]
fn a_filter_that_turns_on_labels_its_matches_once(cx: &mut TestAppContext) {
    let (window, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            fax.cache.set_answer("a", "a-1", 1, answer(0.8, false));
            fax.cache.set_answer("b", "b-1", 1, answer(0.5, false));
            fax.set_view(View::Smart(1), cx);
        })
    });
    let turn_on = |cx: &mut TestAppContext, mode| {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.edit_view_filter(window, cx);
                let editor = fax.smart.editor.as_mut().unwrap();
                editor.mode = mode;
                editor.label = Some("L2".into());
                fax.save_editor(window, cx);
            })
        })
        .unwrap();
    };
    turn_on(cx, crate::smart::Mode::On);
    let labelled = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let fax = fax.read(cx);
            fax.threads.iter().filter(|t| t.has_label("L2")).map(|t| t.id.clone()).collect::<Vec<_>>()
        })
    };
    assert_eq!(labelled(cx), ["a"]);
    assert!(cx.read(|cx| fax.read(cx).cache.answers("a", "a-1").unwrap()[&1].acted));
    // The user removes the label. Off and on again does not add it again.
    cx.update(|cx| fax.update(cx, |fax, _| fax.changed("a", &crate::ui::Change { add: Vec::new(), remove: vec!["L2".into()] })));
    turn_on(cx, crate::smart::Mode::Preview);
    turn_on(cx, crate::smart::Mode::On);
    assert!(labelled(cx).is_empty());
}

#[gpui_kit::test]
fn smart_filters_skip_a_thread_that_holds_only_drafts(cx: &mut TestAppContext) {
    let (window, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            let thread = fax.threads.iter_mut().find(|t| t.id == "a").unwrap();
            for message in &mut thread.messages {
                message.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
            }
            fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
            fax.set_view(View::Smart(1), cx);
        })
    });
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            fax.edit_view_filter(window, cx);
            let editor = fax.smart.editor.as_mut().unwrap();
            editor.mode = crate::smart::Mode::On;
            editor.label = Some("L2".into());
            fax.save_editor(window, cx);
        })
    })
    .unwrap();
    cx.read(|cx| {
        let fax = fax.read(cx);
        assert!(!fax.threads.iter().find(|t| t.id == "a").unwrap().has_label("L2"));
        assert!(fax.smart.log.entries.is_empty());
    });
    // A draft cannot be an example of a filter.
    cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Inbox, cx)));
    open(cx, window, "a");
    press(cx, window, "m");
    assert!(!cx.read(|cx| fax.read(cx).smart.picker_open()));
}

#[gpui_kit::test]
fn a_filter_hides_only_mail_of_a_known_sender_and_the_log_undoes_it(cx: &mut TestAppContext) {
    let (window, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            for thread in &mut fax.threads {
                thread.messages[0].unread = true;
                thread.messages[0].label_ids.push("UNREAD".into());
            }
            // A stranger, whose mail says what the example says.
            fax.threads[1].messages[0].from_email = "mallory@other.example.com".into();
            let example = &fax.threads[0].messages[0];
            fax.smart.texts = Arc::new(crate::smart::Texts::from([(
                example.id.clone(),
                crate::smart::ExampleText::of(example),
            )]));
            fax.smart.store.filters[0].add_example(crate::smart::Example {
                thread_id: "a".into(),
                message_id: "a-1".into(),
                matches: true,
            });
            fax.cache.set_answer("b", "b-1", 1, answer(0.99, false));
            fax.cache.set_answer("c", "c-1", 1, answer(0.8, false));
        })
    });
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            fax.set_view(View::Smart(1), cx);
            fax.edit_view_filter(window, cx);
            let editor = fax.smart.editor.as_mut().unwrap();
            editor.mode = crate::smart::Mode::On;
            editor.label = Some("L2".into());
            (editor.star, editor.skip_inbox, editor.mark_read) = (true, true, true);
            fax.save_editor(window, cx);
            fax.set_view(View::Inbox, cx);
        })
    })
    .unwrap();
    let find = |fax: &Fax, id: &str| {
        let stored = fax.store.values().map(|s| &s.thread);
        fax.threads.iter().chain(stored).find(|t| t.id == id).unwrap().clone()
    };
    cx.read(|cx| {
        let fax = fax.read(cx);
        // The example is the mail of a known sender at 1.0: it is hidden.
        let a = find(fax, "a");
        assert!(a.has_label("L2") && a.has_label("STARRED"));
        assert!(!a.has_label("INBOX") && !a.has_label("UNREAD"));
        assert!(!fax.listed.iter().any(|r| r.id == "a"));
        // The stranger at 0.99 and the known sender at 0.8 get the label and the
        // star, and stay in the inbox, unread.
        for id in ["b", "c"] {
            let thread = find(fax, id);
            assert!(thread.has_label("L2") && thread.has_label("STARRED"), "{id}");
            assert!(thread.has_label("INBOX") && thread.has_label("UNREAD"), "{id}");
        }
        let log = &fax.smart.log.entries;
        assert_eq!(log.len(), 3);
        assert_eq!(log[2].thread, "a");
        assert!(log[2].acts.contains(&crate::smart::Act::SkipInbox));
        assert!(log[2].acts.contains(&crate::smart::Act::MarkRead));
        assert!(!log[1].acts.iter().any(|act| act.hides()));
    });
    press(cx, window, "shift-h");
    assert_eq!(cx.read(|cx| fax.read(cx).smart.log_view), Some(0));
    press(cx, window, "j");
    press(cx, window, "j");
    press(cx, window, "enter");
    cx.read(|cx| {
        let fax = fax.read(cx);
        let a = find(fax, "a");
        assert!(a.has_label("INBOX") && a.has_label("UNREAD"));
        assert!(!a.has_label("L2") && !a.has_label("STARRED"));
        assert!(fax.smart.log.entries[2].undone);
        // The answer stays acted on, so the filter does not hide it again.
        assert!(fax.cache.answers("a", "a-1").unwrap()[&1].acted);
    });
    press(cx, window, "escape");
    assert_eq!(cx.read(|cx| fax.read(cx).smart.log_view), None);
}

#[gpui_kit::test]
fn jev_reads_a_thread_once_for_the_triage_and_the_filters(cx: &mut TestAppContext) {
    let (_, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            // Each thread has its triage, and the filter has no answers yet.
            let jobs = fax.jev_jobs();
            assert_eq!(jobs.len(), 3);
            assert!(jobs.iter().all(|job| job.triage.is_some() && job.filters.len() == 1));
            // A current answer needs no request. An answer of an older revision does.
            fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
            fax.smart.store.get_mut(1).unwrap().set_text("Trips", "Flights.");
            fax.cache.set_answer("b", "b-1", 1, crate::smart::Answer { revision: 1, ..answer(0.9, false) });
            let ids: Vec<String> = fax.jev_jobs().iter().map(|j| j.thread.id.clone()).collect();
            assert_eq!(ids, ["a", "c"]);
            // A filter waits for the texts of its examples. Then only the triage is due.
            let filter = fax.smart.store.get_mut(1).unwrap();
            filter.add_example(crate::smart::Example {
                thread_id: "x".into(),
                message_id: "x-1".into(),
                matches: true,
            });
            assert!(fax.jev_jobs().is_empty());
            fax.triage.remove("c");
            let jobs = fax.jev_jobs();
            assert_eq!(jobs.len(), 1);
            assert!(jobs[0].triage.is_none() && jobs[0].filters.is_empty());
            // An off filter is not asked.
            fax.smart.store.get_mut(1).unwrap().mode = crate::smart::Mode::Off;
            fax.triage.insert("c".into(), Triage { action: 0.1, category: Category::Update });
            assert!(fax.jev_jobs().is_empty());
        })
    });
}

#[gpui_kit::test]
fn the_answers_keep_the_revision_that_jev_read(cx: &mut TestAppContext) {
    let (_, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            let thread = fax.threads[0].clone();
            let asked = crate::ui::Asked {
                triage: Triage { action: 0.1, category: Category::Update },
                revisions: HashMap::from([(1, 4)]),
                answers: HashMap::new(),
                acted: Default::default(),
                done: Default::default(),
                change: crate::ui::Change { add: Vec::new(), remove: Vec::new() },
            };
            fax.take_answers(&thread, &asked);
            // A missing answer is no match, so the filter is not asked again.
            let answer = fax.cache.answers("a", "a-1").unwrap()[&1];
            assert_eq!((answer.revision, answer.probability), (4, 0.0));
        })
    });
}

#[gpui_kit::test]
fn without_a_jev_key_smart_filters_send_no_request(cx: &mut TestAppContext) {
    let (_, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            fax.smart.store.filters[0].add_example(crate::smart::Example {
                thread_id: "a".into(),
                message_id: "a-9".into(),
                matches: true,
            });
            assert!(fax.jev_key().is_none());
            fax.load_examples(cx);
            assert!(!fax.smart.loading);
            fax.setup.demo_key = Some(crate::config::KeySource::Keychain);
            fax.load_examples(cx);
            assert!(fax.smart.loading);
        })
    });
}

#[gpui_kit::test]
fn the_filter_editor_makes_a_label_with_the_name_of_the_filter(cx: &mut TestAppContext) {
    let (window, fax) = inbox(cx, true);
    open(cx, window, "b");
    press(cx, window, "m");
    press(cx, window, "enter");
    let chip = |cx: &mut TestAppContext, text: &str| {
        cx.update_window(window, |_, window, cx| window.input(text, cx)).unwrap();
        cx.read(|cx| fax.read(cx).new_label_name(cx))
    };
    // A label has this name, so there is no chip to make it.
    assert_eq!(chip(cx, "Travel"), None);
    assert_eq!(chip(cx, " plans").as_deref(), Some("Travel plans"));
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| fax.new_filter_label(window, cx));
    })
    .unwrap();
    cx.read(|cx| {
        let fax = fax.read(cx);
        let label = fax.user_labels.iter().find(|l| l.name == "Travel plans").unwrap();
        assert_eq!(fax.smart.editor.as_ref().unwrap().label.as_ref(), Some(&label.id));
        // The thread gets the label only when the filter is on and saved.
        assert!(!fax.threads.iter().any(|t| t.has_label(&label.id)));
    });
}

#[gpui_kit::test]
fn a_new_filter_gets_a_suggested_description_and_cmd_shift_e_suggests_again(
    cx: &mut TestAppContext,
) {
    let (window, fax) = inbox(cx, true);
    open(cx, window, "b");
    press(cx, window, "m");
    press(cx, window, "enter");
    let read = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let fax = fax.read(cx);
            let thread = fax.threads.iter().find(|t| t.id == "b").unwrap();
            let text = crate::smart::ExampleText::of(thread.last());
            let category = fax.triage.get("b").map(|t| t.category.name());
            let expected = crate::smart_suggest::suggest(&[&text], category).unwrap();
            let editor = fax.smart.editor.as_ref().unwrap();
            (expected, editor.description.read(cx).value().to_string())
        })
    };
    let (expected, value) = read(cx);
    assert_eq!(value, expected);
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            let description = fax.smart.editor.as_ref().unwrap().description.clone();
            description.update(cx, |d, cx| d.set_value("", window, cx));
        })
    })
    .unwrap();
    assert_eq!(read(cx).1, "");
    press(cx, window, "cmd-shift-e");
    assert_eq!(read(cx).1, expected);
}

#[gpui_kit::test]
fn the_filter_editor_makes_a_gmail_filter_for_the_sender_of_its_examples(
    cx: &mut TestAppContext,
) {
    let (window, fax) = inbox(cx, true);
    open(cx, window, "b");
    press(cx, window, "m");
    press(cx, window, "enter");
    cx.update_window(window, |_, window, cx| window.input("News", cx)).unwrap();
    // Without an action, there is nothing for Gmail to do.
    press(cx, window, "cmd-shift-g");
    assert!(cx.read(|cx| fax.read(cx).filter_list.is_none()));
    let sender = cx.read(|cx| {
        let fax = fax.read(cx);
        fax.threads.iter().find(|t| t.id == "b").unwrap().last().from_email.clone()
    });
    let label = cx.update(|cx| {
        fax.update(cx, |fax, _| {
            let label = fax.user_labels[0].id.clone();
            let editor = fax.smart.editor.as_mut().unwrap();
            editor.label = Some(label.clone());
            editor.skip_inbox = true;
            label
        })
    });
    press(cx, window, "cmd-shift-g");
    cx.read(|cx| {
        let fax = fax.read(cx);
        // The smart filter is saved, and the Filters dialog shows the new filter.
        assert!(fax.smart.editor.is_none());
        assert_eq!(fax.smart.store.filters.len(), 1);
        let Some(Ok(filters)) = &fax.filter_list.as_ref().unwrap().filters else {
            panic!("no filters");
        };
        let created = filters.last().unwrap();
        assert_eq!(created.criteria.from.as_deref(), Some(sender.as_str()));
        assert_eq!(created.action.add_label_ids, [label]);
        assert_eq!(created.action.remove_label_ids, ["INBOX"]);
    });
}

#[gpui_kit::test]
fn a_token_without_the_new_scope_asks_to_sign_in_again_and_keeps_the_data(
    cx: &mut TestAppContext,
) {
    let (_, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            let session = fax.gmail.clone().unwrap();
            fax.take_labels(&session, Err(anyhow::anyhow!(oauth::NEW_PERMISSION)), cx);
        })
    });
    cx.read(|cx| {
        let fax = fax.read(cx);
        // No session, so no more requests: the sign-in screen shows, with the reason.
        assert!(fax.gmail.is_none());
        assert_eq!(fax.status.as_ref(), oauth::NEW_PERMISSION);
    });
    // A missing scope keeps the files of the account. A revoked token deletes them.
    let wrapped = format!("labels: {}", oauth::NEW_PERMISSION);
    assert_eq!(session_end(&wrapped), Some(SessionEnd::SignInAgain));
    let revoked = "Google revoked the session. Sign in again.";
    assert_eq!(session_end(revoked), Some(SessionEnd::SignOut));
    assert_eq!(session_end("HTTP 500"), None);
}

#[gpui_kit::test]
fn escape_closes_the_filter_editor_and_a_deleted_filter_leaves(cx: &mut TestAppContext) {
    let (window, fax) = with_filter(cx);
    cx.update(|cx| {
        fax.update(cx, |fax, cx| {
            fax.cache.set_answer("a", "a-1", 1, answer(0.9, false));
            fax.set_view(View::Smart(1), cx);
        })
    });
    press(cx, window, "shift-m");
    assert!(cx.read(|cx| fax.read(cx).smart.editor.is_some()));
    press(cx, window, "escape");
    assert!(cx.read(|cx| fax.read(cx).smart.editor.is_none()));
    press(cx, window, "shift-m");
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            fax.delete_filter(window, cx);
            assert!(!fax.smart.store.filters.is_empty(), "the first click asks");
            fax.delete_filter(window, cx);
        })
    })
    .unwrap();
    cx.read(|cx| {
        let fax = fax.read(cx);
        assert!(fax.smart.store.filters.is_empty());
        assert!(fax.view == View::Inbox);
        assert!(fax.cache.answers("a", "a-1").unwrap().is_empty());
    });
}
