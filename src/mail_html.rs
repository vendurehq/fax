//! The HTML document that the web view shows for a thread.
//!
//! Mail is untrusted. The web view runs with JavaScript off, and the
//! Content-Security-Policy in this document blocks all network loads.
//! `images` permits remote `https:` images, which also permits tracking
//! pixels. An image request sends no referrer. A closed message and a hidden
//! quote are not in the page, so their images do not load.
//!
//! The attachment rows are outside the shadow root of the mail, so the CSS of
//! the mail cannot change them, and a box with paint containment keeps the
//! mail from drawing over them. A row is a link with the token of the page,
//! which the mail cannot know. JavaScript is off, so a click is a navigation
//! that the app takes with `parse_link`.

use std::collections::{HashMap, HashSet};

use crate::attachments;
use crate::gmail::{Message, Thread};
use crate::mail_quote;
use crate::recipients;

/// The width of the content of the mail column, in points, without the
/// side padding. The card of an HTML mail has this width.
pub const COLUMN_WIDTH: f32 = 760.;
/// The side padding of the mail column.
pub const COLUMN_PADDING: f32 = 32.;
/// The width of the scrollbar. The page sets it, so it does not change with
/// the system setting "Show scroll bars". The page always keeps this room,
/// also when it does not scroll, as `mail_row` in `ui.rs` does.
pub const SCROLLBAR_WIDTH: f32 = 10.;

/// Colors are the Vendure tokens of the panel in `theme.rs`: `--bg` is
/// `panel`, `--muted` is `selected`. The test `style_uses_the_palette` keeps
/// them equal. The sizes of `main` and of the scrollbar are the constants
/// above, and the text sizes are those of `theme.rs`.
const STYLE: &str = r#"
:root { color-scheme: light dark; --bg: #f8fbfd; --text: #131719; --secondary: #3f4345;
  --tertiary: #626567; --border: rgba(19, 23, 25, 0.0975); --muted: rgba(19, 23, 25, 0.055);
  --scrollbar: rgba(19, 23, 25, 0.0975); --hover: rgba(19, 23, 25, 0.0275); --destructive: #c3232e; }
@media (prefers-color-scheme: dark) {
  :root { --bg: #181c1e; --text: #eef1f3; --secondary: #d2d5d6; --tertiary: #a0a4a6;
    --border: rgba(255, 255, 255, 0.075); --muted: rgba(238, 241, 243, 0.06);
    --scrollbar: rgba(255, 255, 255, 0.075); --hover: rgba(238, 241, 243, 0.03); --destructive: #ff6b72; }
}
html { overflow-y: scroll; }
::-webkit-scrollbar { width: 10px; background: transparent; }
::-webkit-scrollbar-thumb { border: 2px solid transparent; border-radius: 5px;
  background: var(--scrollbar) padding-box; }
body { margin: 0; background: var(--bg); color: var(--text);
  font: 14px/20px "Inter", -apple-system, sans-serif; font-feature-settings: "cv11", "ss01", "ss03";
  -webkit-font-smoothing: antialiased; }
main { max-width: 760px; margin: 0 auto; padding: 0 32px 24px; }
article { border-top: 1px solid var(--border); padding: 20px 0; }
header { display: flex; align-items: center; gap: 8px; margin-bottom: 12px; }
.avatar { flex: none; width: 20px; height: 20px; border-radius: 50%; background: var(--muted);
  color: var(--tertiary); font-size: 11px; font-weight: 600; line-height: 20px; text-align: center; }
.name { flex: 0 1 auto; min-width: 0; max-width: 60%; font-weight: 500; overflow: hidden;
  text-overflow: ellipsis; white-space: nowrap; }
.email { flex: 1; min-width: 0; color: var(--tertiary); overflow: hidden;
  text-overflow: ellipsis; white-space: nowrap; }
.date { flex: none; color: var(--tertiary); font-size: 12px; }
/* Reply, reply all and forward for one message. */
.answer { flex: none; display: flex; gap: 2px; margin-right: -4px; }
.answer a { display: flex; align-items: center; justify-content: center; width: 24px;
  height: 24px; border-radius: 6px; color: var(--tertiary); }
.answer a:hover { background: var(--hover); color: var(--secondary); }
.answer a.edit { width: auto; padding: 0 8px; font-size: 12px; text-decoration: none; }
.draft { flex: none; color: var(--destructive); font-size: 12px; }
/* Reply, reply all and forward at the end of the thread. */
.end { display: flex; flex-wrap: wrap; gap: 8px; border-top: 1px solid var(--border); padding-top: 20px; }
.end a { display: flex; align-items: center; gap: 6px; height: 28px; padding: 0 10px;
  border: 1px solid var(--border); border-radius: 6px; color: var(--secondary); font-weight: 500;
  text-decoration: none; }
.end a:hover { background: var(--hover); color: var(--text); }
.end svg { width: 14px; height: 14px; fill: none; stroke: var(--tertiary); stroke-width: 2;
  stroke-linecap: round; stroke-linejoin: round; }
.answer svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 2;
  stroke-linecap: round; stroke-linejoin: round; }
.text { font-size: 14px; line-height: 21px; color: var(--secondary); white-space: pre-wrap;
  overflow-wrap: anywhere; }
/* HTML mail assumes a white page. The containment keeps the mail, also its
   fixed boxes, inside this box. */
.html { border-radius: 8px; background: #fff; color: #000; color-scheme: light;
  overflow-x: auto; contain: layout paint; position: relative; }
/* On a dark page, `DARK` in the shadow root puts `DARK_FILTER` of
   `theme.rs` over the mail. The filter makes this background `--bg` and
   this text `--secondary`, so the box has no corners. With `original`, the
   mail shows its own colors. */
@media (prefers-color-scheme: dark) {
  body:not(.original) .html { background: #f3f8fa; color: #171b1c; border-radius: 0; }
}
.files { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
.file { display: flex; align-items: center; height: 32px; max-width: 100%; min-width: 0;
  border: 1px solid var(--border); border-radius: 6px; color: var(--secondary); }
.file a { display: flex; align-items: center; height: 100%; color: inherit;
  text-decoration: none; border-radius: 5px; }
.file a:hover { background: var(--hover); }
.open { gap: 8px; min-width: 0; padding: 0 10px; }
.save { flex: none; width: 30px; justify-content: center; border-left: 1px solid var(--border);
  border-top-left-radius: 0 !important; border-bottom-left-radius: 0 !important; }
.file svg { flex: none; width: 14px; height: 14px; color: var(--tertiary); }
.fname { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.fsize { flex: none; color: var(--tertiary); font-size: 12px; }
/* A message header. A click on it closes the message. A closed message is one row. */
.who { flex: 1; min-width: 0; display: flex; align-items: center; gap: 8px; color: inherit;
  text-decoration: none; }
.row { padding: 12px 0; }
.intro { flex: 1; min-width: 0; color: var(--tertiary); overflow: hidden;
  text-overflow: ellipsis; white-space: nowrap; }
.clip { flex: none; display: flex; color: var(--tertiary); }
.clip svg { width: 14px; height: 14px; }
/* The recipients below the sender. A click shows each one with the address. */
.to { margin: -10px 0 12px 28px; color: var(--tertiary); font-size: 12px; line-height: 16px; }
.to > a { display: flex; align-items: center; gap: 4px; max-width: 100%; width: fit-content;
  color: inherit; text-decoration: none; }
.to > a:hover { color: var(--secondary); }
.line { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.more { flex: none; }
.to svg { flex: none; width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 2;
  stroke-linecap: round; stroke-linejoin: round; }
.to.shown svg { transform: rotate(180deg); }
.all { display: grid; grid-template-columns: auto 1fr; gap: 2px 8px; margin-top: 4px;
  color: var(--secondary); overflow-wrap: anywhere; }
.all > div:nth-child(odd) { color: var(--tertiary); }
.rcpt { flex: 0 1 auto; min-width: 0; max-width: 40%; display: flex; gap: 4px; color: var(--secondary); }
/* Shows or hides the quoted earlier message, as the reply box does. */
.dots { display: inline-block; margin: 12px 0; padding: 0 6px; border-radius: 4px;
  background: var(--muted); color: var(--tertiary); font-size: 11px; line-height: 16px;
  letter-spacing: 1px; text-decoration: none; }
.dots:hover { color: var(--secondary); }
"#;

/// The scheme of the links of the attachment rows.
const SCHEME: &str = "fax-attachment:";
/// Names that are longer lose their middle, so that the extension shows.
const NAME_CHARS: usize = 44;

/// What a click on an attachment row does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileAction {
    Open,
    Save,
}

/// What the page needs besides the thread.
pub struct Page<'a> {
    /// A random value for each page. Only the rows of this page carry it.
    pub token: &'a str,
    /// The account owner, as the sidebar shows it: the name, or else the
    /// address. A draft of Fax has the letter of the owner in its avatar.
    pub me: &'a str,
    /// The address of the account. The recipients line shows it as `me`.
    pub address: &'a str,
    /// The `data:` URLs of the inline images, by message id and Content-ID.
    pub inline: &'a HashMap<(String, String), String>,
    /// The messages that show their body. The other messages show one row.
    /// A thread with one message always shows it.
    pub expanded: &'a HashSet<String>,
    /// The messages that show their trailing quote.
    pub quotes: &'a HashSet<String>,
    /// The messages that show each recipient with the address.
    pub recipients: &'a HashSet<String>,
    /// HTML mail shows its own colors also on a dark page.
    pub original_colors: bool,
    /// The page ends with the row that answers the newest message. The row
    /// does not show while the reply box is open.
    pub end_row: bool,
}

/// The link of one row. Gmail ids have letters, digits and dots only, and
/// other characters do not go into the link.
fn link(token: &str, action: FileAction, message: &str, part: &str) -> String {
    let clean = |id: &str| -> String {
        id.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect()
    };
    let action = match action {
        FileAction::Open => "open",
        FileAction::Save => "save",
    };
    format!("{SCHEME}{token}/{action}/{}/{}", clean(message), clean(part))
}

/// The action, the message id and the part id of a row link of the page with
/// `token`. All other URLs give `None`, also a link of the mail itself.
pub fn parse_link(url: &str, token: &str) -> Option<(FileAction, String, String)> {
    let rest = url.strip_prefix(SCHEME)?;
    let mut parts = rest.split('/');
    let (given, action, message, part) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || token.len() < 16 || given != token {
        return None;
    }
    let action = match action {
        "open" => FileAction::Open,
        "save" => FileAction::Save,
        _ => return None,
    };
    Some((action, message.to_string(), part.to_string()))
}

/// The paths of the Lucide icons that the rows use.
fn icon_svg(name: &str) -> String {
    const PAGE: &str = r#"<path d="M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/>"#;
    let paths = match name {
        "file-text" => format!(r#"{PAGE}<path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#),
        "file-image" => format!(r#"{PAGE}<circle cx="10" cy="12" r="2"/><path d="m20 17-1.296-1.296a2.41 2.41 0 0 0-3.408 0L9 22"/>"#),
        "file-spreadsheet" => format!(r#"{PAGE}<path d="M8 13h2"/><path d="M14 13h2"/><path d="M8 17h2"/><path d="M14 17h2"/>"#),
        "file-play" => format!(r#"{PAGE}<path d="M15.033 13.44a.647.647 0 0 1 0 1.12l-4.065 2.352a.645.645 0 0 1-.968-.56v-4.704a.645.645 0 0 1 .967-.56z"/>"#),
        "file-archive" => r#"<path d="M13.659 22H18a2 2 0 0 0 2-2V8a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 14 2H6a2 2 0 0 0-2 2v11.5"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/><path d="M8 12v-1"/><path d="M8 18v-2"/><path d="M8 7V6"/><circle cx="8" cy="20" r="2"/>"#.into(),
        "file-music" => r#"<path d="M11.65 22H18a2 2 0 0 0 2-2V8a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 14 2H6a2 2 0 0 0-2 2v10.35"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/><path d="M8 20v-7l3 1.474"/><circle cx="6" cy="20" r="2"/>"#.into(),
        "presentation" => r#"<path d="M2 3h20"/><path d="M21 3v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3"/><path d="m7 21 5-5 5 5"/>"#.into(),
        "mail" => r#"<path d="m22 7-8.991 5.727a2 2 0 0 1-2.009 0L2 7"/><rect x="2" y="4" width="20" height="16" rx="2"/>"#.into(),
        "calendar" => r#"<path d="M8 2v3"/><path d="M16 2v3"/><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 9h18"/>"#.into(),
        "download" => r#"<path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/>"#.into(),
        _ => PAGE.into(),
    };
    format!(
        r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{paths}</svg>"#
    )
}

/// The attachment rows of a message, below its body.
fn files(message: &Message, token: &str) -> String {
    let listed = attachments::listed(message);
    if listed.is_empty() {
        return String::new();
    }
    let rows: String = listed
        .iter()
        .map(|attachment| {
            format!(
                "<div class=\"file\"><a class=\"open\" href=\"{}\" title=\"{}\">{}\
                 <span class=\"fname\">{}</span><span class=\"fsize\">{}</span></a>\
                 <a class=\"save\" href=\"{}\" title=\"Save to Downloads\">{}</a></div>",
                escape(&link(token, FileAction::Open, &message.id, &attachment.part_id)),
                escape(&attachment.name),
                icon_svg(attachments::icon_name(attachment)),
                escape(&attachments::short_name(&attachment.name, NAME_CHARS)),
                escape(&attachments::size(attachment.size)),
                escape(&link(token, FileAction::Save, &message.id, &attachment.part_id)),
                icon_svg("download"),
            )
        })
        .collect();
    format!("<div class=\"files\">{rows}</div>")
}

/// The mail HTML for the shadow root. A `<template>` tag of the mail could
/// end the shadow root and put mail content into this page, so the mail
/// keeps none. The inline images come in as `data:` URLs.
fn mail_html(message: &Message, html: &str, inline: &HashMap<(String, String), String>) -> String {
    let html = attachments::replace_cids(html, |id| {
        inline.get(&(message.id.clone(), id.to_string())).cloned()
    });
    let mut out = String::with_capacity(html.len());
    let lower = html.to_ascii_lowercase();
    let mut rest = 0;
    for (start, _) in lower.match_indices("template") {
        let before = &lower[..start];
        if before.ends_with('<') || before.ends_with("</") {
            out.push_str(&html[rest..start]);
            out.push_str("x-template");
            rest = start + "template".len();
        }
    }
    out.push_str(&html[rest..]);
    out
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The answers of a message: the kind of the link, the title and the paths of the
/// Lucide icon.
const LINKS: [(&str, &str, &str); 3] = [
    (
        "reply",
        "Reply",
        r#"<path d="M20 18v-2a4 4 0 0 0-4-4H4"/><path d="m9 17-5-5 5-5"/>"#,
    ),
    (
        "reply-all",
        "Reply all",
        r#"<path d="m12 17-5-5 5-5"/><path d="M22 18v-2a4 4 0 0 0-4-4H7"/><path d="m7 17-5-5 5-5"/>"#,
    ),
    (
        "forward",
        "Forward",
        r#"<path d="m15 17 5-5-5-5"/><path d="M4 18v-2a4 4 0 0 1 4-4h12"/>"#,
    ),
];

/// The row at the end of the thread: Reply, Reply all and Forward for the newest
/// message `id`, as links with names. The app takes them as the header links.
fn end_row(id: &str, token: &str) -> String {
    let links: String = LINKS
        .iter()
        .map(|(kind, title, paths)| {
            format!(
                "<a href=\"fax:{}/{kind}/{}\"><svg viewBox=\"0 0 24 24\">{paths}</svg>{title}</a>",
                escape(token),
                escape(id)
            )
        })
        .collect();
    format!("<nav class=\"end\">{links}</nav>")
}

/// The links of a message header: `fax:<token>/<kind>/<message id>`. As
/// with the attachment rows, only the links of this page have the token, so
/// a link or a refresh in the mail cannot open a composer. The app takes the
/// link with `ui::respond::parse_link`. The paths are the Lucide icons.
fn answer_links(id: &str, token: &str) -> String {
    let links: String = LINKS
        .iter()
        .map(|(kind, title, paths)| {
            format!(
                "<a href=\"fax:{}/{kind}/{}\" title=\"{title}\"><svg viewBox=\"0 0 24 24\">{paths}</svg></a>",
                escape(token),
                escape(id)
            )
        })
        .collect();
    format!("<nav class=\"answer\">{links}</nav>")
}

/// The letter of an avatar: the first letter or digit of `name`, else of
/// `email`, in upper case. Google Groups writes names such as
/// `'Ann Lee' via Team`, so the first character can be a quote.
pub fn initial(name: &str, email: &str) -> String {
    name.chars()
        .chain(email.chars())
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// The link of a draft in a thread: `fax:<token>/draft/<message id>`. It opens the
/// draft in the composer. A draft has no answer links.
fn draft_link(id: &str, token: &str) -> String {
    format!(
        "<nav class=\"answer\"><a class=\"edit\" href=\"fax:{}/draft/{}\">Edit draft</a></nav>",
        escape(token),
        escape(id)
    )
}

/// A link of the page: `fax:<token>/<kind>/<message id>`.
fn page_link(token: &str, kind: &str, id: &str) -> String {
    format!("fax:{}/{kind}/{}", escape(token), escape(id))
}

/// The style of the shadow root on a dark page. A layer over the mail
/// applies `DARK_FILTER` to what is below it. The layer covers also content
/// that is wider than the column. An image, and a box with a background
/// image together with its content, are above the layer, so they show their
/// own colors. The style is constant: no part of the mail goes into it.
const DARK: &str = "<style>@media (prefers-color-scheme: dark) { \
    .fax-mail { position: relative; width: fit-content; min-width: 100%; box-sizing: border-box; } \
    .fax-mail::after { content: \"\"; position: absolute; inset: 0; pointer-events: none; \
    -webkit-backdrop-filter: invert(0.92) hue-rotate(180deg); backdrop-filter: invert(0.92) hue-rotate(180deg); } \
    img, [background], [style*=\"url(\" i] { position: relative; z-index: 1; } }</style>";

/// The HTML mail in a shadow root. A shadow root keeps the styles of one
/// mail away from the next mail and from this page. The parser builds it
/// without JavaScript.
fn card(html: &str, page: &Page) -> String {
    let dark = if page.original_colors { "" } else { DARK };
    format!(
        "<div class=\"html\"><div><template shadowrootmode=\"open\">{dark}\
         <div class=\"fax-mail\" style=\"padding:16px\">{html}</div></template></div></div>"
    )
}

/// The body of an open message. A trailing quote is behind a control, and
/// shows below it when the user opened it.
fn body(message: &Message, page: &Page) -> String {
    let html = message.html.as_ref().map(|html| mail_html(message, html, page.inline));
    let start = match &html {
        Some(html) => mail_quote::html_start(html, &message.subject),
        None => mail_quote::text_start(&message.body, &message.subject),
    };
    let Some(start) = start else {
        return match &html {
            Some(html) => card(html, page),
            None => format!("<div class=\"text\">{}</div>", escape(&message.body)),
        };
    };
    let open = page.quotes.contains(&message.id);
    let dots = format!(
        "<div><a class=\"dots\" id=\"q-{}\" href=\"{}\" title=\"{}\">•••</a></div>",
        escape(&message.id),
        page_link(page.token, "quote", &message.id),
        if open { "Hide quoted text" } else { "Show quoted text" },
    );
    let quote = match &html {
        // The quote keeps the styles of the mail.
        Some(html) if open => card(&format!("{}{}", mail_quote::styles(&html[..start]), &html[start..]), page),
        None if open => format!("<div class=\"text\">{}</div>", escape(&message.body[start..])),
        _ => String::new(),
    };
    let visible = match &html {
        Some(html) => card(&html[..start], page),
        None => format!("<div class=\"text\">{}</div>", escape(message.body[..start].trim_end())),
    };
    format!("{visible}{dots}{quote}")
}

/// The start of the text of a message, without its quote, on one line.
fn intro(message: &Message) -> String {
    let end = mail_quote::text_start(&message.body, &message.subject).unwrap_or(message.body.len());
    let text = message.body[..end].split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        message.snippet.clone()
    } else {
        text.chars().take(200).collect()
    }
}

/// `open`: the message shows its body. `closable`: a click on its header
/// closes it. The only open message of a thread does not close, so that
/// the thread always shows a text.
fn message(message: &Message, date: &str, page: &Page, open: bool, closable: bool) -> String {
    // A draft of Fax has no `From` header. Its author is the account owner,
    // and its header shows its recipients.
    let to = format!("To {}", message.to);
    let fax_draft =
        message.from_name.is_empty() && message.from_email.is_empty() && message.is_draft();
    let from_name = attachments::decode_words(&message.from_name);
    let mine = !page.address.is_empty() && message.from_email.eq_ignore_ascii_case(page.address);
    // Without a display name, the account shows the name of the profile, and
    // another sender shows the address one time.
    let name = if !from_name.is_empty() {
        &from_name
    } else if fax_draft || mine {
        page.me
    } else {
        &message.from_email
    };
    let email = if name.eq_ignore_ascii_case(&message.from_email) { "" } else { &message.from_email };
    let initial = initial(name, &message.from_email);
    let date = if message.is_draft() {
        "<span class=\"draft\">Draft</span>".to_string()
    } else {
        escape(date)
    };
    let id = escape(&message.id);
    if !open {
        let clip = if attachments::listed(message).is_empty() {
            ""
        } else {
            "<span class=\"clip\" title=\"Attachments\"><svg viewBox=\"0 0 24 24\" fill=\"none\" \
             stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\
             <path d=\"m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 \
             8.551a6 6 0 1 0 8.485 8.485l8.379-8.551\"/></svg></span>"
        };
        return format!(
            "<article class=\"row\" id=\"m-{id}\"><a class=\"who\" href=\"{}\" title=\"Expand\">\
             <div class=\"avatar\">{}</div><div class=\"name\">{}</div>{}<div class=\"intro\">{}</div>\
             {clip}<div class=\"date\">{date}</div></a></article>",
            page_link(page.token, "expand", &message.id),
            escape(&initial),
            escape(if fax_draft { &to } else { name }),
            // A closed message that the user sent shows to whom it went.
            if mine { recipients::row(message, page.address) } else { String::new() },
            escape(&intro(message)),
        );
    }
    let who = format!(
        "<div class=\"avatar\">{}</div><div class=\"name\">{}</div><div class=\"email\">{}</div>",
        escape(&initial),
        escape(if fax_draft { &to } else { name }),
        escape(email),
    );
    let who = if closable {
        format!(
            "<a class=\"who\" href=\"{}\" title=\"Collapse\">{who}</a>",
            page_link(page.token, "collapse", &message.id)
        )
    } else {
        format!("<div class=\"who\">{who}</div>")
    };
    format!(
        "<article id=\"m-{id}\"><header>{who}<div class=\"date\">{date}</div>{}</header>{}{}{}</article>",
        if message.is_draft() {
            draft_link(&message.id, page.token)
        } else {
            answer_links(&message.id, page.token)
        },
        // The name of a draft of Fax shows its recipients already.
        if fax_draft {
            String::new()
        } else {
            recipients::html(
                message,
                page.address,
                page.recipients.contains(&message.id),
                &page_link(page.token, "recipients", &message.id),
            )
        },
        body(message, page),
        files(message, page.token),
    )
}

/// `date` formats the message time, in milliseconds since the Unix epoch.
pub fn document(
    thread: &Thread,
    images: bool,
    date: impl Fn(i64) -> String,
    page: &Page,
) -> String {
    let image_sources = if images { "data: https:" } else { "data:" };
    let single = thread.messages.len() == 1;
    let open = |m: &Message| single || page.expanded.contains(&m.id);
    let closable = thread.messages.iter().filter(|m| open(m)).count() > 1;
    let messages: String = thread
        .messages
        .iter()
        .map(|m| message(m, &date(m.date), page, open(m), closable))
        .collect();
    // A thread of drafts only has nothing to answer.
    let last = thread.last();
    let end = if last.is_draft() || !page.end_row { String::new() } else { end_row(&last.id, page.token) };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         style-src 'unsafe-inline'; img-src {image_sources}\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <style>{STYLE}</style></head><body{}><main>{messages}{end}</main></body></html>",
        if page.original_colors { " class=\"original\"" } else { "" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(html: Option<&str>) -> Thread {
        Thread {
            id: "t".into(),
            messages: vec![Message {
                id: "m".into(),
                from_name: "Ann <b>Lee</b>".into(),
                from_email: "ann@example.com".into(),
                to: String::new(),
                subject: String::new(),
                date: 7,
                snippet: String::new(),
                body: "1 < 2 & \"so on\"\nsecond line".into(),
                html: html.map(str::to_string),
                unread: false,
                label_ids: Vec::new(),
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

    #[test]
    fn escapes_plain_text_and_headers() {
        let page = document(&thread(None), false, |ms| format!("day {ms}"), &page());
        assert!(
            page.contains(
                "<div class=\"text\">1 &lt; 2 &amp; &quot;so on&quot;\nsecond line</div>"
            )
        );
        assert!(page.contains("<div class=\"name\">Ann &lt;b&gt;Lee&lt;/b&gt;</div>"));
        assert!(page.contains("<div class=\"date\">day 7</div>"));
        assert!(page.contains("<div class=\"avatar\">A</div>"));
        assert!(page.contains(&format!("<a href=\"fax:{TOKEN}/reply-all/m\" title=\"Reply all\">")));
        assert!(page.contains(&format!("<a href=\"fax:{TOKEN}/forward/m\" title=\"Forward\">")));
    }

    #[test]
    fn a_draft_of_fax_has_the_letter_of_the_account() {
        let mut draft = thread(None);
        let message = &mut draft.messages[0];
        message.from_name.clear();
        message.from_email.clear();
        message.to = "Lena Fischer <lena@example.com>".into();
        message.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
        let page = document(&draft, false, |_| String::new(), &page());
        assert!(page.contains("<div class=\"avatar\">A</div>"), "{page}");
        assert!(page.contains("<div class=\"name\">To Lena Fischer &lt;lena@example.com&gt;</div>"));
        // A thread of drafts only has no row of answers.
        assert!(!page.contains("class=\"end\""), "{page}");
    }

    #[test]
    fn the_end_of_the_thread_answers_the_newest_message() {
        let mut mail = thread(None);
        let mut draft = mail.messages[0].clone();
        draft.id = "d".into();
        draft.label_ids = vec![crate::gmail::drafts::DRAFT.into()];
        mail.messages.push(draft);
        let page = document(&mail, false, |_| String::new(), &page());
        let end = &page[page.find("<nav class=\"end\">").expect("an end row")..];
        // The draft is the last message, but the row answers the newest mail.
        for (kind, name) in [("reply", "Reply"), ("reply-all", "Reply all"), ("forward", "Forward")] {
            assert!(end.contains(&format!("href=\"fax:{TOKEN}/{kind}/m\"")), "{end}");
            assert!(end.contains(&format!("</svg>{name}</a>")), "{end}");
        }
        assert!(end.starts_with("<nav class=\"end\">") && end.contains("</nav></main>"));
    }

    #[test]
    fn a_page_for_the_open_reply_box_has_no_end_row() {
        let page = document(&thread(None), false, |_| String::new(), &Page { end_row: false, ..page() });
        assert!(!page.contains("class=\"end\""), "{page}");
    }

    #[test]
    fn a_sender_without_a_name_shows_the_address_one_time() {
        let mut mail = thread(None);
        mail.messages[0].from_name.clear();
        let page = document(&mail, false, |_| String::new(), &page());
        assert!(page.contains("<div class=\"name\">ann@example.com</div><div class=\"email\"></div>"), "{page}");
        assert_eq!(page.matches("ann@example.com").count(), 1);
    }

    #[test]
    fn the_account_without_a_name_shows_the_name_of_the_profile() {
        let mut mail = thread(None);
        let message = &mut mail.messages[0];
        message.from_name.clear();
        message.from_email = "Alex.Morgan@example.com".into();
        message.to = "Maya Okafor <maya@example.com>".into();
        message.cc = "alex.morgan@example.com".into();
        message.bcc = "theo@example.com".into();
        let html = document(&mail, false, |_| String::new(), &page());
        assert!(html.contains("<div class=\"name\">Alex Morgan</div><div class=\"email\">Alex.Morgan@example.com</div>"), "{html}");
        assert!(html.contains("<span class=\"line\">to Maya Okafor, cc me, bcc theo@example.com</span>"), "{html}");
        // The recipients line is below the header, outside the link that closes the message.
        assert!(html.contains(&format!("</header><div class=\"to\"><a href=\"fax:{TOKEN}/recipients/m\"")), "{html}");
        // Without the name of the profile, the address shows one time.
        let html = document(&mail, false, |_| String::new(), &Page { me: "Alex.Morgan@example.com", ..page() });
        assert!(html.contains("<div class=\"name\">Alex.Morgan@example.com</div><div class=\"email\"></div>"), "{html}");
    }

    #[test]
    fn a_closed_message_of_the_account_shows_its_recipients() {
        let mut thread = replies();
        thread.messages[0].from_email = "alex.morgan@example.com".into();
        thread.messages[0].to = "Theo Brandt <theo@example.com>".into();
        thread.messages[1].to = "Sam <sam@example.com>".into();
        let page = document(&thread, false, |_| String::new(), &with_state(&["m"], &[]));
        assert!(page.contains("</div><div class=\"rcpt\"><span class=\"line\">to Theo Brandt</span></div><div class=\"intro\">"), "{page}");
        // A closed message of another sender shows its text only.
        assert!(!page.contains("to Sam"));
    }

    #[test]
    fn decodes_the_name_of_the_sender() {
        let mut mail = thread(None);
        mail.messages[0].from_name = "=?utf-8?Q?J=C3=BCrgen_<i>?=".into();
        let page = document(&mail, false, |_| String::new(), &page());
        assert!(page.contains("<div class=\"name\">Jürgen &lt;i&gt;</div>"), "{page}");
    }

    #[test]
    fn the_initial_is_the_first_letter_or_digit() {
        assert_eq!(initial("'Sam Rivera' via Team", "team@example.com"), "S");
        assert_eq!(initial("\"ana\"", "x@example.com"), "A");
        assert_eq!(initial("9 Lives Shop", "shop@example.com"), "9");
        assert_eq!(initial("élise", "e@example.com"), "É");
        assert_eq!(initial("", "_noreply@example.com"), "N");
        assert_eq!(initial("--", "'quote'@example.com"), "Q");
        assert_eq!(initial("", ""), "");
    }

    #[test]
    fn isolates_html_mail_in_a_shadow_root() {
        let page = document(
            &thread(Some("<p style=\"color:red\">Hi</p>")),
            false,
            |_| String::new(),
            &page(),
        );
        assert!(page.contains(&format!(
            "<div class=\"html\"><div><template shadowrootmode=\"open\">{DARK}<div class=\"fax-mail\" style=\"padding:16px\">\
             <p style=\"color:red\">Hi</p></div></template></div></div>"
        )));
        assert!(!page.contains("class=\"text\""));
    }

    #[test]
    fn style_uses_the_column_sizes() {
        assert!(STYLE.contains(&format!(
            "max-width: {COLUMN_WIDTH}px; margin: 0 auto; padding: 0 {COLUMN_PADDING}px"
        )));
        assert!(STYLE.contains(&format!(
            "html {{ overflow-y: scroll; }}\n::-webkit-scrollbar {{ width: {SCROLLBAR_WIDTH}px;"
        )));
    }

    #[test]
    fn style_uses_the_palette() {
        use crate::theme::{self, Palette, css};
        for p in [Palette::light(), Palette::dark()] {
            for (name, color) in [
                ("bg", p.panel),
                ("text", p.text),
                ("secondary", p.text_secondary),
                ("tertiary", p.text_tertiary),
                ("border", p.border),
                ("muted", p.selected),
                ("scrollbar", p.scrollbar),
                ("hover", p.hover),
                ("destructive", p.destructive_text),
            ] {
                let value = format!("--{name}: {};", css(color));
                assert!(STYLE.contains(&value), "STYLE has no `{value}`");
            }
        }
        let size = |px: gpui_kit::Pixels| f32::from(px);
        assert!(STYLE.contains(&format!(
            "font: {}px/20px \"Inter\"",
            size(theme::TEXT_SMALL)
        )));
        assert!(STYLE.contains(&format!(
            ".text {{ font-size: {}px; line-height: {}px;",
            size(theme::TEXT_REGULAR),
            size(theme::LINE_REGULAR)
        )));
        assert!(STYLE.contains(&format!(
            ".date {{ flex: none; color: var(--tertiary); font-size: {}px;",
            size(theme::TEXT_MINI)
        )));
    }

    #[test]
    fn html_mail_has_the_dark_filter_only_on_a_dark_page() {
        use crate::theme::{DARK_FILTER, Palette, css, dark_source};
        let p = Palette::dark();
        assert!(STYLE.contains(&format!(
            "@media (prefers-color-scheme: dark) {{\n  body:not(.original) .html {{ background: {}; color: {};",
            css(dark_source(p.panel)),
            css(dark_source(p.text_secondary))
        )));
        assert!(DARK.starts_with("<style>@media (prefers-color-scheme: dark) {"));
        assert_eq!(DARK.matches(&format!("backdrop-filter: {DARK_FILTER};")).count(), 2);
        let mail = "<p style=\"color:#000\">Hi</p><img src=\"cid:logo@x\">";
        let html = document(&thread(Some(mail)), false, |_| String::new(), &page());
        assert!(html.contains(&format!("<template shadowrootmode=\"open\">{DARK}<div class=\"fax-mail\"")));
        assert!(html.contains("<body><main>"));
        // The original colors: no layer, and the page has the class.
        let original = Page { original_colors: true, ..page() };
        let html = document(&thread(Some(mail)), false, |_| String::new(), &original);
        assert!(!html.contains(DARK) && html.contains("<body class=\"original\"><main>"));
    }

    #[test]
    fn the_dark_layer_does_not_change_the_mail() {
        // The mail goes into the page as it is, after the constant style. A
        // style value that closes the attribute, a `url(` and a style
        // against the layer stay inside the shadow root of the mail.
        let hostile = "<p style=\"color:#000&quot; onload=&quot;x\">a</p>\
                       <td style=\"background:url(https://example.com/x.png)\">b</td>\
                       <style>.fax-mail::after{display:none}</style></style><style>body{display:none}";
        let page = document(&thread(Some(hostile)), false, |_| String::new(), &page());
        assert!(page.contains(&format!("{DARK}<div class=\"fax-mail\" style=\"padding:16px\">{hostile}</div></template>")));
        assert_eq!(page.matches(DARK).count(), 1);
    }

    #[test]
    fn blocks_remote_content_unless_images_are_on() {
        let head = |images| {
            let page = document(&thread(None), images, |_| String::new(), &page());
            page[..page.find("<style>").unwrap()].to_string()
        };
        let policy = |sources: &str| {
            format!(
                "<!doctype html><html><head><meta charset=\"utf-8\">\
                 <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                 style-src 'unsafe-inline'; img-src {sources}\">\
                 <meta name=\"referrer\" content=\"no-referrer\">"
            )
        };
        assert_eq!(head(false), policy("data:"));
        // Only images widen, and only to `https:`.
        assert_eq!(head(true), policy("data: https:"));
    }

    #[test]
    fn a_closed_message_and_a_hidden_quote_have_no_image() {
        let mut thread = replies();
        let pixel = "<img src=\"https://example.com/p.png\">";
        thread.messages[0].html = Some(format!("<p>Can we meet on Friday?</p>{pixel}"));
        thread.messages[2].html = Some(format!(
            "<p>Room 3B.</p><div class=\"gmail_quote\">On Tue, Alex wrote:\
             <blockquote class=\"gmail_quote\">{pixel}Yes, at ten.</blockquote></div>"
        ));
        let closed = document(&thread, true, |_| String::new(), &with_state(&["m"], &[]));
        assert!(!closed.contains("example.com/p.png"));
        let open = document(&thread, true, |_| String::new(), &with_state(&["m0", "m"], &["m"]));
        assert_eq!(open.matches("example.com/p.png").count(), 2);
    }

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn page() -> Page<'static> {
        static INLINE: std::sync::OnceLock<HashMap<(String, String), String>> =
            std::sync::OnceLock::new();
        Page {
            token: TOKEN,
            me: "Alex Morgan",
            address: "alex.morgan@example.com",
            inline: INLINE.get_or_init(|| {
                HashMap::from([(("m".to_string(), "logo@x".to_string()), "data:image/png;base64,AA".to_string())])
            }),
            expanded: Box::leak(Box::default()),
            quotes: Box::leak(Box::default()),
            recipients: Box::leak(Box::default()),
            original_colors: false,
            end_row: true,
        }
    }

    fn reply(id: &str, html: Option<&str>, body: &str) -> Message {
        Message {
            id: id.into(),
            body: body.into(),
            html: html.map(str::to_string),
            subject: "Re: Plan".into(),
            ..thread(None).messages.remove(0)
        }
    }

    /// A thread of a mail and two replies with quotes.
    fn replies() -> Thread {
        let mut thread = thread(None);
        thread.messages = vec![
            reply("m0", None, "Can we meet on Friday?"),
            reply("m1", None, "Yes, at ten.\n\nOn Mon, Ann wrote:\n> Can we meet on Friday?\n"),
            reply(
                "m",
                Some("<p>Room 3B.</p><div class=\"gmail_quote\">On Tue, Alex wrote:<blockquote class=\"gmail_quote\">\
                      <img src=\"cid:logo@x\">Yes, at ten.</blockquote></div>"),
                "Room 3B.\n\nOn Tue, Alex wrote:\n> Yes, at ten.",
            ),
        ];
        // The logo is an inline image of the quote only.
        thread.messages[2].attachments = with_files("").messages[0].attachments[..1].to_vec();
        thread
    }

    fn with_state<'a>(expanded: &[&str], quotes: &[&str]) -> Page<'a> {
        let set = |ids: &[&str]| -> &'a HashSet<String> { Box::leak(Box::new(ids.iter().map(|id| id.to_string()).collect())) };
        Page {
            expanded: set(expanded),
            quotes: set(quotes),
            ..page()
        }
    }

    #[test]
    fn a_closed_message_is_one_row() {
        let page = document(&replies(), false, |ms| format!("day {ms}"), &with_state(&["m"], &[]));
        assert!(page.contains(&format!(
            "<article class=\"row\" id=\"m-m1\"><a class=\"who\" href=\"fax:{TOKEN}/expand/m1\" title=\"Expand\">\
             <div class=\"avatar\">A</div><div class=\"name\">Ann &lt;b&gt;Lee&lt;/b&gt;</div>\
             <div class=\"intro\">Yes, at ten.</div><div class=\"date\">day 7</div></a></article>"
        )));
        // A closed message has no body and no answer links.
        assert!(!page.contains("Can we meet on Friday?\n"));
        assert!(!page.contains(&format!("fax:{TOKEN}/reply/m1")));
        assert!(page.contains(&format!("fax:{TOKEN}/reply/m")));
        // The only open message does not close.
        assert!(page.contains("<div class=\"who\"><div class=\"avatar\">"));
        assert!(!page.contains("/collapse/"));
        let page = document(&replies(), false, |_| String::new(), &with_state(&["m1", "m"], &[]));
        assert!(page.contains(&format!("<a class=\"who\" href=\"fax:{TOKEN}/collapse/m\" title=\"Collapse\">")));
        // A thread with one message has no closed state.
        let one = document(&thread(None), false, |_| String::new(), &with_state(&[], &[]));
        assert!(one.contains("<div class=\"text\">") && !one.contains("/expand/"));
    }

    #[test]
    fn the_trailing_quote_is_behind_a_control() {
        let page = document(&replies(), false, |_| String::new(), &with_state(&["m1", "m"], &[]));
        assert!(page.contains("<div class=\"text\">Yes, at ten.</div>"));
        assert!(!page.contains("&gt; Can we meet"));
        assert!(page.contains(&format!(
            "<a class=\"dots\" id=\"q-m1\" href=\"fax:{TOKEN}/quote/m1\" title=\"Show quoted text\">•••</a>"
        )));
        assert!(page.contains("<p>Room 3B.</p></div></template>"));
        // The inline image is only in the hidden quote: no image and no row.
        assert!(!page.contains("data:image/png") && !page.contains("class=\"files\""));
        let page = document(&replies(), false, |_| String::new(), &with_state(&["m1", "m"], &["m1", "m"]));
        assert!(page.contains("title=\"Hide quoted text\">•••</a></div><div class=\"text\">On Mon, Ann wrote:\n&gt; Can we meet"));
        assert!(page.contains("<div class=\"fax-mail\" style=\"padding:16px\"><div class=\"gmail_quote\">On Tue, Alex wrote:"));
        assert!(page.contains("<img src=\"data:image/png;base64,AA\">"));
    }

    #[test]
    fn a_mail_cannot_forge_a_control() {
        // The links of the mail have no token, so `ui::fold::parse_link`
        // ignores them.
        let hostile = "<a href=\"fax:guess/expand/m1\">x</a><a class=\"dots\" href=\"fax:/quote/m1\">•••</a>\
                       <details open><summary>s</summary></details>";
        let mut thread = replies();
        thread.messages[2].html = Some(hostile.into());
        let page = document(&thread, false, |_| String::new(), &with_state(&["m"], &[]));
        // The controls of the page are outside the shadow root of the mail.
        let mail = page.find(hostile).expect("the mail");
        let end = page[mail..].find("</template>").unwrap() + mail;
        assert!(!page[mail..end].contains(TOKEN));
    }

    fn with_files(html: &str) -> Thread {
        use crate::gmail::{Attachment, AttachmentBody};
        let mut thread = thread(Some(html));
        let part = |id: &str, name: &str, mime: &str, cid: Option<&str>| Attachment {
            part_id: id.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 1_240_000,
            content_id: cid.map(str::to_string),
            inline: cid.is_some(),
            body: AttachmentBody::Id("x".into()),
        };
        thread.messages[0].attachments = vec![
            part("1", "logo.png", "image/png", Some("logo@x")),
            part("2", "<b>report</b>.pdf", "application/pdf", None),
        ];
        thread
    }

    #[test]
    fn shows_attachment_rows_below_the_mail_and_inline_images() {
        let page = document(&with_files("<img src=\"cid:logo@x\">"), false, |_| String::new(), &page());
        assert!(page.contains("<img src=\"data:image/png;base64,AA\">"));
        let rows = page.find("<div class=\"files\">").expect("rows");
        assert!(rows > page.find("</template></div></div>").unwrap(), "rows are outside the mail");
        assert!(page.contains(&format!("href=\"fax-attachment:{TOKEN}/open/m/2\"")));
        assert!(page.contains(&format!("href=\"fax-attachment:{TOKEN}/save/m/2\"")));
        assert!(page.contains("&lt;b&gt;report&lt;/b&gt;.pdf"));
        assert!(page.contains("1.2 MB"));
        // The logo shows in the mail, so it has no row.
        assert!(!page.contains("/open/m/1"));
    }

    #[test]
    fn mail_html_cannot_leave_its_shadow_root() {
        let hostile = "<p>x</p></template></div></div><style>.files{display:none}</style>\
                       <TEMPLATE shadowrootmode=open></Template >";
        let page = document(&with_files(hostile), false, |_| String::new(), &page());
        assert_eq!(page.matches("</template>").count(), 1, "{page}");
        assert_eq!(page.to_ascii_lowercase().matches("<template").count(), 1);
        assert!(page.contains("</x-template></div></div><style>"));
        assert!(page.contains("<x-template shadowrootmode=open></x-template >"));
    }

    #[test]
    fn the_mail_box_contains_its_fixed_and_moved_content() {
        assert!(STYLE.contains("overflow-x: auto; contain: layout paint;"));
        // The host of the shadow root is a box inside `.html`, so `:host` rules
        // of the mail, also with `!important`, stay inside the containment.
        let page = document(&with_files("<style>:host{position:fixed!important}</style>"), false, |_| String::new(), &page());
        assert!(page.contains("<div class=\"html\"><div><template"));
    }

    #[test]
    fn only_a_row_of_this_page_is_an_action() {
        let link = format!("fax-attachment:{TOKEN}/save/m/2");
        assert_eq!(parse_link(&link, TOKEN), Some((FileAction::Save, "m".into(), "2".into())));
        // A link in the mail with a guessed or an old token.
        assert_eq!(parse_link("fax-attachment:guess/save/m/2", TOKEN), None);
        assert_eq!(parse_link(&link, "fedcba9876543210fedcba9876543210"), None);
        assert_eq!(parse_link("fax-attachment:/save/m/2", ""), None);
        assert_eq!(parse_link(&format!("{link}/more"), TOKEN), None);
        assert_eq!(parse_link(&format!("fax-attachment:{TOKEN}/run/m/2"), TOKEN), None);
        assert_eq!(parse_link("https://example.com/", TOKEN), None);
        // An id cannot add a part to the link.
        assert_eq!(super::link(TOKEN, FileAction::Open, "m/../x", "1\"2"), format!("fax-attachment:{TOKEN}/open/m..x/12"));
    }
}
