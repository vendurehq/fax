//! Gmail REST API client. All calls block; run them on a background thread.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::attachments;
use crate::filters::Filter;
use crate::mime;
use crate::net::{self, Tally};
use crate::oauth::Auth;

pub mod drafts;
mod photo;

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const UPLOAD_API: &str = "https://gmail.googleapis.com/upload/gmail/v1/users/me";
/// Threads in a page of `threads.list`. Gmail allows up to 500 in one request, at the
/// same cost of 10 units.
pub const PAGE_SIZE: usize = 50;
/// The most threads that one `threads.list` request gives: the maximum of `maxResults`.
pub const MAX_RESULTS: usize = 500;
const FETCH_THREADS: usize = 6;
/// The first build of the address book reads this many sent messages.
const SENT_MESSAGES: usize = 200;
/// A refresh reads at most this many, the oldest of the new ones first.
const REFRESH_MESSAGES: usize = 500;
const REFRESH_PAGE: &str = "500";
/// Pages of ids that a refresh follows. A page costs 5 units.
const REFRESH_PAGES: usize = 20;
/// Gmail allows 6,000 quota units per minute for one user. A `messages.get`
/// with `format=metadata` costs 20, so this is 3,000 units per minute.
const SENT_GET_INTERVAL: Duration = Duration::from_millis(400);
/// The headers that the list and the thread header show.
const LIST_HEADERS: [&str; 8] = [
    "From",
    "To",
    "Cc",
    "Bcc",
    "Subject",
    "Message-ID",
    "References",
    "Reply-To",
];

/// Quota units per call, from the Gmail API quota page. Gmail allows 6,000
/// per minute for one user. The format of a get changes its cost.
const THREADS_LIST: u32 = 10;
const THREAD_METADATA: u32 = 40;
const THREAD_FULL: u32 = 120;
const MESSAGES_LIST: u32 = 5;
const MESSAGE_METADATA: u32 = 20;
const MESSAGE_FULL: u32 = 60;
const ATTACHMENT_GET: u32 = 20;
const LABELS_CREATE: u32 = 5;
/// The quota page has no line for `labels.patch`. It has 5 for `labels.update`,
/// which changes the same resource.
const LABELS_PATCH: u32 = 5;
const LABELS_DELETE: u32 = 5;
const FILTERS_LIST: u32 = 1;
const FILTERS_CREATE: u32 = 5;
const MESSAGE_INSERT: u32 = 25;
const MESSAGE_TRASH: u32 = 20;
const THREAD_MODIFY: u32 = 10;
const THREAD_TRASH: u32 = 20;
const THREAD_UNTRASH: u32 = 10;
const MESSAGE_MODIFY: u32 = 5;
const SEND: u32 = 100;
const PROFILE_GET: u32 = 1;
const HISTORY_LIST: u32 = 2;
/// Records in a page of `history.list`: the maximum of `maxResults`.
const HISTORY_PAGE: &str = "500";
/// A history sync reads at most this many pages. More changes than that cost less with
/// a full sync.
const HISTORY_PAGES: usize = 4;
/// The largest message that `messages.send` takes: `maxSize` of its media
/// upload in the Gmail discovery document, 35 MiB. Base64 makes a file
/// about 37% larger, so 25 MiB of files fill most of it.
pub const MAX_MESSAGE: usize = 36_700_160;
/// An upload of a large message can take minutes on a slow line.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// The boundary of an upload. No line of a message starts with it.
const UPLOAD: &str = "=_fax_upload_-";
/// The batch endpoint of Gmail: `rootUrl` and `batchPath` of the discovery document.
const BATCH_URL: &str = "https://gmail.googleapis.com/batch";
/// The boundary of a batch request. A request line has no `=`.
const BATCH: &str = "=_fax_batch_-";
/// Threads in one batch request of the caching run. Google allows 100 calls in a batch
/// and recommends 50 at most. Each call counts for the quota: 10 threads with bodies are
/// 1,200 units, a third of the background budget of a minute.
pub const BATCH_THREADS: usize = 10;
/// Background work stays under this many units per minute, the calls of the
/// inbox and of an open thread included. That leaves 40% for them to burst.
const BACKGROUND_UNITS: u32 = 3_600;
/// A view load waits for the quota when it would take the last minute above this.
/// Gmail allows 6,000. The rest is a margin for the actions of the user, which never
/// wait, and for a clock of Gmail that counts the minute in a different way.
const VIEW_UNITS: u32 = 5_700;
/// The requests of a bulk action stay under this many units per minute. A cold view
/// (2,010 units) then still fits under `VIEW_UNITS`. The minute as a whole stays under
/// `VIEW_UNITS` too.
const BULK_UNITS: u32 = 3_600;
/// How often background work looks again while a view loads.
const HOLD_POLL: Duration = Duration::from_millis(200);
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub from_name: String,
    pub from_email: String,
    pub to: String,
    /// The raw `Cc` header, as `to`.
    pub cc: String,
    /// The raw `Bcc` header. Only the copy of a message that the user sent has it.
    pub bcc: String,
    pub subject: String,
    /// Milliseconds since the Unix epoch.
    pub date: i64,
    pub snippet: String,
    /// Plain text, for Jev and for mail without an HTML part.
    pub body: String,
    pub html: Option<String>,
    pub unread: bool,
    pub label_ids: Vec<String>,
    /// `Message-ID` header, used to thread replies.
    pub rfc_id: String,
    pub references: String,
    pub reply_to: String,
    /// Each MIME part that is not the text or the HTML body, in the order of
    /// the payload, with the inline `cid:` parts. Empty after a metadata fetch.
    pub attachments: Vec<Attachment>,
    /// The message has an attachment that `attachments::listed` shows. After a
    /// metadata fetch, the top-level Content-Type `multipart/mixed` tells it.
    pub has_attachment: bool,
}

impl Message {
    /// An unsent message that Gmail keeps as a draft.
    pub fn is_draft(&self) -> bool {
        self.label_ids.iter().any(|l| l == drafts::DRAFT)
    }
}

/// One part of a message that is not its text: a file or an inline image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub part_id: String,
    /// The decoded file name. It is not a path: `attachments::safe_name` makes
    /// a name for a file.
    pub name: String,
    pub mime_type: String,
    /// Bytes of the decoded data.
    pub size: u64,
    /// The Content-ID, without `<` and `>`.
    pub content_id: Option<String>,
    /// Content-Disposition is `inline`, or the part has a Content-ID and no
    /// disposition.
    pub inline: bool,
    pub body: AttachmentBody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AttachmentBody {
    /// The id for `messages.attachments.get`.
    Id(String),
    /// Gmail sent the decoded bytes in the message.
    Data(Vec<u8>),
}

/// The local mail store (`mail_store.rs`) keeps a thread as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub messages: Vec<Message>,
}

impl Thread {
    /// The newest message that is not a draft, as in Gmail: a reply, Jev and the list
    /// row read it. A thread of drafts only gives its newest draft.
    pub fn last(&self) -> &Message {
        self.messages
            .iter()
            .rev()
            .find(|m| !m.is_draft())
            .or(self.messages.last())
            .expect("a thread has a message")
    }

    /// Each message of the thread is a draft. Smart filters do not use such a thread.
    pub fn only_drafts(&self) -> bool {
        self.messages.iter().all(Message::is_draft)
    }

    /// The newest draft of the thread.
    pub fn draft(&self) -> Option<&Message> {
        self.messages.iter().rev().find(|m| m.is_draft())
    }

    pub fn unread(&self) -> bool {
        self.messages.iter().any(|m| m.unread)
    }

    pub fn has_label(&self, id: &str) -> bool {
        self.messages
            .iter()
            .any(|m| m.label_ids.iter().any(|l| l == id))
    }

    /// Each message is in the trash. A reply to a message in the trash puts the
    /// thread back in the inbox, and the message stays in the trash.
    pub fn in_trash(&self) -> bool {
        self.messages
            .iter()
            .all(|m| m.label_ids.iter().any(|l| l == TRASH))
    }

    /// Gmail shows a thread as starred when one of its messages has the star.
    pub fn starred(&self) -> bool {
        self.has_label(STARRED)
    }

    /// The list row shows a paperclip.
    pub fn has_attachment(&self) -> bool {
        self.messages.iter().any(|m| m.has_attachment)
    }

    /// Make the change of `op` in the local data, as Gmail makes it.
    pub fn apply(&mut self, op: &Op) {
        let edit = |message: &mut Message, add: &[String], remove: &[String]| {
            message.label_ids.retain(|label| !remove.contains(label));
            for label in add {
                if !message.label_ids.contains(label) {
                    message.label_ids.push(label.clone());
                }
            }
            // The list and the reply read `unread`, not the label.
            if add.iter().any(|label| label == UNREAD) {
                message.unread = true;
            } else if remove.iter().any(|label| label == UNREAD) {
                message.unread = false;
            }
        };
        let trash = [TRASH.to_string()];
        for message in &mut self.messages {
            match op {
                Op::Labels { add, remove } => edit(message, add, remove),
                Op::Message { id, add, remove } if *id == message.id => edit(message, add, remove),
                Op::Message { .. } => {}
                Op::Trash => edit(message, &trash, &[]),
                Op::Untrash => edit(message, &[], &trash),
            }
        }
    }
}

pub const INBOX: &str = "INBOX";
pub const UNREAD: &str = "UNREAD";
pub const STARRED: &str = "STARRED";
pub const SPAM: &str = "SPAM";
pub const TRASH: &str = "TRASH";

/// One request that changes a thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `threads.modify`: the labels of each message of the thread.
    Labels {
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// `messages.modify`: the labels of one message of the thread.
    Message {
        id: String,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// `threads.trash`. Gmail deletes the thread after 30 days in the trash.
    Trash,
    /// `threads.untrash`.
    Untrash,
}

impl Op {
    /// The quota units of the requests `ops` of one thread.
    pub fn cost(ops: &[Op]) -> u32 {
        ops.iter().map(|op| op.request("").0).sum()
    }

    pub fn labels(add: &[&str], remove: &[&str]) -> Self {
        let owned = |labels: &[&str]| labels.iter().map(|l| l.to_string()).collect();
        Op::Labels {
            add: owned(add),
            remove: owned(remove),
        }
    }

    /// The quota units, the path and the body of the request.
    fn request(&self, thread_id: &str) -> (u32, String, Value) {
        match self {
            Op::Labels { add, remove } => (
                THREAD_MODIFY,
                format!("/threads/{thread_id}/modify"),
                json!({ "addLabelIds": add, "removeLabelIds": remove }),
            ),
            Op::Message { id, add, remove } => (
                MESSAGE_MODIFY,
                format!("/messages/{id}/modify"),
                json!({ "addLabelIds": add, "removeLabelIds": remove }),
            ),
            Op::Trash => (THREAD_TRASH, format!("/threads/{thread_id}/trash"), json!({})),
            Op::Untrash => (
                THREAD_UNTRASH,
                format!("/threads/{thread_id}/untrash"),
                json!({}),
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThread {
    id: String,
    #[serde(default)]
    history_id: String,
    #[serde(default)]
    messages: Vec<RawMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMessage {
    id: String,
    #[serde(default)]
    label_ids: Vec<String>,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    internal_date: String,
    payload: Part,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(default)]
    part_id: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    headers: Vec<Header>,
    #[serde(default)]
    body: PartBody,
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PartBody {
    data: Option<String>,
    attachment_id: Option<String>,
    #[serde(default)]
    size: u64,
}

impl Part {
    fn find(&self, mime_type: &str) -> Option<Vec<u8>> {
        if self.mime_type == mime_type
            && let Some(data) = &self.body.data
        {
            return decode_data(data);
        }
        self.parts.iter().find_map(|part| part.find(mime_type))
    }

    fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map_or("", |h| h.value.as_str())
    }

    /// Add the parts that are not the body text to `out`, depth first.
    fn attachments(&self, out: &mut Vec<Attachment>) {
        let body = match (&self.body.attachment_id, &self.body.data) {
            (Some(id), _) => Some(AttachmentBody::Id(id.clone())),
            (None, Some(data)) => decode_data(data).map(AttachmentBody::Data),
            (None, None) => None,
        };
        let mime_type = self.mime_type.to_ascii_lowercase();
        // An attached message with a body of its own is one file. Without one,
        // its parts are the attachments.
        let message = mime_type == "message/rfc822" && body.is_some();
        if !self.parts.is_empty() && !message {
            for part in &self.parts {
                part.attachments(out);
            }
            return;
        }
        let Some(body) = body else {
            return;
        };
        if mime_type.starts_with("multipart/") {
            return;
        }
        let disposition = self.header("Content-Disposition");
        let named = attachments::part_name(
            &self.filename,
            disposition,
            self.header("Content-Type"),
        );
        let attached = disposition
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("attachment");
        // The text and the HTML of the mail.
        if (mime_type == "text/plain" || mime_type == "text/html") && named.is_none() && !attached {
            return;
        }
        let content_id = self.header("Content-ID").trim();
        let content_id = content_id
            .strip_prefix('<')
            .and_then(|id| id.strip_suffix('>'))
            .unwrap_or(content_id);
        let content_id = (!content_id.is_empty()).then(|| content_id.to_string());
        let inline = match disposition.trim() {
            "" => content_id.is_some(),
            value => value.to_ascii_lowercase().starts_with("inline"),
        };
        out.push(Attachment {
            part_id: self.part_id.clone(),
            name: named.unwrap_or_else(|| attachments::fallback_name(&mime_type)),
            mime_type,
            size: match &body {
                AttachmentBody::Data(bytes) if self.body.size == 0 => bytes.len() as u64,
                _ => self.body.size,
            },
            content_id,
            inline,
            body,
        });
    }

    fn text(&self) -> String {
        if let Some(plain) = self.find("text/plain") {
            return String::from_utf8_lossy(&plain).trim().to_string();
        }
        let Some(html) = self.find("text/html") else {
            return String::new();
        };
        // Raw mode drops table layout, which most HTML mail misuses for design.
        html2text::config::plain_no_decorate()
            .raw_mode(true)
            .string_from_read(html.as_slice(), 10_000)
            .map(|text| collapse_blank_lines(&text))
            .unwrap_or_default()
    }
}

/// Gmail uses URL-safe base64. Padding is not guaranteed.
fn decode_data(data: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).ok()
}

/// The attachments of a payload, and if the list row shows a paperclip. A
/// payload of a metadata fetch has no parts and no body, so its Content-Type
/// header tells it.
fn parse_attachments(payload: &Part, html: Option<&str>) -> (Vec<Attachment>, bool) {
    let mut found = Vec::new();
    payload.attachments(&mut found);
    attachments::drop_calendar_copies(&mut found);
    let metadata = payload.parts.is_empty()
        && payload.body.data.is_none()
        && payload.body.attachment_id.is_none();
    if metadata {
        let mixed = payload
            .header("Content-Type")
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("multipart/mixed");
        return (found, mixed);
    }
    let shown = html.map(attachments::cid_refs).unwrap_or_default();
    let listed = found.iter().any(|attachment| {
        !attachments::shows_inline(attachment, &shown)
    });
    (found, listed)
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.lines().map(str::trim_end) {
        blank = if line.trim().is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

/// Gmail escapes snippets as HTML.
fn unescape(text: &str) -> String {
    text.replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Split `Ann Lee <ann@example.com>` into name and address.
pub fn parse_address(value: &str) -> (String, String) {
    match value.rsplit_once('<') {
        Some((name, email)) => (
            name.trim().trim_matches('"').to_string(),
            email.trim().trim_end_matches('>').to_string(),
        ),
        None => (String::new(), value.trim().to_string()),
    }
}

fn parse_message(message: RawMessage) -> Message {
    let header = |name: &str| {
        message
            .payload
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.clone())
            .unwrap_or_default()
    };
    let (from_name, from_email) = parse_address(&header("From"));
    let html = message
        .payload
        .find("text/html")
        .map(|html| String::from_utf8_lossy(&html).into_owned());
    let (attachments, has_attachment) = parse_attachments(&message.payload, html.as_deref());
    Message {
        from_name,
        from_email,
        to: header("To"),
        cc: header("Cc"),
        bcc: header("Bcc"),
        subject: header("Subject"),
        date: message.internal_date.parse().unwrap_or_default(),
        snippet: unescape(&message.snippet),
        body: message.payload.text(),
        html,
        unread: message.label_ids.iter().any(|l| l == "UNREAD"),
        rfc_id: header("Message-ID"),
        references: header("References"),
        reply_to: header("Reply-To"),
        attachments,
        has_attachment,
        label_ids: message.label_ids,
        id: message.id,
    }
}

/// A thread from a `format=metadata` response has no body and no HTML.
fn parse_thread(raw: RawThread) -> Option<Thread> {
    let messages: Vec<Message> = raw.messages.into_iter().map(parse_message).collect();
    (!messages.is_empty()).then_some(Thread {
        id: raw.id,
        messages,
    })
}

/// One entry of `threads.list`.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadRef {
    pub id: String,
    /// Changes when the thread changes.
    pub history_id: String,
}

fn parse_refs(list: &Value) -> Vec<ThreadRef> {
    list["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            Some(ThreadRef {
                id: thread["id"].as_str()?.to_string(),
                history_id: thread["historyId"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// What a record of `users.history.list` changed in a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Added,
    Deleted,
    Labels { add: Vec<String>, remove: Vec<String> },
}

/// One change of a message, from a record of `users.history.list`.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The id of the history record.
    pub id: String,
    pub thread: String,
    pub message: String,
    pub kind: Kind,
}

/// The changes of the mailbox since a history id, oldest first.
#[derive(Debug, Default)]
pub struct Changes {
    pub changes: Vec<Change>,
    /// The history id of the mailbox after these changes.
    pub history_id: String,
}

/// Add the changes of a page of `users.history.list` to `out`. Gmail gives the records
/// in the order of their ids. The messages of a record have the id and the thread id.
fn parse_history(page: &Value, out: &mut Vec<Change>) {
    let ids = |list: &Value| -> Vec<String> {
        let ids = list.as_array().into_iter().flatten().filter_map(Value::as_str);
        ids.map(str::to_string).collect()
    };
    for record in page["history"].as_array().into_iter().flatten() {
        let id = record["id"].as_str().unwrap_or_default();
        let kinds = [
            ("messagesAdded", None),
            ("messagesDeleted", None),
            ("labelsAdded", Some(true)),
            ("labelsRemoved", Some(false)),
        ];
        for (field, labels) in kinds {
            for entry in record[field].as_array().into_iter().flatten() {
                let message = &entry["message"];
                let (Some(thread), Some(message)) = (message["threadId"].as_str(), message["id"].as_str())
                else {
                    continue;
                };
                let kind = match labels {
                    None if field == "messagesAdded" => Kind::Added,
                    None => Kind::Deleted,
                    Some(true) => Kind::Labels { add: ids(&entry["labelIds"]), remove: Vec::new() },
                    Some(false) => Kind::Labels { add: Vec::new(), remove: ids(&entry["labelIds"]) },
                };
                out.push(Change {
                    id: id.to_string(),
                    thread: thread.to_string(),
                    message: message.to_string(),
                    kind,
                });
            }
        }
    }
}

/// The body of a batch request that gets the threads `ids` with their bodies. The
/// Content-ID of a call is its index.
fn batch_body(ids: &[String]) -> String {
    let mut body = String::new();
    for (index, id) in ids.iter().enumerate() {
        body.push_str(&format!(
            "--{BATCH}\r\nContent-Type: application/http\r\nContent-ID: <{index}>\r\n\r\n\
             GET /gmail/v1/users/me/threads/{}?format=full\r\n\r\n",
            net::encode(id)
        ));
    }
    body.push_str(&format!("--{BATCH}--\r\n"));
    body
}

/// The head and the rest of a part: the text before and after the first empty line.
fn split_head(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start_matches(['\r', '\n']);
    let crlf = text.find("\r\n\r\n").map(|at| (at, 4));
    let lf = text.find("\n\n").map(|at| (at, 2));
    let (at, length) = [crlf, lf].into_iter().flatten().min()?;
    Some((&text[..at], &text[at + length..]))
}

/// The answers of a batch response: the index of the call, its HTTP status and its body.
/// The first line of the body is the boundary. Gmail can answer the calls in any order,
/// so the index comes from the Content-ID `<response-N>`.
fn parse_batch(body: &str) -> Vec<(usize, u16, String)> {
    let Some(boundary) = body.lines().map(str::trim).find(|line| line.starts_with("--")) else {
        return Vec::new();
    };
    body.split(boundary)
        .filter_map(|part| {
            let (head, rest) = split_head(part)?;
            let index = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                let value = value.trim().trim_start_matches('<').trim_end_matches('>');
                name.trim().eq_ignore_ascii_case("content-id").then_some(())?;
                value.strip_prefix("response-")?.parse().ok()
            })?;
            let (status, body) = split_head(rest)?;
            let status = status.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
            Some((index, status, body.trim().to_string()))
        })
        .collect()
}

/// The result of each call of a batch for the threads `ids`, in order. `None`: the call
/// failed or has no answer, and goes again alone.
fn batch_results(ids: &[String], answers: &[(usize, u16, String)]) -> Vec<Option<Result<Option<Fetched>>>> {
    (0..ids.len())
        .map(|index| match answers.iter().find(|(at, ..)| *at == index) {
            Some((_, 200, body)) => Some(serde_json::from_str::<RawThread>(body).map_err(Into::into).map(|raw| {
                let history_id = raw.history_id.clone();
                parse_thread(raw).map(|thread| Fetched {
                    thread,
                    history_id,
                    full: true,
                })
            })),
            Some((_, 404, _)) => Some(Ok(None)),
            _ => None,
        })
        .collect()
}

/// The threads that a list shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The threads that have this label id.
    Label(String),
    /// All Mail: each thread except spam and trash, as in Gmail.
    All,
    /// The threads that match a Gmail search query.
    Search(String),
}

impl From<&str> for Source {
    fn from(label_id: &str) -> Self {
        Source::Label(label_id.to_string())
    }
}

impl PartialEq<&str> for Source {
    fn eq(&self, label_id: &&str) -> bool {
        matches!(self, Source::Label(id) if id == label_id)
    }
}

/// For the log: a label id, `ALL` or `SEARCH`. It never shows the query, because
/// a query can contain addresses.
impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Source::Label(id) => f.write_str(id),
            Source::All => f.write_str("ALL"),
            Source::Search(_) => f.write_str("SEARCH"),
        }
    }
}

/// The places that a search query names with `in:` or `label:`, in lower case, such
/// as `inbox`, `trash` or `anywhere`. Text in quotes and negated terms do not count.
pub fn query_places(query: &str) -> Vec<String> {
    query
        .split('"')
        .step_by(2)
        .flat_map(str::split_whitespace)
        .filter(|term| !term.starts_with('-'))
        .filter_map(|term| {
            let term = term.trim_start_matches(['(', '{']).to_lowercase();
            let place = term
                .strip_prefix("in:")
                .or_else(|| term.strip_prefix("label:"))?;
            Some(place.trim_end_matches([')', '}']).to_string())
        })
        .collect()
}

/// The query of `threads.list` for `size` threads, from the page `page` on. The list
/// leaves out spam and trash unless `includeSpamTrash` is set. The views of those two
/// set it, and so does a search that names them or `in:anywhere`, as Gmail web does.
fn list_query<'a>(source: &'a Source, size: &'a str, page: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut query = vec![("maxResults", size)];
    let spam_trash = match source {
        Source::Label(id) => {
            query.push(("labelIds", id.as_str()));
            [SPAM, TRASH].contains(&id.as_str())
        }
        Source::All => false,
        Source::Search(q) => {
            query.push(("q", q.as_str()));
            query_places(q)
                .iter()
                .any(|place| ["spam", "trash", "anywhere"].contains(&place.as_str()))
        }
    };
    if spam_trash {
        query.push(("includeSpamTrash", "true"));
    }
    query.extend(page.map(|token| ("pageToken", token)));
    query
}

/// A thread as `threads.get` returned it.
pub struct Fetched {
    pub thread: Thread,
    pub history_id: String,
    /// The bodies are loaded. Without them, a message has no body and no HTML.
    pub full: bool,
}

/// The listed threads that the app must fetch again: the new ones, and
/// those whose history id differs from `have`. A history id that is empty,
/// on either side, never matches.
pub fn changed<'a>(listed: &'a [ThreadRef], have: &HashMap<String, String>) -> Vec<&'a ThreadRef> {
    listed
        .iter()
        .filter(|thread| {
            thread.history_id.is_empty() || have.get(&thread.id) != Some(&thread.history_id)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub id: String,
    pub name: String,
    /// False for Gmail's own labels, such as INBOX.
    pub user: bool,
    /// Background color that the user chose in Gmail, as `#rrggbb`.
    pub color: Option<String>,
}

fn parse_label(raw: &Value) -> Option<Label> {
    Some(Label {
        id: raw["id"].as_str()?.to_string(),
        name: raw["name"].as_str()?.to_string(),
        user: raw["type"]
            .as_str()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("user")),
        color: raw["color"]["backgroundColor"].as_str().map(str::to_string),
    })
}

/// The filters of a `filters.list` answer. Gmail leaves out `filter` when the
/// account has none. A filter that does not parse is left out.
fn parse_filters(list: &Value) -> Vec<Filter> {
    list["filter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|raw| serde_json::from_value(raw.clone()).ok())
        .collect()
}

/// A send-as address of the account (`settings.sendAs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Alias {
    pub email: String,
    /// The display name. It can be empty.
    pub name: String,
    /// The `Reply-To` address of the alias.
    pub reply_to: Option<String>,
    /// The HTML signature. An empty signature is `None`.
    pub signature: Option<String>,
    /// Gmail web uses this address for a new message.
    pub default: bool,
    /// The address of the account.
    pub primary: bool,
}

/// The send-as addresses that can send: not those that wait for a verification,
/// and none with an address that is not valid. A line break in a name becomes a
/// space.
pub fn parse_aliases(send_as: &Value) -> Vec<Alias> {
    let text = |entry: &Value, key: &str| entry[key].as_str().unwrap_or_default().trim().to_string();
    send_as["sendAs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["verificationStatus"] != "pending")
        .filter_map(|entry| {
            let email = text(entry, "sendAsEmail");
            let reply_to = text(entry, "replyToAddress");
            let signature = entry["signature"].as_str().unwrap_or_default();
            crate::compose::valid_email(&email).then(|| Alias {
                email,
                name: text(entry, "displayName").replace(['\r', '\n'], " "),
                reply_to: crate::compose::valid_email(&reply_to).then_some(reply_to),
                signature: (!signature.trim().is_empty()).then(|| signature.to_string()),
                default: entry["isDefault"] == true,
                primary: entry["isPrimary"] == true,
            })
        })
        .collect()
}

/// The address of a new message: the default send-as address, or else the
/// primary one.
pub fn default_alias(aliases: &[Alias]) -> Option<&Alias> {
    aliases.iter().find(|a| a.default).or_else(|| primary_alias(aliases))
}

/// The address of the account, with its display name.
pub fn primary_alias(aliases: &[Alias]) -> Option<&Alias> {
    aliases.iter().find(|a| a.primary)
}

pub struct Draft<'a> {
    /// The `From` header. `None` lets Gmail use the default send-as address.
    pub from: Option<&'a str>,
    /// The `Reply-To` header of the send-as address.
    pub reply_address: Option<&'a str>,
    /// The `X-Fax-Draft` header of a saved draft. See `crate::drafts::Marker`.
    pub marker: Option<&'a str>,
    /// Each item is one address or `Name <address>`.
    pub to: &'a [String],
    pub cc: &'a [String],
    pub bcc: &'a [String],
    pub subject: &'a str,
    /// Plain text. It is the fallback part when `html` is set.
    pub body: &'a str,
    pub html: Option<&'a str>,
    /// The message that this draft answers or forwards. It gives
    /// `In-Reply-To` and `References`.
    pub reply_to: Option<&'a Message>,
    /// The images that the HTML shows with `cid:`.
    pub inline: &'a [mime::File],
    pub files: &'a [mime::File],
}

impl Draft<'_> {
    /// The headers, then the text part and the HTML part, without an
    /// encoding, and one line for each file and image. Demo mode keeps it
    /// for the checks of the scenes.
    pub fn readable(&self) -> String {
        let mut headers = String::new();
        self.write_headers(&mut headers);
        let mut out = format!(
            "{headers}\r\n{}\r\n\r\n{}",
            self.body,
            self.html.unwrap_or_default()
        );
        for (kind, file) in self
            .inline
            .iter()
            .map(|file| ("Inline", file))
            .chain(self.files.iter().map(|file| ("Attachment", file)))
        {
            let id = file.content_id.as_deref().unwrap_or_default();
            out.push_str(&format!(
                "\r\n{kind}: {} <{id}> {} {} bytes",
                file.name,
                file.mime_type,
                file.data.len()
            ));
        }
        out
    }

    /// RFC 5322 text for `messages.send`, and for drafts.
    pub fn rfc822(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    /// Add the RFC 5322 text to `out`.
    fn write(&self, out: &mut String) {
        self.write_headers(out);
        mime::write_body(out, self.body, self.html, self.inline, self.files);
    }

    fn write_headers(&self, out: &mut String) {
        let one_line = |text: &str| text.replace(['\r', '\n'], " ");
        let address_list = |list: &[String]| one_line(&list.join(", "));
        if let Some(from) = self.from {
            out.push_str(&format!("From: {}\r\n", one_line(from)));
        }
        if let Some(reply_address) = self.reply_address {
            out.push_str(&format!("Reply-To: {}\r\n", one_line(reply_address)));
        }
        let subject = one_line(self.subject);
        let subject = if subject.is_ascii() {
            subject
        } else {
            format!("=?UTF-8?B?{}?=", STANDARD.encode(subject))
        };
        out.push_str(&format!("To: {}\r\n", address_list(self.to)));
        if !self.cc.is_empty() {
            out.push_str(&format!("Cc: {}\r\n", address_list(self.cc)));
        }
        // Gmail removes the Bcc header when it sends the message.
        if !self.bcc.is_empty() {
            out.push_str(&format!("Bcc: {}\r\n", address_list(self.bcc)));
        }
        out.push_str(&format!("Subject: {subject}\r\n"));
        if let Some(original) = self.reply_to.filter(|m| !m.rfc_id.is_empty()) {
            let references = format!("{} {}", original.references, original.rfc_id);
            out.push_str(&format!(
                "In-Reply-To: {}\r\nReferences: {}\r\n",
                original.rfc_id,
                references.trim()
            ));
        }
        if let Some(marker) = self.marker {
            out.push_str(&format!("{}: {}\r\n", drafts::MARKER, one_line(marker)));
        }
    }
}

/// The quota units that the last minute used, to pace the background work.
#[derive(Default)]
struct Budget {
    spent: VecDeque<(Instant, u32)>,
    /// View loads that run. Background work waits while there is one.
    held: usize,
    /// The units of the requests of bulk actions in the last minute. They are in `spent` too.
    bulk_spent: VecDeque<(Instant, u32)>,
    /// Bulk actions that run. Background work waits while there is one.
    bulks: usize,
}

impl Budget {
    /// Record `units` spent at `now`. A background call waits instead, while a view
    /// loads, or when it would take the last minute above the limit. The result is how
    /// long it must wait, and nothing is recorded then.
    fn reserve(&mut self, now: Instant, units: u32, background: bool) -> Option<Duration> {
        self.forget(now);
        if background && (self.held > 0 || self.bulks > 0) {
            return Some(HOLD_POLL);
        }
        if background && let Some(wait) = self.wait(now, units, BACKGROUND_UNITS) {
            return Some(wait);
        }
        self.spent.push_back((now, units));
        None
    }

    /// How long a view load must wait before it spends `units`. It records nothing.
    fn room(&mut self, now: Instant, units: u32) -> Option<Duration> {
        self.forget(now);
        self.wait(now, units, VIEW_UNITS)
    }

    /// How long the next request of a bulk action must wait before it spends `units`.
    /// It gives way to a view load. It records nothing.
    fn bulk_room(&mut self, now: Instant, units: u32) -> Option<Duration> {
        self.forget(now);
        if self.held > 0 {
            return Some(HOLD_POLL);
        }
        let own = wait_in(&self.bulk_spent, now, units, BULK_UNITS);
        own.max(self.wait(now, units, VIEW_UNITS))
    }

    fn forget(&mut self, now: Instant) {
        for spent in [&mut self.spent, &mut self.bulk_spent] {
            while spent
                .front()
                .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
            {
                spent.pop_front();
            }
        }
    }

    /// The wait until `units` more keep the last minute at `limit` or below.
    fn wait(&self, now: Instant, units: u32, limit: u32) -> Option<Duration> {
        wait_in(&self.spent, now, units, limit)
    }
}

/// The wait until `units` more keep the units of `spent` in the last minute at `limit`
/// or below.
fn wait_in(spent: &VecDeque<(Instant, u32)>, now: Instant, units: u32, limit: u32) -> Option<Duration> {
    let mut total: u32 = spent.iter().map(|(_, units)| units).sum();
    if total == 0 || total + units <= limit {
        return None;
    }
    // Wait until enough of the oldest spending has left the window.
    for (at, old) in spent {
        total -= old;
        if total == 0 || total + units <= limit {
            return Some((*at + WINDOW).saturating_duration_since(now));
        }
    }
    None
}

/// Background work waits while this lives. A view load holds it.
pub struct Hold(Arc<Gmail>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.budget.lock().unwrap().held -= 1;
    }
}

/// Background work waits while this lives. A bulk action holds it.
pub struct Busy(Arc<Gmail>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.budget.lock().unwrap().bulks -= 1;
    }
}

/// Recipient headers of sent mail.
pub struct Sent {
    pub headers: Vec<String>,
    /// Unix seconds that the headers reach. `None` means up to the start of the call.
    pub until: Option<u64>,
}

/// The ids of a list that has pages, newest first. It follows `nextPageToken` for
/// at most `max_pages` pages. The second value is false when the list goes on after them.
fn list_pages(
    mut page: impl FnMut(Option<&str>) -> Result<Value>,
    max_pages: usize,
) -> Result<(Vec<String>, bool)> {
    let mut ids = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..max_pages {
        let list = page(token.as_deref())?;
        ids.extend(
            list["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["id"].as_str().map(str::to_string)),
        );
        token = list["nextPageToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    Ok((ids, token.is_none()))
}

/// How to read the ids of a list: the `after` time and the message limit for `read_sent`.
/// A list that goes on after its last page (`complete` is false) has more new mail than a
/// refresh can follow. Then the oldest mail of the ids is not the oldest mail that was
/// sent, and a covered time at its end would skip the mail in between. So this is a
/// rebuild, as for the first start: the newest mail, up to now. The older mail is not read.
fn sent_plan(after: Option<u64>, complete: bool) -> (Option<u64>, usize) {
    match after {
        Some(_) if complete => (after, REFRESH_MESSAGES),
        _ => (None, SENT_MESSAGES),
    }
}

/// Read up to `limit` of the sent messages `ids` (newest first). `get` gives the
/// recipient headers and the send time in milliseconds of one message. With `after`,
/// the ids are the mail since that time (Unix seconds). When there are more than
/// `limit`, it reads the oldest ones, and `until` is the time of the newest one it
/// read, so that the next call can continue from there. Otherwise it reads the newest
/// ones, and `until` is `None`. A message that Gmail no longer has (HTTP 404) is skipped.
fn read_sent(
    ids: Vec<String>,
    after: Option<u64>,
    limit: usize,
    mut get: impl FnMut(&str) -> Result<(Vec<String>, i64)>,
) -> Result<Sent> {
    let partial = after.is_some() && ids.len() > limit;
    let chosen: Vec<&String> = if partial {
        ids.iter().rev().take(limit).collect()
    } else {
        ids.iter().take(limit).collect()
    };
    let mut headers = Vec::new();
    let mut newest = 0;
    for id in chosen {
        let (found, sent) = match get(id) {
            Err(error) if error.is::<net::NotFound>() => continue,
            result => result?,
        };
        headers.extend(found);
        newest = newest.max(sent);
    }
    let until = partial.then(|| {
        let newest = u64::try_from(newest / 1000).unwrap_or_default();
        // One second back, so that a message of the same second counts twice and is not
        // lost. When that is not after the start, more than `limit` messages came in one
        // second. Skip the rest of that second, or the next call reads the same page.
        let until = newest.saturating_sub(1);
        if after.is_some_and(|after| until <= after) {
            newest + 1
        } else {
            until
        }
    });
    Ok(Sent { headers, until })
}

/// What a request costs, whether it can wait for the quota, and how it waits for Gmail.
#[derive(Clone, Copy)]
struct Call {
    units: u32,
    background: bool,
    /// A request of a bulk action. Its units count for `BULK_UNITS`.
    bulk: bool,
    wait: net::Wait,
}

impl Call {
    /// The user waits for it, so it never waits for the quota.
    fn now(units: u32) -> Self {
        Self {
            units,
            background: false,
            bulk: false,
            wait: net::Wait::Short,
        }
    }

    fn later(units: u32) -> Self {
        Self {
            units,
            background: true,
            bulk: false,
            wait: net::Wait::Long,
        }
    }

    /// A request of a view load. The view shows a rate limit and tries again itself.
    fn view(units: u32) -> Self {
        Self {
            wait: net::Wait::Shown,
            ..Self::now(units)
        }
    }

    /// A request of a bulk action. The caller waits for `Gmail::bulk_wait` first. A rate
    /// limit ends it at once with `Limited`, so that the action can show the wait.
    fn bulk(units: u32) -> Self {
        Self {
            bulk: true,
            wait: net::Wait::Shown,
            ..Self::now(units)
        }
    }
}

pub struct Gmail {
    /// `None` in demo mode: each request fails and nothing goes to the network.
    auth: Option<Auth>,
    budget: Mutex<Budget>,
    /// The session ended. Background work that waits for the quota stops.
    stopped: AtomicBool,
}

impl Gmail {
    pub fn new(auth: Auth) -> Self {
        Self {
            auth: Some(auth),
            budget: Mutex::default(),
            stopped: AtomicBool::new(false),
        }
    }

    pub fn offline() -> Self {
        Self {
            auth: None,
            budget: Mutex::default(),
            stopped: AtomicBool::new(false),
        }
    }

    pub(crate) fn auth(&self) -> Result<&Auth> {
        self.auth.as_ref().context("Demo mode has no network")
    }

    /// The token for a request that costs `call`. Waits first when background work is
    /// over budget, or while a view loads. It reads the token after the wait, so that
    /// a long wait does not make it old.
    fn start(&self, call: Call, tally: &Tally) -> Result<String> {
        let auth = self.auth()?;
        loop {
            if call.background && self.stopped.load(Ordering::Relaxed) {
                anyhow::bail!("The session ended");
            }
            let wait = {
                let (mut budget, now) = (self.budget.lock().unwrap(), Instant::now());
                let wait = budget.reserve(now, call.units, call.background);
                if wait.is_none() && call.bulk {
                    budget.bulk_spent.push_back((now, call.units));
                }
                wait
            };
            match wait {
                Some(wait) => {
                    tally.budget(wait);
                    std::thread::sleep(wait);
                }
                None => return auth.access_token(),
            }
        }
    }

    /// `net::call` with the token of `start`. If Gmail refuses the token, the request
    /// goes one more time with a new token.
    fn send_request(
        &self,
        call: Call,
        repeatable: bool,
        tally: &Tally,
        mut attempt: impl FnMut(&str) -> Result<net::Reply>,
    ) -> Result<net::Reply> {
        let token = self.start(call, tally)?;
        let auth = self.auth()?;
        net::authorized(
            token.clone(),
            || auth.renew(&token),
            |token| net::call(repeatable, call.wait, tally, || attempt(token)),
        )
    }

    /// End the session: background work that waits for the quota sends no request.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// Background work waits until the result is dropped. A view load holds it.
    pub fn hold(self: &Arc<Self>) -> Hold {
        self.budget.lock().unwrap().held += 1;
        Hold(self.clone())
    }

    /// Background work waits until the result is dropped. A bulk action holds it.
    pub fn busy(self: &Arc<Self>) -> Busy {
        self.budget.lock().unwrap().bulks += 1;
        Busy(self.clone())
    }

    /// How long the next request of a bulk action must wait before it spends `units`.
    pub fn bulk_wait(&self, units: u32) -> Option<Duration> {
        self.budget.lock().unwrap().bulk_room(Instant::now(), units)
    }

    /// How long a view load must wait before it fetches threads that cost `units`.
    pub fn view_wait(&self, units: u32) -> Option<Duration> {
        self.budget.lock().unwrap().room(Instant::now(), units)
    }

    /// The quota units of a `threads.get`.
    pub fn thread_cost(full: bool) -> u32 {
        if full { THREAD_FULL } else { THREAD_METADATA }
    }

    fn get_with<T: DeserializeOwned>(
        &self,
        call: Call,
        path: &str,
        query: &[(&str, &str)],
        tally: &Tally,
    ) -> Result<T> {
        let reply = self.send_request(call, true, tally, |token| {
            let mut request = net::agent()
                .get(format!("{API}{path}"))
                .header("Authorization", format!("Bearer {token}"));
            for (key, value) in query {
                request = request.query(key, value);
            }
            net::reply(request.call())
        })?;
        Ok(serde_json::from_str(&reply.body)?)
    }

    fn get<T: DeserializeOwned>(
        &self,
        units: u32,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        self.get_with(Call::now(units), path, query, &Tally::default())
    }

    /// A post is not repeated after a server error, because Gmail may have done it.
    fn post<T: DeserializeOwned>(&self, units: u32, path: &str, body: Value) -> Result<T> {
        self.post_with(Call::now(units), path, body)
    }

    fn post_with<T: DeserializeOwned>(&self, call: Call, path: &str, body: Value) -> Result<T> {
        let tally = Tally::default();
        let reply = self.send_request(call, false, &tally, |token| {
            let request = net::agent()
                .post(format!("{API}{path}"))
                .header("Authorization", format!("Bearer {token}"));
            net::reply(request.send_json(&body))
        })?;
        // Gmail accepted the request, so an answer that does not parse is not a failure to hide.
        serde_json::from_str(&reply.body)
            .map_err(|error| net::Unsure(format!("unreadable answer: {error}")).into())
    }

    pub fn profile_email(&self) -> Result<String> {
        let profile: Value = self.get(1, "/profile", &[])?;
        Ok(profile["emailAddress"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    /// `users.getProfile`: the id of the current history record of the mailbox. Each
    /// change of the mailbox gives a new one. It waits for the quota as background work.
    pub fn history_id(&self) -> Result<String> {
        let call = Call::later(PROFILE_GET);
        let profile: Value = self.get_with(call, "/profile", &[], &Tally::default())?;
        Ok(profile["historyId"].as_str().unwrap_or_default().to_string())
    }

    /// `users.history.list`: the changes of the mailbox since the history id `start`, as
    /// a request of a view load. `None` when Gmail has no history from `start` on (HTTP
    /// 404), or when there are more than `HISTORY_PAGES` pages. Then a full sync is
    /// cheaper and correct.
    pub fn history(&self, start: &str, tally: &Tally) -> Result<Option<Changes>> {
        let mut out = Changes::default();
        let mut token: Option<String> = None;
        for _ in 0..HISTORY_PAGES {
            let mut query = vec![("startHistoryId", start), ("maxResults", HISTORY_PAGE)];
            query.extend(token.as_deref().map(|token| ("pageToken", token)));
            let page: Value = match self.get_with(Call::view(HISTORY_LIST), "/history", &query, tally) {
                Err(error) if error.is::<net::NotFound>() => return Ok(None),
                page => page?,
            };
            parse_history(&page, &mut out.changes);
            out.history_id = page["historyId"].as_str().unwrap_or_default().to_string();
            token = page["nextPageToken"].as_str().map(str::to_string);
            if token.is_none() {
                return Ok(Some(out));
            }
        }
        Ok(None)
    }

    /// The newest `size` threads of `source`, newest first, from the page `page` on, and
    /// the token of the page after them. Their data comes from `threads`.
    pub fn thread_refs(
        &self,
        source: &Source,
        size: usize,
        page: Option<&str>,
        tally: &Tally,
    ) -> Result<(Vec<ThreadRef>, Option<String>)> {
        let call = Call::view(THREADS_LIST);
        let size = size.to_string();
        let query = list_query(source, &size, page);
        let list: Value = self.get_with(call, "/threads", &query, tally)?;
        let next = list["nextPageToken"].as_str().map(str::to_string);
        Ok((parse_refs(&list), next))
    }

    /// One thread. With `full`, it has the bodies and costs three times as much quota.
    /// A thread that Gmail does not have (HTTP 404) gives `None`.
    pub fn thread(&self, id: &str, full: bool, tally: &Tally) -> Result<Option<Fetched>> {
        self.fetch(id, Call::now(Self::thread_cost(full)), full, tally)
    }

    /// One thread with its bodies, for the local mail store. It waits for the quota as
    /// background work does. While it waits, and before each try, it stops when
    /// `current` is false or the session ended. A thread that Gmail does not have
    /// (HTTP 404) gives `None`.
    pub fn thread_later(
        &self,
        id: &str,
        current: &(dyn Fn() -> bool + Sync),
        tally: &Tally,
    ) -> Result<Option<Fetched>> {
        let go_on = || self.go_on(current);
        self.reserve_later(THREAD_FULL, &go_on, tally)?;
        // The units are recorded, so the request does not wait for the quota again.
        let call = Call {
            wait: net::Wait::Long,
            ..Call::now(0)
        };
        let path = format!("{API}/threads/{id}");
        let reply = self.send_request(call, true, tally, |token| {
            go_on()?;
            net::reply(
                net::agent()
                    .get(&path)
                    .header("Authorization", format!("Bearer {token}"))
                    .query("format", "full")
                    .call(),
            )
        });
        let reply = match reply {
            Err(error) if error.is::<net::NotFound>() => return Ok(None),
            reply => reply?,
        };
        let raw: RawThread = serde_json::from_str(&reply.body)?;
        let history_id = raw.history_id.clone();
        Ok(parse_thread(raw).map(|thread| Fetched {
            thread,
            history_id,
            full: true,
        }))
    }

    /// Background work of the local mail store goes on: the session did not end, and
    /// `current` is true.
    fn go_on(&self, current: &(dyn Fn() -> bool + Sync)) -> Result<()> {
        anyhow::ensure!(!self.stopped.load(Ordering::Relaxed), "The session ended");
        anyhow::ensure!(current(), "The run stopped");
        Ok(())
    }

    /// Record `units` of background work. Wait first while a view loads or the budget is
    /// spent, and look at `go_on` again at least each `HOLD_POLL`.
    fn reserve_later(&self, units: u32, go_on: &dyn Fn() -> Result<()>, tally: &Tally) -> Result<()> {
        loop {
            go_on()?;
            let wait = self.budget.lock().unwrap().reserve(Instant::now(), units, true);
            let Some(wait) = wait else { return Ok(()) };
            let wait = wait.min(HOLD_POLL);
            tally.budget(wait);
            std::thread::sleep(wait);
        }
    }

    /// Several threads with their bodies in one batch request, for the local mail store.
    /// The budget counts each call. A call that failed in the batch (a rate limit, a
    /// server error, HTTP 401) goes again alone with the rules of `thread_later`. The
    /// result has the threads in the order of `ids`, up to the first error.
    pub fn threads_later(
        &self,
        ids: &[String],
        current: &(dyn Fn() -> bool + Sync),
        tally: &Tally,
    ) -> Result<Vec<(String, Result<Option<Fetched>>)>> {
        let go_on = || self.go_on(current);
        self.reserve_later(THREAD_FULL * ids.len() as u32, &go_on, tally)?;
        let call = Call {
            wait: net::Wait::Long,
            ..Call::now(0)
        };
        let body = batch_body(ids);
        let reply = self.send_request(call, true, tally, |token| {
            go_on()?;
            net::reply(
                net::agent()
                    .post(BATCH_URL)
                    .header("Authorization", format!("Bearer {token}"))
                    .header("Content-Type", format!("multipart/mixed; boundary={BATCH}"))
                    .send(body.as_str()),
            )
        })?;
        let mut out = Vec::new();
        for (id, result) in ids.iter().zip(batch_results(ids, &parse_batch(&reply.body))) {
            let result = result.unwrap_or_else(|| self.thread_later(id, current, tally));
            let failed = result.is_err();
            out.push((id.clone(), result));
            if failed {
                break;
            }
        }
        Ok(out)
    }

    /// One thread. A thread that Gmail does not have (HTTP 404) gives `None`. For
    /// example, a thread is gone when its only draft was sent or discarded after the list.
    fn fetch(&self, id: &str, call: Call, full: bool, tally: &Tally) -> Result<Option<Fetched>> {
        let path = format!("/threads/{id}");
        let raw: Result<RawThread> = if full {
            self.get_with(call, &path, &[("format", "full")], tally)
        } else {
            let mut query = vec![("format", "metadata")];
            query.extend(LIST_HEADERS.iter().map(|name| ("metadataHeaders", *name)));
            // For the paperclip of the list row.
            query.push(("metadataHeaders", "Content-Type"));
            self.get_with(call, &path, &query, tally)
        };
        let raw = match raw {
            Err(error) if error.is::<net::NotFound>() => return Ok(None),
            raw => raw?,
        };
        let history_id = raw.history_id.clone();
        Ok(parse_thread(raw).map(|thread| Fetched {
            thread,
            history_id,
            full,
        }))
    }

    /// Several threads of a view load at once. Each one is `(id, full)`. The workers
    /// stop at the first error, and when `current` is false. The result has the threads
    /// that arrived, and the first error.
    pub fn threads(
        &self,
        wanted: &[(&str, bool)],
        current: &(dyn Fn() -> bool + Sync),
        tally: &Tally,
    ) -> (Vec<Fetched>, Result<()>) {
        if wanted.is_empty() {
            return (Vec::new(), Ok(()));
        }
        let chunk_size = wanted.len().div_ceil(FETCH_THREADS);
        let results: Vec<(Vec<Fetched>, Result<()>)> = std::thread::scope(|scope| {
            let workers: Vec<_> = wanted
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        let mut fetched = Vec::new();
                        for (id, full) in chunk.iter().take_while(|_| current()) {
                            let call = Call::view(Self::thread_cost(*full));
                            match self.fetch(id, call, *full, tally) {
                                Ok(thread) => fetched.extend(thread),
                                Err(error) => return (fetched, Err(error)),
                            }
                        }
                        (fetched, Ok(()))
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().expect("fetch worker panicked"))
                .collect()
        });
        let mut fetched = Vec::new();
        let mut result = Ok(());
        for (threads, outcome) in results {
            fetched.extend(threads);
            if result.is_ok() {
                result = outcome;
            }
        }
        (fetched, result)
    }

    /// One message with its body, for Jev. It can wait for the quota.
    pub fn message(&self, id: &str) -> Result<Message> {
        let raw: RawMessage = self.get_with(
            Call::later(MESSAGE_FULL),
            &format!("/messages/{id}"),
            &[("format", "full")],
            &Tally::default(),
        )?;
        Ok(parse_message(raw))
    }

    /// The decoded bytes of one attachment of the message `message_id`. Bytes
    /// that came with the message cost nothing. Else it is one
    /// `messages.attachments.get`, which the user waits for.
    pub fn attachment(&self, message_id: &str, attachment: &Attachment) -> Result<Vec<u8>> {
        let id = match &attachment.body {
            AttachmentBody::Data(bytes) => return Ok(bytes.clone()),
            AttachmentBody::Id(id) => id,
        };
        let body: PartBody = self.get(
            ATTACHMENT_GET,
            &format!("/messages/{message_id}/attachments/{id}"),
            &[],
        )?;
        body.data
            .as_deref()
            .and_then(decode_data)
            .context("attachment without data")
    }

    /// All labels of the account. Creates the `required` labels that do not exist.
    pub fn labels(&self, required: &[String]) -> Result<Vec<Label>> {
        let list: Value = self.get(1, "/labels", &[])?;
        let mut labels: Vec<Label> = list["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_label)
            .collect();
        for name in required {
            if !labels.iter().any(|label| &label.name == name) {
                labels.push(self.create_label(name, None)?);
            }
        }
        Ok(labels)
    }

    /// `labels.create`. A label that shows in the label list and in the message list,
    /// as Gmail web makes it. `color` is a background and a text color of the palette.
    pub fn create_label(&self, name: &str, color: Option<(&str, &str)>) -> Result<Label> {
        let mut body = json!({
            "name": name,
            "labelListVisibility": "labelShow",
            "messageListVisibility": "show",
        });
        if let Some((background, text)) = color {
            body["color"] = json!({ "backgroundColor": background, "textColor": text });
        }
        let created: Value = self.post(LABELS_CREATE, "/labels", body)?;
        parse_label(&created).context("label without id")
    }

    /// `labels.patch`: a new name, and a new color if `color` is set.
    pub fn rename_label(&self, id: &str, name: &str, color: Option<(&str, &str)>) -> Result<Label> {
        let mut body = json!({ "name": name });
        if let Some((background, text)) = color {
            body["color"] = json!({ "backgroundColor": background, "textColor": text });
        }
        let reply = self.patch_or_delete(LABELS_PATCH, &format!("/labels/{id}"), Some(body))?;
        let changed: Value = serde_json::from_str(&reply)
            .map_err(|error| net::Unsure(format!("unreadable answer: {error}")))?;
        parse_label(&changed).context("label without id")
    }

    /// `labels.delete`. Gmail removes the label from each message, and the messages
    /// stay. A label that is not there now is deleted already.
    pub fn delete_label(&self, id: &str) -> Result<()> {
        match self.patch_or_delete(LABELS_DELETE, &format!("/labels/{id}"), None) {
            Err(error) if error.to_string().starts_with("HTTP 404") => Ok(()),
            result => result.map(drop),
        }
    }

    /// `settings.filters.list`. It accepts `gmail.modify`.
    pub fn filters(&self) -> Result<Vec<Filter>> {
        let list: Value = self.get(FILTERS_LIST, "/settings/filters", &[])?;
        Ok(parse_filters(&list))
    }

    /// `messages.list` of one label, without spam and trash: the ids only.
    pub fn messages_with_label(&self, label: &str, max: usize) -> Result<Vec<String>> {
        let max = max.to_string();
        let query = [("labelIds", label), ("maxResults", max.as_str())];
        let list: Value = self.get(MESSAGES_LIST, "/messages", &query)?;
        Ok(list["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().map(str::to_string))
            .collect())
    }

    /// `messages.insert`: put a message into the mailbox. It sends nothing.
    pub fn insert_message(&self, raw: &str, labels: &[String]) -> Result<String> {
        let body = json!({ "raw": URL_SAFE.encode(raw), "labelIds": labels });
        let inserted: Value = self.post(MESSAGE_INSERT, "/messages", body)?;
        inserted["id"]
            .as_str()
            .map(str::to_string)
            .context("message without id")
    }

    /// `messages.trash`: move one message to the trash. It deletes nothing.
    pub fn trash_message(&self, id: &str) -> Result<()> {
        let _: Value = self.post(MESSAGE_TRASH, &format!("/messages/{id}/trash"), json!({}))?;
        Ok(())
    }

    /// `settings.filters.create`. It needs `gmail.settings.basic`.
    pub fn create_filter(&self, filter: &Filter) -> Result<Filter> {
        self.post(FILTERS_CREATE, "/settings/filters", serde_json::to_value(filter)?)
    }

    /// A `PATCH` with the JSON `body`, or a `DELETE` without a body. It is not
    /// repeated after a server error, because Gmail may have done it. The result is
    /// the body of the answer.
    fn patch_or_delete(&self, units: u32, path: &str, body: Option<Value>) -> Result<String> {
        let (call, tally) = (Call::now(units), Tally::default());
        let reply = self.send_request(call, false, &tally, |token| {
            let (url, auth) = (format!("{API}{path}"), format!("Bearer {token}"));
            net::reply(match &body {
                Some(body) => net::agent()
                    .patch(url)
                    .header("Authorization", auth)
                    .send_json(body),
                None => net::agent().delete(url).header("Authorization", auth).call(),
            })
        })?;
        Ok(reply.body)
    }

    pub fn modify_thread(&self, id: &str, add: &[String], remove: &[String]) -> Result<()> {
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        let op = Op::Labels {
            add: add.to_vec(),
            remove: remove.to_vec(),
        };
        self.change_thread(id, &[op])
    }

    /// Send the requests of `ops` in their order. It stops at the first that fails.
    pub fn change_thread(&self, thread_id: &str, ops: &[Op]) -> Result<()> {
        for op in ops {
            let (units, path, body) = op.request(thread_id);
            let _: Value = self.post(units, &path, body)?;
        }
        Ok(())
    }

    /// Send the requests of `ops` for one thread of a bulk action, in their order. It
    /// stops at the first that fails. A rate limit fails with `net::Limited`, and Gmail
    /// did not do that request.
    pub fn change_bulk(&self, thread_id: &str, ops: &[Op]) -> Result<()> {
        for op in ops {
            let (units, path, body) = op.request(thread_id);
            let _: Value = self.post_with(Call::bulk(units), &path, body)?;
        }
        Ok(())
    }

    /// The send-as addresses, with their signatures.
    pub fn aliases(&self) -> Result<Vec<Alias>> {
        let send_as: Value = self.get(1, "/settings/sendAs", &[])?;
        Ok(parse_aliases(&send_as))
    }

    /// The To, Cc and Bcc headers of sent mail. Without `after`, they are those of the
    /// newest messages. With `after` (Unix seconds), they are those of the mail sent
    /// since then. It reads them slowly and can wait for the quota.
    pub fn sent_recipients(&self, after: Option<u64>) -> Result<Sent> {
        let query = after.map(|seconds| format!("after:{seconds}"));
        let (size, pages) = match query {
            Some(_) => (REFRESH_PAGE, REFRESH_PAGES),
            None => ("200", 1),
        };
        let (ids, complete) = list_pages(
            |token| {
                let mut params = vec![("labelIds", "SENT"), ("maxResults", size)];
                params.extend(query.as_deref().map(|q| ("q", q)));
                params.extend(token.map(|token| ("pageToken", token)));
                self.get_with(
                    Call::later(MESSAGES_LIST),
                    "/messages",
                    &params,
                    &Tally::default(),
                )
            },
            pages,
        )?;
        let (after, limit) = sent_plan(after, complete);
        // One request at a time, so that the inbox load keeps its quota.
        read_sent(ids, after, limit, |id| {
            let started = Instant::now();
            let raw: RawMessage = self.get_with(
                Call::later(MESSAGE_METADATA),
                &format!("/messages/{id}"),
                &[
                    ("format", "metadata"),
                    ("metadataHeaders", "To"),
                    ("metadataHeaders", "Cc"),
                    ("metadataHeaders", "Bcc"),
                ],
                &Tally::default(),
            )?;
            let sent = raw.internal_date.parse().unwrap_or_default();
            let headers = raw
                .payload
                .headers
                .into_iter()
                .filter(|h| {
                    ["To", "Cc", "Bcc"]
                        .iter()
                        .any(|name| h.name.eq_ignore_ascii_case(name))
                })
                .map(|h| h.value)
                .collect();
            std::thread::sleep(SENT_GET_INTERVAL.saturating_sub(started.elapsed()));
            Ok((headers, sent))
        })
    }

    /// Send the draft. A message with files or images goes as a multipart
    /// upload: a JSON part with the thread id, and the message as bytes. So
    /// the message is not in base64 a second time, as in the `raw` field.
    pub fn send(&self, draft: &Draft, thread_id: Option<&str>) -> Result<()> {
        let metadata = match thread_id {
            Some(thread_id) => json!({ "threadId": thread_id }),
            None => json!({}),
        };
        let sent = self.write_message(Call::now(SEND), false, "/messages/send", metadata, None, draft);
        sent.map(|_| ()).map_err(may_have_sent)
    }

    /// Post or put `draft` to `path`, with the JSON `metadata`. Without files, the
    /// message goes as base64 in the `raw` field of `metadata`, or of its member
    /// `member`. With files, it goes as a multipart upload. It is not repeated after a
    /// server error, because Gmail may have done it.
    fn write_message(
        &self,
        call: Call,
        put: bool,
        path: &str,
        mut metadata: Value,
        member: Option<&str>,
        draft: &Draft,
    ) -> Result<Value> {
        if draft.files.is_empty() && draft.inline.is_empty() {
            let raw = json!(URL_SAFE.encode(draft.rfc822()));
            match member {
                Some(member) => metadata[member]["raw"] = raw,
                None => metadata["raw"] = raw,
            }
            let tally = Tally::default();
            let reply = self.send_request(call, false, &tally, |token| {
                let url = format!("{API}{path}");
                let request = if put { net::agent().put(url) } else { net::agent().post(url) };
                let request = request.header("Authorization", format!("Bearer {token}"));
                net::reply(request.send_json(&metadata))
            })?;
            return serde_json::from_str(&reply.body)
                .map_err(|error| net::Unsure(format!("unreadable answer: {error}")).into());
        }
        let mut body = format!(
            "--{UPLOAD}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n\
             --{UPLOAD}\r\nContent-Type: message/rfc822\r\n\r\n"
        );
        let start = body.len();
        draft.write(&mut body);
        let size = body.len() - start;
        if size > MAX_MESSAGE {
            anyhow::bail!(
                "The message has {}. Gmail sends at most {} with its attachments",
                attachments::size(size as u64),
                attachments::size(MAX_MESSAGE as u64)
            );
        }
        body.push_str(&format!("\r\n--{UPLOAD}--\r\n"));
        self.upload(call, put, path, body.into_bytes())
    }

    /// A multipart upload (`uploadType=multipart`). It is one request, so it is
    /// not repeated after a server error, as `post`.
    fn upload<T: DeserializeOwned>(&self, call: Call, put: bool, path: &str, body: Vec<u8>) -> Result<T> {
        let tally = Tally::default();
        let reply = self.send_request(call, false, &tally, |token| {
            let url = format!("{UPLOAD_API}{path}");
            let request = if put { net::agent().put(url) } else { net::agent().post(url) };
            let request = request
                .query("uploadType", "multipart")
                .header("Authorization", format!("Bearer {token}"))
                .header(
                    "Content-Type",
                    format!("multipart/related; boundary=\"{UPLOAD}\""),
                )
                .config()
                .timeout_global(Some(UPLOAD_TIMEOUT))
                .build();
            net::reply(request.send(&body[..]))
        })?;
        serde_json::from_str(&reply.body)
            .map_err(|error| net::Unsure(format!("unreadable answer: {error}")).into())
    }
}

/// The text of a send that Gmail may have done.
fn may_have_sent(error: anyhow::Error) -> anyhow::Error {
    match error.downcast::<net::Unsure>() {
        Ok(net::Unsure(cause)) => net::Unsure(format!(
            "Gmail may have sent the message. Check the Sent folder before you send it again ({cause})"
        ))
        .into(),
        Err(error) => error,
    }
}

/// Parse a message as Gmail does after a send, with the parts that it
/// gives in `format=full`. The tests of the MIME builder use it, and demo
/// mode reads the drafts that it keeps with it.
pub fn parse_rfc822(raw: &str) -> Message {
    fn read(raw: &str, id: String) -> Part {
        let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw, ""));
        let head = head.replace("\r\n ", " ");
        let headers: Vec<Header> = head
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| Header {
                name: name.trim().into(),
                value: value.trim().into(),
            })
            .collect();
        let mut out = Part {
            part_id: id.clone(),
            headers,
            ..Default::default()
        };
        let content_type = out.header("Content-Type").to_string();
        out.mime_type = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if out.mime_type.starts_with("multipart/") {
            let boundary = content_type
                .split("boundary=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("a boundary");
            let delimiter = format!("\r\n--{boundary}");
            let body = format!("\r\n{body}");
            for (index, chunk) in body.split(&delimiter).skip(1).enumerate() {
                if chunk.starts_with("--") {
                    break;
                }
                let chunk = chunk.strip_prefix("\r\n").expect("a line break");
                let child = if id.is_empty() {
                    index.to_string()
                } else {
                    format!("{id}.{index}")
                };
                out.parts.push(read(chunk, child));
            }
        } else {
            let bytes = STANDARD
                .decode(body.replace("\r\n", ""))
                .expect("base64 content");
            out.body = PartBody {
                data: Some(URL_SAFE.encode(&bytes)),
                attachment_id: None,
                size: bytes.len() as u64,
            };
        }
        out
    }
    parse_message(RawMessage {
        id: "m".into(),
        label_ids: Vec::new(),
        snippet: String::new(),
        internal_date: "0".into(),
        payload: read(raw, String::new()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(text: &str) -> String {
        URL_SAFE.encode(text)
    }

    fn thread_json() -> Value {
        json!({
            "id": "t1",
            "messages": [{
                "id": "m1",
                "threadId": "t1",
                "labelIds": ["INBOX", "UNREAD"],
                "snippet": "Can you sign &amp; return it? It&#39;s due Friday",
                "internalDate": "1700000000000",
                "payload": {
                    "mimeType": "multipart/alternative",
                    "headers": [
                        {"name": "From", "value": "\"Lee, Ann\" <ann@example.com>"},
                        {"name": "To", "value": "me@example.com"},
                        {"name": "subject", "value": "Contract"},
                        {"name": "Message-ID", "value": "<abc@example.com>"}
                    ],
                    "body": {"size": 0},
                    "parts": [
                        {"mimeType": "text/plain", "body": {"data": b64("Can you sign it?\n")}},
                        {"mimeType": "text/html", "body": {"data": b64("<p>Can you sign it?</p>")}}
                    ]
                }
            }]
        })
    }

    #[test]
    fn builds_and_reads_a_batch_of_threads() {
        let ids = vec!["t1".to_string(), "t2".to_string(), "t3".to_string(), "t4".to_string()];
        let body = batch_body(&ids[..2]);
        assert_eq!(
            body,
            "--=_fax_batch_-\r\nContent-Type: application/http\r\nContent-ID: <0>\r\n\r\n\
             GET /gmail/v1/users/me/threads/t1?format=full\r\n\r\n\
             --=_fax_batch_-\r\nContent-Type: application/http\r\nContent-ID: <1>\r\n\r\n\
             GET /gmail/v1/users/me/threads/t2?format=full\r\n\r\n\
             --=_fax_batch_---\r\n"
        );
        // Gmail answers in another order. The third call has a rate limit, and the
        // fourth has no answer.
        let thread = json!({"id": "t1", "historyId": "77", "messages": [{
            "id": "m1", "threadId": "t1", "labelIds": ["INBOX"], "internalDate": "1",
            "payload": {"mimeType": "text/plain", "headers": [], "body": {"data": b64("Hello")}}
        }]});
        let response = format!(
            "--batch_abc\r\nContent-Type: application/http\r\nContent-ID: <response-1>\r\n\r\n\
             HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{{\"error\": {{\"code\": 404}}}}\r\n\
             --batch_abc\r\nContent-Type: application/http\r\nContent-ID: <response-0>\r\n\r\n\
             HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{thread}\r\n\
             --batch_abc\r\nContent-Type: application/http\r\nContent-ID: <response-2>\r\n\r\n\
             HTTP/1.1 429 Too Many Requests\r\n\r\n{{}}\r\n\
             --batch_abc--\r\n"
        );
        let answers = parse_batch(&response);
        let statuses: Vec<(usize, u16)> = answers.iter().map(|(at, status, _)| (*at, *status)).collect();
        assert_eq!(statuses, [(1, 404), (0, 200), (2, 429)]);
        let results = batch_results(&ids, &answers);
        let first = results[0].as_ref().unwrap().as_ref().unwrap().as_ref().unwrap();
        assert_eq!((first.thread.id.as_str(), first.history_id.as_str(), first.full), ("t1", "77", true));
        assert_eq!(first.thread.messages[0].body, "Hello");
        assert!(matches!(results[1], Some(Ok(None))), "Gmail no longer has it");
        assert!(results[2].is_none() && results[3].is_none(), "they go again alone");
    }

    #[test]
    fn a_batch_counts_each_call_and_waits_as_background_work() {
        let gmail = Arc::new(Gmail::offline());
        let ids: Vec<String> = (0..BATCH_THREADS).map(|n| format!("t{n}")).collect();
        // Demo mode has no network, so the request fails after the quota was counted.
        assert!(gmail.threads_later(&ids, &|| true, &Tally::default()).is_err());
        let spent: u32 = gmail.budget.lock().unwrap().spent.iter().map(|(_, units)| units).sum();
        assert_eq!(spent, THREAD_FULL * BATCH_THREADS as u32);
        // While a view loads, or after the end of the run, it sends nothing.
        let hold = gmail.hold();
        let error = gmail.threads_later(&ids, &|| false, &Tally::default()).map(|_| ()).unwrap_err();
        assert_eq!(error.to_string(), "The run stopped");
        drop(hold);
        gmail.stop();
        let error = gmail.threads_later(&ids, &|| true, &Tally::default()).map(|_| ()).unwrap_err();
        assert_eq!(error.to_string(), "The session ended");
    }

    #[test]
    fn parses_the_records_of_the_history() {
        let page = json!({
            "history": [
                {"id": "11", "messages": [{"id": "m1", "threadId": "t1"}],
                 "messagesAdded": [{"message": {"id": "m1", "threadId": "t1", "labelIds": ["INBOX"]}}]},
                {"id": "12", "labelsAdded": [{"message": {"id": "m1", "threadId": "t1"}, "labelIds": ["STARRED"]}],
                 "labelsRemoved": [{"message": {"id": "m1", "threadId": "t1"}, "labelIds": ["UNREAD", "INBOX"]}]},
                {"id": "13", "messagesDeleted": [{"message": {"id": "m0", "threadId": "t0"}}]},
                {"id": "14", "labelsAdded": [{"message": {"id": "m2"}, "labelIds": ["X"]}]}
            ],
            "historyId": "15"
        });
        let mut changes = Vec::new();
        parse_history(&page, &mut changes);
        let change = |id: &str, thread: &str, message: &str, kind: Kind| Change {
            id: id.into(),
            thread: thread.into(),
            message: message.into(),
            kind,
        };
        let labels = |add: &[&str], remove: &[&str]| Kind::Labels {
            add: add.iter().map(|l| l.to_string()).collect(),
            remove: remove.iter().map(|l| l.to_string()).collect(),
        };
        // The list of all changed messages is left out. A message without a thread id
        // is left out.
        assert_eq!(
            changes,
            [
                change("11", "t1", "m1", Kind::Added),
                change("12", "t1", "m1", labels(&["STARRED"], &[])),
                change("12", "t1", "m1", labels(&[], &["UNREAD", "INBOX"])),
                change("13", "t0", "m0", Kind::Deleted),
            ]
        );
    }

    #[test]
    fn parses_a_thread() {
        let thread = parse_thread(serde_json::from_value(thread_json()).unwrap()).unwrap();
        let message = thread.last();
        assert_eq!(message.from_name, "Lee, Ann");
        assert_eq!(message.from_email, "ann@example.com");
        assert_eq!(message.subject, "Contract");
        assert_eq!(message.body, "Can you sign it?");
        assert_eq!(message.html.as_deref(), Some("<p>Can you sign it?</p>"));
        assert_eq!(message.snippet, "Can you sign & return it? It's due Friday");
        assert_eq!(message.date, 1_700_000_000_000);
        assert!(thread.unread());
        assert!(thread.has_label("INBOX"));
    }

    #[test]
    fn falls_back_to_html_body() {
        let html = "<table><tr><td><h1>Weekly digest</h1></td></tr>\
                    <tr><td><p>Three new posts.</p><br><br><br><p>Unsubscribe</p></td></tr></table>";
        let part = Part {
            mime_type: "text/html".into(),
            body: PartBody {
                data: Some(b64(html)),
                ..Default::default()
            },
            ..Default::default()
        };
        let text = part.text();
        assert!(text.contains("Weekly digest"), "{text}");
        assert!(text.contains("Three new posts."), "{text}");
        assert!(!text.contains("\n\n\n"), "{text}");
        assert!(!text.contains('<'), "{text}");
    }

    #[test]
    fn parses_labels() {
        let colored = json!({
            "id": "Label_7",
            "name": "To Do",
            "type": "user",
            "color": {"backgroundColor": "#ffad46", "textColor": "#ffffff"}
        });
        assert_eq!(
            parse_label(&colored),
            Some(Label {
                id: "Label_7".into(),
                name: "To Do".into(),
                user: true,
                color: Some("#ffad46".into()),
            })
        );
        let system = parse_label(&json!({"id": "INBOX", "name": "INBOX", "type": "system"}));
        assert_eq!(
            system.map(|label| (label.user, label.color)),
            Some((false, None))
        );
        assert_eq!(parse_label(&json!({"name": "no id"})), None);
    }

    #[test]
    fn parses_the_filters_of_an_account() {
        assert!(parse_filters(&json!({})).is_empty());
        let filters = parse_filters(&json!({"filter": [
            {"id": "ANe1", "criteria": {"from": "ann@example.com"}, "action": {"removeLabelIds": ["INBOX"]}},
            {"id": "ANe2", "criteria": {"size": "not a number"}}
        ]}));
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].criteria.from.as_deref(), Some("ann@example.com"));
        assert_eq!(filters[0].action.remove_label_ids, ["INBOX"]);
    }

    #[test]
    fn parses_addresses() {
        assert_eq!(
            parse_address("Ann Lee <ann@example.com>"),
            ("Ann Lee".into(), "ann@example.com".into())
        );
        assert_eq!(
            parse_address("ann@example.com"),
            (String::new(), "ann@example.com".into())
        );
    }

    fn draft<'a>(to: &'a [String], body: &'a str) -> Draft<'a> {
        Draft {
            from: None,
            reply_address: None,
            marker: None,
            to,
            cc: &[],
            bcc: &[],
            subject: "Hi",
            body,
            html: None,
            reply_to: None,
            inline: &[],
            files: &[],
        }
    }

    #[test]
    fn builds_a_threaded_reply() {
        let thread = parse_thread(serde_json::from_value(thread_json()).unwrap()).unwrap();
        let to = ["ann@example.com\r\nBcc: evil@example.com".to_string()];
        let draft = Draft {
            subject: "Re: Contract ✓",
            reply_to: Some(thread.last()),
            ..draft(&to, "Signed. Grüße")
        };
        let raw = draft.rfc822();
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("To: ann@example.com  Bcc: evil@example.com\r\n"));
        assert!(headers.contains("In-Reply-To: <abc@example.com>\r\n"));
        assert!(headers.contains("References: <abc@example.com>\r\n"));
        assert!(headers.contains("Subject: =?UTF-8?B?"));
        assert!(headers.contains("Content-Type: text/plain; charset=UTF-8\r\n"));
        assert!(!headers.contains("Cc:") && !headers.contains("\r\nBcc:"));
        assert_eq!(
            STANDARD.decode(body.trim()).unwrap(),
            "Signed. Grüße".as_bytes()
        );
    }

    #[test]
    fn keeps_the_plain_message_unchanged() {
        let to = ["ann@example.com".to_string()];
        assert_eq!(
            draft(&to, "Hello").rfc822(),
            "To: ann@example.com\r\nSubject: Hi\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\r\nSGVsbG8=\r\n"
        );
    }

    #[test]
    fn builds_a_multipart_message() {
        let to = [
            "Ann Lee <ann@example.com>".to_string(),
            "bob@example.com".to_string(),
        ];
        let draft = Draft {
            html: Some("<p>Hällo</p>"),
            ..draft(&to, "Hällo")
        };
        let raw = draft.rfc822();
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("To: Ann Lee <ann@example.com>, bob@example.com\r\n"));
        assert!(headers.ends_with(&format!(
            "Content-Type: multipart/alternative; boundary=\"{}\"",
            mime::ALTERNATIVE
        )));
        let parts: Vec<&str> = body.split(&format!("--{}", mime::ALTERNATIVE)).collect();
        assert_eq!(parts.len(), 4, "{body}");
        assert!(parts[3].starts_with("--"));
        let decode = |part: &str| {
            let (headers, text) = part.trim().split_once("\r\n\r\n").unwrap();
            let text = text.replace("\r\n", "");
            (
                headers.to_string(),
                String::from_utf8(STANDARD.decode(text).unwrap()).unwrap(),
            )
        };
        let (plain_headers, plain) = decode(parts[1]);
        let (html_headers, html) = decode(parts[2]);
        assert!(plain_headers.starts_with("Content-Type: text/plain; charset=UTF-8"));
        assert!(html_headers.starts_with("Content-Type: text/html; charset=UTF-8"));
        assert!(plain_headers.contains("Content-Transfer-Encoding: base64"));
        assert!(html_headers.contains("Content-Transfer-Encoding: base64"));
        assert_eq!((plain.as_str(), html.as_str()), ("Hällo", "<p>Hällo</p>"));
    }

    #[test]
    fn writes_cc_and_bcc_only_when_set() {
        let to = ["ann@example.com".to_string()];
        let cc = [
            "bob@example.com".to_string(),
            "Cy <cy@example.com>".to_string(),
        ];
        let bcc = ["dee@example.com".to_string()];
        let raw = Draft {
            cc: &cc,
            bcc: &bcc,
            ..draft(&to, "Hi")
        }
        .rfc822();
        assert!(raw.contains("\r\nCc: bob@example.com, Cy <cy@example.com>\r\n"));
        assert!(raw.contains("\r\nBcc: dee@example.com\r\n"));
        let raw = draft(&to, "Hi").rfc822();
        assert!(!raw.contains("Cc:") && !raw.contains("Bcc:"));
    }

    #[test]
    fn blocks_header_injection_in_cc() {
        let to = ["ann@example.com".to_string()];
        let cc = ["bob@example.com\r\nBcc: evil@example.com".to_string()];
        let raw = Draft {
            cc: &cc,
            ..draft(&to, "Hi")
        }
        .rfc822();
        let (headers, _) = raw.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("\r\nCc: bob@example.com  Bcc: evil@example.com\r\n"));
        assert!(!headers.contains("\r\nBcc:"));
    }

    fn signature(send_as: &Value) -> Option<String> {
        default_alias(&parse_aliases(send_as)).and_then(|alias| alias.signature.clone())
    }

    #[test]
    fn picks_the_default_signature() {
        let send_as = json!({"sendAs": [
            {"sendAsEmail": "a@example.com", "isPrimary": true, "signature": "<b>Primary</b>"},
            {"sendAsEmail": "b@example.com", "isDefault": true, "signature": "<i>Default</i>"},
        ]});
        assert_eq!(signature(&send_as).as_deref(), Some("<i>Default</i>"));
    }

    #[test]
    fn falls_back_to_the_primary_signature() {
        let send_as = json!({"sendAs": [
            {"sendAsEmail": "b@example.com", "signature": "<i>Alias</i>"},
            {"sendAsEmail": "a@example.com", "isPrimary": true, "signature": "<b>Primary</b>"},
        ]});
        assert_eq!(signature(&send_as).as_deref(), Some("<b>Primary</b>"));
    }

    #[test]
    fn treats_an_empty_signature_as_none() {
        let empty = json!({"sendAs": [
            {"sendAsEmail": "a@example.com", "isDefault": true, "isPrimary": true, "signature": ""},
        ]});
        assert_eq!(signature(&empty), None);
        let missing = json!({"sendAs": [{"sendAsEmail": "a@example.com", "isDefault": true}]});
        assert_eq!(signature(&missing), None);
        assert_eq!(signature(&json!({})), None);
    }

    #[test]
    fn reads_the_aliases_that_can_send() {
        let send_as = json!({"sendAs": [
            {"sendAsEmail": "me@example.com", "displayName": "Ann\nLee", "isPrimary": true,
             "verificationStatus": "accepted"},
            {"sendAsEmail": "team@example.com", "displayName": "Team", "isDefault": true,
             "replyToAddress": "help@example.com", "signature": "<p>Team</p>"},
            {"sendAsEmail": "new@example.com", "verificationStatus": "pending"},
            {"sendAsEmail": "not an address"},
            {"sendAsEmail": "odd@example.com", "replyToAddress": "x\r\nBcc: evil@example.com"},
        ]});
        let aliases = parse_aliases(&send_as);
        let emails: Vec<_> = aliases.iter().map(|a| a.email.as_str()).collect();
        assert_eq!(emails, ["me@example.com", "team@example.com", "odd@example.com"]);
        assert_eq!(aliases[0].name, "Ann Lee");
        assert_eq!(aliases[1].reply_to.as_deref(), Some("help@example.com"));
        assert_eq!(aliases[2].reply_to, None);
        assert_eq!(default_alias(&aliases).unwrap().email, "team@example.com");
        let primary = primary_alias(&aliases).unwrap();
        assert_eq!((primary.name.as_str(), primary.email.as_str()), ("Ann Lee", "me@example.com"));
        assert!(parse_aliases(&json!({})).is_empty());
    }

    #[test]
    fn writes_from_and_reply_to_on_one_line() {
        let from = crate::compose::address(&crate::compose::Recipient {
            name: "Ann \"A, B\" Lée\r\nBcc: evil@example.com".into(),
            email: "team@example.com".into(),
        });
        let to = ["bob@example.com".to_string()];
        let raw = Draft {
            from: Some(&from),
            reply_address: Some("help@example.com\r\nBcc: evil@example.com"),
            ..draft(&to, "Hi")
        }
        .rfc822();
        let (headers, _) = raw.split_once("\r\n\r\n").unwrap();
        assert!(
            headers.starts_with(
                "From: \"Ann \\\"A, B\\\" Lée  Bcc: evil@example.com\" <team@example.com>\r\n\
                 Reply-To: help@example.com  Bcc: evil@example.com\r\n"
            ),
            "{headers}"
        );
        assert!(!headers.contains("\r\nBcc:"));
        let (_, parsed) = parse_address(headers.lines().next().unwrap().strip_prefix("From: ").unwrap());
        assert_eq!(parsed, "team@example.com");
    }

    #[test]
    fn gives_no_name_when_the_primary_address_has_none() {
        let name = |send_as: Value| {
            primary_alias(&parse_aliases(&send_as)).map(|a| a.name.clone()).unwrap_or_default()
        };
        assert_eq!(name(json!({"sendAs": [{"sendAsEmail": "a@example.com", "isPrimary": true, "displayName": "  "}]})), "");
        assert_eq!(name(json!({"sendAs": [{"sendAsEmail": "a@example.com", "isPrimary": true}]})), "");
        assert_eq!(name(json!({"sendAs": [{"sendAsEmail": "b@example.com", "displayName": "Alias"}]})), "");
    }

    /// A `threads.get` answer with `format=metadata`: no body, no parts.
    fn metadata_json() -> Value {
        json!({
            "id": "t1",
            "historyId": "9001",
            "messages": [{
                "id": "m1",
                "threadId": "t1",
                "labelIds": ["INBOX", "UNREAD"],
                "snippet": "Can you sign &amp; return it?",
                "historyId": "9001",
                "internalDate": "1700000000000",
                "payload": {
                    "partId": "",
                    "mimeType": "multipart/alternative",
                    "filename": "",
                    "headers": [
                        {"name": "From", "value": "\"Lee, Ann\" <ann@example.com>"},
                        {"name": "To", "value": "me@example.com"},
                        {"name": "Cc", "value": "Bob <bob@example.com>"},
                        {"name": "Subject", "value": "Contract"},
                        {"name": "Message-ID", "value": "<abc@example.com>"},
                        {"name": "References", "value": "<old@example.com>"},
                        {"name": "Reply-To", "value": "team@example.com"}
                    ]
                },
                "sizeEstimate": 4096
            }]
        })
    }

    #[test]
    fn asks_for_the_headers_of_a_reply() {
        for name in ["To", "Cc", "Reply-To", "Message-ID", "References"] {
            assert!(LIST_HEADERS.contains(&name), "{name}");
        }
    }

    #[test]
    fn parses_a_metadata_thread() {
        let raw: RawThread = serde_json::from_value(metadata_json()).unwrap();
        assert_eq!(raw.history_id, "9001");
        let thread = parse_thread(raw).unwrap();
        let message = thread.last();
        assert_eq!(message.from_name, "Lee, Ann");
        assert_eq!(message.from_email, "ann@example.com");
        assert_eq!(message.subject, "Contract");
        assert_eq!(message.to, "me@example.com");
        assert_eq!(message.rfc_id, "<abc@example.com>");
        assert_eq!(message.references, "<old@example.com>");
        assert_eq!(message.reply_to, "team@example.com");
        assert_eq!(message.cc, "Bob <bob@example.com>");
        assert_eq!(message.snippet, "Can you sign & return it?");
        assert_eq!(message.date, 1_700_000_000_000);
        assert!(message.unread);
        assert!(thread.has_label("INBOX"));
        assert_eq!((message.body.as_str(), message.html.as_deref()), ("", None));
    }

    #[test]
    fn parses_the_thread_list() {
        let list = json!({
            "threads": [
                {"id": "t1", "snippet": "Hi", "historyId": "9001"},
                {"id": "t2", "historyId": "77"},
                {"snippet": "no id"}
            ],
            "resultSizeEstimate": 3
        });
        let refs = parse_refs(&list);
        assert_eq!(
            refs,
            [
                ThreadRef {
                    id: "t1".into(),
                    history_id: "9001".into()
                },
                ThreadRef {
                    id: "t2".into(),
                    history_id: "77".into()
                }
            ]
        );
        assert!(parse_refs(&json!({"resultSizeEstimate": 0})).is_empty());
    }

    fn reference(id: &str, history_id: &str) -> ThreadRef {
        ThreadRef {
            id: id.into(),
            history_id: history_id.into(),
        }
    }

    fn dated(id: &str, date: i64, body: &str) -> Thread {
        let mut thread = parse_thread(serde_json::from_value(thread_json()).unwrap()).unwrap();
        thread.id = id.into();
        thread.messages[0].date = date;
        thread.messages[0].body = body.into();
        thread
    }

    #[test]
    fn finds_the_threads_that_changed() {
        let listed = [
            reference("same", "1"),
            reference("edited", "3"),
            reference("new", "4"),
        ];
        let have = HashMap::from([
            ("same".to_string(), "1".to_string()),
            ("edited".to_string(), "2".to_string()),
            ("gone".to_string(), "9".to_string()),
        ]);
        let ids: Vec<&str> = changed(&listed, &have)
            .into_iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["edited", "new"]);
        assert!(changed(&listed[..1], &have).is_empty());
    }

    #[test]
    fn background_calls_wait_for_the_quota() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut budget = Budget::default();
        // The user's calls never wait, and they count.
        assert_eq!(budget.reserve(start, 2_000, false), None);
        assert_eq!(budget.reserve(start, 2_000, false), None);
        assert_eq!(budget.reserve(start + second, 1_000, false), None);
        // 5,000 units are in the window. A background call of 60 must wait until
        // the first two calls leave it, which is 60 s after the start.
        assert_eq!(
            budget.reserve(start + 2 * second, 60, true),
            Some(WINDOW - 2 * second)
        );
        // Nothing was recorded for the call that waited, so it is the same again.
        assert_eq!(
            budget.reserve(start + 2 * second, 60, true),
            Some(WINDOW - 2 * second)
        );
        // After that, it goes: only the 1,000 units of the third call remain.
        assert_eq!(budget.reserve(start + WINDOW, 60, true), None);
    }

    #[test]
    fn background_calls_run_under_the_limit() {
        let start = Instant::now();
        let mut budget = Budget::default();
        let units = BACKGROUND_UNITS / 60;
        for _ in 0..60 {
            assert_eq!(budget.reserve(start, units, true), None);
        }
        assert!(budget.reserve(start, 1, true).is_some());
        // A call that alone is above the limit runs when the window is empty.
        let mut empty = Budget::default();
        assert_eq!(empty.reserve(start, BACKGROUND_UNITS + 1, true), None);
    }

    #[test]
    fn background_calls_give_way_to_a_view_load() {
        let start = Instant::now();
        let mut budget = Budget {
            held: 1,
            ..Budget::default()
        };
        // The window is empty, and still the background call waits.
        assert_eq!(budget.reserve(start, 60, true), Some(HOLD_POLL));
        assert_eq!(budget.reserve(start, 40, false), None);
        budget.held = 0;
        assert_eq!(budget.reserve(start, 60, true), None);
    }

    /// A bodies fetch for the local mail store is background work: it waits while a
    /// view loads, and the end of the session stops it before it sends a request.
    #[test]
    fn a_store_fetch_waits_for_a_view_load_and_stops_at_the_session_end() {
        let config = crate::config::Config {
            google_client_id: "id".into(),
            google_client_secret: "secret".into(),
            client_from: crate::config::KeySource::Keychain,
            typesafe_api_key: None,
            jev_key_from: None,
        };
        let gmail = Arc::new(Gmail::new(Auth::new(config.clone(), "token".into())));
        let hold = gmail.hold();
        let tally = Arc::new(Tally::default());
        let fetch = {
            let (gmail, tally) = (gmail.clone(), tally.clone());
            std::thread::spawn(move || gmail.thread_later("t1", &|| true, &tally).map(|_| ()))
        };
        std::thread::sleep(3 * HOLD_POLL);
        assert!(!fetch.is_finished(), "the fetch waits while the view loads");
        gmail.stop();
        let error = fetch.join().unwrap().unwrap_err();
        assert_eq!(error.to_string(), "The session ended");
        assert!(tally.line().contains("requests=0"), "{}", tally.line());
        assert!(!tally.line().contains("budget_wait=0.0s"), "{}", tally.line());
        drop(hold);

        // A run that stops while it waits sends nothing either.
        let gmail = Arc::new(Gmail::new(Auth::new(config, "token".into())));
        let _hold = gmail.hold();
        let current = Arc::new(AtomicBool::new(true));
        let fetch = {
            let (gmail, current) = (gmail.clone(), current.clone());
            std::thread::spawn(move || {
                let tally = Tally::default();
                let result = gmail.thread_later("t1", &|| current.load(Ordering::Relaxed), &tally);
                (result.map(|_| ()), tally.line())
            })
        };
        std::thread::sleep(2 * HOLD_POLL);
        current.store(false, Ordering::Relaxed);
        let (result, line) = fetch.join().unwrap();
        assert_eq!(result.unwrap_err().to_string(), "The run stopped");
        assert!(line.contains("requests=0"), "{line}");
    }

    #[test]
    fn a_view_load_waits_when_it_would_go_over_the_limit() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut budget = Budget::default();
        // The background work spent its share. A cold view of 50 threads still fits.
        assert_eq!(budget.reserve(start, BACKGROUND_UNITS, true), None);
        let view = THREADS_LIST + 50 * THREAD_METADATA;
        assert_eq!(budget.room(start + second, view), None);
        assert_eq!(budget.reserve(start + second, view, false), None);
        // A second cold view in the same minute waits until the background spending
        // leaves the window. Nothing is recorded while it waits.
        assert_eq!(
            budget.room(start + 2 * second, 12 * THREAD_METADATA),
            Some(WINDOW - 2 * second)
        );
        assert_eq!(budget.room(start + WINDOW, 12 * THREAD_METADATA), None);
    }

    /// Spend the units of one bulk request, as `Gmail::start` does.
    fn spend_bulk(budget: &mut Budget, now: Instant, units: u32) {
        assert_eq!(budget.reserve(now, units, false), None, "a bulk request never waits here");
        budget.bulk_spent.push_back((now, units));
    }

    #[test]
    fn a_bulk_action_on_200_threads_goes_at_once_and_leaves_room_for_a_view() {
        let start = Instant::now();
        let mut budget = Budget {
            bulks: 1,
            ..Budget::default()
        };
        for _ in 0..200 {
            assert_eq!(budget.bulk_room(start, THREAD_MODIFY), None);
            spend_bulk(&mut budget, start, THREAD_MODIFY);
        }
        // Background work waits while the bulk action runs.
        assert_eq!(budget.reserve(start, 40, true), Some(HOLD_POLL));
        // A cold view of 50 threads still fits in the same minute.
        assert_eq!(budget.room(start, THREADS_LIST + 50 * THREAD_METADATA), None);
        budget.bulks = 0;
        assert_eq!(budget.reserve(start, 40, true), None);
    }

    #[test]
    fn a_bulk_action_waits_for_its_share_of_the_minute() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut budget = Budget::default();
        // 360 label changes fit in a minute. The next one waits until the first leaves it.
        for _ in 0..BULK_UNITS / THREAD_MODIFY {
            assert_eq!(budget.bulk_room(start, THREAD_MODIFY), None);
            spend_bulk(&mut budget, start, THREAD_MODIFY);
        }
        assert_eq!(
            budget.bulk_room(start + second, THREAD_MODIFY),
            Some(WINDOW - second)
        );
        assert_eq!(budget.bulk_room(start + WINDOW, THREAD_MODIFY), None);
        // It gives way to a view load.
        budget.held = 1;
        assert_eq!(budget.bulk_room(start + WINDOW, THREAD_MODIFY), Some(HOLD_POLL));
    }

    #[test]
    fn a_bulk_action_keeps_the_minute_under_the_limit_of_gmail() {
        let start = Instant::now();
        let mut budget = Budget::default();
        // Background work spent its share before the action.
        assert_eq!(budget.reserve(start, BACKGROUND_UNITS, true), None);
        let fits = (VIEW_UNITS - BACKGROUND_UNITS) / THREAD_MODIFY;
        for _ in 0..fits {
            assert_eq!(budget.bulk_room(start, THREAD_MODIFY), None);
            spend_bulk(&mut budget, start, THREAD_MODIFY);
        }
        assert!(budget.bulk_room(start, THREAD_MODIFY).is_some());
    }

    #[test]
    fn the_cost_of_the_requests_of_a_thread() {
        assert_eq!(Op::cost(&[Op::labels(&[], &[INBOX])]), THREAD_MODIFY);
        assert_eq!(Op::cost(&[Op::Untrash, Op::labels(&[INBOX], &[])]), 20);
        assert_eq!(Op::cost(&[Op::Trash]), THREAD_TRASH);
    }

    #[test]
    fn an_entry_without_a_history_id_always_counts_as_changed() {
        let have = HashMap::from([("a".to_string(), String::new())]);
        assert_eq!(changed(&[reference("a", "")], &have).len(), 1);
        // A thread that the app marked as stale (empty id) loads again.
        assert_eq!(changed(&[reference("a", "5")], &have).len(), 1);
    }

    #[test]
    fn follows_the_pages_of_a_list() {
        let pages = [
            json!({"messages": [{"id": "m1"}, {"id": "m2"}], "nextPageToken": "p1"}),
            json!({"messages": [{"id": "m3"}], "nextPageToken": "p2"}),
            json!({"messages": [{"id": "m4"}]}),
        ];
        let mut tokens = Vec::new();
        let (ids, complete) = list_pages(
            |token| {
                tokens.push(token.map(str::to_string));
                Ok(pages[tokens.len() - 1].clone())
            },
            10,
        )
        .unwrap();
        assert_eq!(ids, ["m1", "m2", "m3", "m4"]);
        assert!(complete);
        assert_eq!(tokens, [None, Some("p1".into()), Some("p2".into())]);
        // A bound ends it early.
        let mut calls = 0;
        let (ids, complete) = list_pages(
            |_| {
                calls += 1;
                Ok(json!({"messages": [{"id": "m"}], "nextPageToken": "more"}))
            },
            2,
        )
        .unwrap();
        assert_eq!((ids.len(), calls), (2, 2));
        // It says that the list goes on, so the caller knows that it has the newest mail only.
        assert!(!complete);
        let (ids, complete) = list_pages(|_| Ok(json!({"resultSizeEstimate": 0})), 5).unwrap();
        assert!(ids.is_empty() && complete);
    }

    /// The time of the last refresh in the sent-mail tests, before "m1".
    const AFTER: Option<u64> = Some(1_699_990_000);

    /// Sent messages "m1" (oldest) to "m5" (newest), one hour apart.
    fn sent_ids() -> Vec<String> {
        ["m5", "m4", "m3", "m2", "m1"].map(String::from).to_vec()
    }

    fn read(order: &mut Vec<String>) -> impl FnMut(&str) -> Result<(Vec<String>, i64)> + '_ {
        move |id| {
            order.push(id.to_string());
            let hour: i64 = id[1..].parse().unwrap();
            Ok((
                vec![format!("{id}@example.com")],
                1_700_000_000_000 + hour * 3_600_000,
            ))
        }
    }

    #[test]
    fn a_refresh_reads_the_oldest_mail_first_and_says_how_far_it_got() {
        let mut order = Vec::new();
        let sent = read_sent(sent_ids(), AFTER, 3, read(&mut order)).unwrap();
        assert_eq!(order, ["m1", "m2", "m3"]);
        assert_eq!(
            sent.headers,
            ["m1@example.com", "m2@example.com", "m3@example.com"]
        );
        // The time of m3, less one second. The next refresh starts after it.
        assert_eq!(sent.until, Some(1_700_000_000 + 3 * 3_600 - 1));
    }

    #[test]
    fn a_refresh_that_reads_everything_reaches_the_present() {
        let mut order = Vec::new();
        let sent = read_sent(sent_ids(), AFTER, 5, read(&mut order)).unwrap();
        assert_eq!(order.len(), 5);
        assert_eq!(sent.until, None);
    }

    #[test]
    fn a_sent_message_that_went_away_is_skipped() {
        let mut order = Vec::new();
        let mut inner = read(&mut order);
        let sent = read_sent(sent_ids(), None, 3, |id| {
            if id == "m4" {
                return Err(net::NotFound("HTTP 404 notFound".into()).into());
            }
            inner(id)
        })
        .unwrap();
        assert_eq!(sent.headers, ["m5@example.com", "m3@example.com"]);
    }

    #[test]
    fn the_first_build_reads_the_newest_mail() {
        let mut order = Vec::new();
        let sent = read_sent(sent_ids(), None, 3, read(&mut order)).unwrap();
        assert_eq!(order, ["m5", "m4", "m3"]);
        assert_eq!(sent.until, None);
    }

    #[test]
    fn a_list_that_goes_on_is_read_from_the_newest_end() {
        let last = Some(1_699_990_000);
        // The refresh saw all the new mail, so it catches up.
        assert_eq!(sent_plan(last, true), (last, REFRESH_MESSAGES));
        // It saw the newest mail only. The covered time must not pass the mail
        // that it did not see, so it reads the newest mail, up to now.
        assert_eq!(sent_plan(last, false), (None, SENT_MESSAGES));
        assert_eq!(sent_plan(None, true), (None, SENT_MESSAGES));
    }

    #[test]
    fn more_mail_in_one_second_than_a_refresh_reads_still_moves_on() {
        // Six messages from the same second, and a limit of three.
        let ids: Vec<String> = (1..=6).map(|n| format!("m{n}")).collect();
        let second = 1_700_000_000;
        let after = Some(second - 1);
        let sent = read_sent(ids, after, 3, |_| Ok((Vec::new(), second as i64 * 1000))).unwrap();
        // The covered time is after the start. A next call with it does not list these again.
        assert!(sent.until.unwrap() > second - 1);
        assert!(sent.until.unwrap() > second);
    }

    #[test]
    fn builds_the_request_of_each_change() {
        let request = |op: Op| op.request("t1");
        assert_eq!(
            request(Op::labels(&[SPAM], &[INBOX])),
            (
                10,
                "/threads/t1/modify".into(),
                json!({"addLabelIds": ["SPAM"], "removeLabelIds": ["INBOX"]})
            )
        );
        let star = Op::Message {
            id: "m2".into(),
            add: vec![STARRED.into()],
            remove: Vec::new(),
        };
        assert_eq!(
            request(star),
            (
                5,
                "/messages/m2/modify".into(),
                json!({"addLabelIds": ["STARRED"], "removeLabelIds": []})
            )
        );
        // Gmail wants an empty body. It is never a permanent delete.
        assert_eq!(
            request(Op::Trash),
            (20, "/threads/t1/trash".into(), json!({}))
        );
        assert_eq!(
            request(Op::Untrash),
            (10, "/threads/t1/untrash".into(), json!({}))
        );
    }

    #[test]
    fn lists_spam_and_trash_only_in_their_views() {
        let query = |source: &Source| {
            list_query(source, "50", None)
                .into_iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<Vec<_>>()
        };
        let spam_trash = ("includeSpamTrash".to_string(), "true".to_string());
        assert!(!query(&INBOX.into()).contains(&spam_trash));
        assert!(!query(&STARRED.into()).contains(&spam_trash));
        for label in [SPAM, TRASH] {
            let query = query(&label.into());
            assert!(query.contains(&("labelIds".into(), label.into())));
            assert!(query.contains(&spam_trash));
        }
        // All Mail has no label and leaves out spam and trash.
        assert_eq!(query(&Source::All), [("maxResults".into(), "50".into())]);
        // A search goes to Gmail unchanged. It has spam and trash only when it names them.
        let search = |q: &str| query(&Source::Search(q.into()));
        let text = "from:maya \"in:trash\" has:attachment -in:spam";
        assert!(search(text).contains(&("q".into(), text.into())));
        assert!(!search(text).contains(&spam_trash));
        for q in ["in:trash invoice", "IN:Spam", "(in:anywhere movie)", "label:trash"] {
            assert!(search(q).contains(&spam_trash), "{q}");
        }
    }

    #[test]
    fn a_next_page_sends_its_token() {
        let query = list_query(&Source::All, "120", Some("p2"));
        assert_eq!(query, [("maxResults", "120"), ("pageToken", "p2")]);
    }

    #[test]
    fn finds_the_places_of_a_query() {
        assert_eq!(
            query_places("in:inbox from:x \"in:spam\" -in:trash {label:Work in:sent}"),
            ["inbox", "work", "sent"]
        );
        // The log shows no query.
        assert_eq!(Source::Search("from:ann@example.com".into()).to_string(), "SEARCH");
    }

    #[test]
    fn applies_a_change_to_the_local_thread() {
        let mut thread = dated("t", 1, "");
        let mut second = thread.messages[0].clone();
        second.id = "m2".into();
        thread.messages.push(second);
        thread.apply(&Op::Message {
            id: "m2".into(),
            add: vec![STARRED.into()],
            remove: Vec::new(),
        });
        assert!(thread.starred());
        assert!(!thread.messages[0].label_ids.contains(&STARRED.to_string()));
        thread.apply(&Op::labels(&[], &[STARRED, UNREAD]));
        assert!(!thread.starred() && !thread.unread());
        thread.apply(&Op::labels(&[UNREAD], &[]));
        assert!(thread.messages.iter().all(|m| m.unread));
        thread.apply(&Op::Trash);
        assert!(thread.has_label(TRASH) && thread.has_label(INBOX));
        thread.apply(&Op::Untrash);
        assert!(!thread.has_label(TRASH));
    }

    fn header(name: &str, value: &str) -> Value {
        json!({"name": name, "value": value})
    }

    /// `multipart/mixed` with `multipart/related` (HTML and a `cid:` image)
    /// inside, and `multipart/alternative` inside that. Then a PDF, a part
    /// without a file name, a name in RFC 2231 form, and an attached message.
    fn nested_json() -> Value {
        json!({
            "id": "m1",
            "internalDate": "1",
            "payload": {
                "partId": "",
                "mimeType": "multipart/mixed",
                "filename": "",
                "headers": [header("Content-Type", "multipart/mixed; boundary=a")],
                "body": {"size": 0},
                "parts": [
                    {
                        "partId": "0",
                        "mimeType": "multipart/related",
                        "filename": "",
                        "body": {"size": 0},
                        "parts": [
                            {
                                "partId": "0.0",
                                "mimeType": "multipart/alternative",
                                "filename": "",
                                "body": {"size": 0},
                                "parts": [
                                    {"partId": "0.0.0", "mimeType": "text/plain", "filename": "",
                                     "body": {"size": 3, "data": b64("Hi\n")}},
                                    {"partId": "0.0.1", "mimeType": "text/html", "filename": "",
                                     "body": {"size": 30, "data": b64("<p>Hi</p><img src=\"cid:logo@x\">")}}
                                ]
                            },
                            {
                                "partId": "0.1",
                                "mimeType": "image/png",
                                "filename": "logo.png",
                                "headers": [
                                    header("Content-Type", "image/png; name=\"logo.png\""),
                                    header("Content-Disposition", "inline; filename=\"logo.png\""),
                                    header("Content-ID", "<logo@x>")
                                ],
                                "body": {"size": 2048, "attachmentId": "ATT-logo"}
                            }
                        ]
                    },
                    {
                        "partId": "1",
                        "mimeType": "application/pdf",
                        "filename": "report.pdf",
                        "headers": [header("Content-Disposition", "attachment; filename=\"report.pdf\"")],
                        "body": {"size": 120000, "attachmentId": "ATT-pdf"}
                    },
                    {
                        "partId": "2",
                        "mimeType": "text/calendar",
                        "filename": "",
                        "headers": [header("Content-Type", "text/calendar; method=REQUEST")],
                        "body": {"size": 5, "data": b64("BEGIN")}
                    },
                    {
                        "partId": "3",
                        "mimeType": "text/plain",
                        "filename": "",
                        "headers": [header("Content-Disposition",
                            "attachment; filename*=UTF-8''Gr%C3%BC%C3%9Fe.txt")],
                        "body": {"size": 4, "data": b64("text")}
                    },
                    {
                        "partId": "4",
                        "mimeType": "message/rfc822",
                        "filename": "",
                        "headers": [header("Content-Type", "message/rfc822")],
                        "body": {"size": 900, "attachmentId": "ATT-eml"},
                        "parts": [{"partId": "4.0", "mimeType": "text/plain", "filename": "",
                                   "body": {"size": 5, "data": b64("inner")}}]
                    }
                ]
            }
        })
    }

    #[test]
    fn parses_the_attachments_of_nested_mail() {
        let message = parse_message(serde_json::from_value(nested_json()).unwrap());
        assert_eq!(message.body, "Hi");
        let names: Vec<_> = message.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            ["logo.png", "report.pdf", "attachment.ics", "Grüße.txt", "message.eml"]
        );
        let logo = &message.attachments[0];
        assert_eq!(logo.content_id.as_deref(), Some("logo@x"));
        assert!(logo.inline);
        assert_eq!(logo.body, AttachmentBody::Id("ATT-logo".into()));
        let pdf = &message.attachments[1];
        assert_eq!((pdf.part_id.as_str(), pdf.size, pdf.inline), ("1", 120000, false));
        assert_eq!(message.attachments[2].body, AttachmentBody::Data(b"BEGIN".to_vec()));
        assert_eq!(message.attachments[4].body, AttachmentBody::Id("ATT-eml".into()));
        // The logo shows in the HTML, so the list leaves it out.
        let listed: Vec<_> = attachments::listed(&message).iter().map(|a| a.part_id.clone()).collect();
        assert_eq!(listed, ["1", "2", "3", "4"]);
        assert!(message.has_attachment);
    }

    /// The structure of an invite from Google Calendar: the inline
    /// `text/calendar` part has no file name, and `invite.ics` has its bytes.
    fn invite_json(file: &str) -> Value {
        let ics = "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n";
        json!({
            "id": "m2",
            "internalDate": "1",
            "payload": {
                "partId": "",
                "mimeType": "multipart/mixed",
                "filename": "",
                "headers": [header("Content-Type", "multipart/mixed; boundary=a")],
                "body": {"size": 0},
                "parts": [
                    {
                        "partId": "0",
                        "mimeType": "multipart/alternative",
                        "filename": "",
                        "body": {"size": 0},
                        "parts": [
                            {"partId": "0.0", "mimeType": "text/plain", "filename": "",
                             "body": {"size": 3, "data": b64("Hi\n")}},
                            {"partId": "0.1", "mimeType": "text/calendar", "filename": "",
                             "headers": [header("Content-Type", "text/calendar; method=REQUEST")],
                             "body": {"size": ics.len(), "attachmentId": "ATT-inline"}}
                        ]
                    },
                    {
                        "partId": "1",
                        "mimeType": "application/ics",
                        "filename": "invite.ics",
                        "headers": [header("Content-Disposition", "attachment; filename=\"invite.ics\"")],
                        "body": {"size": if file == "same" { ics.len() } else { 900 }, "attachmentId": "ATT-file"}
                    }
                ]
            }
        })
    }

    #[test]
    fn an_invite_lists_its_calendar_file_once() {
        let message = parse_message(serde_json::from_value(invite_json("same")).unwrap());
        let names: Vec<_> = message.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["invite.ics"]);
        // The paperclip, the file list and the files of a forward agree.
        assert!(message.has_attachment);
        assert_eq!(attachments::listed(&message).len(), 1);
        let quote = crate::reply::Quote::new(&message, crate::reply::Respond::Forward);
        assert_eq!(crate::reply::forwarded_attachments(&message, &quote).len(), 1);
    }

    #[test]
    fn a_different_calendar_file_is_listed_next_to_the_invite() {
        let message = parse_message(serde_json::from_value(invite_json("other")).unwrap());
        let names: Vec<_> = message.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["attachment.ics", "invite.ics"]);
        assert_eq!(attachments::listed(&message).len(), 2);
    }

    #[test]
    fn inline_images_alone_show_no_paperclip() {
        let mut raw = nested_json();
        let parts = raw["payload"]["parts"].as_array_mut().unwrap();
        parts.truncate(1);
        let message = parse_message(serde_json::from_value(raw).unwrap());
        assert_eq!(message.attachments.len(), 1);
        assert!(!message.has_attachment);
    }

    #[test]
    fn a_plain_mail_has_no_attachments() {
        let thread = parse_thread(serde_json::from_value(thread_json()).unwrap()).unwrap();
        assert!(thread.last().attachments.is_empty());
        assert!(!thread.has_attachment());
    }

    #[test]
    fn a_metadata_fetch_reads_the_paperclip_from_the_content_type() {
        let mut raw = metadata_json();
        let headers = raw["messages"][0]["payload"]["headers"].as_array_mut().unwrap();
        headers.push(header("Content-Type", "multipart/mixed; boundary=\"b\""));
        let thread = parse_thread(serde_json::from_value(raw).unwrap()).unwrap();
        assert!(thread.has_attachment());
        assert!(thread.last().attachments.is_empty());
        let plain = parse_thread(serde_json::from_value(metadata_json()).unwrap()).unwrap();
        assert!(!plain.has_attachment());
    }
}
