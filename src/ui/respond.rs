//! Reply all, reply to one message and forward. These open the composer
//! with the recipients, the subject and the quoted original. The quick
//! reply in the reply box answers the newest message.

use gpui_kit::*;

use super::Fax;
use crate::compose::Outgoing;
use crate::gmail::{Draft, Message};
use crate::reply::{self, Quote, Respond};

/// The message that the open composer answers.
pub struct Answer {
    pub thread_id: String,
    pub message: Message,
    pub kind: Respond,
}

/// A link of a message header in the mail view: `fax:<kind>/<message id>`.
/// The mail view has no script, so its controls are links.
pub fn parse_link(url: &str) -> Option<(Respond, String)> {
    let (kind, id) = url.strip_prefix("fax:")?.split_once('/')?;
    let kind = match kind {
        "reply" => Respond::Reply,
        "reply-all" => Respond::ReplyAll,
        "forward" => Respond::Forward,
        _ => return None,
    };
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| (kind, id.to_string()))
}

/// The draft of `message`. `original` is the message that it answers or forwards.
pub fn draft<'a>(message: &'a Outgoing, original: Option<&'a Message>) -> Draft<'a> {
    Draft {
        to: &message.to,
        cc: &message.cc,
        bcc: &message.bcc,
        subject: &message.subject,
        body: &message.text,
        html: Some(&message.html),
        reply_to: original,
    }
}

impl Fax {
    /// The addresses of the user. The send-as aliases go here too.
    pub(super) fn my_addresses(&self) -> Vec<String> {
        vec![self.me.clone()]
    }

    /// The quote of `message`, and the attachments that a forward does not
    /// have. `None` while the bodies of the thread load.
    pub(super) fn quote_of(
        &self,
        thread_id: &str,
        message: &Message,
        kind: Respond,
    ) -> Option<(Quote, Vec<String>)> {
        if self.partial(thread_id) {
            return None;
        }
        let missing = match kind {
            Respond::Forward => reply::forwarded_attachments(message),
            _ => Vec::new(),
        };
        Some((Quote::new(message, kind), missing))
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
            None => thread.messages.last(),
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
        view.update(cx, |composer, cx| {
            composer.respond(to, cc, subject, quote, window, cx)
        });
        if let Some(compose) = &mut self.compose {
            compose.answer = Some(Answer {
                thread_id,
                message,
                kind,
            });
        }
    }

    /// A link of the mail view.
    pub(super) fn mail_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((kind, id)) = parse_link(url) {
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
        let message = message.clone();
        let view = compose.view.clone();
        if let Some(answer) = self.compose.as_mut().and_then(|c| c.answer.as_mut()) {
            // The full message has the attachments that the metadata lacks.
            answer.message = message;
        }
        view.update(cx, |composer, cx| composer.set_quote(quote, cx));
    }

    /// Demo mode keeps each message that it would send, for the checks of
    /// the scenes. It sends nothing.
    pub(super) fn record(&mut self, draft: &Draft, thread_id: Option<&str>) {
        if self.fixture.is_some() {
            self.outbox.push(format!(
                "threadId: {}\r\n{}",
                thread_id.unwrap_or_default(),
                draft.readable()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use super::parse_link;
    use crate::reply::Respond;

    #[test]
    fn reads_the_links_of_the_mail_view() {
        assert_eq!(
            parse_link("fax:reply-all/contract-0"),
            Some((Respond::ReplyAll, "contract-0".into()))
        );
        assert_eq!(
            parse_link("fax:forward/18c2f"),
            Some((Respond::Forward, "18c2f".into()))
        );
        for other in [
            "fax:delete/m1",
            "fax:reply/",
            "fax:reply/a b",
            "fax:reply/../x",
            "https://example.com/reply/m1",
        ] {
            assert_eq!(parse_link(other), None, "{other}");
        }
    }
}
