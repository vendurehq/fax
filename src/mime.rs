//! The MIME body of an outgoing message: the text and the HTML part, the
//! inline images and the attached files. It is a plain function from parts
//! to text, for `messages.send` and for Gmail drafts.
//!
//! The structure is that of Gmail web:
//!
//! ```text
//! multipart/mixed                 (only with files)
//!   multipart/related             (only with inline images)
//!     multipart/alternative
//!       text/plain
//!       text/html
//!     image/png  Content-ID      (each inline image)
//!   application/pdf  attachment  (each file)
//! ```

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// A file or an inline image of an outgoing message.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// The file name only. It is never a path.
    pub name: String,
    pub mime_type: String,
    /// The Content-ID of an inline image, without `<` and `>`.
    pub content_id: Option<String>,
    pub data: Arc<Vec<u8>>,
}

// All content is base64, and base64 has no `_`. So no boundary can occur in
// a part. Each boundary differs from the others before its end.
pub const ALTERNATIVE: &str = "=_fax_alternative_-";
const RELATED: &str = "=_fax_related_-";
const MIXED: &str = "=_fax_mixed_-";

/// A parameter value of at most this many characters stays on one line.
const PARAMETER_LINE: usize = 60;
/// One piece of an encoded value. With its key and the charset, the line
/// stays below 78 characters.
const PIECE: usize = 54;

/// Write the body of a message, from `MIME-Version` on, after its headers.
/// Inline images need `html`. Without it, they are not in the message.
pub fn write_body(out: &mut String, text: &str, html: Option<&str>, inline: &[File], files: &[File]) {
    out.push_str("MIME-Version: 1.0\r\n");
    if files.is_empty() {
        return content(out, text, html, inline);
    }
    multipart(out, "mixed", MIXED, "");
    out.push_str(&format!("--{MIXED}\r\n"));
    content(out, text, html, inline);
    for file in files {
        out.push_str(&format!("--{MIXED}\r\n"));
        file_part(out, file, false);
    }
    out.push_str(&format!("--{MIXED}--\r\n"));
}

/// The text, the HTML and the inline images.
fn content(out: &mut String, text: &str, html: Option<&str>, inline: &[File]) {
    let Some(html) = html else {
        return text_part(out, "text/plain", text);
    };
    if inline.is_empty() {
        return alternative(out, text, html);
    }
    multipart(out, "related", RELATED, "; type=\"multipart/alternative\"");
    out.push_str(&format!("--{RELATED}\r\n"));
    alternative(out, text, html);
    for image in inline {
        out.push_str(&format!("--{RELATED}\r\n"));
        file_part(out, image, true);
    }
    out.push_str(&format!("--{RELATED}--\r\n"));
}

fn multipart(out: &mut String, subtype: &str, boundary: &str, extra: &str) {
    out.push_str(&format!(
        "Content-Type: multipart/{subtype}{extra}; boundary=\"{boundary}\"\r\n\r\n"
    ));
}

fn alternative(out: &mut String, text: &str, html: &str) {
    multipart(out, "alternative", ALTERNATIVE, "");
    out.push_str(&format!("--{ALTERNATIVE}\r\n"));
    text_part(out, "text/plain", text);
    out.push_str(&format!("--{ALTERNATIVE}\r\n"));
    text_part(out, "text/html", html);
    out.push_str(&format!("--{ALTERNATIVE}--\r\n"));
}

fn text_part(out: &mut String, content_type: &str, text: &str) {
    out.push_str(&format!(
        "Content-Type: {content_type}; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
    ));
    base64_lines(out, text.as_bytes());
}

fn file_part(out: &mut String, file: &File, inline: bool) {
    let mime_type = safe_type(&file.mime_type);
    let disposition = if inline { "inline" } else { "attachment" };
    out.push_str(&format!(
        "Content-Type: {mime_type}{}\r\n",
        parameter("name", &file.name)
    ));
    out.push_str(&format!(
        "Content-Disposition: {disposition}{}\r\n",
        parameter("filename", &file.name)
    ));
    out.push_str("Content-Transfer-Encoding: base64\r\n");
    if inline && let Some(id) = &file.content_id {
        out.push_str(&format!("Content-ID: <{}>\r\n", content_id(id)));
    }
    out.push_str("\r\n");
    base64_lines(out, &file.data);
}

/// Base64 in lines of 76 characters, as RFC 2045 asks.
fn base64_lines(out: &mut String, bytes: &[u8]) {
    // 57 bytes give 76 characters.
    for chunk in bytes.chunks(57) {
        out.push_str(&STANDARD.encode(chunk));
        out.push_str("\r\n");
    }
}

/// A MIME type that is safe in a header. A `message/*` or `multipart/*`
/// type cannot have base64 (RFC 2046), so such a file goes as bytes.
fn safe_type(mime_type: &str) -> String {
    let lower = mime_type.trim().to_ascii_lowercase();
    let token = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&^_.+-".contains(c))
    };
    match lower.split_once('/') {
        Some((kind, sub))
            if token(kind) && token(sub) && kind != "message" && kind != "multipart" =>
        {
            lower
        }
        _ => "application/octet-stream".into(),
    }
}

/// `; name="report.pdf"`. A name with other characters than printable
/// ASCII, or a long name, gets the RFC 2231 form with UTF-8, in pieces of
/// one line each: `; name*0*=UTF-8''%C3%9C...; name*1*=...`.
fn parameter(key: &str, value: &str) -> String {
    let plain = value
        .chars()
        .all(|c| (' '..='~').contains(&c) && c != '"' && c != '\\');
    if plain && value.len() <= PARAMETER_LINE {
        return format!("; {key}=\"{value}\"");
    }
    // RFC 5987 `attr-char`: the other bytes are percent-encoded.
    let mut pieces = vec![String::new()];
    for byte in value.bytes() {
        let encoded = if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            (byte as char).to_string()
        } else {
            format!("%{byte:02X}")
        };
        if pieces.last().expect("one piece").len() + encoded.len() > PIECE {
            pieces.push(String::new());
        }
        pieces.last_mut().expect("one piece").push_str(&encoded);
    }
    if pieces.len() == 1 {
        return format!(";\r\n {key}*=UTF-8''{}", pieces[0]);
    }
    pieces
        .iter()
        .enumerate()
        .map(|(index, piece)| {
            let charset = if index == 0 { "UTF-8''" } else { "" };
            format!(";\r\n {key}*{index}*={charset}{piece}")
        })
        .collect()
}

/// A Content-ID without characters that could end the header or the
/// angle brackets.
fn content_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_graphic() && !"<>\"\\".contains(*c))
        .collect()
}

/// The `cid:` URL of an inline image for the HTML part. It refers to the
/// Content-ID that `write_body` writes for `id`.
pub fn cid_url(id: &str) -> String {
    let mut url = String::from("cid:");
    for byte in content_id(id).bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~@!$*+=:/".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// The MIME type of a file from the extension of its name.
pub fn type_of(name: &str) -> &'static str {
    match crate::attachments::extension(name).as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "json" => "application/json",
        "xml" => "application/xml",
        "rtf" => "application/rtf",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "key" => "application/vnd.apple.keynote",
        "numbers" => "application/vnd.apple.numbers",
        "pages" => "application/vnd.apple.pages",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gmail::{AttachmentBody, parse_rfc822};

    fn file(name: &str, mime_type: &str, data: &[u8]) -> File {
        File {
            name: name.into(),
            mime_type: mime_type.into(),
            content_id: None,
            data: Arc::new(data.to_vec()),
        }
    }

    fn message(html: Option<&str>, inline: &[File], files: &[File]) -> String {
        let mut out = String::from("To: ann@example.com\r\nSubject: Files\r\n");
        write_body(&mut out, "Hällo", html, inline, files);
        out
    }

    #[test]
    fn keeps_a_message_without_files_unchanged() {
        let mut out = String::new();
        write_body(&mut out, "Hello", None, &[], &[]);
        assert_eq!(
            out,
            "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\r\nSGVsbG8=\r\n"
        );
    }

    #[test]
    fn attaches_files_around_the_alternative() {
        let pdf: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let files = [
            file("report.pdf", "application/pdf", &pdf),
            file("Übersicht März.csv", "text/csv", b"a,b\n"),
        ];
        let raw = message(Some("<p>Hällo</p>"), &[], &files);
        assert!(raw.contains(&format!("Content-Type: multipart/mixed; boundary=\"{MIXED}\"")));
        assert!(raw.contains("Content-Disposition: attachment; filename=\"report.pdf\"\r\n"));
        assert!(raw.contains("Content-Type: application/pdf; name=\"report.pdf\"\r\n"));
        assert!(raw.contains(" filename*=UTF-8''%C3%9Cbersicht%20M%C3%A4rz.csv\r\n"));
        // Each line has at most 76 characters of base64 and ends with CRLF.
        for line in raw.split("\r\n") {
            assert!(line.len() <= 78, "{line}");
        }
        assert!(!raw.replace("\r\n", "").contains('\n'));
        let parsed = parse_rfc822(&raw);
        assert_eq!(parsed.body, "Hällo");
        assert_eq!(parsed.html.as_deref(), Some("<p>Hällo</p>"));
        let found: Vec<(&str, &str, &AttachmentBody)> = parsed
            .attachments
            .iter()
            .map(|a| (a.name.as_str(), a.mime_type.as_str(), &a.body))
            .collect();
        assert_eq!(
            found,
            [
                ("report.pdf", "application/pdf", &AttachmentBody::Data(pdf)),
                (
                    "Übersicht März.csv",
                    "text/csv",
                    &AttachmentBody::Data(b"a,b\n".to_vec())
                ),
            ]
        );
        assert!(parsed.has_attachment);
    }

    #[test]
    fn puts_inline_images_in_a_related_part() {
        let image = File {
            content_id: Some("logo@example.com".into()),
            ..file("logo.png", "image/png", b"\x89PNG\r\n\x1a\nrest")
        };
        let html = format!("<img src=\"{}\">", cid_url("logo@example.com"));
        let raw = message(Some(&html), &[image], &[file("a.txt", "text/plain", b"x")]);
        let mixed = raw.find("multipart/mixed").unwrap();
        let related = raw.find("multipart/related; type=\"multipart/alternative\"").unwrap();
        let alternative = raw.find("multipart/alternative; boundary").unwrap();
        assert!(mixed < related && related < alternative);
        assert!(raw.contains("Content-Disposition: inline; filename=\"logo.png\"\r\n"));
        assert!(raw.contains("Content-ID: <logo@example.com>\r\n"));
        let parsed = parse_rfc822(&raw);
        let logo = &parsed.attachments[0];
        assert_eq!(logo.content_id.as_deref(), Some("logo@example.com"));
        assert!(logo.inline);
        // The page of the mail view shows it, so the list does not.
        assert_eq!(
            crate::attachments::listed(&parsed)
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["a.txt"]
        );
    }

    #[test]
    fn leaves_out_inline_images_without_html() {
        let image = File {
            content_id: Some("x".into()),
            ..file("x.png", "image/png", b"x")
        };
        assert!(!message(None, &[image], &[]).contains("related"));
    }

    #[test]
    fn splits_a_long_name_into_lines() {
        let name = format!("{}.pdf", "Ä".repeat(60));
        let raw = message(None, &[], &[file(&name, "application/pdf", b"x")]);
        assert!(raw.contains(" filename*0*=UTF-8''%C3%84"));
        assert!(raw.contains(" filename*1*=%C3%84"));
        for line in raw.split("\r\n") {
            assert!(line.len() <= 78, "{line}");
        }
        assert_eq!(parse_rfc822(&raw).attachments[0].name, name);
    }

    #[test]
    fn a_name_or_a_type_cannot_add_a_header() {
        let raw = message(
            None,
            &[],
            &[file(
                "a\"\r\nBcc: evil@example.com\r\n.pdf",
                "text/plain\r\nBcc: evil@example.com",
                b"x",
            )],
        );
        assert!(!raw.contains("\r\nBcc:"), "{raw}");
        assert!(raw.contains("Content-Type: application/octet-stream;"));
        let image = File {
            content_id: Some("a>\r\nBcc: evil@example.com".into()),
            ..file("x.png", "image/png", b"x")
        };
        let raw = message(Some("<p>x</p>"), &[image], &[]);
        assert!(raw.contains("Content-ID: <aBcc:evil@example.com>\r\n"), "{raw}");
    }

    #[test]
    fn sends_a_message_file_as_bytes() {
        assert_eq!(safe_type("message/rfc822"), "application/octet-stream");
        assert_eq!(safe_type("Image/PNG"), "image/png");
        assert_eq!(safe_type("text"), "application/octet-stream");
    }

    #[test]
    fn knows_the_common_types() {
        assert_eq!(type_of("Report.PDF"), "application/pdf");
        assert_eq!(type_of("photo.jpeg"), "image/jpeg");
        assert_eq!(type_of("archive"), "application/octet-stream");
        assert_eq!(type_of("run.sh"), "application/octet-stream");
    }

    #[test]
    fn writes_a_cid_url_that_refers_to_the_content_id() {
        assert_eq!(cid_url("a b&c@x"), "cid:ab%26c@x");
        assert_eq!(
            crate::attachments::cid_refs(&format!("<img src=\"{}\">", cid_url("ä&b@x"))),
            [content_id("ä&b@x")]
        );
    }
}
