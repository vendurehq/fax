//! The rules of a reply, a reply all and a forward: the recipients, the
//! subject, and the quoted original that goes below the text of the user.
//! The rules are those of Gmail web.

use chrono::{Local, TimeZone};

use crate::attachments;
use crate::compose::{Recipient, address, parse_address, split_addresses};
use crate::gmail::Message;
use crate::mail_html::escape;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Respond {
    Reply,
    ReplyAll,
    Forward,
}

/// The addresses in a header such as `To`. Items that are not an address go away.
pub fn addresses(header: &str) -> Vec<Recipient> {
    split_addresses(header)
        .iter()
        .filter_map(|part| parse_address(part))
        .collect()
}

/// The recipients of an answer to `message`, as To and Cc. `me` holds the
/// addresses of the user. Gmail web does this:
/// - Reply: the `Reply-To` of the message, or else its sender. When the
///   user sent the message, its To.
/// - Reply all: To is the `Reply-To` or the sender, then the To of the
///   message. Cc is the Cc of the message. When the user sent the message,
///   To and Cc are those of the message.
/// - The addresses of the user go away, and no address is there twice. A
///   message that the user sent only to the user keeps its To.
/// - Forward: no recipients.
pub fn recipients(
    message: &Message,
    me: &[String],
    kind: Respond,
) -> (Vec<Recipient>, Vec<Recipient>) {
    let mine = |email: &str| me.iter().any(|m| m.eq_ignore_ascii_case(email));
    let from_me = mine(&message.from_email);
    let sender = || {
        let reply_to = addresses(&message.reply_to);
        if reply_to.is_empty() {
            vec![Recipient {
                name: message.from_name.clone(),
                email: message.from_email.clone(),
            }]
        } else {
            reply_to
        }
    };
    let (to, cc) = match (kind, from_me) {
        (Respond::Forward, _) => return (Vec::new(), Vec::new()),
        (Respond::Reply, true) => (addresses(&message.to), Vec::new()),
        (Respond::Reply, false) => (sender(), Vec::new()),
        (Respond::ReplyAll, true) => (addresses(&message.to), addresses(&message.cc)),
        (Respond::ReplyAll, false) => {
            let mut to = sender();
            to.extend(addresses(&message.to));
            (to, addresses(&message.cc))
        }
    };
    let mut seen: Vec<String> = Vec::new();
    let mut keep = |list: Vec<Recipient>| -> Vec<Recipient> {
        list.into_iter()
            .filter(|r| {
                let email = r.email.to_lowercase();
                let new = !mine(&email) && !seen.contains(&email);
                seen.push(email);
                new
            })
            .collect()
    };
    let (kept_to, kept_cc) = (keep(to.clone()), keep(cc));
    if kept_to.is_empty() && kept_cc.is_empty() && from_me {
        return (to, Vec::new());
    }
    (kept_to, kept_cc)
}

/// The subject of the answer. A subject that has the prefix already does
/// not get a second one.
pub fn subject(kind: Respond, subject: &str) -> String {
    let lower = subject.to_lowercase();
    match kind {
        Respond::Forward if lower.starts_with("fwd:") || lower.starts_with("fw:") => {
            subject.to_string()
        }
        Respond::Forward => format!("Fwd: {subject}"),
        _ if lower.starts_with("re:") => subject.to_string(),
        _ => format!("Re: {subject}"),
    }
}

/// The file names of the attachments of `message`, as its rows in the mail
/// view show them: without the inline `cid:` images that the HTML shows.
pub fn attachment_names(message: &Message) -> Vec<String> {
    attachments::listed(message)
        .into_iter()
        .map(|attachment| attachment.name.clone())
        .collect()
}

/// The attachments that a forward of `message` must add. Fax cannot send
/// attachments yet, so a forward sends none of them and the composer says
/// so. The lane that sends attachments adds them to the draft here.
pub fn forwarded_attachments(message: &Message) -> Vec<String> {
    attachment_names(message)
}

/// The date as Gmail writes it in a quote: `Mon, Nov 30, 2026 at 10:15 AM`.
fn date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|date| date.format("%a, %b %-d, %Y at %-I:%M %p").to_string())
        .unwrap_or_default()
}

/// `Name <email>`, or `<email>` without a name, as text and as HTML.
fn person(name: &str, email: &str) -> (String, String) {
    let link = format!("&lt;<a href=\"mailto:{0}\">{0}</a>&gt;", escape(email));
    if name.is_empty() {
        (format!("<{email}>"), link)
    } else {
        (
            format!("{name} <{email}>"),
            format!("{} {link}", escape(name)),
        )
    }
}

/// The original below the text of the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub kind: Respond,
    /// The attribution line of a reply, or the header block of a forward.
    pub head_text: String,
    pub head_html: String,
    /// The content of the original. The editor cleans the HTML before it
    /// shows it.
    pub html: String,
    pub text: String,
}

impl Quote {
    pub fn new(message: &Message, kind: Respond) -> Self {
        let (from_text, from_html) = person(&message.from_name, &message.from_email);
        let (head_text, head_html) = match kind {
            Respond::Forward => {
                let mut text = vec![
                    "---------- Forwarded message ---------".to_string(),
                    format!("From: {from_text}"),
                    format!("Date: {}", date(message.date)),
                    format!("Subject: {}", message.subject),
                ];
                let mut html = vec![
                    text[0].clone(),
                    format!(
                        "From: <strong class=\"gmail_sendername\" dir=\"auto\">{}</strong> \
                         <span dir=\"auto\">&lt;{}&gt;</span>",
                        escape(&message.from_name),
                        escape(&message.from_email)
                    ),
                    escape(&text[2]),
                    escape(&text[3]),
                ];
                for (label, header) in [("To", &message.to), ("Cc", &message.cc)] {
                    let list = addresses(header);
                    if list.is_empty() {
                        continue;
                    }
                    let (texts, htmls): (Vec<String>, Vec<String>) =
                        list.iter().map(|r| person(&r.name, &r.email)).unzip();
                    text.push(format!("{label}: {}", texts.join(", ")));
                    html.push(format!("{label}: {}", htmls.join(", ")));
                }
                (text.join("\n"), html.join("<br>"))
            }
            _ => (
                format!("On {} {from_text} wrote:", date(message.date)),
                format!("On {} {from_html} wrote:", escape(&date(message.date))),
            ),
        };
        let html = match &message.html {
            Some(html) => html.clone(),
            None => text_html(&message.body),
        };
        Self {
            kind,
            head_text,
            head_html,
            html,
            text: message.body.clone(),
        }
    }

    /// The parts of the quote in the sent mail, from the content as the
    /// user left it. Gmail web and other clients fold a `gmail_quote`.
    pub fn wrap(&self, html: &str, text: &str) -> (String, String) {
        let Self {
            head_text,
            head_html,
            ..
        } = self;
        match self.kind {
            Respond::Forward => (
                format!("\n\n{head_text}\n\n\n{text}"),
                format!(
                    "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">\
                     {head_html}<br></div><br><br>{html}</div>"
                ),
            ),
            _ => {
                let quoted: Vec<String> = text
                    .lines()
                    .map(|line| {
                        if line.is_empty() {
                            ">".to_string()
                        } else {
                            format!("> {line}")
                        }
                    })
                    .collect();
                (
                    format!("\n\n{head_text}\n\n{}", quoted.join("\n")),
                    format!(
                        "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">\
                         {head_html}<br></div><blockquote class=\"gmail_quote\" \
                         style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);\
                         padding-left:1ex\">{html}</blockquote></div>"
                    ),
                )
            }
        }
    }
}

/// Plain text as HTML: a paragraph for each block, a `<br>` for each line break.
fn text_html(text: &str) -> String {
    text.split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .map(|block| {
            let lines: Vec<String> = block.trim_matches('\n').lines().map(escape).collect();
            format!("<p>{}</p>", lines.join("<br>"))
        })
        .collect()
}

/// The recipients as header items.
pub fn header_items(list: &[Recipient]) -> Vec<String> {
    list.iter().map(address).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "me@example.com";

    fn message(from: (&str, &str), to: &str, cc: &str) -> Message {
        Message {
            id: "m".into(),
            from_name: from.0.into(),
            from_email: from.1.into(),
            to: to.into(),
            cc: cc.into(),
            subject: "Plan".into(),
            date: 0,
            snippet: String::new(),
            body: "Line one\nLine two\n\nLast <b>line</b>".into(),
            html: None,
            unread: false,
            label_ids: Vec::new(),
            rfc_id: "<m@example.com>".into(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }
    }

    fn emails(list: &[Recipient]) -> Vec<&str> {
        list.iter().map(|r| r.email.as_str()).collect()
    }

    fn me() -> Vec<String> {
        vec![ME.to_string()]
    }

    #[test]
    fn reply_all_goes_to_the_sender_and_the_other_recipients() {
        let m = message(
            ("Ann", "ann@example.com"),
            "Me <ME@example.com>, Bob <bob@example.com>, ann@example.com",
            "Cy <cy@example.com>, me@example.com, bob@example.com",
        );
        let (to, cc) = recipients(&m, &me(), Respond::ReplyAll);
        assert_eq!(emails(&to), ["ann@example.com", "bob@example.com"]);
        assert_eq!(emails(&cc), ["cy@example.com"]);
        assert_eq!(to[0].name, "Ann");
    }

    #[test]
    fn reply_to_replaces_the_sender() {
        let mut m = message(("Ann", "ann@example.com"), ME, "");
        m.reply_to = "Team <team@example.com>, ops@example.com".into();
        let (to, cc) = recipients(&m, &me(), Respond::Reply);
        assert_eq!(emails(&to), ["team@example.com", "ops@example.com"]);
        assert!(cc.is_empty());
        let (to, _) = recipients(&m, &me(), Respond::ReplyAll);
        assert_eq!(emails(&to), ["team@example.com", "ops@example.com"]);
    }

    #[test]
    fn a_reply_to_the_own_message_goes_to_its_recipients() {
        let m = message(
            ("Me", ME),
            "Ann <ann@example.com>, bob@example.com",
            "cy@example.com",
        );
        let (to, cc) = recipients(&m, &me(), Respond::Reply);
        assert_eq!(emails(&to), ["ann@example.com", "bob@example.com"]);
        assert!(cc.is_empty());
        let (to, cc) = recipients(&m, &me(), Respond::ReplyAll);
        assert_eq!(emails(&to), ["ann@example.com", "bob@example.com"]);
        assert_eq!(emails(&cc), ["cy@example.com"]);
        // A note to self.
        let note = message(("Me", ME), ME, "");
        let (to, _) = recipients(&note, &me(), Respond::ReplyAll);
        assert_eq!(emails(&to), [ME]);
    }

    #[test]
    fn a_reply_does_not_go_to_the_other_recipients() {
        let m = message(
            ("Ann", "ann@example.com"),
            "me@example.com, bob@example.com",
            "cy@example.com",
        );
        let (to, cc) = recipients(&m, &me(), Respond::Reply);
        assert_eq!(emails(&to), ["ann@example.com"]);
        assert!(cc.is_empty());
        assert_eq!(
            recipients(&m, &me(), Respond::Forward),
            (Vec::new(), Vec::new())
        );
    }

    #[test]
    fn subjects_get_one_prefix() {
        assert_eq!(subject(Respond::Reply, "Plan"), "Re: Plan");
        assert_eq!(subject(Respond::ReplyAll, "RE: Plan"), "RE: Plan");
        assert_eq!(subject(Respond::Forward, "Re: Plan"), "Fwd: Re: Plan");
        assert_eq!(subject(Respond::Forward, "Fwd: Plan"), "Fwd: Plan");
        assert_eq!(subject(Respond::Forward, "FW: Plan"), "FW: Plan");
    }

    #[test]
    fn a_reply_quotes_the_original_with_prefixes() {
        let m = message(("Ann <Lee>", "ann@example.com"), ME, "");
        let quote = Quote::new(&m, Respond::Reply);
        assert_eq!(
            quote.html,
            "<p>Line one<br>Line two</p><p>Last &lt;b&gt;line&lt;/b&gt;</p>"
        );
        assert!(quote.head_text.starts_with("On "));
        assert!(
            quote
                .head_text
                .ends_with(" Ann <Lee> <ann@example.com> wrote:")
        );
        assert!(quote.head_html.ends_with(
            " Ann &lt;Lee&gt; &lt;<a href=\"mailto:ann@example.com\">ann@example.com</a>&gt; wrote:"
        ));
        let (text, html) = quote.wrap("<p>x</p>", "Line one\n\nLine two");
        assert_eq!(
            text,
            format!("\n\n{}\n\n> Line one\n>\n> Line two", quote.head_text)
        );
        assert!(html.starts_with(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">On "
        ));
        assert!(html.ends_with(
            "wrote:<br></div><blockquote class=\"gmail_quote\" style=\"margin:0px 0px 0px 0.8ex;\
             border-left:1px solid rgb(204,204,204);padding-left:1ex\"><p>x</p></blockquote></div>"
        ));
    }

    #[test]
    fn a_forward_has_the_header_block() {
        let m = message(
            ("Ann", "ann@example.com"),
            "Me <me@example.com>",
            "bob@example.com",
        );
        let quote = Quote::new(&m, Respond::Forward);
        let lines: Vec<&str> = quote.head_text.lines().collect();
        assert_eq!(lines[0], "---------- Forwarded message ---------");
        assert_eq!(lines[1], "From: Ann <ann@example.com>");
        assert!(lines[2].starts_with("Date: "));
        assert_eq!(
            lines[3..],
            [
                "Subject: Plan",
                "To: Me <me@example.com>",
                "Cc: <bob@example.com>"
            ]
        );
        assert!(quote.head_html.contains(
            "From: <strong class=\"gmail_sendername\" dir=\"auto\">Ann</strong> \
             <span dir=\"auto\">&lt;ann@example.com&gt;</span><br>"
        ));
        let (text, html) = quote.wrap("<p>x</p>", "x");
        assert_eq!(text, format!("\n\n{}\n\n\nx", quote.head_text));
        assert!(html.ends_with("<br></div><br><br><p>x</p></div>"));
        assert!(!html.contains("blockquote"));
        // Without Cc, the block has no Cc line.
        let m = message(("Ann", "ann@example.com"), ME, "");
        assert!(!Quote::new(&m, Respond::Forward).head_text.contains("Cc:"));
    }

    #[test]
    fn an_html_mail_quotes_its_html() {
        let mut m = message(("Ann", "ann@example.com"), ME, "");
        m.html = Some("<table><tr><td>Hi</td></tr></table>".into());
        assert_eq!(
            Quote::new(&m, Respond::Reply).html,
            "<table><tr><td>Hi</td></tr></table>"
        );
    }

    #[test]
    fn a_forward_names_the_files_but_not_the_images_of_the_html() {
        use crate::gmail::{Attachment, AttachmentBody};
        let part = |id: &str, name: &str, mime: &str, cid: Option<&str>| Attachment {
            part_id: id.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 2_000,
            content_id: cid.map(str::to_string),
            inline: cid.is_some(),
            body: AttachmentBody::Id("x".into()),
        };
        let mut m = message(("Ann", "ann@example.com"), ME, "");
        m.html = Some("<img src=\"cid:logo@x\">".into());
        m.attachments = vec![
            part("1", "logo.png", "image/png", Some("logo@x")),
            part("2", "plan.pdf", "application/pdf", None),
            // An inline image that the HTML does not show is a file too.
            part("3", "chart.png", "image/png", Some("chart@x")),
        ];
        assert_eq!(forwarded_attachments(&m), ["plan.pdf", "chart.png"]);
    }
}
