//! A signature: its HTML for the editor, and its plain-text form for the sent
//! mail.

use html2text::render::RichAnnotation;

use crate::editor::Parts;

#[derive(Clone)]
pub struct Signature {
    pub html: String,
    /// The plain-text part of the sent mail.
    pub text: String,
    /// The key of the signature in the menu (`signatures::Choice::key`). It is
    /// empty when Fax does not know where the signature came from, as for a draft.
    pub key: String,
}

impl Signature {
    pub fn new(html: String) -> Self {
        Self {
            text: to_text(&html),
            html,
            key: String::new(),
        }
    }

    pub fn keyed(mut self, key: String) -> Self {
        self.key = key;
        self
    }
}

/// Give the message the signature. `Parts::mail` puts it after the body, or after
/// the quote.
pub fn append(parts: &mut Parts, text: &str, html: &str) {
    parts.signature = Some((text.to_string(), html.to_string()));
}

/// The signature as lines of text. Table cells become lines, images go
/// away, and a link becomes `text (url)`, or only the text when it shows
/// the URL.
pub fn to_text(html: &str) -> String {
    let Ok(lines) = html2text::config::rich()
        .raw_mode(true)
        .lines_from_read(html.as_bytes(), 10_000)
    else {
        return String::new();
    };
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        let mut text = String::new();
        let mut link: Option<(String, usize)> = None;
        let mut image = false;
        for part in line.tagged_strings() {
            if part
                .tag
                .iter()
                .any(|tag| matches!(tag, RichAnnotation::Image(_)))
            {
                image = true;
                continue;
            }
            let url = part.tag.iter().find_map(|tag| match tag {
                RichAnnotation::Link(url) => Some(url.clone()),
                _ => None,
            });
            if link.as_ref().map(|(url, _)| url) != url.as_ref() {
                end_link(&mut text, link.take());
                link = url.map(|url| (url, text.len()));
            }
            text.push_str(&part.s);
        }
        end_link(&mut text, link);
        let text = text.trim_end().to_string();
        // A line with only an image goes away. Where the HTML has a gap,
        // one empty line stays.
        if !text.is_empty() || !image && out.last().is_some_and(|last| !last.is_empty()) {
            out.push(text);
        }
    }
    out.join("\n").trim().to_string()
}

/// Add the URL after the text of a link that started at `start`.
fn end_link(text: &mut String, link: Option<(String, usize)>) {
    let Some((url, start)) = link else {
        return;
    };
    let bare = |s: &str| {
        let s = ["mailto:", "tel:", "https://", "http://"]
            .iter()
            .find_map(|scheme| s.strip_prefix(scheme))
            .unwrap_or(s);
        let s = s.strip_prefix("www.").unwrap_or(s);
        s.trim_end_matches('/').to_lowercase()
    };
    let label = text[start..].trim();
    if !label.is_empty() && bare(label) != bare(&url) {
        text.push_str(&format!(" ({url})"));
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use super::to_text;
    use crate::demo::SIGNATURE;

    #[test]
    fn a_table_signature_becomes_clean_lines() {
        assert_eq!(
            to_text(SIGNATURE),
            "Best regards,\n\
             Alex Morgan\n\
             Product Lead · Fernhill Studio\n\
             Book a call → (https://example.com/book)\n\
             Design that ships.\n\
             Fernhill Studio Ltd.\n\
             12 Harbour Lane\n\
             Example City 10115\n\
             +1 555 0100\n\
             www.example.com"
        );
    }

    #[test]
    fn links_show_their_url_once() {
        let html = r#"<table border="1"><tr><td>
            <a href="mailto:ann@example.com">ann@example.com</a> |
            <a href="https://example.com/">Example.com</a> |
            <a href="https://example.com/jobs">We are hiring</a>
            </td></tr><tr><td><img src="https://example.com/logo.png" alt="Logo"></td></tr>
            <tr><td><br><br>Ann</td></tr></table>"#;
        assert_eq!(
            to_text(html),
            "ann@example.com | Example.com | We are hiring (https://example.com/jobs)\n\nAnn"
        );
    }
}
