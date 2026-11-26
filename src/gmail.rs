//! Gmail REST API client. All calls block; run them on a background thread.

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
const SENT_MESSAGES: &str = "200";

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
}

#[derive(Deserialize)]
struct RawThread {
    id: String,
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

fn parse_thread(raw: RawThread) -> Option<Thread> {
    let messages: Vec<Message> = raw
        .messages
        .into_iter()
        .map(|message| {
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
        })
        .collect();
    (!messages.is_empty()).then_some(Thread {
        id: raw.id,
        messages,
    })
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

pub struct Gmail {
    /// `None` in demo mode: each request fails and nothing goes to the network.
    auth: Option<Auth>,
}

impl Gmail {
    pub fn new(auth: Auth) -> Self {
        Self { auth: Some(auth) }
    }

    pub fn offline() -> Self {
        Self { auth: None }
    }

    fn access_token(&self) -> Result<String> {
        self.auth
            .as_ref()
            .context("Demo mode has no network")?
            .access_token()
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let mut request = net::agent()
            .get(format!("{API}{path}"))
            .header("Authorization", format!("Bearer {}", self.access_token()?));
        for (key, value) in query {
            request = request.query(key, value);
        }
        net::json(request.call())
    }

    fn post<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T> {
        let request = net::agent()
            .post(format!("{API}{path}"))
            .header("Authorization", format!("Bearer {}", self.access_token()?));
        net::json(request.send_json(body))
    }

    pub fn profile_email(&self) -> Result<String> {
        let profile: Value = self.get("/profile", &[])?;
        Ok(profile["emailAddress"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    /// The newest threads with this label, with full message content, newest first.
    pub fn threads(&self, label_id: &str) -> Result<Vec<Thread>> {
        let list: Value = self.get(
            "/threads",
            &[("labelIds", label_id), ("maxResults", PAGE_SIZE)],
        )?;
        let ids: Vec<&str> = list["threads"]
            .as_array()
            .map(|threads| threads.iter().filter_map(|t| t["id"].as_str()).collect())
            .unwrap_or_default();
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let chunk_size = ids.len().div_ceil(FETCH_THREADS);
        let fetched: Result<Vec<Vec<Option<Thread>>>> = std::thread::scope(|scope| {
            let workers: Vec<_> = ids
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|id| {
                                let path = format!("/threads/{id}");
                                let raw: RawThread = self.get(&path, &[("format", "full")])?;
                                Ok(parse_thread(raw))
                            })
                            .collect::<Result<Vec<_>>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().expect("fetch worker panicked"))
                .collect()
        });
        let mut threads: Vec<Thread> = fetched?.into_iter().flatten().flatten().collect();
        threads.sort_by_key(|thread| std::cmp::Reverse(thread.last().date));
        Ok(threads)
    }

    /// All labels of the account. Creates the `required` labels that do not exist.
    pub fn labels(&self, required: &[String]) -> Result<Vec<Label>> {
        let list: Value = self.get("/labels", &[])?;
        let mut labels: Vec<Label> = list["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_label)
            .collect();
        for name in required {
            if !labels.iter().any(|label| &label.name == name) {
                let created: Value = self.post(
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
        let _: Value = self.post(
            &format!("/threads/{id}/modify"),
            json!({ "addLabelIds": add, "removeLabelIds": remove }),
        )?;
        Ok(())
    }

    pub fn signature(&self) -> Result<Option<String>> {
        let send_as: Value = self.get("/settings/sendAs", &[])?;
        Ok(parse_signature(&send_as))
    }

    /// Raw To, Cc and Bcc header values of the newest sent messages.
    pub fn sent_recipients(&self) -> Result<Vec<String>> {
        let list: Value = self.get(
            "/messages",
            &[("labelIds", "SENT"), ("maxResults", SENT_MESSAGES)],
        )?;
        let ids: Vec<&str> = list["messages"]
            .as_array()
            .map(|messages| messages.iter().filter_map(|m| m["id"].as_str()).collect())
            .unwrap_or_default();
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let chunk_size = ids.len().div_ceil(FETCH_THREADS);
        let fetched: Result<Vec<Vec<Vec<String>>>> = std::thread::scope(|scope| {
            let workers: Vec<_> = ids
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|id| {
                                let path = format!("/messages/{id}");
                                let raw: RawMessage = self.get(
                                    &path,
                                    &[
                                        ("format", "metadata"),
                                        ("metadataHeaders", "To"),
                                        ("metadataHeaders", "Cc"),
                                        ("metadataHeaders", "Bcc"),
                                    ],
                                )?;
                                Ok(raw
                                    .payload
                                    .headers
                                    .into_iter()
                                    .filter(|h| {
                                        ["To", "Cc", "Bcc"]
                                            .iter()
                                            .any(|name| h.name.eq_ignore_ascii_case(name))
                                    })
                                    .map(|h| h.value)
                                    .collect())
                            })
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

    pub fn send(&self, draft: &Draft, thread_id: Option<&str>) -> Result<()> {
        let mut body = json!({ "raw": URL_SAFE.encode(draft.rfc822()) });
        if let Some(thread_id) = thread_id {
            body["threadId"] = json!(thread_id);
        }
        let _: Value = self.post("/messages/send", body)?;
        Ok(())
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
}
