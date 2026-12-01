//! Helpers for the tests of the app view and its feature modules.

use std::sync::Arc;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions};
use super::{Fax, Row};
use crate::config::Config;
use crate::gmail::{Fetched, Gmail, Label, Message, Thread, ThreadRef};
use crate::theme;

pub(super) fn thread(id: &str) -> Thread {
    Thread {
        id: id.into(),
        messages: vec![Message {
            id: format!("{id}-1"),
            from_name: "Ann Lee".into(),
            from_email: "ann@example.com".into(),
            to: "me@example.com".into(),
            subject: format!("Subject {id}"),
            date: 1_700_000_000_000,
            snippet: String::new(),
            body: "First line\nSecond line".into(),
            html: None,
            unread: false,
            label_ids: vec!["INBOX".into()],
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }],
    }
}

pub(super) fn label(id: &str, name: &str, user: bool) -> Label {
    Label {
        id: id.into(),
        name: name.into(),
        user,
        color: Some("#ffad46".into()),
    }
}

pub(super) fn config() -> Config {
    Config {
        google_client_id: "id".into(),
        google_client_secret: "secret".into(),
        client_from: crate::config::KeySource::Keychain,
        typesafe_api_key: None,
        jev_key_from: None,
    }
}

pub(super) fn order(fax: &Fax) -> Vec<String> {
    fax.rows()
        .iter()
        .map(|row| match row {
            Row::Header(group, count) => format!("{} {count}", fax.group_title(*group)),
            Row::Thread(_, Some(index)) => fax.threads[*index].id.clone(),
            Row::Thread(at, None) => format!("loading {}", fax.listed[*at].id),
        })
        .collect()
}

pub(super) fn listed(id: &str, history_id: &str) -> ThreadRef {
    ThreadRef {
        id: id.into(),
        history_id: history_id.into(),
    }
}

pub(super) fn fetched(id: &str, history_id: &str, full: bool) -> Fetched {
    let mut thread = thread(id);
    if !full {
        thread.messages[0].body.clear();
    }
    Fetched {
        thread,
        history_id: history_id.into(),
        full,
    }
}

/// The id of the sync that runs.
pub(super) fn run(fax: &Fax) -> u64 {
    fax.run.as_ref().expect("a sync runs").id
}

pub(super) fn refs(ids: &[&str]) -> Vec<ThreadRef> {
    ids.iter().map(|id| listed(id, "1")).collect()
}

/// A window with the threads "a", "b" and "c" in the inbox, signed in to an
/// account whose requests fail without network. `demo` makes the requests stay local.
pub(super) fn inbox(
    cx: &mut TestAppContext,
    demo: bool,
) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
    let (window, fax) = cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load_fonts(cx);
        theme::apply(WindowAppearance::Dark, cx);
        let configured = if demo { Err("Demo mode".into()) } else { Ok(config()) };
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            cx.new(|cx| Fax::new(configured, None, window, cx))
        })
        .unwrap()
    });
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| {
            fax.gmail = Some(Arc::new(Gmail::offline()));
            fax.set_labels(vec![label("L1", "Clients", true), label("L2", "Travel", true)]);
            fax.set_listed(
                vec![listed("a", "1"), listed("b", "1"), listed("c", "1")],
                vec![fetched("a", "1", true), fetched("b", "1", true), fetched("c", "1", true)],
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    (window, fax)
}

pub(super) fn ids(fax: &Fax) -> Vec<String> {
    fax.threads.iter().map(|t| t.id.clone()).collect()
}

pub(super) fn press(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

pub(super) fn open(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &str) {
    cx.update_window(window, |_, window, cx| {
        window.click(SharedString::from(format!("thread-{id}")), cx)
    })
    .unwrap();
}

pub(super) fn input(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
}

/// Give "a" two messages: Ann wrote to the user and Bob, with Cy in Cc,
/// and the user answered Ann. Keep each message that the app sends.
pub(super) fn conversation(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) {
    cx.update(|cx| {
        fax.update(cx, |fax, _| {
            fax.me = "me@example.com".into();
            let thread = &mut fax.threads[0];
            let first = &mut thread.messages[0];
            first.to = "me@example.com, Bob <bob@example.com>".into();
            first.cc = "Cy <cy@example.com>".into();
            first.rfc_id = "<a1@example.com>".into();
            first.attachments = vec![crate::gmail::Attachment {
                part_id: "1".into(),
                name: "plan.pdf".into(),
                mime_type: "application/pdf".into(),
                size: 4,
                content_id: None,
                inline: false,
                body: crate::gmail::AttachmentBody::Id("x".into()),
            }];
            let mut second = first.clone();
            second.id = "a-2".into();
            (second.from_name, second.from_email) = ("Me".into(), "me@example.com".into());
            second.to = "Ann Lee <ann@example.com>".into();
            second.cc = String::new();
            second.rfc_id = "<a2@example.com>".into();
            second.references = "<a1@example.com>".into();
            second.subject = "Re: Subject a".into();
            second.attachments = Vec::new();
            thread.messages.push(second);
            fax.fixture = Some(Vec::new());
        })
    });
}

pub(super) fn outbox(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<String> {
    cx.read(|cx| fax.read(cx).outbox.clone())
}

/// A click on a link of the mail view.
pub(super) fn answer_link(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, fax: &gpui_kit::Entity<Fax>, url: String) {
    cx.update_window(window, |_, window, cx| {
        fax.update(cx, |fax, cx| fax.mail_link(&url, window, cx))
    })
    .unwrap();
}

/// The link of a control of a message header: `path` is `<kind>/<id>`.
pub(super) fn page_link(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, path: &str) -> String {
    cx.read(|cx| format!("fax:{}/{path}", fax.read(cx).files.token))
}

pub(super) fn names(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|n| format!("t{n:03}")).collect()
}

pub(super) fn refs_of(ids: &[String]) -> Vec<ThreadRef> {
    ids.iter().map(|id| listed(id, "1")).collect()
}

/// Give the sync that runs the data of each thread that it wants.
pub(super) fn fetch_all(fax: &mut Fax, session: &Arc<Gmail>, cx: &mut gpui_kit::Context<Fax>) {
    while fax.run.as_ref().is_some_and(|run| run.wanted.is_some()) {
        let piece = fax.piece();
        let arrived = piece.iter().map(|(id, _)| fetched(id, "1", false)).collect();
        fax.take_piece(run(fax), session, piece.len(), arrived, Ok(()), cx);
    }
}

/// Scroll the list so that the row `at` of the list is the top row in view.
pub(super) fn scroll(fax: &mut Fax, at: usize, cx: &mut gpui_kit::Context<Fax>) {
    fax.seen = at;
    fax.load_near(cx);
}

pub(super) fn listed_ids(fax: &Fax) -> Vec<String> {
    fax.listed.iter().map(|r| r.id.clone()).collect()
}

pub(super) fn selection(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<String> {
    cx.read(|cx| {
        let fax = fax.read(cx);
        let mut ids: Vec<String> = fax
            .threads
            .iter()
            .filter(|t| fax.selection.contains(&t.id))
            .map(|t| t.id.clone())
            .collect();
        ids.sort();
        ids
    })
}

pub(super) fn demo_drafts(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<(crate::gmail::drafts::DraftRef, String)> {
    cx.run_until_parked();
    cx.read(|cx| fax.read(cx).demo_drafts_now())
}
