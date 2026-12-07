//! The answers to calendar invites, with the Google Calendar API and the scope
//! `calendar.events` (`oauth::CALENDAR_SCOPE`). Fax sends two kinds of request,
//! both on the primary calendar of the user:
//!
//! - `events.list` with `iCalUID` finds the event of an open invite and the answer
//!   of the user. It runs once per invite and session, when the user opens it.
//! - `events.patch` with `attendeesOmitted` changes only the answer of the user
//!   (`attendees[].responseStatus`). It runs once per click or key. With
//!   `sendUpdates=all`, Google Calendar sends the answer to the organizer, as
//!   Gmail web does.
//!
//! Fax never deletes an event. The Calendar API has its own quota (600 requests
//! per minute per user), so these requests do not count against the Gmail budget
//! of `gmail.rs`. A test build and a capture send no request.

use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::ics::Answer;
use crate::net::{self, Tally, Wait};
use crate::oauth::{self, Auth};
use crate::focus_guard;

const EVENTS: &str = "https://www.googleapis.com/calendar/v3/calendars/primary/events";

/// The event of an invite in the calendar of the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: String,
    /// The address of the attendee entry of the user (`self`). It can be an alias.
    pub email: String,
    pub answer: Answer,
    /// `start.dateTime` and `end.dateTime` of the event. An event of a whole day
    /// has none.
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
}

/// The result of the search for the event of an invite.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Event(Event),
    /// The calendar has no such event, or the organizer cancelled it.
    Missing,
    /// The event has no attendee entry of the user, for example when the user is
    /// the organizer or a group got the invite.
    NotInvited,
}

/// The Google reasons of a project without the Calendar API (HTTP 403).
const API_OFF: [&str; 2] = ["accessNotConfigured", "SERVICE_DISABLED"];

/// Why the search for an event failed. Its text is for the log: it has no event
/// data and no text of the reply.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Google answered with an error: the status and the Google reason.
    Http(u16, String),
    /// Fax did not get an access token.
    Auth,
    /// The reply is not JSON: the category of the error.
    Parse(&'static str),
    /// The request got no answer.
    Network,
    /// A test build or a capture, which send no request.
    Offline,
}

impl Failure {
    /// The Calendar API is off in the Google Cloud project of the client.
    pub fn api_off(&self) -> bool {
        matches!(self, Failure::Http(403, reason) if API_OFF.contains(&reason.as_str()))
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Http(status, reason) if reason.is_empty() => write!(f, "HTTP {status}"),
            Failure::Http(status, reason) => write!(f, "HTTP {status} {reason}"),
            Failure::Auth => f.write_str("auth"),
            Failure::Parse(category) => write!(f, "parse {category}"),
            Failure::Network => f.write_str("network"),
            Failure::Offline => f.write_str("offline"),
        }
    }
}

/// The failure of an error reply: the status and the Google reason only.
/// The reason is `error.errors[].reason`, `error.details[].reason` or
/// `error.status`. A reason of `API_OFF` comes first. It keeps only letters,
/// digits and `_`, so the reply cannot write other text into the log.
fn refused(status: u16, body: &str) -> Failure {
    let reply: Value = serde_json::from_str(body).unwrap_or_default();
    let error = &reply["error"];
    let entries = |key: &str| error[key].as_array().cloned().unwrap_or_default();
    let reasons: Vec<String> = entries("errors")
        .iter()
        .chain(entries("details").iter())
        .map(|entry| &entry["reason"])
        .chain([&error["status"]])
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let reason = reasons
        .iter()
        .find(|reason| API_OFF.contains(&reason.as_str()))
        .or(reasons.first())
        .map(|reason| reason.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(64).collect())
        .unwrap_or_default();
    Failure::Http(status, reason)
}

/// True when the session has the scope of the answers.
pub fn permitted(auth: &Auth) -> Result<bool> {
    auth.permits(oauth::CALENDAR_SCOPE)
}

fn offline() -> Result<()> {
    if cfg!(test) || focus_guard::in_capture() {
        bail!("A test build and a capture send no request");
    }
    Ok(())
}

/// Find the event with the `UID` of the invite. One `events.list`.
pub fn find(auth: &Auth, uid: &str) -> Result<Found, Failure> {
    offline().map_err(|_| Failure::Offline)?;
    let token = auth.access_token().map_err(|_| Failure::Auth)?;
    let tally = Tally::calendar();
    // The last error reply, and a failed renewal of the token. They tell why
    // the request failed.
    let mut last: Option<Failure> = None;
    let mut renewal_failed = false;
    let reply = net::authorized(
        token.clone(),
        || auth.renew(&token).inspect_err(|_| renewal_failed = true),
        |token| {
            net::call(true, Wait::Short, &tally, || {
                let reply = net::reply(
                    net::agent()
                        .get(EVENTS)
                        .header("Authorization", format!("Bearer {token}"))
                        .query("iCalUID", uid)
                        .query("maxResults", "10")
                        .call(),
                )?;
                if !(200..300).contains(&reply.status) {
                    last = Some(refused(reply.status, &reply.body));
                }
                Ok(reply)
            })
        },
    );
    let reply = reply.map_err(|error| {
        if renewal_failed {
            Failure::Auth
        } else if net::not_reached(&error) {
            Failure::Network
        } else {
            last.unwrap_or(Failure::Network)
        }
    })?;
    parse(&reply.body)
}

/// The event of the body of an `events.list` reply.
fn parse(body: &str) -> Result<Found, Failure> {
    use serde_json::error::Category;
    let list: Value = serde_json::from_str(body).map_err(|error| {
        Failure::Parse(match error.classify() {
            Category::Io => "io",
            Category::Syntax => "syntax",
            Category::Data => "data",
            Category::Eof => "eof",
        })
    })?;
    Ok(found(&list))
}

/// Set the answer of the user. One `events.patch`. It is not sent again after a
/// failure that does not tell if Google did it, because the organizer would get
/// the answer twice.
pub fn answer(auth: &Auth, event: &Event, answer: Answer) -> Result<()> {
    offline()?;
    let token = auth.access_token()?;
    let tally = Tally::calendar();
    let url = format!("{EVENTS}/{}", net::encode(&event.id));
    let body = patch(&event.email, answer);
    net::authorized(token.clone(), || auth.renew(&token), |token| {
        net::call(false, Wait::Short, &tally, || {
            net::reply(
                net::agent()
                    .patch(&url)
                    .header("Authorization", format!("Bearer {token}"))
                    .query("sendUpdates", "all")
                    .send_json(&body),
            )
        })
    })?;
    Ok(())
}

/// The body of the patch: only the attendee entry of the user. With
/// `attendeesOmitted`, the other attendees stay as they are.
fn patch(email: &str, answer: Answer) -> Value {
    json!({
        "attendeesOmitted": true,
        "attendees": [{ "email": email, "responseStatus": answer.api() }],
    })
}

/// The event of an `events.list` answer.
fn found(list: &Value) -> Found {
    let Some(event) = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["status"] != "cancelled")
    else {
        return Found::Missing;
    };
    let (Some(id), Some(me)) = (
        event["id"].as_str(),
        event["attendees"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|attendee| attendee["self"] == true),
    ) else {
        return Found::NotInvited;
    };
    match me["email"].as_str() {
        Some(email) => Found::Event(Event {
            id: id.into(),
            email: email.into(),
            answer: Answer::from_api(me["responseStatus"].as_str().unwrap_or_default()),
            start: time(&event["start"]),
            end: time(&event["end"]),
        }),
        None => Found::NotInvited,
    }
}

/// The instant of `dateTime` in a `start` or `end` of an event.
fn time(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value["dateTime"].as_str()?).ok().map(|time| time.to_utc())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn the_event_and_the_answer_of_the_user_come_from_the_list() {
        let list = json!({"items": [{
            "id": "evt1", "status": "confirmed",
            "attendees": [
                {"email": "theo.brandt@example.com", "organizer": true, "responseStatus": "accepted"},
                {"email": "alex@example.com", "self": true, "responseStatus": "tentative"},
            ],
        }]});
        assert_eq!(
            found(&list),
            Found::Event(Event {
                id: "evt1".into(),
                email: "alex@example.com".into(),
                answer: Answer::Tentative,
                start: None,
                end: None,
            })
        );
    }

    #[test]
    fn the_times_of_the_event_come_from_the_list() {
        let list = json!({"items": [{
            "id": "evt1",
            "start": {"dateTime": "2026-12-10T08:30:00-05:00", "timeZone": "America/New_York"},
            "end": {"dateTime": "2026-12-10T14:00:00+01:00"},
            "attendees": [{"email": "alex@example.com", "self": true}],
        }]});
        let Found::Event(event) = found(&list) else { panic!("no event") };
        let utc = |h, m| Utc.with_ymd_and_hms(2026, 12, 10, h, m, 0).unwrap();
        assert_eq!((event.start, event.end), (Some(utc(13, 30)), Some(utc(13, 0))));
        // An event of a whole day has a date and no time.
        let day = json!({"items": [{"id": "e", "start": {"date": "2026-12-10"},
            "attendees": [{"email": "alex@example.com", "self": true}]}]});
        let Found::Event(event) = found(&day) else { panic!("no event") };
        assert_eq!(event.start, None);
    }

    /// An error reply in the shape that Google sends when the project does not
    /// have the Calendar API. The message has a URL and the project number.
    const API_OFF_REPLY: &str = r#"{"error": {"code": 403,
        "message": "Google Calendar API has not been used in project 123456 before or it is disabled. Enable it by visiting https://console.developers.google.com/apis/api/calendar-json.googleapis.com/overview?project=123456 then retry.",
        "errors": [{"message": "Google Calendar API has not been used in project 123456", "domain": "usageLimits", "reason": "accessNotConfigured", "extendedHelp": "https://console.developers.google.com"}],
        "status": "PERMISSION_DENIED",
        "details": [{"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "SERVICE_DISABLED", "domain": "googleapis.com",
            "metadata": {"consumer": "projects/123456", "service": "calendar-json.googleapis.com"}}]}}"#;

    #[test]
    fn a_project_without_the_calendar_api_is_named_and_the_log_has_no_reply_text() {
        let failure = refused(403, API_OFF_REPLY);
        assert!(failure.api_off());
        let line = failure.to_string();
        assert_eq!(line, "HTTP 403 accessNotConfigured");
        assert!(!line.contains("123456") && !line.contains("https"));
        // A reply with only the reason of the details.
        let details = r#"{"error": {"code": 403, "status": "PERMISSION_DENIED",
            "details": [{"reason": "SERVICE_DISABLED"}]}}"#;
        assert_eq!(refused(403, details), Failure::Http(403, "SERVICE_DISABLED".into()));
        assert!(refused(403, details).api_off());
    }

    #[test]
    fn other_failures_say_their_kind_and_are_not_the_api_note() {
        let scope = r#"{"error": {"code": 403, "message": "Request had insufficient authentication scopes.",
            "errors": [{"reason": "insufficientPermissions"}], "status": "PERMISSION_DENIED"}}"#;
        assert_eq!(refused(403, scope).to_string(), "HTTP 403 insufficientPermissions");
        let status = r#"{"error": {"code": 400, "message": "Bad", "status": "INVALID_ARGUMENT"}}"#;
        assert_eq!(refused(400, status).to_string(), "HTTP 400 INVALID_ARGUMENT");
        assert_eq!(refused(502, "<html>Bad Gateway for alex@example.com</html>").to_string(), "HTTP 502");
        // A hostile reason is cut to a short word.
        let odd = r#"{"error": {"errors": [{"reason": "a b\nc<script>"}]}}"#;
        assert_eq!(refused(400, odd).to_string(), "HTTP 400 abcscript");
        assert!(!refused(403, scope).api_off());
        assert!(!refused(404, API_OFF_REPLY).api_off());
        for failure in [Failure::Auth, Failure::Network, Failure::Offline, Failure::Parse("syntax")] {
            assert!(!failure.api_off());
        }
        assert_eq!(Failure::Auth.to_string(), "auth");
        assert_eq!(Failure::Network.to_string(), "network");
        assert_eq!(Failure::Parse("eof").to_string(), "parse eof");
        assert_eq!(parse("{\"items\": [").unwrap_err(), Failure::Parse("eof"));
        assert_eq!(parse("Spring workshop").unwrap_err(), Failure::Parse("syntax"));
        assert_eq!(parse("{}").unwrap(), Found::Missing);
    }

    #[test]
    fn no_event_a_cancelled_event_and_no_entry_of_the_user_have_no_buttons() {
        assert_eq!(found(&json!({"items": []})), Found::Missing);
        assert_eq!(found(&json!({})), Found::Missing);
        assert_eq!(found(&json!({"items": [{"id": "e", "status": "cancelled"}]})), Found::Missing);
        let organizer = json!({"items": [{"id": "e", "attendees": [{"email": "x@example.com"}]}]});
        assert_eq!(found(&organizer), Found::NotInvited);
        assert_eq!(found(&json!({"items": [{"id": "e"}]})), Found::NotInvited);
    }

    #[test]
    fn the_patch_changes_only_the_answer_of_the_user() {
        assert_eq!(
            patch("alex@example.com", Answer::Declined),
            json!({"attendeesOmitted": true, "attendees": [{"email": "alex@example.com", "responseStatus": "declined"}]})
        );
    }

    #[test]
    fn a_test_build_sends_no_request() {
        let config = crate::config::Config {
            google_client_id: "client".into(),
            google_client_secret: "secret".into(),
            client_from: crate::config::KeySource::Keychain,
            typesafe_api_key: None,
            jev_key_from: None,
        };
        let auth = Auth::new(config, "refresh".into());
        let event =
            Event { id: "e".into(), email: "a@example.com".into(), answer: Answer::NeedsAction, start: None, end: None };
        assert_eq!(find(&auth, "uid"), Err(Failure::Offline));
        assert!(answer(&auth, &event, Answer::Accepted).is_err());
    }
}
