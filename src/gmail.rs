//! Gmail REST API client. All calls block; run them on a background thread.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::net;
use crate::oauth::Auth;

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const PAGE_SIZE: &str = "50";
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
const LIST_HEADERS: [&str; 6] = [
    "From",
    "To",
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
const LABELS_CREATE: u32 = 5;
const THREAD_MODIFY: u32 = 10;
const THREAD_TRASH: u32 = 20;
const THREAD_UNTRASH: u32 = 10;
const MESSAGE_MODIFY: u32 = 5;
const SEND: u32 = 100;
/// Background work stays under this many units per minute, the calls of the
/// inbox and of an open thread included. That leaves 40% for them to burst.
const BACKGROUND_UNITS: u32 = 3_600;
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub from_name: String,
    pub from_email: String,
    pub to: String,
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub id: String,
    pub messages: Vec<Message>,
}

impl Thread {
    pub fn last(&self) -> &Message {
        self.messages.last().expect("a thread has a message")
    }

    pub fn unread(&self) -> bool {
        self.messages.iter().any(|m| m.unread)
    }

    pub fn has_label(&self, id: &str) -> bool {
        self.messages
            .iter()
            .any(|m| m.label_ids.iter().any(|l| l == id))
    }

    /// Gmail shows a thread as starred when one of its messages has the star.
    pub fn starred(&self) -> bool {
        self.has_label(STARRED)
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
struct PartBody {
    data: Option<String>,
}

impl Part {
    fn find(&self, mime_type: &str) -> Option<Vec<u8>> {
        if self.mime_type == mime_type
            && let Some(data) = &self.body.data
        {
            // Gmail uses URL-safe base64. Padding is not guaranteed.
            return URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).ok();
        }
        self.parts.iter().find_map(|part| part.find(mime_type))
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
    Message {
        from_name,
        from_email,
        to: header("To"),
        subject: header("Subject"),
        date: message.internal_date.parse().unwrap_or_default(),
        snippet: unescape(&message.snippet),
        body: message.payload.text(),
        html: message
            .payload
            .find("text/html")
            .map(|html| String::from_utf8_lossy(&html).into_owned()),
        unread: message.label_ids.iter().any(|l| l == "UNREAD"),
        rfc_id: header("Message-ID"),
        references: header("References"),
        reply_to: header("Reply-To"),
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

/// The query of `threads.list`. The list leaves out spam and trash unless
/// `includeSpamTrash` is set, so the views of those two set it.
fn list_query(label_id: &str) -> Vec<(&str, &str)> {
    let mut query = vec![("labelIds", label_id), ("maxResults", PAGE_SIZE)];
    if [SPAM, TRASH].contains(&label_id) {
        query.push(("includeSpamTrash", "true"));
    }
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

/// The listed threads that have no data: the fetch did not bring them, and the app
/// does not have them. `merge` would drop them, so the caller loads them first.
pub fn lacking<'a>(
    listed: &'a [ThreadRef],
    old: &[Thread],
    fetched: &[Fetched],
) -> Vec<&'a ThreadRef> {
    listed
        .iter()
        .filter(|thread| {
            !old.iter().any(|t| t.id == thread.id)
                && !fetched.iter().any(|f| f.thread.id == thread.id)
        })
        .collect()
}

/// The threads in the order of `listed`, newest first. A listed thread takes
/// the fetched data, or else the data of `old`. A thread that has neither is dropped.
pub fn merge(listed: &[ThreadRef], old: Vec<Thread>, fetched: Vec<Thread>) -> Vec<Thread> {
    let mut known: HashMap<String, Thread> = old.into_iter().map(|t| (t.id.clone(), t)).collect();
    known.extend(fetched.into_iter().map(|t| (t.id.clone(), t)));
    let mut threads: Vec<Thread> = listed
        .iter()
        .filter_map(|thread| known.remove(&thread.id))
        .collect();
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.last().date));
    threads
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

/// The HTML signature of the default send-as address, or of the primary one.
fn parse_signature(send_as: &Value) -> Option<String> {
    let entries = send_as["sendAs"].as_array()?;
    let flagged = |flag: &str| entries.iter().find(|entry| entry[flag] == true);
    let signature = flagged("isDefault").or_else(|| flagged("isPrimary"))?["signature"].as_str()?;
    (!signature.trim().is_empty()).then(|| signature.to_string())
}

pub struct Draft<'a> {
    /// Each item is one address or `Name <address>`.
    pub to: &'a [String],
    pub cc: &'a [String],
    pub bcc: &'a [String],
    pub subject: &'a str,
    /// Plain text. It is the fallback part when `html` is set.
    pub body: &'a str,
    pub html: Option<&'a str>,
    /// The message that this draft answers.
    pub reply_to: Option<&'a Message>,
}

/// A boundary cannot occur in base64 text, because `_` and `-` are not in its alphabet.
const BOUNDARY: &str = "=_fax_alternative_-";

fn push_base64_part(out: &mut String, content_type: &str, text: &str) {
    out.push_str(&format!(
        "Content-Type: {content_type}; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
    ));
    for line in STANDARD.encode(text).as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(line).unwrap());
        out.push_str("\r\n");
    }
}

impl Draft<'_> {
    /// RFC 5322 text for `messages.send`.
    fn rfc822(&self) -> String {
        let one_line = |text: &str| text.replace(['\r', '\n'], " ");
        let address_list = |list: &[String]| one_line(&list.join(", "));
        let subject = one_line(self.subject);
        let subject = if subject.is_ascii() {
            subject
        } else {
            format!("=?UTF-8?B?{}?=", STANDARD.encode(subject))
        };
        let mut out = format!("To: {}\r\n", address_list(self.to));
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
        out.push_str("MIME-Version: 1.0\r\n");
        match self.html {
            None => push_base64_part(&mut out, "text/plain", self.body),
            Some(html) => {
                out.push_str(&format!(
                    "Content-Type: multipart/alternative; boundary=\"{BOUNDARY}\"\r\n\r\n"
                ));
                out.push_str(&format!("--{BOUNDARY}\r\n"));
                push_base64_part(&mut out, "text/plain", self.body);
                out.push_str(&format!("--{BOUNDARY}\r\n"));
                push_base64_part(&mut out, "text/html", html);
                out.push_str(&format!("--{BOUNDARY}--\r\n"));
            }
        }
        out
    }
}

/// The quota units that the last minute used, to pace the background work.
#[derive(Default)]
struct Budget {
    spent: VecDeque<(Instant, u32)>,
}

impl Budget {
    /// Record `units` spent at `now`. A background call waits instead, when it would
    /// take the last minute above the limit. The result is how long it must wait,
    /// and nothing is recorded then.
    fn reserve(&mut self, now: Instant, units: u32, background: bool) -> Option<Duration> {
        while self
            .spent
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
        {
            self.spent.pop_front();
        }
        let mut total: u32 = self.spent.iter().map(|(_, units)| units).sum();
        if background && total > 0 && total + units > BACKGROUND_UNITS {
            // Wait until enough of the oldest spending has left the window.
            for (at, old) in &self.spent {
                total -= old;
                if total == 0 || total + units <= BACKGROUND_UNITS {
                    return Some((*at + WINDOW).saturating_duration_since(now));
                }
            }
        }
        self.spent.push_back((now, units));
        None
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
/// ones, and `until` is `None`.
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
        let (found, sent) = get(id)?;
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

/// What a request costs, and whether it can wait for the quota.
#[derive(Clone, Copy)]
struct Call {
    units: u32,
    background: bool,
}

impl Call {
    /// The user waits for it, so it never waits for the quota.
    fn now(units: u32) -> Self {
        Self {
            units,
            background: false,
        }
    }

    fn later(units: u32) -> Self {
        Self {
            units,
            background: true,
        }
    }
}

pub struct Gmail {
    /// `None` in demo mode: each request fails and nothing goes to the network.
    auth: Option<Auth>,
    budget: Mutex<Budget>,
}

impl Gmail {
    pub fn new(auth: Auth) -> Self {
        Self {
            auth: Some(auth),
            budget: Mutex::default(),
        }
    }

    pub fn offline() -> Self {
        Self {
            auth: None,
            budget: Mutex::default(),
        }
    }

    fn access_token(&self) -> Result<String> {
        self.auth
            .as_ref()
            .context("Demo mode has no network")?
            .access_token()
    }

    /// The token for a request that costs `call`. Waits first when background work is over budget.
    fn start(&self, call: Call) -> Result<String> {
        let token = self.access_token()?;
        loop {
            let wait =
                self.budget
                    .lock()
                    .unwrap()
                    .reserve(Instant::now(), call.units, call.background);
            match wait {
                Some(wait) => std::thread::sleep(wait),
                None => return Ok(token),
            }
        }
    }

    fn get_with<T: DeserializeOwned>(
        &self,
        call: Call,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        let token = self.start(call)?;
        let wait = if call.background {
            net::Wait::Long
        } else {
            net::Wait::Short
        };
        let reply = net::call(true, wait, || {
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
        self.get_with(Call::now(units), path, query)
    }

    /// A post is not repeated after a server error, because Gmail may have done it.
    fn post<T: DeserializeOwned>(&self, units: u32, path: &str, body: Value) -> Result<T> {
        let token = self.start(Call::now(units))?;
        let reply = net::call(false, net::Wait::Short, || {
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

    /// The newest threads with this label, newest first. Their data comes from `threads`.
    pub fn thread_refs(&self, label_id: &str) -> Result<Vec<ThreadRef>> {
        let list: Value = self.get(THREADS_LIST, "/threads", &list_query(label_id))?;
        Ok(parse_refs(&list))
    }

    /// One thread. With `full`, it has the bodies and costs three times as much quota.
    pub fn thread(&self, id: &str, full: bool) -> Result<Option<Fetched>> {
        let path = format!("/threads/{id}");
        let raw: RawThread = if full {
            self.get(THREAD_FULL, &path, &[("format", "full")])?
        } else {
            let mut query = vec![("format", "metadata")];
            query.extend(LIST_HEADERS.iter().map(|name| ("metadataHeaders", *name)));
            self.get(THREAD_METADATA, &path, &query)?
        };
        let history_id = raw.history_id.clone();
        Ok(parse_thread(raw).map(|thread| Fetched {
            thread,
            history_id,
            full,
        }))
    }

    /// Several threads at once. Each one is `(id, full)`.
    pub fn threads(&self, wanted: &[(&str, bool)]) -> Result<Vec<Fetched>> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let chunk_size = wanted.len().div_ceil(FETCH_THREADS);
        let fetched: Result<Vec<Vec<Option<Fetched>>>> = std::thread::scope(|scope| {
            let workers: Vec<_> = wanted
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|(id, full)| self.thread(id, *full))
                            .collect::<Result<Vec<_>>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().expect("fetch worker panicked"))
                .collect()
        });
        Ok(fetched?.into_iter().flatten().flatten().collect())
    }

    /// One message with its body, for Jev. It can wait for the quota.
    pub fn message(&self, id: &str) -> Result<Message> {
        let raw: RawMessage = self.get_with(
            Call::later(MESSAGE_FULL),
            &format!("/messages/{id}"),
            &[("format", "full")],
        )?;
        Ok(parse_message(raw))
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
                let created: Value = self.post(
                    LABELS_CREATE,
                    "/labels",
                    json!({
                        "name": name,
                        "labelListVisibility": "labelShow",
                        "messageListVisibility": "show",
                    }),
                )?;
                labels.push(parse_label(&created).context("label without id")?);
            }
        }
        Ok(labels)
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

    pub fn signature(&self) -> Result<Option<String>> {
        let send_as: Value = self.get(1, "/settings/sendAs", &[])?;
        Ok(parse_signature(&send_as))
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
                self.get_with(Call::later(MESSAGES_LIST), "/messages", &params)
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

    pub fn send(&self, draft: &Draft, thread_id: Option<&str>) -> Result<()> {
        let mut body = json!({ "raw": URL_SAFE.encode(draft.rfc822()) });
        if let Some(thread_id) = thread_id {
            body["threadId"] = json!(thread_id);
        }
        let sent: Result<Value> = self.post(SEND, "/messages/send", body);
        sent.map(|_| ()).map_err(|error| match error.downcast::<net::Unsure>() {
            Ok(net::Unsure(cause)) => net::Unsure(format!(
                "Gmail may have sent the message. Check the Sent folder before you send it again ({cause})"
            ))
            .into(),
            Err(error) => error,
        })
    }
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
            to,
            cc: &[],
            bcc: &[],
            subject: "Hi",
            body,
            html: None,
            reply_to: None,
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
            "Content-Type: multipart/alternative; boundary=\"{BOUNDARY}\""
        )));
        let parts: Vec<&str> = body.split(&format!("--{BOUNDARY}")).collect();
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

    #[test]
    fn picks_the_default_signature() {
        let send_as = json!({"sendAs": [
            {"sendAsEmail": "a@example.com", "isPrimary": true, "signature": "<b>Primary</b>"},
            {"sendAsEmail": "b@example.com", "isDefault": true, "signature": "<i>Default</i>"},
        ]});
        assert_eq!(parse_signature(&send_as).as_deref(), Some("<i>Default</i>"));
    }

    #[test]
    fn falls_back_to_the_primary_signature() {
        let send_as = json!({"sendAs": [
            {"sendAsEmail": "b@example.com", "signature": "<i>Alias</i>"},
            {"sendAsEmail": "a@example.com", "isPrimary": true, "signature": "<b>Primary</b>"},
        ]});
        assert_eq!(parse_signature(&send_as).as_deref(), Some("<b>Primary</b>"));
    }

    #[test]
    fn treats_an_empty_signature_as_none() {
        let empty = json!({"sendAs": [
            {"sendAsEmail": "a@example.com", "isDefault": true, "isPrimary": true, "signature": ""},
        ]});
        assert_eq!(parse_signature(&empty), None);
        let missing = json!({"sendAs": [{"sendAsEmail": "a@example.com", "isDefault": true}]});
        assert_eq!(parse_signature(&missing), None);
        assert_eq!(parse_signature(&json!({})), None);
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
    fn merges_old_and_new_threads() {
        let listed = [
            reference("kept", "1"),
            reference("edited", "3"),
            reference("new", "4"),
            reference("lost", "5"),
        ];
        let old = vec![
            dated("kept", 3_000, "old body"),
            dated("edited", 1_000, "old body"),
            dated("archived", 9_000, "old body"),
        ];
        let fetched = vec![dated("edited", 5_000, ""), dated("new", 4_000, "")];
        let merged = merge(&listed, old, fetched);
        let summary: Vec<(&str, i64, &str)> = merged
            .iter()
            .map(|t| (t.id.as_str(), t.last().date, t.last().body.as_str()))
            .collect();
        // The fetched data replaces the old data. A thread that Gmail no longer
        // lists goes, and so does a listed thread that has no data.
        assert_eq!(
            summary,
            [
                ("edited", 5_000, ""),
                ("new", 4_000, ""),
                ("kept", 3_000, "old body")
            ]
        );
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
        assert!(!list_query(INBOX).contains(&("includeSpamTrash", "true")));
        assert!(!list_query(STARRED).contains(&("includeSpamTrash", "true")));
        for label in [SPAM, TRASH] {
            let query = list_query(label);
            assert!(query.contains(&("labelIds", label)));
            assert!(query.contains(&("includeSpamTrash", "true")));
        }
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

    #[test]
    fn lists_the_threads_that_have_no_data() {
        let listed = [
            reference("old", "1"),
            reference("new", "2"),
            reference("lost", "1"),
        ];
        let old = [dated("old", 1_000, "")];
        let fetched = [Fetched {
            thread: dated("new", 2_000, ""),
            history_id: "2".into(),
            full: false,
        }];
        let ids: Vec<&str> = lacking(&listed, &old, &fetched)
            .into_iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["lost"]);
        assert!(lacking(&listed[..2], &old, &fetched).is_empty());
    }
}
