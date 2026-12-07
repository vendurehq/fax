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
pub fn find(auth: &Auth, uid: &str) -> Result<Found> {
    offline()?;
    let token = auth.access_token()?;
    let tally = Tally::calendar();
    let reply = net::authorized(token.clone(), || auth.renew(&token), |token| {
        net::call(true, Wait::Short, &tally, || {
            net::reply(
                net::agent()
                    .get(EVENTS)
                    .header("Authorization", format!("Bearer {token}"))
                    .query("iCalUID", uid)
                    .query("maxResults", "10")
                    .call(),
            )
        })
    })?;
    Ok(found(&serde_json::from_str(&reply.body)?))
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
        }),
        None => Found::NotInvited,
    }
}

#[cfg(test)]
mod tests {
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
            Found::Event(Event { id: "evt1".into(), email: "alex@example.com".into(), answer: Answer::Tentative })
        );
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
        let event = Event { id: "e".into(), email: "a@example.com".into(), answer: Answer::NeedsAction };
        assert!(find(&auth, "uid").is_err());
        assert!(answer(&auth, &event, Answer::Accepted).is_err());
    }
}
