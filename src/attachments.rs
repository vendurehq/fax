//! Attachments of incoming mail: file names, the list of a message, `cid:`
//! images, and the files that "Open", "Save" and the preview write.
//!
//! A file name from a mail is hostile input. It is never a path: `safe_name`
//! removes directory parts, control characters and leading dots, and
//! `write_new` writes only into the directory that it gets.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::gmail::{Attachment, AttachmentBody, Message};

/// The largest inline image that the mail page shows, in bytes.
pub const MAX_IMAGE: u64 = 5 * 1024 * 1024;
/// The inline images of one thread together, in bytes. The images after it
/// do not show.
pub const MAX_IMAGES: u64 = 20 * 1024 * 1024;
/// The longest file name that `safe_name` gives, in bytes. macOS permits 255.
const MAX_NAME: usize = 200;

/// The extensions that "Open" gives to the default app of macOS. These are the
/// groups that Safari opens after a download with "Open safe files": pictures,
/// movies, sounds, PDF and text documents. Archives are not in the list,
/// because Archive Utility unpacks them, and HTML and SVG are not in it,
/// because a browser runs their script. All other files are only saved.
const SAFE_TO_OPEN: &[&str] = &[
    // Pictures.
    "png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "tif", "tiff", "bmp",
    // Movies and sounds.
    "mp4", "mov", "m4v", "mp3", "m4a", "wav", "aac", "aiff",
    // PDF and text documents. The Office formats are those without macros.
    "pdf", "txt", "rtf", "csv", "md", "docx", "xlsx", "pptx", "doc", "xls", "ppt",
    "pages", "numbers", "key", "odt", "ods", "odp",
    // Mail and calendar files open in Mail and Calendar, which ask first.
    "eml", "ics",
];

/// The attachments that the message lists: all parts except the inline
/// images that its HTML shows with `cid:`.
pub fn listed(message: &Message) -> Vec<&Attachment> {
    let shown = message.html.as_deref().map(cid_refs).unwrap_or_default();
    message
        .attachments
        .iter()
        .filter(|attachment| !shows_inline(attachment, &shown))
        .collect()
}

/// A calendar part: `text/calendar`, `application/ics` or an `.ics` file.
pub fn is_calendar(attachment: &Attachment) -> bool {
    let mime = attachment.mime_type.to_ascii_lowercase();
    matches!(mime.as_str(), "text/calendar" | "application/ics")
        || attachment.name.to_ascii_lowercase().ends_with(".ics")
}

/// Remove the calendar parts that repeat another calendar part of the same
/// message. Gmail lists the inline `text/calendar` part of an invite, which
/// has no file name, next to the `invite.ics` file with the same bytes.
/// Two parts are the same file when their sizes are equal and, if both give
/// their bytes, the bytes are equal. Gmail gives only an attachment id for a
/// large part, so then the size is all that is known. Of two copies, the part
/// with a real file name stays, else the first part. A calendar file with
/// other content stays.
pub fn drop_calendar_copies(list: &mut Vec<Attachment>) {
    fn named(attachment: &Attachment) -> bool {
        attachment.name != fallback_name(&attachment.mime_type)
    }
    fn same(a: &Attachment, b: &Attachment) -> bool {
        a.size == b.size
            && match (&a.body, &b.body) {
                (AttachmentBody::Data(x), AttachmentBody::Data(y)) if !x.is_empty() && !y.is_empty() => x == y,
                _ => true,
            }
    }
    let keep: Vec<bool> = list
        .iter()
        .enumerate()
        .map(|(i, part)| {
            !is_calendar(part)
                || !list.iter().enumerate().any(|(j, other)| {
                    j != i
                        && is_calendar(other)
                        && same(part, other)
                        && (named(other), j < i) > (named(part), i < j)
                })
        })
        .collect();
    let mut keep = keep.into_iter();
    list.retain(|_| keep.next().unwrap_or(true));
}

/// The page shows this part as an image, so the list leaves it out.
pub fn shows_inline(attachment: &Attachment, shown: &[String]) -> bool {
    attachment.size <= MAX_IMAGE
        && image_type(&attachment.mime_type)
        && attachment
            .content_id
            .as_ref()
            .is_some_and(|id| shown.iter().any(|shown| shown == id))
}

/// The image types that the page shows. Never SVG: an SVG file can hold
/// script and links.
fn image_type(mime_type: &str) -> bool {
    ["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"]
        .iter()
        .any(|kind| mime_type.eq_ignore_ascii_case(kind))
}

/// The inline images that the page of `message` needs: those that `listed`
/// leaves out.
pub fn images(message: &Message) -> Vec<&Attachment> {
    let shown = message.html.as_deref().map(cid_refs).unwrap_or_default();
    message
        .attachments
        .iter()
        .filter(|attachment| shows_inline(attachment, &shown))
        .collect()
}

/// The Content-IDs that the HTML refers to with `cid:`, percent-decoded.
pub fn cid_refs(html: &str) -> Vec<String> {
    let mut refs = Vec::new();
    replace_cids(html, |id| {
        refs.push(id.to_string());
        None
    });
    refs
}

/// Replace each `cid:` reference for which `data` gives a value. The other
/// references stay. The page CSP blocks `cid:`, so they load nothing.
pub fn replace_cids(html: &str, mut data: impl FnMut(&str) -> Option<String>) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut rest = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find("cid:") {
        let start = from + found;
        let id_start = start + 4;
        let end = html[id_start..]
            .find(|c: char| c.is_whitespace() || "\"'()<>".contains(c))
            .map_or(html.len(), |end| id_start + end);
        from = end.max(id_start);
        let id = percent_decode(&html[id_start..end]);
        if id.is_empty() {
            continue;
        }
        if let Some(value) = data(&id) {
            out.push_str(&html[rest..start]);
            out.push_str(&value);
            rest = end;
        }
    }
    out.push_str(&html[rest..]);
    out
}

/// A `data:` URL for an inline image, or `None` when the bytes are not a
/// PNG, JPEG, GIF or WebP image. The type comes from the bytes, not from the
/// mail, so an SVG with another name does not go into the page.
pub fn data_url(bytes: &[u8]) -> Option<String> {
    let kind = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return None;
    };
    Some(format!("data:{kind};base64,{}", STANDARD.encode(bytes)))
}

// ---- names ----

/// The file name of a part: the `filename` that Gmail gives, else the
/// `filename` parameter of Content-Disposition, else the `name` parameter of
/// Content-Type. RFC 2231 and RFC 2047 forms are decoded.
pub fn part_name(filename: &str, disposition: &str, content_type: &str) -> Option<String> {
    let name = if filename.trim().is_empty() {
        parameter(disposition, "filename").or_else(|| parameter(content_type, "name"))?
    } else {
        filename.to_string()
    };
    let name = decode_words(name.trim());
    (!name.trim().is_empty()).then_some(name)
}

/// A name for a part without a file name.
pub fn fallback_name(mime_type: &str) -> String {
    let extension = match mime_type.to_ascii_lowercase().as_str() {
        "message/rfc822" => "eml",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/calendar" => "ics",
        "text/html" => "html",
        _ => return "attachment".into(),
    };
    let stem = if extension == "eml" {
        "message"
    } else {
        "attachment"
    };
    format!("{stem}.{extension}")
}

/// The value of one parameter of a MIME header, with RFC 2231 extended
/// values and continuations (`name*=`, `name*0*=`, `name*1=`).
fn parameter(header: &str, name: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    let mut pieces: Vec<(usize, bool, String)> = Vec::new();
    for item in split_parameters(header).into_iter().skip(1) {
        let Some((key, value)) = item.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = unquote(value.trim());
        let Some(rest) = key.strip_prefix(name) else {
            continue;
        };
        match rest {
            "" => plain = Some(value),
            "*" => extended = Some(value),
            _ => {
                let rest = rest.strip_prefix('*').unwrap_or(rest);
                let (number, encoded) = match rest.strip_suffix('*') {
                    Some(number) => (number, true),
                    None => (rest, false),
                };
                if let Ok(number) = number.parse() {
                    pieces.push((number, encoded, value));
                }
            }
        }
    }
    if let Some(value) = extended {
        return Some(decode_extended(&value, true));
    }
    if !pieces.is_empty() {
        pieces.sort_by_key(|piece| piece.0);
        // The charset is in the first piece only.
        let mut charset = String::new();
        let mut bytes = Vec::new();
        for (index, (_, encoded, value)) in pieces.iter().enumerate() {
            let mut value = value.as_str();
            if index == 0
                && *encoded
                && let Some((set, rest)) = value.split_once('\'')
                && let Some((_, rest)) = rest.split_once('\'')
            {
                charset = set.to_string();
                value = rest;
            }
            if *encoded {
                bytes.extend(percent_bytes(value));
            } else {
                bytes.extend(value.as_bytes());
            }
        }
        return Some(decode_charset(&charset, &bytes));
    }
    plain
}

/// Split a header at the semicolons that are not in quotes.
fn split_parameters(header: &str) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut quoted = false;
    let mut escaped = false;
    for c in header.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                items.push(String::new());
                continue;
            }
            _ => {}
        }
        items.last_mut().expect("one item").push(c);
    }
    items
}

fn unquote(value: &str) -> String {
    match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => value.to_string(),
    }
}

/// An RFC 2231 value: `charset'language'percent-encoded`.
fn decode_extended(value: &str, with_charset: bool) -> String {
    let mut parts = value.splitn(3, '\'');
    match (with_charset, parts.next(), parts.next(), parts.next()) {
        (true, Some(charset), Some(_), Some(text)) => decode_charset(charset, &percent_bytes(text)),
        _ => decode_charset("utf-8", &percent_bytes(value)),
    }
}

fn percent_bytes(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = text.get(index + 1..index + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    String::from_utf8_lossy(&percent_bytes(text)).into_owned()
}

/// UTF-8 and the Latin charsets. Other charsets are read as UTF-8, and bytes
/// that are not UTF-8 become U+FFFD.
fn decode_charset(charset: &str, bytes: &[u8]) -> String {
    match charset.trim().to_ascii_lowercase().as_str() {
        "iso-8859-1" | "latin1" | "iso-8859-15" | "windows-1252" | "us-ascii" => {
            bytes.iter().map(|&b| b as char).collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Decode the RFC 2047 encoded words in `text` (`=?utf-8?B?...?=` and
/// `=?utf-8?Q?...?=`). The space between two encoded words goes away.
pub fn decode_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let Some(word) = encoded_word(&rest[start..]) else {
            out.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
            after_word = false;
            continue;
        };
        let between = &rest[..start];
        if !(after_word && between.trim().is_empty()) {
            out.push_str(between);
        }
        out.push_str(&word.1);
        rest = &rest[start + word.0..];
        after_word = true;
    }
    out.push_str(rest);
    out
}

/// One encoded word at the start of `text`: its length and its text.
fn encoded_word(text: &str) -> Option<(usize, String)> {
    let inner = text.strip_prefix("=?")?;
    let (charset, inner) = inner.split_once('?')?;
    let (encoding, inner) = inner.split_once('?')?;
    let end = inner.find("?=")?;
    let data = &inner[..end];
    let bytes = match encoding {
        "B" | "b" => base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(data.trim_end_matches('='))
            .ok()?,
        "Q" | "q" => percent_bytes(&data.replace('_', " ").replace('=', "%")),
        _ => return None,
    };
    let length = 2 + charset.len() + 1 + encoding.len() + 1 + end + 2;
    // RFC 2231 permits a language after a star: `utf-8*en`.
    let charset = charset.split('*').next().unwrap_or_default();
    Some((length, decode_charset(charset, &bytes)))
}

// ---- files ----

/// A file name that is safe to create in a directory. Directory parts, control
/// and direction characters and leading dots go away, and the length is
/// limited. The extension stays.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .filter(|c| !c.is_control() && !direction_mark(*c))
        // Finder shows a colon as a slash.
        .map(|c| if c == ':' { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches(['.', ' ']).trim_end();
    let mut name = clean.to_string();
    if name.len() > MAX_NAME {
        let (stem, extension) = split_extension(clean);
        let extension = if extension.len() > 20 { "" } else { extension };
        let mut stem: String = stem.to_string();
        while stem.len() + extension.len() > MAX_NAME {
            stem.pop();
        }
        name = format!("{}{extension}", stem.trim_end());
    }
    if name.is_empty() {
        "attachment".into()
    } else {
        name
    }
}

/// Characters that change the direction of the text, as in `exe.fdp` shown as
/// `pdf.exe`.
pub(crate) fn direction_mark(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The stem and the extension with its dot. A name that starts with a dot has
/// no extension.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// The lowercase extension of a name, without the dot.
pub fn extension(name: &str) -> String {
    split_extension(name).1.trim_start_matches('.').to_ascii_lowercase()
}

/// "Open" gives the file to the default app. All other files are only saved.
pub fn safe_to_open(name: &str) -> bool {
    SAFE_TO_OPEN.contains(&extension(name).as_str())
}

/// Write `bytes` into `dir` as a new file. An existing file is never replaced:
/// the name gets a number, as in `report (1).pdf`. The result is the path.
pub fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let name = safe_name(name);
    let (stem, extension) = split_extension(&name);
    for number in 0..1000 {
        let file = match number {
            0 => name.clone(),
            n => format!("{stem} ({n}){extension}"),
        };
        let path = dir.join(&file);
        // `safe_name` gives one path component. This makes sure of it.
        if path.parent() != Some(dir) || path.file_name().is_none() {
            bail!("unsafe file name");
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(mut out) => {
                let written = out.write_all(bytes).and_then(|()| out.sync_all());
                if let Err(error) = written {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                quarantine(&path);
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    bail!("too many files with this name")
}

/// Mark the file as downloaded from the internet, as a browser does. An app
/// outside the App Sandbox writes files without this attribute, so without it
/// Gatekeeper would not check an app or an installer from a mail.
fn quarantine(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn setxattr(
                path: *const std::ffi::c_char,
                name: *const std::ffi::c_char,
                value: *const std::ffi::c_void,
                size: usize,
                position: u32,
                options: std::ffi::c_int,
            ) -> std::ffi::c_int;
        }
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_secs())
            .unwrap_or_default();
        // Flags, time, agent and event id, as Safari writes them.
        let value = format!("0083;{seconds:08x};Fax;");
        let (Ok(path), Ok(name)) = (
            CString::new(path.as_os_str().as_bytes()),
            CString::new("com.apple.quarantine"),
        ) else {
            return;
        };
        // SAFETY: both strings end with a zero byte, and `value` lives for the call.
        let result = unsafe {
            setxattr(path.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0)
        };
        if result != 0 {
            eprintln!("fax: attachment quarantine not set");
        }
    }
}

/// The directory where "Open" writes files: private to the user, in the
/// temporary directory of macOS. A test build has none.
pub fn open_dir() -> Result<PathBuf> {
    if cfg!(test) {
        bail!("A test build opens no files");
    }
    // The app that opens the file would take the focus.
    if crate::focus_guard::in_capture() {
        bail!("A capture opens no files");
    }
    let dir = std::env::temp_dir().join("fax-attachments");
    private_dir(&dir)?;
    Ok(dir)
}

/// The directory where "Save" writes files. Demo mode writes into a temporary
/// directory, so that a scene does not change the Downloads folder. A test
/// build has none.
pub fn save_dir(demo: bool) -> Result<PathBuf> {
    if cfg!(test) {
        bail!("A test build saves no files");
    }
    if demo {
        let dir = std::env::temp_dir().join("fax-demo").join("Downloads");
        private_dir(&dir)?;
        return Ok(dir);
    }
    dirs::download_dir().context("No Downloads folder")
}

/// The directory where a preview writes its file for the Quick Look panel:
/// private to the user, in the temporary directory of macOS. Demo mode writes
/// into `fax-demo`. A test build and a capture have none, because a capture
/// shows no panel.
pub fn preview_dir(demo: bool) -> Result<PathBuf> {
    if cfg!(test) {
        bail!("A test build shows no previews");
    }
    if crate::focus_guard::in_capture() {
        bail!("A capture shows no previews");
    }
    let dir = preview_path(demo);
    private_dir(&dir)?;
    Ok(dir)
}

fn preview_path(demo: bool) -> PathBuf {
    match demo {
        true => std::env::temp_dir().join("fax-demo").join("Preview"),
        false => std::env::temp_dir().join("fax-preview"),
    }
}

/// Remove the files of the previews. The app calls it when it quits.
pub fn remove_previews() {
    if cfg!(test) {
        return;
    }
    for demo in [false, true] {
        let _ = fs::remove_dir_all(preview_path(demo));
    }
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Give the file to the default app of macOS, or show it in Finder. A test
/// build and a capture do neither.
pub fn launch(path: &Path, reveal: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build opens no files");
    }
    let mut command = std::process::Command::new("/usr/bin/open");
    if reveal {
        command.arg("-R");
    }
    // `--` stops `open` from reading a name as an option.
    command.arg("--").arg(path).spawn()?;
    Ok(())
}

// ---- display ----

/// `1.2 MB`, as Finder writes sizes.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{} KB", bytes.div_ceil(1_000)),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.),
    }
}

/// A long name with the middle left out, so that the extension stays.
pub fn short_name(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_string();
    }
    let tail = (max / 3).max(1);
    let head = max.saturating_sub(tail + 1);
    let mut out: String = chars[..head].iter().collect();
    out = out.trim_end().to_string();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// The Lucide icon for the type of an attachment.
pub fn icon_name(attachment: &Attachment) -> &'static str {
    icon_for(&attachment.mime_type, &attachment.name)
}

/// The Lucide icon for a file of this type and name.
pub fn icon_for(mime_type: &str, name: &str) -> &'static str {
    let mime = mime_type.to_ascii_lowercase();
    let extension = extension(name);
    if mime.starts_with("image/") {
        "file-image"
    } else if mime.starts_with("video/") {
        "file-play"
    } else if mime.starts_with("audio/") {
        "file-music"
    } else if mime == "message/rfc822" {
        "mail"
    } else if ["xlsx", "xls", "csv", "numbers", "ods"].contains(&extension.as_str()) {
        "file-spreadsheet"
    } else if ["pptx", "ppt", "key", "odp"].contains(&extension.as_str()) {
        "presentation"
    } else if mime.contains("zip")
        || ["zip", "gz", "tgz", "rar", "7z", "tar", "dmg"].contains(&extension.as_str())
    {
        "file-archive"
    } else if mime.starts_with("text/") || mime == "application/pdf" || extension == "docx" {
        "file-text"
    } else if mime == "text/calendar" {
        "calendar"
    } else {
        "file"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gmail::AttachmentBody;

    fn attachment(name: &str, mime: &str, cid: Option<&str>) -> Attachment {
        Attachment {
            part_id: name.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 10,
            content_id: cid.map(str::to_string),
            inline: cid.is_some(),
            body: AttachmentBody::Id(format!("id-{name}")),
        }
    }

    fn message(html: Option<&str>, attachments: Vec<Attachment>) -> Message {
        Message {
            id: "m".into(),
            from_name: String::new(),
            from_email: String::new(),
            to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            subject: String::new(),
            date: 0,
            snippet: String::new(),
            body: String::new(),
            html: html.map(str::to_string),
            unread: false,
            label_ids: Vec::new(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments,
            has_attachment: false,
        }
    }

    #[test]
    fn removes_directory_parts_and_hidden_names() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("..\\..\\Windows\\evil.bat"), "evil.bat");
        assert_eq!(safe_name("/Users/someone/.zshrc"), "zshrc");
        assert_eq!(safe_name("..."), "attachment");
        assert_eq!(safe_name(""), "attachment");
        assert_eq!(safe_name("a\u{0}b\nc\u{7f}.txt"), "abc.txt");
        assert_eq!(safe_name("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
        assert_eq!(safe_name("a:b.txt"), "a_b.txt");
        assert_eq!(safe_name("  .  report.pdf "), "report.pdf");
    }

    #[test]
    fn limits_the_length_and_keeps_the_extension() {
        let long = format!("{}.pdf", "ä".repeat(300));
        let name = safe_name(&long);
        assert!(name.len() <= MAX_NAME, "{}", name.len());
        assert!(name.ends_with("ä.pdf"));
    }

    #[test]
    fn writes_a_new_file_and_never_replaces_one() {
        let dir = std::env::temp_dir().join(format!("fax-test-{}", rand::random::<u64>()));
        fs::create_dir_all(&dir).unwrap();
        let first = write_new(&dir, "report.pdf", b"one").unwrap();
        let second = write_new(&dir, "report.pdf", b"two").unwrap();
        let third = write_new(&dir, "../report.pdf", b"three").unwrap();
        assert_eq!(first, dir.join("report.pdf"));
        assert_eq!(second, dir.join("report (1).pdf"));
        assert_eq!(third, dir.join("report (2).pdf"));
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        let hidden = write_new(&dir, ".hidden", b"x").unwrap();
        assert_eq!(hidden, dir.join("hidden"));
        // Nothing is outside the directory.
        assert!(!dir.parent().unwrap().join("report.pdf").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_test_build_opens_and_saves_nothing() {
        assert!(open_dir().is_err());
        assert!(save_dir(false).is_err());
        assert!(save_dir(true).is_err());
        assert!(preview_dir(false).is_err());
        assert!(preview_dir(true).is_err());
        assert!(launch(Path::new("/tmp/x.pdf"), false).is_err());
    }

    #[test]
    fn a_preview_file_is_private_and_has_a_safe_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir()
            .join(format!("fax-test-{}", rand::random::<u64>()))
            .join("fax-preview");
        private_dir(&dir).unwrap();
        let path = write_new(&dir, "../../.hidden report.pdf", b"data").unwrap();
        assert_eq!(path, dir.join("hidden report.pdf"));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&path), 0o600);
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn opens_only_document_types() {
        for name in ["a.pdf", "b.JPG", "c.docx", "d.txt", "e.eml"] {
            assert!(safe_to_open(name), "{name}");
        }
        for name in [
            "a.app", "b.command", "c.terminal", "d.pkg", "e.dmg", "f.sh", "g.zip",
            "h.html", "i.svg", "j.shortcut", "k.scpt", "l.jar", "m.docm", "n.webloc",
            "o.inetloc", "p.fileloc", "noextension", "q.pdf.app", "r.workflow", "s.py",
        ] {
            assert!(!safe_to_open(name), "{name}");
        }
    }

    #[test]
    fn reads_rfc_2231_and_rfc_2047_names() {
        assert_eq!(
            part_name("", "attachment; filename*=UTF-8''Gr%C3%BC%C3%9Fe%20an%20alle.pdf", ""),
            Some("Grüße an alle.pdf".into())
        );
        assert_eq!(
            part_name(
                "",
                "attachment; filename*0*=utf-8''Quar%C3%A4tal; filename*1=\" report\"; filename*2=.xlsx",
                ""
            ),
            Some("Quarätal report.xlsx".into())
        );
        assert_eq!(
            part_name("", "", "application/pdf; name=\"=?UTF-8?B?UmVjaG51bmcgw5Yu?= =?UTF-8?Q?pdf?=\""),
            Some("Rechnung Ö.pdf".into())
        );
        assert_eq!(
            part_name("=?iso-8859-1?Q?caf=E9_menu.txt?=", "", ""),
            Some("café menu.txt".into())
        );
        assert_eq!(part_name("plain.txt", "inline", ""), Some("plain.txt".into()));
        assert_eq!(part_name("", "inline", "image/png"), None);
        assert_eq!(
            part_name("", "attachment; filename=\"semi;colon.txt\"", ""),
            Some("semi;colon.txt".into())
        );
    }

    #[test]
    fn keeps_text_that_only_looks_encoded() {
        assert_eq!(decode_words("a =? b"), "a =? b");
        assert_eq!(decode_words("x =?utf-8?X?abc?= y"), "x =?utf-8?X?abc?= y");
    }

    fn calendar(id: &str, name: &str, mime: &str, size: u64, body: AttachmentBody) -> Attachment {
        Attachment {
            part_id: id.into(),
            name: name.into(),
            mime_type: mime.into(),
            size,
            content_id: None,
            inline: false,
            body,
        }
    }

    fn names(list: &[Attachment]) -> Vec<&str> {
        list.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn an_invite_with_both_parts_lists_one_calendar_file() {
        let bytes = AttachmentBody::Data(b"BEGIN:VCALENDAR".to_vec());
        let mut list = vec![
            calendar("1", "attachment.ics", "text/calendar", 15, bytes.clone()),
            calendar("2", "invite.ics", "application/ics", 15, bytes),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["invite.ics"]);
        // Only the size is known when Gmail gives attachment ids.
        let mut list = vec![
            calendar("1", "attachment.ics", "text/calendar", 15, AttachmentBody::Id("a".into())),
            calendar("2", "invite.ics", "application/ics", 15, AttachmentBody::Id("b".into())),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["invite.ics"]);
        // The named file stays when it comes first, too.
        let mut list = vec![
            calendar("2", "invite.ics", "application/ics", 15, AttachmentBody::Id("b".into())),
            calendar("1", "attachment.ics", "text/calendar", 15, AttachmentBody::Id("a".into())),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["invite.ics"]);
    }

    #[test]
    fn a_calendar_file_with_other_content_stays() {
        let mut list = vec![
            calendar("1", "attachment.ics", "text/calendar", 15, AttachmentBody::Data(b"BEGIN:VCALENDAR".to_vec())),
            calendar("2", "other.ics", "application/ics", 15, AttachmentBody::Data(b"BEGIN:VEVENT!!!".to_vec())),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["attachment.ics", "other.ics"]);
        let mut list = vec![
            calendar("1", "attachment.ics", "text/calendar", 15, AttachmentBody::Id("a".into())),
            calendar("2", "other.ics", "application/ics", 40, AttachmentBody::Id("b".into())),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["attachment.ics", "other.ics"]);
    }

    #[test]
    fn two_named_copies_keep_the_first_and_other_files_stay() {
        let mut list = vec![
            calendar("1", "a.ics", "text/calendar", 15, AttachmentBody::Id("a".into())),
            calendar("2", "plan.pdf", "application/pdf", 15, AttachmentBody::Id("p".into())),
            calendar("3", "b.ics", "application/ics", 15, AttachmentBody::Id("b".into())),
        ];
        drop_calendar_copies(&mut list);
        assert_eq!(names(&list), ["a.ics", "plan.pdf"]);
    }

    #[test]
    fn lists_inline_images_once() {
        let message = message(
            Some("<img src=\"cid:logo@x\"><img src='CID:missing'>"),
            vec![
                attachment("logo.png", "image/png", Some("logo@x")),
                attachment("chart.png", "image/png", Some("chart@x")),
                attachment("report.pdf", "application/pdf", None),
            ],
        );
        let names: Vec<_> = listed(&message).iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["chart.png", "report.pdf"]);
        let images: Vec<_> = images(&message).iter().map(|a| a.name.as_str()).collect();
        assert_eq!(images, ["logo.png"]);
    }

    #[test]
    fn an_svg_or_a_large_image_is_listed_and_not_shown() {
        let mut large = attachment("big.png", "image/png", Some("big"));
        large.size = MAX_IMAGE + 1;
        let message = message(
            Some("<img src=\"cid:svg\"><img src=\"cid:big\">"),
            vec![attachment("a.svg", "image/svg+xml", Some("svg")), large],
        );
        assert_eq!(listed(&message).len(), 2);
        assert!(images(&message).is_empty());
    }

    #[test]
    fn replaces_only_known_cid_references() {
        let html = "<img src=\"cid:a%40x\"> <td background=cid:b>cid:</td> <img src='cid:c'>";
        let out = replace_cids(html, |id| (id != "b").then(|| format!("[{id}]")));
        assert_eq!(out, "<img src=\"[a@x]\"> <td background=cid:b>cid:</td> <img src='[c]'>");
        assert_eq!(cid_refs(html), ["a@x", "b", "c"]);
    }

    #[test]
    fn a_data_url_needs_image_bytes() {
        assert!(data_url(b"\x89PNG\r\n\x1a\nrest").unwrap().starts_with("data:image/png;base64,"));
        assert!(data_url(b"GIF89a....").unwrap().starts_with("data:image/gif;"));
        assert_eq!(data_url(b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>"), None);
        assert_eq!(data_url(b"<html>"), None);
    }

    #[test]
    fn formats_sizes_and_long_names() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1_500), "2 KB");
        assert_eq!(size(1_240_000), "1.2 MB");
        let name = "Board summary revenue hiring and infrastructure plan FINAL v3.xlsx";
        let short = short_name(name, 32);
        assert_eq!(short.chars().count(), 32);
        assert!(short.ends_with("v3.xlsx") && short.contains('…'), "{short}");
        assert_eq!(short_name("a.pdf", 32), "a.pdf");
    }
}
