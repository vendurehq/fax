//! The HTML document that the web view shows for a thread.
//!
//! Mail is untrusted. The web view runs with JavaScript off, and the
//! Content-Security-Policy in this document blocks all network loads.
//! `images` permits remote images, which also permits tracking pixels.

use crate::gmail::{Message, Thread};

/// The width of the mail column, in points.
pub const COLUMN_WIDTH: f32 = 760.;
/// The side padding of the mail column.
pub const COLUMN_PADDING: f32 = 32.;
/// The width of the scrollbar. The page sets it, so it does not change with
/// the system setting "Show scroll bars".
pub const SCROLLBAR_WIDTH: f32 = 10.;

/// Colors are the Linear tokens that `theme.rs` uses for the panel. The
/// sizes of `main` and of the scrollbar are the constants above.
const STYLE: &str = r#"
:root { color-scheme: light dark; --bg: #ffffff; --text: #282a30; --secondary: #3c4149;
  --tertiary: #6f6e77; --border: #e9e8ea; --scrollbar: rgba(0, 0, 0, 0.1);
  --hover: rgba(0, 0, 0, 0.05); }
@media (prefers-color-scheme: dark) {
  :root { --bg: #0f1011; --text: #f7f8f8; --secondary: #d0d6e0; --tertiary: #8a8f98;
    --border: #23252a; --scrollbar: rgba(255, 255, 255, 0.1); --hover: rgba(255, 255, 255, 0.05); }
}
::-webkit-scrollbar { width: 10px; background: transparent; }
::-webkit-scrollbar-thumb { border: 2px solid transparent; border-radius: 5px;
  background: var(--scrollbar) padding-box; }
body { margin: 0; background: var(--bg); color: var(--text);
  font: 13px/1.5 "Inter", -apple-system, sans-serif; }
main { max-width: 760px; margin: 0 auto; padding: 0 32px 24px; }
article { border-top: 1px solid var(--border); padding: 20px 0; }
header { display: flex; align-items: center; gap: 8px; margin-bottom: 12px; }
.avatar { flex: none; width: 20px; height: 20px; border-radius: 50%; background: #5e6ad2;
  color: #fff; font-size: 11px; font-weight: 600; line-height: 20px; text-align: center; }
.name { flex: none; font-weight: 500; }
.email { flex: 1; min-width: 0; color: var(--tertiary); overflow: hidden;
  text-overflow: ellipsis; white-space: nowrap; }
.date { flex: none; color: var(--tertiary); font-size: 12px; }
/* Reply, reply all and forward for one message. */
.answer { flex: none; display: flex; gap: 2px; margin-right: -4px; }
.answer a { display: flex; align-items: center; justify-content: center; width: 24px;
  height: 24px; border-radius: 6px; color: var(--tertiary); }
.answer a:hover { background: var(--hover); color: var(--secondary); }
.answer svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 2;
  stroke-linecap: round; stroke-linejoin: round; }
.text { font-size: 15px; line-height: 24px; color: var(--secondary); white-space: pre-wrap;
  overflow-wrap: anywhere; }
/* HTML mail assumes a white page. */
.html { border-radius: 8px; background: #fff; color: #000; color-scheme: light;
  overflow-x: auto; }
"#;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The links of a message header. The app takes a `fax:` link, see
/// `ui::respond::parse_link`. The paths are the Lucide icons.
fn answer_links(id: &str) -> String {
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
                "<a href=\"fax:{kind}/{}\" title=\"{title}\"><svg viewBox=\"0 0 24 24\">{paths}</svg></a>",
                escape(id)
            )
        })
        .collect();
    format!("<nav class=\"answer\">{links}</nav>")
}

fn message(message: &Message, date: &str) -> String {
    let name = if message.from_name.is_empty() {
        &message.from_email
    } else {
        &message.from_name
    };
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let body = match &message.html {
        // A shadow root keeps the styles of one mail away from the next
        // mail and from this page. The parser builds it without JavaScript.
        Some(html) => format!(
            "<div class=\"html\"><template shadowrootmode=\"open\">\
             <div style=\"padding:16px\">{html}</div></template></div>"
        ),
        None => format!("<div class=\"text\">{}</div>", escape(&message.body)),
    };
    format!(
        "<article><header><div class=\"avatar\">{}</div><div class=\"name\">{}</div>\
         <div class=\"email\">{}</div><div class=\"date\">{}</div>{}</header>{body}</article>",
        escape(&initial),
        escape(name),
        escape(&message.from_email),
        escape(date),
        answer_links(&message.id),
    )
}

/// `date` formats the message time, in milliseconds since the Unix epoch.
pub fn document(thread: &Thread, images: bool, date: impl Fn(i64) -> String) -> String {
    let image_sources = if images { "data: https:" } else { "data:" };
    let messages: String = thread
        .messages
        .iter()
        .map(|m| message(m, &date(m.date)))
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
                attachment_names: Vec::new(),
            }],
        }
    }

    #[test]
    fn escapes_plain_text_and_headers() {
        let page = document(&thread(None), false, |ms| format!("day {ms}"));
        assert!(
            page.contains(
                "<div class=\"text\">1 &lt; 2 &amp; &quot;so on&quot;\nsecond line</div>"
            )
        );
        assert!(page.contains("<div class=\"name\">Ann &lt;b&gt;Lee&lt;/b&gt;</div>"));
        assert!(page.contains("<div class=\"date\">day 7</div>"));
        assert!(page.contains("<div class=\"avatar\">A</div>"));
        assert!(page.contains("<a href=\"fax:reply-all/m\" title=\"Reply all\">"));
        assert!(page.contains("<a href=\"fax:forward/m\" title=\"Forward\">"));
    }

    #[test]
    fn isolates_html_mail_in_a_shadow_root() {
        let page = document(
            &thread(Some("<p style=\"color:red\">Hi</p>")),
            false,
            |_| String::new(),
        );
        assert!(page.contains(
            "<template shadowrootmode=\"open\"><div style=\"padding:16px\">\
             <p style=\"color:red\">Hi</p></div></template>"
        ));
        assert!(!page.contains("class=\"text\""));
    }

    #[test]
    fn style_uses_the_column_sizes() {
        assert!(STYLE.contains(&format!(
            "max-width: {COLUMN_WIDTH}px; margin: 0 auto; padding: 0 {COLUMN_PADDING}px"
        )));
        assert!(STYLE.contains(&format!(
            "::-webkit-scrollbar {{ width: {SCROLLBAR_WIDTH}px;"
        )));
    }

    #[test]
    fn blocks_remote_content_unless_images_are_on() {
        let blocked = document(&thread(None), false, |_| String::new());
        assert!(blocked.contains("default-src 'none'; style-src 'unsafe-inline'; img-src data:\""));
        let shown = document(&thread(None), true, |_| String::new());
        assert!(shown.contains("img-src data: https:\""));
        assert!(!shown.contains("script-src"));
    }
}
