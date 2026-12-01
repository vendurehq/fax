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

    /// The signature of the reply box: that of its send-as address. Without send-as
    /// addresses, as in most scenes, it is the default signature.
    pub(super) fn reply_signature(&self) -> Option<Signature> {
        let Some(original) = self.selected_thread().map(|thread| thread.last()) else {
            return self.signature.clone();
        };
        match self.reply_alias(original) {
            Some(alias) => alias.signature.clone().map(Signature::new),
            None => self.signature.clone(),
        }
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
        self.reply_from = Some(alias.email);
        let signature = alias.signature.map(Signature::new);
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
    /// older page have another token and do nothing.
    pub(super) fn mail_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((kind, id)) = parse_link(url, &self.files.token) {
            self.respond(kind, Some(&id), window, cx);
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
        };
        let page = document(&thread, false, |_| String::new(), &page);
        let urls = fax_urls(&page);
        let taken: Vec<_> = urls.iter().filter_map(|url| parse_link(url, TOKEN)).collect();
        // Only the three controls of the header of the page.
        assert_eq!(
            taken,
            [
                (Respond::Reply, "m".to_string()),
                (Respond::ReplyAll, "m".to_string()),
                (Respond::Forward, "m".to_string()),
            ],
            "{urls:?}"
        );
        assert_eq!(urls.len(), 3 + 5, "{urls:?}");
    }
}
