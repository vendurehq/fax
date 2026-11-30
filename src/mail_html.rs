//! The HTML document that the web view shows for a thread.
//!
//! Mail is untrusted. The web view runs with JavaScript off, and the
//! Content-Security-Policy in this document blocks all network loads.
//! `images` permits remote images, which also permits tracking pixels.
//!
//! The attachment rows are outside the shadow root of the mail, so the CSS of
//! the mail cannot change them, and a box with paint containment keeps the
//! mail from drawing over them. A row is a link with the token of the page,
//! which the mail cannot know. JavaScript is off, so a click is a navigation
//! that the app takes with `parse_link`.

use std::collections::HashMap;

use crate::attachments;
use crate::gmail::{Message, Thread};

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
.name { flex: none; font-weight: 500; }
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
.answer svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 2;
  stroke-linecap: round; stroke-linejoin: round; }
.text { font-size: 14px; line-height: 21px; color: var(--secondary); white-space: pre-wrap;
  overflow-wrap: anywhere; }
/* HTML mail assumes a white page. The containment keeps the mail, also its
   fixed boxes, inside this box. */
.html { border-radius: 8px; background: #fff; color: #000; color-scheme: light;
  overflow-x: auto; contain: layout paint; position: relative; }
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
    /// The `data:` URLs of the inline images, by message id and Content-ID.
    pub inline: &'a HashMap<(String, String), String>,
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

/// The links of a message header: `fax:<token>/<kind>/<message id>`. As
/// with the attachment rows, only the links of this page have the token, so
/// a link or a refresh in the mail cannot open a composer. The app takes the
/// link with `ui::respond::parse_link`. The paths are the Lucide icons.
fn answer_links(id: &str, token: &str) -> String {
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

fn message(message: &Message, date: &str, page: &Page) -> String {
    // A draft of Fax has no `From` header. Its author is the account owner,
    // and its header shows its recipients.
    let to = format!("To {}", message.to);
    let fax_draft =
        message.from_name.is_empty() && message.from_email.is_empty() && message.is_draft();
    let name = if !message.from_name.is_empty() {
        &message.from_name
    } else if fax_draft {
        page.me
    } else {
        &message.from_email
    };
    let initial = initial(name, &message.from_email);
    let body = match &message.html {
        // A shadow root keeps the styles of one mail away from the next
        // mail and from this page. The parser builds it without JavaScript.
        Some(html) => format!(
            "<div class=\"html\"><div><template shadowrootmode=\"open\">\
             <div style=\"padding:16px\">{}</div></template></div></div>",
            mail_html(message, html, page.inline)
        ),
        None => format!("<div class=\"text\">{}</div>", escape(&message.body)),
    };
    format!(
        "<article><header><div class=\"avatar\">{}</div><div class=\"name\">{}</div>\
         <div class=\"email\">{}</div><div class=\"date\">{}</div>{}</header>{body}{}</article>",
        escape(&initial),
        escape(if fax_draft { &to } else { name }),
        escape(&message.from_email),
        if message.is_draft() {
            "<span class=\"draft\">Draft</span>".to_string()
        } else {
            escape(date)
        },
        if message.is_draft() {
            draft_link(&message.id, page.token)
        } else {
            answer_links(&message.id, page.token)
        },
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
    let messages: String = thread
        .messages
        .iter()
        .map(|m| message(m, &date(m.date), page))
        .collect();
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         style-src 'unsafe-inline'; img-src {image_sources}\">\
         <style>{STYLE}</style></head><body><main>{messages}</main></body></html>"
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
        assert!(page.contains(
            "<div class=\"html\"><div><template shadowrootmode=\"open\"><div style=\"padding:16px\">\
             <p style=\"color:red\">Hi</p></div></template></div></div>"
        ));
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
    fn blocks_remote_content_unless_images_are_on() {
        let blocked = document(&thread(None), false, |_| String::new(), &page());
        assert!(blocked.contains("default-src 'none'; style-src 'unsafe-inline'; img-src data:\""));
        let shown = document(&thread(None), true, |_| String::new(), &page());
        assert!(shown.contains("img-src data: https:\""));
        assert!(!shown.contains("script-src"));
    }

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn page() -> Page<'static> {
        static INLINE: std::sync::OnceLock<HashMap<(String, String), String>> =
            std::sync::OnceLock::new();
        Page {
            token: TOKEN,
            me: "Alex Morgan",
            inline: INLINE.get_or_init(|| {
                HashMap::from([(("m".to_string(), "logo@x".to_string()), "data:image/png;base64,AA".to_string())])
            }),
        }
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
