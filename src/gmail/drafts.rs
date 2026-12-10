//! Gmail drafts (`users.drafts`). A draft is a container with a fixed id. Each
//! update replaces its message, and the message gets a new id. The message of a
//! draft has the label `DRAFT` only, and `threads.get` gives it with the other
//! messages of its thread.

use anyhow::Result;
use serde_json::{Value, json};

use super::{Call, Draft, Gmail, Message, RawMessage, Tally, may_have_sent, parse_message};
use crate::net;

pub const DRAFT: &str = "DRAFT";
/// The header that holds the state of a draft that Fax wrote. See
/// `crate::drafts::Marker`.
pub const MARKER: &str = "X-Fax-Draft";

/// Quota units per call, from the Gmail API quota page.
const DRAFTS_LIST: u32 = 5;
const DRAFT_GET: u32 = 20;
const DRAFT_GET_FULL: u32 = 60;
const DRAFT_CREATE: u32 = 10;
const DRAFT_UPDATE: u32 = 15;
const DRAFT_SEND: u32 = 100;
const DRAFT_DELETE: u32 = 10;
const LABEL_GET: u32 = 1;
/// The most drafts that one `drafts.list` request gives.
const LIST_SIZE: &str = "500";
/// The newest drafts that a search for a lost draft reads. See `find_draft`.
const FIND_DRAFTS: &str = "10";

/// A draft and the message that it holds now.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftRef {
    pub id: String,
    /// Changes at each update.
    pub message_id: String,
    pub thread_id: String,
}

/// A draft with its message, for the composer.
#[derive(Clone, Debug)]
pub struct Opened {
    pub reference: DraftRef,
    pub message: Message,
    /// The raw `Bcc` header. `Message` has no Bcc.
    pub bcc: String,
    /// The `X-Fax-Draft` header, if Fax wrote the draft.
    pub marker: Option<String>,
    /// The `In-Reply-To` header: the message that the draft answers.
    pub in_reply_to: String,
}

fn parse_ref(draft: &Value) -> Option<DraftRef> {
    Some(DraftRef {
        id: draft["id"].as_str()?.to_string(),
        message_id: draft["message"]["id"].as_str()?.to_string(),
        thread_id: draft["message"]["threadId"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    })
}

/// The drafts of a `drafts.list` answer, and whether the list is complete.
fn parse_list(list: &Value) -> (Vec<DraftRef>, bool) {
    let drafts = list["drafts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(parse_ref)
        .collect();
    (drafts, list["nextPageToken"].as_str().is_none())
}

/// The value of the header `name` of a raw message, or of the payload headers
/// of a Gmail message.
fn header(headers: &[super::Header], name: &str) -> String {
    headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.clone())
        .unwrap_or_default()
}

fn parse_opened(draft: Value) -> Result<Opened> {
    let reference = parse_ref(&draft).ok_or_else(|| anyhow::anyhow!("draft without id"))?;
    let raw: RawMessage = serde_json::from_value(draft["message"].clone())?;
    let headers = &raw.payload.headers;
    let marker = header(headers, MARKER);
    let (bcc, in_reply_to) = (header(headers, "Bcc"), header(headers, "In-Reply-To"));
    Ok(Opened {
        reference,
        message: parse_message(raw),
        bcc,
        marker: (!marker.is_empty()).then_some(marker),
        in_reply_to,
    })
}

/// A draft from raw RFC 5322 text, as demo mode keeps it.
pub fn open_raw(reference: DraftRef, raw: &str) -> Opened {
    let mut message = super::parse_rfc822(raw);
    message.id = reference.message_id.clone();
    message.label_ids = vec![DRAFT.into()];
    let head = raw.split("\r\n\r\n").next().unwrap_or_default().replace("\r\n ", " ");
    let find = |name: &str| {
        head.split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_string())
            .unwrap_or_default()
    };
    let marker = find(MARKER);
    Opened {
        bcc: find("Bcc"),
        in_reply_to: find("In-Reply-To"),
        marker: (!marker.is_empty()).then_some(marker),
        reference,
        message,
    }
}

/// The raw message of a draft without the `X-Fax-Draft` header, for a send of the
/// draft as it is. The header is for the drafts of Fax only.
pub fn without_marker(raw: &str) -> String {
    let (head, rest) = raw.split_once("\r\n\r\n").unwrap_or((raw, ""));
    let mut kept = Vec::new();
    let mut marker = false;
    for line in head.split("\r\n") {
        // A line that starts with a space or a tab continues the header above it.
        if !line.starts_with([' ', '\t']) {
            marker = line
                .split_once(':')
                .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(MARKER));
        }
        if !marker {
            kept.push(line);
        }
    }
    format!("{}\r\n\r\n{rest}", kept.join("\r\n"))
}

/// The JSON of a draft for `create`, `update` and `send`, without its message.
fn body(id: Option<&str>, thread_id: Option<&str>) -> Value {
    let mut message = json!({});
    if let Some(thread_id) = thread_id {
        message["threadId"] = json!(thread_id);
    }
    let mut body = json!({ "message": message });
    if let Some(id) = id {
        body["id"] = json!(id);
    }
    body
}

fn call(units: u32, background: bool) -> Call {
    if background { Call::later(units) } else { Call::now(units) }
}

fn not_found(error: &anyhow::Error) -> bool {
    error.to_string().starts_with("HTTP 404")
}

impl Gmail {
    /// Each draft of the account with the id of its message, up to 500 (5 units). The
    /// second value is false when the account has more.
    pub fn draft_refs(&self, background: bool) -> Result<(Vec<DraftRef>, bool)> {
        let list: Value = self.get_with(
            call(DRAFTS_LIST, background),
            "/drafts",
            &[("maxResults", LIST_SIZE)],
            &Tally::default(),
        )?;
        Ok(parse_list(&list))
    }

    /// The draft `id` with the id of its message now (20 units). `None` when Gmail has
    /// no such draft: it was sent or discarded.
    pub fn draft_ref(&self, id: &str, background: bool) -> Result<Option<DraftRef>> {
        let got: Result<Value> = self.get_with(
            call(DRAFT_GET, background),
            &format!("/drafts/{id}"),
            &[("format", "minimal")],
            &Tally::default(),
        );
        match got {
            Ok(draft) => Ok(parse_ref(&draft)),
            Err(error) if not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The draft `id` with its bodies and parts (60 units).
    pub fn open_draft(&self, id: &str) -> Result<Opened> {
        let draft: Value = self.get(DRAFT_GET_FULL, &format!("/drafts/{id}"), &[("format", "full")])?;
        parse_opened(draft)
    }

    /// `drafts.create` (10 units). `background` lets the save wait for the quota and
    /// for a view load.
    pub fn create_draft(&self, draft: &Draft, thread_id: Option<&str>, background: bool) -> Result<DraftRef> {
        let made = self.write_message(
            call(DRAFT_CREATE, background),
            false,
            "/drafts",
            body(None, thread_id),
            Some("message"),
            draft,
        )?;
        parse_ref(&made).ok_or_else(|| net::Unsure("Gmail gave no draft id".into()).into())
    }

    /// `drafts.update` (15 units). It replaces the whole message, so the draft gets a
    /// new message id.
    pub fn update_draft(
        &self,
        id: &str,
        draft: &Draft,
        thread_id: Option<&str>,
        background: bool,
    ) -> Result<DraftRef> {
        let made = self.write_message(
            call(DRAFT_UPDATE, background),
            true,
            &format!("/drafts/{id}"),
            body(Some(id), thread_id),
            Some("message"),
            draft,
        )?;
        parse_ref(&made).ok_or_else(|| net::Unsure("Gmail gave no draft id".into()).into())
    }

    /// `drafts.send` (100 units) with `draft` as the new content: one request
    /// replaces the message and sends it. Gmail then deletes the draft.
    pub fn send_draft(&self, id: &str, draft: &Draft, thread_id: Option<&str>) -> Result<()> {
        self.write_message(
            Call::now(DRAFT_SEND),
            false,
            "/drafts/send",
            body(Some(id), thread_id),
            Some("message"),
            draft,
        )
        .map(|_| ())
        .map_err(may_have_sent)
    }

    /// `drafts.delete` (10 units). Gmail deletes the draft permanently: this is what
    /// "Discard draft" does in Gmail. It is the only permanent delete of the app, and
    /// only the discard of a draft calls it. A draft that is gone already counts as
    /// deleted.
    pub fn delete_draft(&self, id: &str) -> Result<()> {
        let tally = Tally::default();
        let done = self.send_request(Call::now(DRAFT_DELETE), true, &tally, |token| {
            let request = net::agent()
                .delete(format!("{}/drafts/{id}", super::API))
                .header("Authorization", format!("Bearer {token}"));
            net::reply(request.call())
        });
        match done {
            Ok(_) => Ok(()),
            Err(error) if not_found(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// After a create that Gmail may have done: the draft whose `X-Fax-Draft` header
    /// has `token`, among the 10 newest drafts. 5 units for the list and 20 for each
    /// draft that it reads.
    pub fn find_draft(&self, token: &str, background: bool) -> Result<Option<DraftRef>> {
        let list: Value = self.get_with(
            call(DRAFTS_LIST, background),
            "/drafts",
            &[("maxResults", FIND_DRAFTS)],
            &Tally::default(),
        )?;
        for reference in parse_list(&list).0 {
            let got: Result<Value> = self.get_with(
                call(DRAFT_GET, background),
                &format!("/drafts/{}", reference.id),
                &[("format", "metadata")],
                &Tally::default(),
            );
            // A draft that was sent or discarded after the list is not the one.
            let draft = match got {
                Err(error) if not_found(&error) => continue,
                draft => draft?,
            };
            let raw: RawMessage = serde_json::from_value(draft["message"].clone())?;
            if crate::drafts::Marker::token_of(&header(&raw.payload.headers, MARKER)) == Some(token) {
                return Ok(Some(reference));
            }
        }
        Ok(None)
    }

    /// The draft `id` with its raw message (60 units). `None` when Gmail has no such
    /// draft: it was sent or deleted.
    pub fn raw_draft(&self, id: &str) -> Result<Option<(DraftRef, String)>> {
        let got: Result<Value> = self.get(DRAFT_GET_FULL, &format!("/drafts/{id}"), &[("format", "raw")]);
        let draft = match got {
            Ok(draft) => draft,
            Err(error) if not_found(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let reference = parse_ref(&draft).ok_or_else(|| anyhow::anyhow!("draft without id"))?;
        let raw = draft["message"]["raw"]
            .as_str()
            .and_then(super::decode_data)
            .ok_or_else(|| anyhow::anyhow!("draft without a raw message"))?;
        Ok(Some((reference, String::from_utf8_lossy(&raw).into_owned())))
    }

    /// `drafts.send` (100 units) of the draft `id` with the raw message `raw`, as an
    /// upload. A send of a draft with its `id` only is not in the API reference, so
    /// the message goes with it.
    pub fn send_raw_draft(&self, id: &str, raw: &str, thread_id: Option<&str>) -> Result<()> {
        if raw.contains(super::UPLOAD) {
            anyhow::bail!("The message cannot go as an upload");
        }
        if raw.len() > super::MAX_MESSAGE {
            anyhow::bail!("The message is too large for Gmail");
        }
        let metadata = body(Some(id), thread_id);
        let body = format!(
            "--{upload}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n\
             --{upload}\r\nContent-Type: message/rfc822\r\n\r\n{raw}\r\n--{upload}--\r\n",
            upload = super::UPLOAD
        );
        self.upload::<Value>(Call::now(DRAFT_SEND), false, "/drafts/send", body.into_bytes())
            .map(|_| ())
            .map_err(may_have_sent)
    }

    /// `drafts.create` (10 units) with the raw message `raw`, as an upload. The outbox
    /// makes the draft of a message with it. It is not repeated after a server error,
    /// because Gmail may have made the draft.
    pub fn create_raw_draft(&self, raw: &str, thread_id: Option<&str>) -> Result<DraftRef> {
        if raw.contains(super::UPLOAD) {
            anyhow::bail!("The message cannot go as an upload");
        }
        if raw.len() > super::MAX_MESSAGE {
            anyhow::bail!("The message is too large for Gmail");
        }
        let metadata = body(None, thread_id);
        let body = format!(
            "--{upload}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n\
             --{upload}\r\nContent-Type: message/rfc822\r\n\r\n{raw}\r\n--{upload}--\r\n",
            upload = super::UPLOAD
        );
        let made: Value = self.upload(call(DRAFT_CREATE, false), false, "/drafts", body.into_bytes())?;
        parse_ref(&made).ok_or_else(|| net::Unsure("Gmail gave no draft id".into()).into())
    }

    /// The number of drafts, from the label `DRAFT` (1 unit).
    pub fn draft_count(&self) -> Result<usize> {
        let label: Value = self.get_with(
            Call::later(LABEL_GET),
            &format!("/labels/{DRAFT}"),
            &[],
            &Tally::default(),
        )?;
        Ok(label["messagesTotal"].as_u64().unwrap_or_default() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list_of_drafts() {
        let list = json!({
            "drafts": [
                {"id": "r1", "message": {"id": "m1", "threadId": "t1"}},
                {"id": "r2", "message": {"id": "m2", "threadId": "t2"}},
                {"id": "broken"}
            ],
            "resultSizeEstimate": 2
        });
        let (drafts, complete) = parse_list(&list);
        assert!(complete);
        assert_eq!(
            drafts,
            [
                DraftRef { id: "r1".into(), message_id: "m1".into(), thread_id: "t1".into() },
                DraftRef { id: "r2".into(), message_id: "m2".into(), thread_id: "t2".into() },
            ]
        );
        let (_, complete) = parse_list(&json!({"drafts": [], "nextPageToken": "x"}));
        assert!(!complete);
    }

    #[test]
    fn the_body_of_a_request_has_the_draft_id_and_the_thread() {
        assert_eq!(body(None, None), json!({"message": {}}));
        assert_eq!(
            body(Some("r1"), Some("t1")),
            json!({"id": "r1", "message": {"threadId": "t1"}})
        );
    }

    #[test]
    fn a_scheduled_send_has_no_marker_header() {
        let raw = "From: me@example.com\r\nx-fax-draft: v=1; token=abc;\r\n kind=reply\r\nSubject: Hi\r\n\r\nBody\r\nX-Fax-Draft: text of the body\r\n";
        assert_eq!(
            without_marker(raw),
            "From: me@example.com\r\nSubject: Hi\r\n\r\nBody\r\nX-Fax-Draft: text of the body\r\n"
        );
        assert_eq!(without_marker("Subject: Hi\r\n\r\n"), "Subject: Hi\r\n\r\n");
    }

    #[test]
    fn opens_a_draft_with_its_headers() {
        let b64 = |text: &str| base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE, text);
        let draft = json!({
            "id": "r1",
            "message": {
                "id": "m9",
                "threadId": "t1",
                "labelIds": ["DRAFT"],
                "payload": {
                    "mimeType": "text/html",
                    "headers": [
                        {"name": "To", "value": "ann@example.com"},
                        {"name": "Bcc", "value": "bo@example.com"},
                        {"name": "Subject", "value": "Re: Plan"},
                        {"name": "In-Reply-To", "value": "<a@example.com>"},
                        {"name": "X-Fax-Draft", "value": "v=1; token=abc; kind=reply; quote=open"}
                    ],
                    "body": {"data": b64("<p>Hi</p>")}
                }
            }
        });
        let opened = parse_opened(draft).unwrap();
        assert_eq!(opened.reference.message_id, "m9");
        assert_eq!(opened.reference.thread_id, "t1");
        assert_eq!(opened.bcc, "bo@example.com");
        assert_eq!(opened.in_reply_to, "<a@example.com>");
        assert_eq!(opened.marker.as_deref(), Some("v=1; token=abc; kind=reply; quote=open"));
        assert_eq!(opened.message.html.as_deref(), Some("<p>Hi</p>"));
        assert!(opened.message.is_draft());
    }
}
