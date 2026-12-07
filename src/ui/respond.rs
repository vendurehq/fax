//! Reply all, reply to one message and forward. These open the composer
//! with the recipients, the subject and the quoted original. The quick
//! reply in the reply box answers the newest message.

use gpui_kit::*;

use super::Fax;
use super::attach as attach_ui;
use super::from;
use crate::attach::Attached;
use crate::compose::Outgoing;
use crate::gmail::{Alias, Draft, Message};
use crate::mime;
use crate::reply::{self, Quote, Respond};
use crate::signature::Signature;

/// The message that the open composer answers.
pub struct Answer {
    pub thread_id: String,
    pub message: Message,
    pub kind: Respond,
}

/// A link of a message header in the mail view:
/// `fax:<token>/<kind>/<message id>`. The mail view has no script, so its
/// controls are links. Only the header links of the page with `token` have
/// the token. A link, a form or a refresh of the mail itself gives `None`.
pub fn parse_link(url: &str, token: &str) -> Option<(Respond, String)> {
    let (given, rest) = url.strip_prefix("fax:")?.split_once('/')?;
    if token.len() < 16 || given != token {
        return None;
    }
    let (kind, id) = rest.split_once('/')?;
    let kind = match kind {
        "reply" => Respond::Reply,
        "reply-all" => Respond::ReplyAll,
        "forward" => Respond::Forward,
        _ => return None,
    };
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| (kind, id.to_string()))
}

/// The draft link of a message header: `fax:<token>/draft/<message id>`.
pub fn parse_draft_link(url: &str, token: &str) -> Option<String> {
    let (given, rest) = url.strip_prefix("fax:")?.split_once('/')?;
    let id = rest.strip_prefix("draft/")?;
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (token.len() >= 16 && given == token && plain).then(|| id.to_string())
}

/// The draft of `message`. `original` is the message that it answers or
/// forwards. `files` are the loaded files of `message`.
pub fn draft<'a>(
    message: &'a Outgoing,
    original: Option<&'a Message>,
    files: &'a [mime::File],
) -> Draft<'a> {
    Draft {
        from: message.from.as_deref(),
        reply_address: message.reply_address.as_deref(),
        marker: None,
        to: &message.to,
        cc: &message.cc,
        bcc: &message.bcc,
        subject: &message.subject,
        body: &message.text,
        html: Some(&message.html),
        reply_to: original,
        inline: &message.inline,
        files,
    }
}

impl Fax {
    /// The addresses of the user: the account and its send-as addresses.
    pub(super) fn my_addresses(&self) -> Vec<String> {
        std::iter::once(self.me.clone())
            .chain(self.aliases.iter().map(|alias| alias.email.clone()))
            .collect()
    }

    /// The send-as address of a reply to `original`: the choice of the user in
    /// the reply box, or else the address that got the message.
    pub(super) fn reply_alias(&self, original: &Message) -> Option<&Alias> {
        let chosen = self
            .reply_from
            .as_deref()
            .filter(|_| self.selected_thread().is_some_and(|thread| thread.last().id == original.id))
            .and_then(|email| from::find(&self.aliases, email));
        chosen.or_else(|| from::alias_for(&self.aliases, original))
    }

    /// The signature of the reply box: the reply default of its send-as address.
    /// Without send-as addresses, as in most scenes, it is that of the account.
    pub(super) fn reply_signature(&self, cx: &App) -> Option<Signature> {
        let email = self
            .selected_thread()
            .and_then(|thread| self.reply_alias(thread.last()))
            .map(|alias| alias.email.clone());
        self.default_signature(email.as_deref(), crate::signatures::Use::Reply, cx)
    }

    /// The send-as addresses arrived. The default one gives the signature.
    pub(super) fn set_aliases(&mut self, aliases: Vec<Alias>, cx: &mut Context<Self>) {
        let signature = crate::gmail::default_alias(&aliases).and_then(|alias| alias.signature.clone());
        // The primary address gives the name of the account in the sidebar.
        self.me_name = crate::gmail::primary_alias(&aliases)
            .map(|alias| alias.name.clone())
            .unwrap_or_default();
        self.aliases = aliases;
        if let Some(compose) = &self.compose {
            let aliases = self.aliases.clone();
            compose
                .view
                .update(cx, |composer, cx| composer.set_aliases(aliases, cx));
        }
        self.set_signature(signature, cx);
    }

    /// `⌘⇧F` or a click: open or close the list of the From addresses of the reply box.
    pub(super) fn toggle_reply_from(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aliases.len() < 2 {
            return;
        }
        match self.reply_picker.take() {
            Some(picker) => picker.close(window, cx),
            None => {
                let current = self.reply_from_alias().map(|alias| alias.email.clone());
                let index = current
                    .and_then(|email| self.aliases.iter().position(|alias| alias.email == email))
                    .unwrap_or(0);
                self.reply_picker = Some(from::Picker::open(index, window, cx));
            }
        }
        cx.notify();
    }

    /// The send-as address of the reply box.
    pub(super) fn reply_from_alias(&self) -> Option<&Alias> {
        self.selected_thread().and_then(|thread| self.reply_alias(thread.last()))
    }

    pub(super) fn pick_reply_from(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.reply_picker.take() {
            picker.close(window, cx);
        }
        let Some(alias) = self.aliases.get(index).cloned() else {
            return;
        };
        if self.reply_from_alias().is_some_and(|current| current.email == alias.email) {
            return cx.notify();
        }
        let signature = self.default_signature(Some(&alias.email), crate::signatures::Use::Reply, cx);
        self.reply_from = Some(alias.email);
        self.reply
            .update(cx, |reply, cx| reply.swap_signature(signature, cx));
        self.reply_changed(cx);
        cx.notify();
    }

    pub(super) fn reply_from_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.aliases.len();
        match self.reply_picker.as_mut().and_then(|picker| picker.key(key, count)) {
            Some(from::Key::Pick(index)) => self.pick_reply_from(index, window, cx),
            Some(from::Key::Close) => {
                if let Some(picker) = self.reply_picker.take() {
                    picker.close(window, cx);
                }
            }
            Some(from::Key::Moved) | None => {}
        }
        cx.notify();
    }

    /// The quote of `message` with the inline images that the mail view
    /// has, and the attachments that a forward carries. `None` while the
    /// bodies of the thread load.
    pub(super) fn quote_of(
        &self,
        thread_id: &str,
        message: &Message,
        kind: Respond,
    ) -> Option<(Quote, Vec<Attached>)> {
        if self.partial(thread_id) {
            return None;
        }
        let quote = Quote::new(message, kind).with_images(message, |id| {
            self.files
                .inline
                .get(&(message.id.clone(), id.to_string()))
                .cloned()
        });
        let files = match kind {
            Respond::Forward => attach_ui::forwarded(
                &message.id,
                reply::forwarded_attachments(message, &quote),
                self.fixture.is_some(),
            ),
            _ => Vec::new(),
        };
        Some((quote, files))
    }

    /// Open the composer for an answer to a message of the open thread:
    /// `id`, or else the newest message.
    pub(super) fn respond(
        &mut self,
        kind: Respond,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread) = self.selected_thread() else {
            return;
        };
        let message = match id {
            Some(id) => thread.messages.iter().find(|m| m.id == id),
            None => Some(thread.last()),
        };
        let (Some(message), thread_id) = (message.cloned(), thread.id.clone()) else {
            return;
        };
        let Some(view) = self.open_compose(window, cx) else {
            return;
        };
        let (to, cc) = reply::recipients(&message, &self.my_addresses(), kind);
        let subject = reply::subject(kind, &message.subject);
        let quote = self.quote_of(&thread_id, &message, kind);
        let files = quote.as_ref().map(|(_, files)| files.clone()).unwrap_or_default();
        let alias = from::alias_for(&self.aliases, &message).map(|alias| alias.email.clone());
        view.update(cx, |composer, cx| {
            composer.respond(to, cc, subject, quote, window, cx);
            if let Some(email) = alias {
                composer.set_from(&email, true, cx);
            }
        });
        if let Some(compose) = &mut self.compose {
            compose.answer = Some(Answer {
                thread_id,
                message,
                kind,
            });
        }
        self.load_forwarded(&files, cx);
    }

    /// A link of the mail view. Links of the mail itself and links of an
    /// older page have another token and do nothing. `command`: the user held
    /// `⌘` at the click.
    pub(super) fn mail_link(&mut self, url: &str, command: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((kind, id)) = parse_link(url, &self.files.token) {
            self.answer(kind, Some(&id), command, window, cx);
        }
    }

    /// The bodies of the thread `id` arrived. The reply box and the
    /// composer get the quotes that waited for them.
    pub(super) fn quotes_loaded(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) && !self.reply.read(cx).quoted() {
            let quote = self.selected_thread().and_then(|thread| {
                self.quote_of(id, thread.last(), Respond::Reply)
                    .map(|(quote, _)| quote)
            });
            self.reply
                .update(cx, |reply, cx| reply.set_quote(quote, cx));
        }
        let Some(compose) = &self.compose else {
            return;
        };
        let Some(answer) = compose.answer.as_ref().filter(|a| a.thread_id == id) else {
            return;
        };
        let message = self
            .threads
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.messages.iter().find(|m| m.id == answer.message.id));
        let Some(message) = message else {
            return;
        };
        let quote = self.quote_of(id, message, answer.kind);
        let files = quote.as_ref().map(|(_, files)| files.clone()).unwrap_or_default();
        let message = message.clone();
        let view = compose.view.clone();
        if let Some(answer) = self.compose.as_mut().and_then(|c| c.answer.as_mut()) {
            // The full message has the attachments that the metadata lacks.
            answer.message = message;
        }
        view.update(cx, |composer, cx| composer.set_quote(quote, cx));
        self.load_forwarded(&files, cx);
    }

    /// Demo mode keeps each message that it would send, for the checks of
    /// the scenes. It sends nothing.
    pub(super) fn record(
        &mut self,
        message: &Outgoing,
        original: Option<&Message>,
        thread_id: Option<&str>,
    ) {
        if self.fixture.is_none() {
            return;
        }
        // Demo files are bytes in memory, so this reads no file.
        let readable = match crate::attach::load(&message.files, &message.inline) {
            Ok(files) => draft(message, original, &files).readable(),
            Err(error) => format!("Not sent: {error}"),
        };
        self.outbox.push(format!(
            "threadId: {}\r\n{readable}",
            thread_id.unwrap_or_default()
        ));
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::collections::HashMap;
    use super::parse_link;
    use crate::gmail::{Message, Thread};
    use crate::mail_html::{Page, document};
    use crate::reply::Respond;
    use std::cell::RefCell;
    use std::rc::Rc;
    use gpui_kit::{AppContext as _, TestAppContext};
    use crate::ui::{Fax, View};
    use crate::compose;
    use crate::editor::{EditorEvent, Parts};
    use crate::signature::Signature;
    use crate::ui::test_support::{answer_link, conversation, fetched, inbox, input, listed, open, outbox, page_link, press, refs, run};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn reads_the_links_of_the_mail_view() {
        assert_eq!(
            parse_link(&format!("fax:{TOKEN}/reply-all/contract-0"), TOKEN),
            Some((Respond::ReplyAll, "contract-0".into()))
        );
        assert_eq!(
            parse_link(&format!("fax:{TOKEN}/forward/18c2f"), TOKEN),
            Some((Respond::Forward, "18c2f".into()))
        );
        for other in [
            format!("fax:{TOKEN}/delete/m1"),
            format!("fax:{TOKEN}/reply/"),
            format!("fax:{TOKEN}/reply/a b"),
            format!("fax:{TOKEN}/reply/../x"),
            // No token, a guessed token, an empty token.
            "fax:reply/m1".into(),
            format!("fax:{}/reply/m1", "0".repeat(32)),
            "fax:/reply/m1".into(),
            format!("fax-attachment:{TOKEN}/open/m1/1"),
            "https://example.com/reply/m1".into(),
        ] {
            assert_eq!(parse_link(&other, TOKEN), None, "{other}");
        }
        // A page without a token takes no link.
        assert_eq!(parse_link("fax:/reply/m1", ""), None);
    }

    /// Each `fax:` URL in `page`, from an attribute or a refresh.
    fn fax_urls(page: &str) -> Vec<String> {
        page.match_indices("fax:")
            .map(|(start, _)| {
                page[start..]
                    .split(['"', '\'', ' ', '>', '<', ';'])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn a_link_in_the_mail_cannot_answer_or_forward() {
        let hostile = "<a href=\"fax:reply-all/m\">a</a>\
            <a href=\"fax:0000000000000000/forward/m\">b</a>\
            <meta http-equiv=\"refresh\" content=\"0; url=fax:forward/m\">\
            <form action=\"fax:reply/m\"><button>c</button></form>\
            </template></div></div><header><nav class=\"answer\">\
            <a href=\"fax:/reply-all/m\">d</a></nav></header>";
        let message = Message {
            id: "m".into(),
            from_name: "Ann".into(),
            from_email: "ann@example.com".into(),
            to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            subject: "Plan".into(),
            date: 0,
            snippet: String::new(),
            body: String::new(),
            html: Some(hostile.into()),
            unread: false,
            label_ids: Vec::new(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        };
        let thread = Thread {
            id: "t".into(),
            messages: vec![message],
        };
        let inline = HashMap::new();
        let page = Page {
            token: TOKEN,
            me: "",
            address: "",
            inline: &inline,
            expanded: &Default::default(),
            quotes: &Default::default(),
            recipients: &Default::default(),
            original_colors: false,
            end_row: true,
        };
        let page = document(&thread, false, |_| String::new(), &page);
        let urls = fax_urls(&page);
        let taken: Vec<_> = urls.iter().filter_map(|url| parse_link(url, TOKEN)).collect();
        // Only the three controls of the header of the page, and the same three in
        // the row at the end of the thread.
        let three = [
            (Respond::Reply, "m".to_string()),
            (Respond::ReplyAll, "m".to_string()),
            (Respond::Forward, "m".to_string()),
        ];
        assert_eq!(taken, [three.clone(), three].concat(), "{urls:?}");
        assert_eq!(urls.len(), 6 + 5, "{urls:?}");
    }

    /// The reply to the open thread, as `send_reply` would send it.
    fn take_reply(
        cx: &mut TestAppContext,
        window: gpui_kit::AnyWindowHandle,
        fax: &gpui_kit::Entity<Fax>,
    ) -> Option<(compose::Outgoing, Thread)> {
        let parts: Rc<RefCell<Option<Parts>>> = Rc::default();
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        let _output = cx.update(|cx| {
            let parts = parts.clone();
            cx.subscribe(&reply, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(output) = event {
                    *parts.borrow_mut() = Some(output.clone());
                }
            })
        });
        cx.update(|cx| reply.update(cx, |reply, cx| reply.send(cx)));
        let mut parts = parts.take().expect("the reply box gives its parts");
        // The tests of the signature do not look at the quote.
        parts.quote = None;
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.take_reply(parts, window, cx))
        })
        .unwrap()
    }

    fn reply_signature(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> bool {
        cx.read(|cx| fax.read(cx).reply.read(cx).has_signature())
    }

    #[gpui_kit::test]
    fn a_reply_goes_from_the_address_that_got_the_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let alias = |email: &str, signature: &str| crate::gmail::Alias {
            email: email.into(),
            name: "Ann Lee".into(),
            reply_to: (email == "team@example.com").then(|| "help@example.com".into()),
            signature: Some(signature.into()),
            default: email == "me@example.com",
            primary: email == "me@example.com",
        };
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.threads[1].messages[0].to = "Team <team@example.com>".into();
                fax.set_aliases(vec![alias("me@example.com", "<p>Me</p>"), alias("team@example.com", "<p>Team</p>")], cx);
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <me@example.com>"));
        assert_eq!(reply.reply_address, None);
        assert!(reply.html.contains("<p>Me</p>"));

        open(cx, window, "b");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <team@example.com>"));
        assert_eq!(reply.reply_address.as_deref(), Some("help@example.com"));
        assert!(reply.html.contains("<p>Team</p>") && !reply.html.contains("<p>Me</p>"));
        // The aliases are addresses of the user.
        assert_eq!(reply.to, ["Ann Lee <ann@example.com>"]);

        // The key opens the list of the reply box. The choice changes the signature.
        press(cx, window, "r");
        press(cx, window, "cmd-shift-f");
        assert!(cx.read(|cx| fax.read(cx).reply_picker.is_some()));
        press(cx, window, "down");
        press(cx, window, "enter");
        assert!(cx.read(|cx| fax.read(cx).reply_picker.is_none()));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.from.as_deref(), Some("Ann Lee <me@example.com>"));
        assert!(reply.html.contains("<p>Me</p>") && !reply.html.contains("<p>Team</p>"));
    }

    #[gpui_kit::test]
    fn a_reply_gets_the_reply_default(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            let mut store = crate::signatures::Signatures::with(vec![crate::signatures::FaxSignature {
                id: "short".into(),
                name: "Short".into(),
                html: "<p>Ann · Example Ltd.</p>".into(),
            }]);
            let short = crate::signatures::Choice::Fax("short".into());
            store.set_default("", crate::signatures::Use::Reply, short).unwrap();
            cx.set_global(store);
            fax.update(cx, |fax, _| {
                fax.signature = Some(Signature::new("<p>Ann Lee</p>".into()));
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        let key = cx.read(|cx| fax.read(cx).reply.read(cx).signature_key().map(String::from));
        assert_eq!(key.as_deref(), Some("fax:short"));
    }

    #[gpui_kit::test]
    fn a_reply_has_the_signature_until_the_user_removes_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.signature = Some(Signature::new("<p>Ann Lee</p>".into()));
            })
        });
        open(cx, window, "a");
        press(cx, window, "r");
        assert!(reply_signature(cx, &fax));

        // An empty reply sends nothing, also with the signature.
        assert!(take_reply(cx, window, &fax).is_none());
        input(cx, window, "  ");
        assert!(take_reply(cx, window, &fax).is_none());

        // The text is Markdown. Each line break stays a line break.
        press(cx, window, "cmd-a");
        input(cx, window, "Thanks, **Ann**.");
        press(cx, window, "shift-enter");
        input(cx, window, "See you");
        let (reply, thread) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(
            reply,
            compose::Outgoing {
                from: None,
                reply_address: None,
                to: vec!["Ann Lee <ann@example.com>".into()],
                cc: vec![],
                bcc: vec![],
                subject: "Re: Subject a".into(),
                text: "Thanks, Ann.\nSee you\n\n-- \nAnn Lee".into(),
                html: "<p style=\"margin:0 0 12px\">Thanks, <strong>Ann</strong>.<br>See you</p>\
                       <br><div class=\"gmail_signature\"><p>Ann Lee</p></div>"
                    .into(),
                inline: Vec::new(),
                files: Vec::new(),
                quote: None,
            }
        );
        // The send uses the thread id and the last message for In-Reply-To
        // and References.
        assert_eq!(thread, cx.read(|cx| fax.read(cx).threads[0].clone()));
        assert!(cx.read(|cx| fax.read(cx).reply.read(cx).is_empty(cx)));

        // The key removes the signature from this reply only.
        press(cx, window, "r");
        input(cx, window, "Hi");
        press(cx, window, "cmd-shift-s");
        assert!(!reply_signature(cx, &fax));
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi");
        assert_eq!(reply.html, "<p style=\"margin:0 0 12px\">Hi</p>");
        assert!(reply_signature(cx, &fax));

        // The next thread shows it again.
        press(cx, window, "r");
        press(cx, window, "cmd-shift-s");
        assert!(!reply_signature(cx, &fax));
        open(cx, window, "b");
        assert!(reply_signature(cx, &fax));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, thread) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi\n\n-- \nAnn Lee");
        assert_eq!(thread.id, "b");
    }

    #[gpui_kit::test]
    fn only_the_controls_of_the_page_open_a_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let composer = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).compose.is_some());
        let old = page_link(cx, &fax, "forward/a-1");
        // A link or a refresh of the mail does not know the token.
        answer_link(cx, window, &fax, "fax:forward/a-1".into());
        answer_link(cx, window, &fax, format!("fax:{}/forward/a-1", "0".repeat(32)));
        answer_link(cx, window, &fax, "fax:/forward/a-1".into());
        assert!(!composer(cx));
        // A new page has a new token, and the old one does nothing.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.load_mail(cx)));
        answer_link(cx, window, &fax, old);
        assert!(!composer(cx));
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        assert!(composer(cx));
    }

    #[gpui_kit::test]
    fn a_reply_quotes_the_newest_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Hi");
        let parts: Rc<RefCell<Option<Parts>>> = Rc::default();
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        let _output = cx.update(|cx| {
            let parts = parts.clone();
            cx.subscribe(&reply, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(output) = event {
                    *parts.borrow_mut() = Some(output.clone());
                }
            })
        });
        cx.update(|cx| reply.update(cx, |reply, cx| reply.send(cx)));
        let parts = parts.take().unwrap();
        let (reply, _) = cx
            .update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| fax.take_reply(parts, window, cx))
            })
            .unwrap()
            .unwrap();
        assert!(reply.text.starts_with("Hi\n\nOn "), "{}", reply.text);
        assert!(
            reply
                .text
                .ends_with(" Ann Lee <ann@example.com> wrote:\n\n> First line\n> Second line")
        );
        assert!(reply.html.contains("<blockquote class=\"gmail_quote\""));
    }

    #[gpui_kit::test]
    fn reply_all_answers_the_message_of_its_control(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        // The control of the first message.
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        let (to, cc, subject) = cx.read(|cx| {
            let composer = fax.read(cx).compose.as_ref().unwrap().view.read(cx);
            composer.recipients(cx)
        });
        assert_eq!(to, ["Ann Lee <ann@example.com>", "Bob <bob@example.com>"]);
        assert_eq!(cc, ["Cy <cy@example.com>"]);
        assert_eq!(subject, "Re: Subject a");
        input(cx, window, "Sounds good");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        for line in [
            "threadId: a\r\n",
            "To: Ann Lee <ann@example.com>, Bob <bob@example.com>\r\n",
            "Cc: Cy <cy@example.com>\r\n",
            "Subject: Re: Subject a\r\n",
            "In-Reply-To: <a1@example.com>\r\nReferences: <a1@example.com>\r\n",
            "Sounds good\n\nOn ",
            "> First line\n> Second line",
        ] {
            assert!(sent[0].contains(line), "{line:?} in {}", sent[0]);
        }
    }

    #[gpui_kit::test]
    fn keys_answer_the_newest_message(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        // The newest message is from the user, so a reply all goes to its recipients.
        press(cx, window, "a");
        let (to, cc, _) = cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .unwrap()
                .view
                .read(cx)
                .recipients(cx)
        });
        assert_eq!(
            (to, cc),
            (vec!["Ann Lee <ann@example.com>".to_string()], vec![])
        );
        // An answer without text closes without a question.
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));

        press(cx, window, "f");
        let (to, _, subject) = cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .unwrap()
                .view
                .read(cx)
                .recipients(cx)
        });
        assert!(to.is_empty());
        assert_eq!(subject, "Fwd: Re: Subject a");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        for line in [
            "threadId: a\r\n",
            "To: zed@example.com\r\n",
            "Subject: Fwd: Re: Subject a\r\n",
            "In-Reply-To: <a2@example.com>\r\nReferences: <a1@example.com> <a2@example.com>\r\n",
            "---------- Forwarded message ---------\nFrom: Me <me@example.com>\nDate: ",
            "To: Ann Lee <ann@example.com>\n\n\nFirst line\nSecond line",
        ] {
            assert!(sent[0].contains(line), "{line:?} in {}", sent[0]);
        }
    }

    /// Reply all and forward on a thread that is open in `view`.
    fn answer_in(cx: &mut TestAppContext, view: View) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(view.clone(), cx);
                let session = fax.gmail.clone().unwrap();
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
            })
        })
        .unwrap();
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |_, cx| cx.notify()));
        open(cx, window, "a");
        cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("a")));
        cx.read(|cx| assert!(fax.read(cx).view == view));
        let recipients = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let composer = fax.read(cx).compose.as_ref().unwrap().view.read(cx);
                composer.recipients(cx)
            })
        };
        // Reply all from the control of the first message.
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        let (to, cc, subject) = recipients(cx);
        assert_eq!(to, ["Ann Lee <ann@example.com>", "Bob <bob@example.com>"]);
        assert_eq!(cc, ["Cy <cy@example.com>"]);
        assert_eq!(subject, "Re: Subject a");
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        // Forward with its key.
        press(cx, window, "f");
        let (to, _, subject) = recipients(cx);
        assert!(to.is_empty());
        assert_eq!(subject, "Fwd: Re: Subject a");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("threadId: a\r\n") && sent[0].contains("To: zed@example.com\r\n"));
    }

    #[gpui_kit::test]
    fn reply_all_and_forward_work_in_all_mail(cx: &mut TestAppContext) {
        answer_in(cx, View::All);
    }

    #[gpui_kit::test]
    fn reply_all_and_forward_work_in_a_search(cx: &mut TestAppContext) {
        answer_in(cx, View::Search("subject".into()));
    }

    #[gpui_kit::test]
    fn an_answer_waits_for_the_bodies_of_the_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.set_listed(vec![listed("a", "2")], vec![fetched("a", "2", false)], cx)
            })
        });
        open(cx, window, "a");
        press(cx, window, "f");
        let waiting = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                fax.read(cx)
                    .compose
                    .as_ref()
                    .unwrap()
                    .view
                    .read(cx)
                    .waiting()
            })
        };
        assert!(waiting(cx));
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.thread_loaded(fetched("a", "2", true), fax.epoch, cx)
            })
        });
        assert!(!waiting(cx));
        assert!(cx.read(|cx| fax.read(cx).reply.read(cx).quoted()));
    }

    #[gpui_kit::test]
    fn a_reply_without_a_signature_has_none(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        assert!(!reply_signature(cx, &fax));
        press(cx, window, "r");
        input(cx, window, "Hi");
        let (reply, _) = take_reply(cx, window, &fax).unwrap();
        assert_eq!(reply.text, "Hi");
        assert_eq!(reply.html, "<p style=\"margin:0 0 12px\">Hi</p>");
    }
}
