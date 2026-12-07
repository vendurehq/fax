//! The reply box opens on demand. A thread opens without it, and the end of the
//! thread has a row with Reply, Reply all and Forward. `r` or a click on Reply
//! opens the box. Escape and a send close it. `⌘`-click on Reply, and `⌘⇧P` in
//! the box, open the reply in the composer.

use gpui_kit::*;

use super::Fax;
use super::attach;
use super::drafts;
use super::respond::Answer;
use crate::editor::Parts;
use crate::gmail::Thread;
use crate::reply::Respond;

impl Fax {
    /// `r` or a click on Reply: show the reply box below the thread, with the
    /// caret in it. The box stays below the mail view, so it is always in view.
    pub(super) fn open_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_thread().is_none() || !self.selection.is_empty() {
            return;
        }
        let opens = !self.reply_open;
        self.reply_open = true;
        self.reply.update(cx, |reply, cx| reply.focus(window, cx));
        if opens {
            // The web view gets its frame at the next paint. WebKit scrolls the
            // caret into the old, small frame, so the first line is clipped.
            // The caret of a box that opens is at the start.
            let reply = self.reply.clone();
            window.on_next_frame(move |_, cx| reply.update(cx, |reply, cx| reply.script("fax.scroll(0)", cx)));
        }
        if opens {
            self.reload_at_newest(cx);
        }
        cx.notify();
    }

    /// Escape in the reply box: save its text as a draft, then close it. An empty
    /// box saves nothing.
    pub(super) fn close_reply_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reply(cx);
        self.reset_reply(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Close the reply box and start it again empty, for the open thread. The page
    /// shows the draft of the box again.
    pub(super) fn reset_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reload = self.reply_open;
        self.reply_open = false;
        self.reply_picker = None;
        self.close_reply_signatures();
        self.end_chip_preview_of(super::attach_preview::Owner::Reply, cx);
        let signature = self.reply_signature(cx);
        self.reply
            .update(cx, |reply, cx| reply.reset(signature, window, cx));
        self.reply_files = attach::FileList::default();
        if reload {
            self.reload_at_newest(cx);
        }
    }

    /// Load the page again for the state of the reply box: the end row and the
    /// draft of the box show only while the box is closed. The page shows the
    /// newest message.
    fn reload_at_newest(&mut self, cx: &mut Context<Self>) {
        let hidden = self.hidden_draft();
        let Some(newest) = self
            .selected_thread()
            .and_then(|thread| thread.messages.iter().rev().find(|m| Some(&m.id) != hidden.as_ref()))
        else {
            return;
        };
        self.folds.anchor = Some(format!("m-{}", newest.id));
        self.load_mail(cx);
    }

    /// A click on Reply, Reply all or Forward, for the message `id` or else the
    /// newest message. Reply to the newest message opens the reply box. With
    /// `command`, and for an older message, the composer opens.
    pub(super) fn answer(
        &mut self,
        kind: Respond,
        id: Option<&str>,
        command: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let newest = self.selected_thread().map(|thread| thread.last().id.clone());
        let box_answers = id.is_none() || id.map(str::to_string) == newest;
        if kind == Respond::Reply && !command && box_answers {
            return self.open_reply(window, cx);
        }
        self.respond(kind, id, window, cx);
    }

    /// `⌘⇧P` in the reply box: ask for its parts, to move them into the composer.
    pub(super) fn move_reply_out(&mut self, cx: &mut Context<Self>) {
        if !self.reply_open {
            return;
        }
        if self.compose.is_some() {
            return self.set_status("Close the open message first", cx);
        }
        self.reply_move = true;
        self.reply.update(cx, |reply, cx| reply.send(cx));
    }

    /// The parts of the reply box arrived for `⌘⇧P`. The composer opens with the
    /// reply: the recipients, the text, the signature, the quote and the files. The
    /// draft of the box goes with it.
    pub(super) fn move_reply(&mut self, parts: Parts, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.selected_thread().cloned() else {
            return;
        };
        let original = thread.last().clone();
        let quote = self.reply.read(cx).quote().cloned();
        let files = self.reply_files.take();
        let from = self.reply_alias(&original);
        let message = drafts::reply_message(&original, &self.my_addresses(), from, parts, quote.as_ref(), files);
        let Some(view) = self.open_compose(window, cx) else {
            return;
        };
        let moved = self.move_reply_job(view.clone(), message.files.clone(), quote);
        let marker = crate::drafts::Marker::new(Some(Respond::Reply));
        let content = crate::drafts::of_outgoing(&message, &marker);
        view.update(cx, |composer, cx| {
            composer.open_draft(&content, message.files.clone(), true, window, cx)
        });
        if moved {
            // The content as it came over, so that a close without a change saves nothing.
            view.update(cx, |composer, cx| composer.snapshot(cx));
        }
        if let Some(compose) = &mut self.compose {
            compose.answer = Some(Answer {
                thread_id: thread.id.clone(),
                message: original,
                kind: Respond::Reply,
            });
        }
        // The job went to the composer, so the box closes without a save.
        self.reset_reply(window, cx);
        cx.notify();
    }

    /// Gmail accepted a send: a short notice says so.
    pub(super) fn sent(&mut self, cx: &mut Context<Self>) {
        self.show_notice("Sent".into(), None, cx);
    }

    /// The draft of the open reply box, which the page leaves out.
    pub(super) fn hidden_draft(&self) -> Option<String> {
        self.reply_open.then(|| self.reply_draft_message()).flatten()
    }
}

/// `thread` without the message `hidden`. A thread keeps at least one message.
pub(super) fn without(thread: &Thread, hidden: &str) -> Option<Thread> {
    let mut shown = thread.clone();
    shown.messages.retain(|m| m.id != hidden);
    (!shown.messages.is_empty() && shown.messages.len() < thread.messages.len()).then_some(shown)
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, Focusable as _, Modifiers, SharedString, TestAppContext};
    use crate::gmail::drafts::DraftRef;
    use crate::ui::test_support::{answer_link, conversation, demo_drafts, inbox, input, open, outbox, page_link, press};

    fn is_open(cx: &mut TestAppContext, fax: &gpui_kit::Entity<crate::ui::Fax>) -> bool {
        cx.read(|cx| fax.read(cx).reply_open)
    }

    fn reply_focused(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, fax: &gpui_kit::Entity<crate::ui::Fax>) -> bool {
        cx.update_window(window, |_, window, cx| {
            let reply = fax.read(cx).reply.clone();
            reply.read(cx).focus_handle(cx).contains_focused(window, cx)
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_thread_opens_without_the_reply_box_and_r_opens_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        assert!(!is_open(cx, &fax));
        assert!(!reply_focused(cx, window, &fax));
        press(cx, window, "r");
        assert!(is_open(cx, &fax));
        assert!(reply_focused(cx, window, &fax));
        // The next thread opens without it.
        open(cx, window, "b");
        assert!(!is_open(cx, &fax));
    }

    #[gpui_kit::test]
    fn the_reply_button_opens_the_box_and_a_command_click_opens_the_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        cx.update_window(window, |_, window, cx| window.click(SharedString::from("reply"), cx))
            .unwrap();
        assert!(is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));

        cx.update_window(window, |_, window, cx| {
            window.click_with_modifiers(SharedString::from("reply"), Modifiers::command(), cx)
        })
        .unwrap();
        assert!(!is_open(cx, &fax));
        let (to, cc, subject) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!((to, cc), (vec!["Ann Lee <ann@example.com>".to_string()], vec![]));
        assert_eq!(subject, "Re: Subject a");
    }

    #[gpui_kit::test]
    fn the_reply_link_of_the_newest_message_opens_the_box(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let link = page_link(cx, &fax, "reply/a-2");
        answer_link(cx, window, &fax, link.clone());
        assert!(is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        press(cx, window, "escape");
        // A command click opens the composer. Each open and close of the box
        // loads the page again, with a new token.
        let link = page_link(cx, &fax, "reply/a-2");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.mail_link(&link, true, window, cx))
        })
        .unwrap();
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
        press(cx, window, "escape");
        // The reply box answers only the newest message. An older one opens the composer.
        let link = page_link(cx, &fax, "reply/a-1");
        answer_link(cx, window, &fax, link);
        assert!(!is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
    }

    #[gpui_kit::test]
    fn escape_closes_an_empty_box_and_saves_a_box_with_text(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
        assert!(demo_drafts(cx, &fax).is_empty());

        press(cx, window, "r");
        input(cx, window, "Draft text");
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
        let drafts = demo_drafts(cx, &fax);
        assert_eq!(drafts.len(), 1);
        let opened = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1);
        assert!(opened.message.body.contains("Draft text"), "{}", opened.message.body);
        // The box opens again empty.
        press(cx, window, "r");
        assert!(cx.read(|cx| fax.read(cx).reply.read(cx).is_empty(cx)));
    }

    #[gpui_kit::test]
    fn escape_ends_the_chip_preview_of_the_box(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        press(cx, window, "r");
        let dir = std::env::temp_dir().join(format!("fax-test-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plan.pdf");
        std::fs::write(&path, b"data").unwrap();
        let file = crate::attach::file(&path).unwrap();
        cx.update(|cx| fax.update(cx, |fax, cx| fax.reply_files.add(vec![file], cx)));
        press(cx, window, "cmd-y");
        assert!(cx.read(|cx| fax.read(cx).files.chip.is_some()));
        // Back in the text, Escape closes the box.
        cx.update_window(window, |_, window, cx| fax.update(cx, |fax, cx| fax.reply.update(cx, |reply, cx| reply.focus(window, cx))))
            .unwrap();
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).files.chip.is_none()));
    }

    #[gpui_kit::test]
    fn the_page_loads_again_without_the_end_row_while_the_box_is_open(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let token = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).files.token.clone());
        let anchor = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).folds.anchor.clone());
        let closed = token(cx);
        press(cx, window, "r");
        let opened = token(cx);
        assert_ne!(opened, closed);
        assert_eq!(anchor(cx), Some("m-a-2".into()));
        // A second Reply does not load the page again.
        press(cx, window, "r");
        assert_eq!(token(cx), opened);
        press(cx, window, "escape");
        assert_ne!(token(cx), opened);
    }

    #[gpui_kit::test]
    fn a_send_closes_the_box(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Thanks");
        press(cx, window, "cmd-enter");
        cx.run_until_parked();
        assert!(!is_open(cx, &fax));
        assert_eq!(outbox(cx, &fax).len(), 1);
    }

    #[gpui_kit::test]
    fn the_draft_of_the_open_box_is_not_in_the_page(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Draft text");
        cx.update(|cx| fax.update(cx, |fax, cx| fax.save_now(cx)));
        let drafts = demo_drafts(cx, &fax);
        let DraftRef { message_id, .. } = drafts[0].0.clone();
        // Gmail gives the thread with the draft as its newest message.
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let mut draft = fax.threads[0].messages[1].clone();
                draft.id = message_id.clone();
                draft.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
                fax.threads[0].messages.push(draft);
            })
        });
        let shown = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let fax = fax.read(cx);
                let thread = fax.selected_thread().unwrap();
                match fax.hidden_draft() {
                    Some(id) => super::without(thread, &id).unwrap_or_else(|| thread.clone()),
                    None => thread.clone(),
                }
                .messages
                .iter()
                .map(|m| m.id.clone())
                .collect::<Vec<_>>()
            })
        };
        assert_eq!(shown(cx), ["a-1", "a-2"]);
        press(cx, window, "escape");
        cx.run_until_parked();
        assert_eq!(shown(cx), ["a-1", "a-2", message_id.as_str()]);
    }

    #[gpui_kit::test]
    fn the_move_key_opens_the_reply_in_the_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.demo_drafts(false, cx)));
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Moved text");
        cx.update(|cx| fax.update(cx, |fax, cx| fax.save_now(cx)));
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        press(cx, window, "cmd-shift-p");
        assert!(!is_open(cx, &fax));
        let (to, _, subject) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["Ann Lee <ann@example.com>"]);
        assert_eq!(subject, "Re: Subject a");
        press(cx, window, "cmd-enter");
        cx.run_until_parked();
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        for line in ["threadId: a\r\n", "In-Reply-To: <a2@example.com>", "Moved text"] {
            assert!(sent[0].contains(line), "{line:?} in {}", sent[0]);
        }
        // The draft of the box went with the reply: no second draft.
        assert!(demo_drafts(cx, &fax).len() <= 1);
    }
}
