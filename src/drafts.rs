//! The content of a Gmail draft: the HTML part that Fax writes, and how a draft
//! goes back into the composer.
//!
//! A draft that Fax wrote has the same HTML as the mail that it sends: the body,
//! the signature in `<div class="gmail_signature">` and the quote in
//! `<div class="gmail_quote">`, as Gmail web writes them. The signature is above
//! the quote, or below it when the user put it there. The editor state that
//! the HTML cannot hold is in the private header `X-Fax-Draft`: the kind of
//! answer and whether the quote is open. Gmail keeps the header in the draft, so
//! the state survives a restart and another Mac, and no local file is needed.
//! Gmail web and the phone write a new message when they change a draft. That
//! message has no `X-Fax-Draft` header, so Fax opens it as a draft of another
//! app: its HTML goes into the body through the clean step of a paste.

use crate::attachments;
use crate::compose::{Outgoing, Recipient};
use crate::gmail::Attachment;
use crate::gmail::drafts::Opened;
use crate::mail_html::escape;
use crate::reply::{self, Quote, Respond};

/// The start of the signature in the HTML part. `signature::append` writes it.
pub const SIGNATURE_START: &str = "<br><div class=\"gmail_signature\">";
/// The start of the quote in the HTML part. `Quote::wrap` writes it.
const QUOTE_START: &str = "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">";
const VERSION: &str = "v=1";

/// The state of a draft that Fax wrote, in its `X-Fax-Draft` header:
/// `v=1; token=<hex>; kind=reply; quote=open`.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    /// A random token. After a create that Gmail may have done, Fax finds the
    /// draft with it and does not create a second one.
    pub token: String,
    pub kind: Option<Respond>,
    /// `Some(open)` when the draft has a quote.
    pub quote: Option<bool>,
}

fn kind_name(kind: Respond) -> &'static str {
    match kind {
        Respond::Reply => "reply",
        Respond::ReplyAll => "reply-all",
        Respond::Forward => "forward",
    }
}

impl Marker {
    pub fn new(kind: Option<Respond>) -> Self {
        Self {
            token: format!("{:016x}", rand::random::<u64>()),
            kind,
            quote: None,
        }
    }

    pub fn header(&self) -> String {
        let mut out = format!("{VERSION}; token={}", self.token);
        if let Some(kind) = self.kind {
            out.push_str(&format!("; kind={}", kind_name(kind)));
        }
        if let Some(open) = self.quote {
            out.push_str(if open { "; quote=open" } else { "; quote=closed" });
        }
        out
    }

    fn fields(value: &str) -> Option<impl Iterator<Item = (&str, &str)>> {
        let mut parts = value.split(';').map(str::trim);
        (parts.next() == Some(VERSION)).then(|| parts.filter_map(|part| part.split_once('=')))
    }

    /// `None` for a header of another version, or none at all.
    pub fn parse(value: &str) -> Option<Self> {
        let mut marker = Self {
            token: String::new(),
            kind: None,
            quote: None,
        };
        for (key, value) in Self::fields(value)? {
            match (key, value) {
                ("token", token) => marker.token = token.to_string(),
                ("kind", "reply") => marker.kind = Some(Respond::Reply),
                ("kind", "reply-all") => marker.kind = Some(Respond::ReplyAll),
                ("kind", "forward") => marker.kind = Some(Respond::Forward),
                ("quote", "open") => marker.quote = Some(true),
                ("quote", "closed") => marker.quote = Some(false),
                _ => {}
            }
        }
        (!marker.token.is_empty()).then_some(marker)
    }

    pub fn token_of(value: &str) -> Option<&str> {
        Self::fields(value)?.find(|(key, _)| *key == "token").map(|(_, token)| token)
    }
}

/// The HTML part of a draft that Fax wrote, in its pieces.
#[derive(Debug, PartialEq)]
pub struct Pieces {
    pub body: String,
    pub signature: Option<String>,
    /// The attribution line or header block, and the content of the quote.
    pub quote: Option<(String, String)>,
    /// The signature is below the quote.
    pub below: bool,
}

/// Split the HTML part that Fax wrote. The body and the quote content come out of
/// the serializer of the editor, which escapes text and removes `class`, so the
/// markers cannot be in them.
pub fn split(html: &str, kind: Option<Respond>) -> Pieces {
    // A signature below the quote is the last piece.
    let below = kind
        .and(html.rfind(QUOTE_START))
        .and_then(|quote| html[quote..].find(SIGNATURE_START).map(|start| quote + start));
    let (html, below) = match below {
        Some(start) => (&html[..start], Some(&html[start..])),
        None => (html, None),
    };
    let (rest, quote) = match (kind, html.rfind(QUOTE_START)) {
        (Some(kind), Some(start)) => {
            let after = &html[start + QUOTE_START.len()..];
            let quote = after.split_once("<br></div>").and_then(|(head, rest)| {
                let content = match kind {
                    Respond::Forward => rest.strip_prefix("<br><br>")?.strip_suffix("</div>")?,
                    _ => {
                        let open = rest.find('>')?;
                        rest[open + 1..].strip_suffix("</blockquote></div>")?
                    }
                };
                Some((head.to_string(), content.to_string()))
            });
            match quote {
                Some(quote) => (&html[..start], Some(quote)),
                None => (html, None),
            }
        }
        _ => (html, None),
    };
    let signature = |piece: &str| {
        let signature = &piece[SIGNATURE_START.len()..];
        signature.strip_suffix("</div>").unwrap_or(signature).to_string()
    };
    let (body, signature) = match (below, rest.find(SIGNATURE_START)) {
        (Some(piece), _) => (rest, Some(signature(piece))),
        (None, Some(start)) => (&rest[..start], Some(signature(&rest[start..]))),
        (None, None) => (rest, None),
    };
    Pieces {
        body: body.to_string(),
        signature,
        quote,
        below: below.is_some(),
    }
}

/// Text of a small piece of HTML that Fax wrote, such as the attribution line:
/// `<br>` is a line break, the tags go away, and the entities of `escape` are text.
pub fn html_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html.replace("<br>", "\n");
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        rest = match rest[open..].find('>') {
            Some(close) => rest[open + close + 1..].to_string(),
            None => String::new(),
        };
    }
    out.push_str(&rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// The formatting of an HTML draft of another app that the editor cannot hold.
/// A save in Fax removes it, so the composer says so before the first save.
pub fn lossy(html: &str) -> Vec<&'static str> {
    let lower = html.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    let checks: [(&[&str], &str); 7] = [
        (&["<table"], "tables"),
        (&["color:", "<font color", " color="], "text colors"),
        (&["font-family", "font-size", "<font face", "<font size", " face=", " size="], "fonts and sizes"),
        (&["<u>", "<u ", "underline"], "underline"),
        (&["text-align", " align="], "alignment"),
        (&["background"], "highlights"),
        (&["src=\"cid:", "src='cid:", "src=cid:"], "inline images"),
    ];
    checks
        .into_iter()
        .filter(|(needles, _)| has(needles))
        .map(|(_, name)| name)
        .collect()
}

/// What the composer needs to open a draft.
#[derive(Clone, Debug)]
pub struct Content {
    /// The address of the `From` header. It is empty when the draft has none.
    pub from: String,
    pub to: Vec<Recipient>,
    pub cc: Vec<Recipient>,
    pub bcc: Vec<Recipient>,
    pub subject: String,
    /// HTML for the body. The editor cleans it as a paste.
    pub body: String,
    /// The signature as it was in the draft. `None` when it had none.
    pub signature: Option<String>,
    /// The signature is below the quote.
    pub below: bool,
    /// The quote and whether it is open.
    pub quote: Option<(Quote, bool)>,
    pub marker: Marker,
    /// The draft came from another app, or Fax could not read its pieces.
    pub foreign: bool,
    /// See `lossy`.
    pub lossy: Vec<&'static str>,
    /// The files of the draft. The images of a quote are not files.
    pub files: Vec<Attachment>,
    /// The quote of the draft showed images that the editor cannot show. They are
    /// not in the reopened draft.
    pub images_lost: bool,
}

/// Plain text as HTML for the body.
fn text_html(text: &str) -> String {
    text.split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .map(|block| format!("<p>{}</p>", block.trim_matches('\n').lines().map(escape).collect::<Vec<_>>().join("<br>")))
        .collect()
}

/// The content of `opened` for the composer.
pub fn content(opened: &Opened) -> Content {
    let message = &opened.message;
    let html = message.html.clone();
    let marker = opened.marker.as_deref().and_then(Marker::parse);
    let shown = html.as_deref().map(attachments::cid_refs).unwrap_or_default();
    let (files, images): (Vec<&Attachment>, Vec<&Attachment>) = message
        .attachments
        .iter()
        .partition(|attachment| !shown.iter().any(|id| attachment.content_id.as_deref() == Some(id)));
    let mut content = Content {
        from: message.from_email.clone(),
        to: reply::addresses(&message.to),
        cc: reply::addresses(&message.cc),
        bcc: reply::addresses(&opened.bcc),
        subject: message.subject.clone(),
        body: html.clone().unwrap_or_else(|| text_html(&message.body)),
        signature: None,
        below: false,
        quote: None,
        marker: marker.clone().unwrap_or_else(|| Marker::new(None)),
        foreign: true,
        lossy: Vec::new(),
        files: files.into_iter().cloned().collect(),
        images_lost: false,
    };
    match (marker, html) {
        (Some(marker), Some(html)) => {
            let pieces = split(&html, marker.kind);
            content.foreign = false;
            content.body = pieces.body;
            content.signature = pieces.signature;
            content.below = pieces.below && pieces.quote.is_some();
            if let (Some(kind), Some((head_html, quoted))) = (marker.kind, pieces.quote) {
                let quote = Quote {
                    kind,
                    head_text: html_text(&head_html),
                    head_html,
                    text: html_text(&quoted),
                    html: quoted,
                    images: Vec::new(),
                };
                content.quote = Some((quote, marker.quote.unwrap_or(false)));
            }
            content.images_lost = !images.is_empty();
        }
        (_, html) => {
            content.lossy = html.as_deref().map(lossy).unwrap_or_default();
            content.images_lost = !images.is_empty();
        }
    }
    content
}

/// The content of a message that Fax still has in memory, for the composer: after
/// Undo Send. The HTML part is the one that Fax wrote, so it splits as a draft of
/// Fax does. The inline images of the quote come back as `data:` URLs.
pub fn of_outgoing(message: &Outgoing, marker: &Marker) -> Content {
    let pieces = split(&message.html, marker.kind);
    let list = |items: &[String]| items.iter().flat_map(|item| reply::addresses(item)).collect();
    let quote = match (marker.kind, pieces.quote) {
        (Some(kind), Some((head_html, mut quoted))) => {
            let mut images = Vec::new();
            for file in &message.inline {
                let (Some(id), Some(url)) = (&file.content_id, attachments::data_url(&file.data)) else {
                    continue;
                };
                quoted = quoted.replace(&crate::mime::cid_url(id), &url);
                images.push(reply::QuoteImage {
                    content_id: id.clone(),
                    name: file.name.clone(),
                    url,
                });
            }
            let quote = Quote {
                kind,
                head_text: html_text(&head_html),
                head_html,
                text: html_text(&quoted),
                html: quoted,
                images,
            };
            Some((quote, message.quote.unwrap_or(false)))
        }
        _ => None,
    };
    Content {
        from: message.from.as_deref().map(crate::gmail::parse_address).map(|(_, email)| email).unwrap_or_default(),
        to: list(&message.to),
        cc: list(&message.cc),
        bcc: list(&message.bcc),
        subject: message.subject.clone(),
        body: pieces.body,
        signature: pieces.signature,
        below: pieces.below && quote.is_some(),
        quote,
        marker: marker.clone(),
        foreign: false,
        lossy: Vec::new(),
        files: Vec::new(),
        images_lost: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Parts;
    use crate::gmail::drafts::DraftRef;
    use crate::gmail::{Draft, Message};
    use crate::signature;

    #[test]
    fn the_marker_goes_into_a_header_and_back() {
        let marker = Marker {
            token: "00ff".into(),
            kind: Some(Respond::ReplyAll),
            quote: Some(false),
        };
        let header = marker.header();
        assert_eq!(header, "v=1; token=00ff; kind=reply-all; quote=closed");
        assert_eq!(Marker::parse(&header), Some(marker));
        assert_eq!(Marker::token_of(&header), Some("00ff"));
        let plain = Marker::new(None);
        assert_eq!(Marker::parse(&plain.header()), Some(plain.clone()));
        assert_eq!(plain.token.len(), 16);
        // Another version or no token: not a marker of this Fax.
        assert_eq!(Marker::parse("v=2; token=00ff"), None);
        assert_eq!(Marker::parse("v=1; kind=reply"), None);
        assert_eq!(Marker::token_of("token=00ff"), None);
    }

    fn message(html: &str) -> Message {
        Message {
            id: "m".into(),
            from_name: String::new(),
            from_email: "alex@example.com".into(),
            to: "Ann Lee <ann@example.com>".into(),
            cc: "bo@example.com".into(),
            bcc: String::new(),
            subject: "Re: Plan".into(),
            date: 1_700_000_000_000,
            snippet: String::new(),
            body: "Hi".into(),
            html: Some(html.into()),
            unread: false,
            label_ids: vec!["DRAFT".into()],
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }
    }

    fn opened(html: &str, marker: Option<&Marker>) -> Opened {
        Opened {
            reference: DraftRef {
                id: "r".into(),
                message_id: "m".into(),
                thread_id: "t".into(),
            },
            message: message(html),
            bcc: "Cy <cy@example.com>".into(),
            marker: marker.map(Marker::header),
            in_reply_to: String::new(),
        }
    }

    /// The HTML part that the composer sends for a body, a signature and a quote.
    fn mail(body: &str, signature: Option<&str>, quote: Option<&Quote>) -> String {
        mail_below(body, signature, quote, false)
    }

    fn mail_below(body: &str, signature: Option<&str>, quote: Option<&Quote>, below: bool) -> String {
        let mut parts = Parts {
            text: String::new(),
            html: body.into(),
            empty: false,
            quote: quote.map(|q| q.wrap(&q.html, &q.text)),
            open: false,
            signature: None,
            below,
        };
        if let Some(html) = signature {
            signature::append(&mut parts, "", html);
        }
        parts.mail().1
    }

    fn original() -> Message {
        Message {
            from_name: "Maya <Okafor>".into(),
            from_email: "maya@example.com".into(),
            to: "alex@example.com".into(),
            cc: "theo@example.com".into(),
            subject: "Plan".into(),
            html: Some("<p>Can you check?</p>".into()),
            body: "Can you check?".into(),
            ..message("")
        }
    }

    #[test]
    fn a_draft_of_fax_comes_back_in_its_pieces() {
        let body = "<p style=\"margin:0 0 12px\">Hi <strong>Ann</strong></p>";
        for kind in [Respond::Reply, Respond::ReplyAll, Respond::Forward] {
            let quote = Quote::new(&original(), kind);
            for signature in [Some("<p>Alex <b>Morgan</b></p>"), None] {
                for open in [true, false] {
                    let html = mail(body, signature, Some(&quote));
                    let marker = Marker {
                        token: "1".into(),
                        kind: Some(kind),
                        quote: Some(open),
                    };
                    let content = content(&opened(&html, Some(&marker)));
                    assert!(!content.foreign);
                    assert_eq!(content.body, body);
                    assert_eq!(content.signature.as_deref(), signature);
                    let (back, back_open) = content.quote.expect("a quote");
                    assert_eq!(back_open, open);
                    assert_eq!(back.kind, kind);
                    assert_eq!(back.head_html, quote.head_html);
                    assert_eq!(back.head_text, quote.head_text, "{kind:?}");
                    assert_eq!(back.html, quote.html);
                    // The next send writes the same quote again.
                    assert_eq!(back.wrap(&back.html, "").1, quote.wrap(&quote.html, "").1);
                }
            }
        }
        // Without a quote, and with the quote removed.
        let html = mail(body, Some("<p>Alex</p>"), None);
        let marker = Marker::new(Some(Respond::Reply));
        let content = content(&opened(&html, Some(&marker)));
        assert_eq!((content.body.as_str(), content.quote.is_none()), (body, true));
        let content = super::content(&opened(&mail(body, None, None), Some(&Marker::new(None))));
        assert_eq!((content.body.as_str(), content.signature), (body, None));
    }

    #[test]
    fn the_signature_goes_below_the_quote_in_each_part() {
        let quote = Quote::new(&original(), Respond::Reply);
        let parts = |below| Parts {
            text: "Hi Ann".into(),
            html: "<p>Hi Ann</p>".into(),
            empty: false,
            quote: Some(quote.wrap(&quote.html, &quote.text)),
            open: false,
            signature: Some(("Alex".into(), "<p>Alex</p>".into())),
            below,
        };
        let (text, html) = parts(false).mail();
        assert!(text.starts_with("Hi Ann\n\n-- \nAlex\n\n"), "{text}");
        assert!(text.ends_with("> Can you check?"), "{text}");
        assert!(html.starts_with(&format!("<p>Hi Ann</p>{SIGNATURE_START}<p>Alex</p></div>{QUOTE_START}")));
        let (text, html) = parts(true).mail();
        assert!(text.starts_with("Hi Ann\n\n"), "{text}");
        assert!(text.ends_with("> Can you check?\n\n-- \nAlex"), "{text}");
        assert!(html.starts_with(&format!("<p>Hi Ann</p>{QUOTE_START}")), "{html}");
        assert!(html.ends_with(&format!("</blockquote></div>{SIGNATURE_START}<p>Alex</p></div>")), "{html}");
        // Without a quote, the place does not matter.
        let alone = Parts { quote: None, ..parts(true) }.mail();
        assert_eq!(alone, Parts { quote: None, ..parts(false) }.mail());
    }

    #[test]
    fn a_draft_with_the_signature_below_the_quote_comes_back_in_its_pieces() {
        let body = "<p style=\"margin:0 0 12px\">Hi</p>";
        // The HTML of a Fax signature as the editor writes it.
        let fax = "<p style=\"margin:0 0 12px\">Alex Morgan<br><a href=\"https://example.com\">example.com</a></p>";
        for kind in [Respond::Reply, Respond::ReplyAll, Respond::Forward] {
            let quote = Quote::new(&original(), kind);
            for below in [true, false] {
                let html = mail_below(body, Some(fax), Some(&quote), below);
                let marker = Marker {
                    token: "1".into(),
                    kind: Some(kind),
                    quote: Some(true),
                };
                let content = content(&opened(&html, Some(&marker)));
                assert_eq!(content.body, body);
                assert_eq!(content.signature.as_deref(), Some(fax));
                assert_eq!(content.below, below, "{kind:?}");
                let (back, _) = content.quote.expect("a quote");
                assert_eq!(back.html, quote.html);
                // The next save writes the same HTML again.
                let again = mail_below(&content.body, content.signature.as_deref(), Some(&back), content.below);
                assert_eq!(again, html);
            }
        }
    }

    #[test]
    fn a_held_message_comes_back_in_its_pieces() {
        let body = "<p>Hi <strong>Ann</strong></p>";
        let png = b"\x89PNG\r\n\x1a\nimage".to_vec();
        for kind in [Respond::Reply, Respond::Forward] {
            let mut quote = Quote::new(&original(), kind);
            quote.html.push_str(&format!("<img src=\"{}\">", crate::mime::cid_url("logo")));
            let message = Outgoing {
                from: None,
                reply_address: None,
                to: vec!["\"Lee, Ann\" <ann@example.com>".into(), "bo@example.com".into()],
                cc: vec!["Cy <cy@example.com>".into()],
                bcc: Vec::new(),
                subject: "Re: Plan".into(),
                text: "Hi Ann".into(),
                html: mail(body, Some("<p>Alex</p>"), Some(&quote)),
                inline: vec![crate::mime::File {
                    name: "logo.png".into(),
                    mime_type: "image/png".into(),
                    content_id: Some("logo".into()),
                    data: std::sync::Arc::new(png.clone()),
                }],
                files: Vec::new(),
                quote: Some(true),
            };
            let marker = Marker::new(Some(kind));
            let content = of_outgoing(&message, &marker);
            assert_eq!(content.body, body);
            assert_eq!(content.signature.as_deref(), Some("<p>Alex</p>"));
            assert_eq!(content.subject, "Re: Plan");
            let emails = |list: &[Recipient]| list.iter().map(|r| r.email.clone()).collect::<Vec<_>>();
            assert_eq!(emails(&content.to), ["ann@example.com", "bo@example.com"]);
            assert_eq!(content.to[0].name, "Lee, Ann");
            assert_eq!(emails(&content.cc), ["cy@example.com"]);
            let (back, open) = content.quote.expect("a quote");
            assert!(open);
            assert_eq!(back.kind, kind);
            assert_eq!(back.head_html, quote.head_html);
            let url = attachments::data_url(&png).unwrap();
            assert!(back.html.contains(&url) && !back.html.contains("cid:logo"));
            assert_eq!(back.images.len(), 1);
            assert_eq!(back.images[0].content_id, "logo");
            // The next send embeds the image again.
            let (html, files) = back.embed(back.html.clone());
            assert!(html.contains("cid:logo"));
            assert_eq!(files[0].data.as_slice(), png.as_slice());
        }
        // A new message without a quote.
        let message = Outgoing {
            from: None,
            reply_address: None,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            text: String::new(),
            html: mail(body, None, None),
            inline: Vec::new(),
            files: Vec::new(),
            quote: None,
        };
        let content = of_outgoing(&message, &Marker::new(None));
        assert_eq!((content.body.as_str(), content.signature, content.quote.is_none()), (body, None, true));
    }

    #[test]
    fn a_draft_keeps_its_recipients_and_subject() {
        let content = content(&opened("<p>x</p>", Some(&Marker::new(None))));
        let emails = |list: &[Recipient]| list.iter().map(|r| r.email.clone()).collect::<Vec<_>>();
        assert_eq!(emails(&content.to), ["ann@example.com"]);
        assert_eq!(content.to[0].name, "Ann Lee");
        assert_eq!(emails(&content.cc), ["bo@example.com"]);
        assert_eq!(emails(&content.bcc), ["cy@example.com"]);
        assert_eq!(content.subject, "Re: Plan");
    }

    #[test]
    fn the_raw_draft_keeps_the_answer_headers_and_the_marker() {
        let original = Message {
            rfc_id: "<a@example.com>".into(),
            references: "<z@example.com>".into(),
            ..original()
        };
        let marker = Marker::new(Some(Respond::Reply)).header();
        let to = ["ann@example.com".to_string()];
        let draft = Draft {
            from: None,
            reply_address: None,
            marker: Some(&marker),
            to: &to,
            cc: &[],
            bcc: &["cy@example.com".to_string()],
            subject: "Re: Plan",
            body: "Hi",
            html: Some("<p>Hi</p>"),
            reply_to: Some(&original),
            inline: &[],
            files: &[],
        };
        let reference = DraftRef {
            id: "r".into(),
            message_id: "m".into(),
            thread_id: "t".into(),
        };
        let opened = crate::gmail::drafts::open_raw(reference, &draft.rfc822());
        assert_eq!(opened.marker.as_deref(), Some(marker.as_str()));
        assert_eq!(opened.in_reply_to, "<a@example.com>");
        assert_eq!(opened.bcc, "cy@example.com");
        assert_eq!(opened.message.html.as_deref(), Some("<p>Hi</p>"));
    }

    /// A draft that Gmail web wrote, with formatting that the editor lacks.
    const GMAIL_WEB: &str = "<div dir=\"ltr\"><div>Hi <b>Ann</b>,</div><div><br></div>\
        <div><font color=\"#ff0000\">Red</font> and <u>underlined</u> text.</div>\
        <div style=\"text-align:center\">Centered</div>\
        <table><tr><td>a</td><td>b</td></tr></table>\
        <ul><li>one</li></ul><br clear=\"all\"><div><br></div>\
        <span class=\"gmail_signature_prefix\">-- </span><br>\
        <div dir=\"ltr\" class=\"gmail_signature\">Alex</div></div>";

    #[test]
    fn a_draft_of_gmail_web_opens_with_a_warning() {
        let content = content(&opened(GMAIL_WEB, None));
        assert!(content.foreign);
        assert_eq!(content.body, GMAIL_WEB);
        assert_eq!(content.signature, None);
        assert!(content.quote.is_none());
        assert_eq!(content.lossy, ["tables", "text colors", "underline", "alignment"]);
        // A plain draft loses nothing.
        assert!(lossy("<div>Hi <b>Ann</b></div><ul><li>a</li></ul><blockquote>q</blockquote>").is_empty());
    }

    #[test]
    fn a_text_draft_opens_as_paragraphs() {
        let mut opened = opened("", None);
        opened.message.html = None;
        opened.message.body = "Line <1>\nline 2\n\nNext".into();
        assert_eq!(content(&opened).body, "<p>Line &lt;1&gt;<br>line 2</p><p>Next</p>");
    }

    #[test]
    fn a_hostile_draft_goes_to_the_editor_as_data() {
        // The editor runs the clean step of a paste on the body, and the page CSP
        // blocks script. Here, the HTML stays a value: it is never a page.
        let hostile = "<p onclick=\"x()\">Hi</p><script>alert(1)</script>\
            <img src=x onerror=alert(1)><a href=\"javascript:alert(1)\">link</a>";
        let content = content(&opened(hostile, None));
        assert!(content.foreign);
        assert_eq!(content.body, hostile);
        // A hostile marker does not make it a draft of Fax.
        let content = super::content(&opened(hostile, Some(&Marker::new(Some(Respond::Reply)))));
        assert!(content.quote.is_none());
        assert_eq!(content.body, hostile);
    }

    #[test]
    fn files_of_a_draft_come_back_and_quote_images_are_named() {
        use crate::gmail::AttachmentBody;
        let part = |id: &str, cid: Option<&str>| Attachment {
            part_id: id.into(),
            name: format!("{id}.png"),
            mime_type: "image/png".into(),
            size: 10,
            content_id: cid.map(str::to_string),
            inline: cid.is_some(),
            body: AttachmentBody::Id(id.into()),
        };
        let mut opened = opened("<p>x</p><img src=\"cid:logo\">", Some(&Marker::new(None)));
        opened.message.attachments = vec![part("1", None), part("2", Some("logo")), part("3", Some("other"))];
        let content = content(&opened);
        let names: Vec<&str> = content.files.iter().map(|f| f.part_id.as_str()).collect();
        assert_eq!(names, ["1", "3"]);
        assert!(content.images_lost);
    }

    #[test]
    fn reads_the_text_of_an_attribution_line() {
        assert_eq!(
            html_text("On Mon <b>Maya</b> &lt;<a href=\"mailto:m@x.io\">m@x.io</a>&gt; wrote:<br>A &amp; B"),
            "On Mon Maya <m@x.io> wrote:\nA & B"
        );
    }
}
