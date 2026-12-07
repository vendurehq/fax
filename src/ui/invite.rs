//! The invite card of the open thread. A message with a calendar part
//! (`text/calendar`, or an `.ics` file) shows the event below the subject:
//! title, time, place and participants. The mail view is a web view with
//! JavaScript off, so the card is GPUI.
//!
//! Only `METHOD:REQUEST` shows the answer buttons: Accept (`⇧A`), Maybe (`⇧T`)
//! and Decline (`⇧N`). `METHOD:CANCEL` shows the card with a note and no
//! buttons. A `REPLY`, another method or no method shows no card: the part is
//! then a file of the mail.
//!
//! An answer changes the card at once. When Google Calendar refuses it, the
//! card shows the answer from before again, and the status line tells why. See
//! `calendar.rs` for the requests. Demo mode sends nothing.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::{Fax, icon, settings};
use crate::calendar::{self, Event, Failure, Found};
use crate::attachments;
use crate::gmail::{Attachment, AttachmentBody, Message, Thread};
use crate::ics::{self, Answer, Invite, Method};
use crate::theme::{self, Palette};

/// The invites of the session.
#[derive(Default)]
pub(super) struct Invites {
    /// The session has the scope of the answers. `None` until the check ends.
    pub(super) scope: Option<bool>,
    /// The invite of each message id with a calendar part.
    pub(super) parts: HashMap<String, Part>,
    /// The event of each `UID` in the calendar of the user.
    pub(super) events: HashMap<String, Lookup>,
    /// The `UID` whose answer is on its way.
    pub(super) busy: Option<String>,
}

pub(super) enum Part {
    Loading,
    Read(Arc<Invite>),
    /// Fax does not read the part: see `ics::Refused`.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Lookup {
    Looking,
    Found(Found),
    Failed(Failure),
}

/// What the card shows below the event.
#[derive(Debug, PartialEq)]
pub(super) enum Answering {
    /// The buttons, with the answer of the user marked.
    Buttons(Answer),
    /// A note instead of the buttons.
    Note(&'static str),
}

pub(super) const SIGN_IN: &str = "To answer here, sign in again. Fax needs the new permission for Google Calendar.";
pub(super) const MISSING: &str = "This event is not in your Google Calendar, so Fax cannot answer it.";
pub(super) const CANCELLED: &str = "The organizer cancelled this event.";
pub(super) const NOT_REACHED: &str = "Fax could not reach Google Calendar. Open the thread again to try again.";
pub(super) const API_OFF: &str =
    "The Google Calendar API is off for this Google client. Turn it on in Google Cloud, then open the thread again.";

/// `when`, with the instant of Google Calendar when the part has a zone without rules.
/// The part gives the time in the zone of the event, and Google gives the instant.
pub(super) fn placed(when: Option<&ics::When>, at: Option<chrono::DateTime<chrono::Utc>>) -> Option<ics::When> {
    match (when, at) {
        (Some(ics::When::Local(wall, Some(zone))), Some(at)) => Some(ics::When::Zoned(at, *wall, zone.clone())),
        (when, _) => when.cloned(),
    }
}

/// The card of `invite`, or `None` for no card.
pub(super) fn answering(invite: &Invite, scope: Option<bool>, lookup: Option<&Lookup>) -> Option<Answering> {
    use Answering::Note;
    match invite.method {
        Method::Request => {}
        Method::Cancel => return Some(Note(CANCELLED)),
        Method::Reply | Method::Other | Method::Missing => return None,
    }
    Some(if invite.instance {
        Note("This changes one event of a series. Answer it in Google Calendar.")
    } else if invite.uid.is_empty() {
        Note("This invite has no event ID, so Fax cannot answer it.")
    } else if scope == Some(false) {
        Note(SIGN_IN)
    } else {
        match lookup {
            None | Some(Lookup::Looking) => Note("Looking for the event in Google Calendar…"),
            Some(Lookup::Failed(failure)) if failure.api_off() => Note(API_OFF),
            Some(Lookup::Failed(_)) => Note(NOT_REACHED),
            Some(Lookup::Found(Found::Missing)) => Note(MISSING),
            Some(Lookup::Found(Found::NotInvited)) => Note("Your calendar has this event, but not as an invite to you."),
            Some(Lookup::Found(Found::Event(event))) => Answering::Buttons(event.answer),
        }
    })
}

/// The newest message of `thread` with a calendar part, and the part. A
/// `text/calendar` part comes before an `.ics` file.
pub(super) fn invite_part(thread: &Thread) -> Option<(&Message, &Attachment)> {
    thread.messages.iter().rev().filter(|m| !m.is_draft()).find_map(|message| {
        let mut parts = message.attachments.iter().filter(|a| attachments::is_calendar(a));
        let first = parts.next()?;
        let part = std::iter::once(first)
            .chain(parts)
            .find(|a| a.mime_type == "text/calendar")
            .unwrap_or(first);
        Some((message, part))
    })
}

/// The labels and keys of the buttons.
const BUTTONS: [(Answer, &str, &str, &str, &str); 3] = [
    (Answer::Accepted, "invite-accept", "check", "Accept", "⇧A"),
    (Answer::Tentative, "invite-maybe", "circle-question-mark", "Maybe", "⇧T"),
    (Answer::Declined, "invite-decline", "x", "Decline", "⇧N"),
];

impl Fax {
    /// The invite of the open thread, if its part is read.
    fn open_invite(&self) -> Option<Arc<Invite>> {
        let (message, _) = invite_part(self.selected_thread()?)?;
        match self.invites.parts.get(&message.id)? {
            Part::Read(invite) => Some(invite.clone()),
            Part::Loading | Part::Unreadable => None,
        }
    }

    /// Read the calendar part of the open thread, then find its event. A part
    /// that came with the message costs nothing. Else it is one
    /// `messages.attachments.get`, as for a file of the mail.
    pub(super) fn load_invite(&mut self, cx: &mut Context<Self>) {
        // Demo mode has the scope, unless a scene took it away.
        if self.fixture.is_some() && self.invites.scope.is_none() {
            self.invites.scope = Some(true);
        }
        let Some(thread) = self.selected_thread() else {
            return;
        };
        if self.partial(&thread.id) {
            return;
        }
        let Some((message, part)) = invite_part(thread) else {
            return;
        };
        let (message, part) = (message.id.clone(), part.clone());
        if self.invites.parts.contains_key(&message) {
            return self.find_event(&message, cx);
        }
        if part.size > ics::MAX_BYTES as u64 {
            self.invites.parts.insert(message, Part::Unreadable);
            return;
        }
        if let AttachmentBody::Data(bytes) = &part.body {
            let read = ics::parse(bytes);
            return self.invite_read(&message, read, cx);
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.invites.parts.insert(message.clone(), Part::Loading);
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let id = message.clone();
            let bytes = cx
                .background_executor()
                .spawn(async move { gmail.attachment(&id, &part) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                match bytes {
                    Ok(bytes) => this.invite_read(&message, ics::parse(&bytes), cx),
                    // The next open tries again.
                    Err(_) => {
                        this.invites.parts.remove(&message);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn invite_read(&mut self, message: &str, read: Result<Invite, ics::Refused>, cx: &mut Context<Self>) {
        let part = match read {
            Ok(invite) => Part::Read(Arc::new(invite)),
            Err(refused) => {
                eprintln!("fax: calendar part not read: {refused:?}");
                Part::Unreadable
            }
        };
        self.invites.parts.insert(message.to_string(), part);
        self.find_event(message, cx);
        cx.notify();
    }

    /// Find the event of the invite of `message` in the calendar, once per session.
    fn find_event(&mut self, message: &str, cx: &mut Context<Self>) {
        let Some(Part::Read(invite)) = self.invites.parts.get(message) else {
            return;
        };
        let invite = invite.clone();
        if invite.method != Method::Request || invite.instance || invite.uid.is_empty() {
            return;
        }
        // A failed search runs again when the thread opens again.
        let known = matches!(self.invites.events.get(&invite.uid), Some(Lookup::Looking | Lookup::Found(_)));
        if known || self.invites.scope != Some(true) {
            return;
        }
        // Demo mode: the event is in the calendar, with the answer of the part.
        if self.fixture.is_some() {
            let answer = invite
                .attendees
                .iter()
                .find(|person| person.email.eq_ignore_ascii_case(&self.me))
                .map_or(Answer::NeedsAction, |person| person.answer);
            let event =
                Event { id: format!("demo-{}", invite.uid), email: self.me.clone(), answer, start: None, end: None };
            self.invites.events.insert(invite.uid.clone(), Lookup::Found(Found::Event(event)));
            return cx.notify();
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let uid = invite.uid.clone();
        self.invites.events.insert(uid.clone(), Lookup::Looking);
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let key = uid.clone();
            let found = cx
                .background_executor()
                .spawn(async move { calendar::find(gmail.auth().map_err(|_| Failure::Offline)?, &key) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                let lookup = match found {
                    Ok(found) => Lookup::Found(found),
                    Err(failure) => {
                        eprintln!("fax: calendar lookup failed: {failure}");
                        Lookup::Failed(failure)
                    }
                };
                this.invites.events.insert(uid, lookup);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Check the scope of the answers when the session starts.
    pub(super) fn check_calendar_scope(&mut self, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if self.fixture.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let permitted = cx
                .background_executor()
                .spawn(async move { calendar::permitted(gmail.auth()?) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                if let Ok(permitted) = permitted {
                    this.invites.scope = Some(permitted);
                    this.load_invite(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// `⇧A`, `⇧T` and `⇧N` on the open thread. True when the key answered an invite.
    pub(super) fn invite_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let answer = match key {
            "a" => Answer::Accepted,
            "t" => Answer::Tentative,
            "n" => Answer::Declined,
            _ => return false,
        };
        self.answer_invite(answer, cx)
    }

    /// Send `answer` for the invite of the open thread. The card shows it at
    /// once. True when the invite has buttons.
    pub(super) fn answer_invite(&mut self, answer: Answer, cx: &mut Context<Self>) -> bool {
        let Some(invite) = self.open_invite() else {
            return false;
        };
        let lookup = self.invites.events.get(&invite.uid);
        let Some(Answering::Buttons(before)) = answering(&invite, self.invites.scope, lookup) else {
            return false;
        };
        let Some(Lookup::Found(Found::Event(event))) = lookup.cloned() else {
            return false;
        };
        if self.invites.busy.is_some() || before == answer {
            return true;
        }
        let uid = invite.uid.clone();
        let set = |this: &mut Fax, answer: Answer| {
            if let Some(Lookup::Found(Found::Event(event))) = this.invites.events.get_mut(&uid) {
                event.answer = answer;
            }
        };
        set(self, answer);
        let name = label(answer);
        if self.fixture.is_some() {
            self.set_status(format!("{name} (demo)"), cx);
            return true;
        }
        let Some(gmail) = self.gmail.clone() else {
            set(self, before);
            return true;
        };
        self.invites.busy = Some(uid.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { calendar::answer(gmail.auth()?, &event, answer) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                this.invites.busy = None;
                match result {
                    Ok(()) => this.set_status(name, cx),
                    Err(error) => {
                        let set = |this: &mut Fax| {
                            if let Some(Lookup::Found(Found::Event(event))) = this.invites.events.get_mut(&uid) {
                                event.answer = before;
                            }
                        };
                        set(this);
                        let unsure = error.chain().any(|cause| cause.is::<crate::net::Unsure>());
                        let text = if unsure {
                            format!("The answer may not have reached Google Calendar: {error}. Check it there.")
                        } else {
                            format!("Answer not sent: {error}")
                        };
                        this.set_status(text, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// The card of the open thread, below the subject.
    pub(super) fn render_invite(&self, thread: &Thread, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (message, _) = invite_part(thread)?;
        let Some(Part::Read(invite)) = self.invites.parts.get(&message.id) else {
            return None;
        };
        let lookup = self.invites.events.get(&invite.uid);
        let answering = answering(invite, self.invites.scope, lookup)?;
        let cancelled = invite.method == Method::Cancel;
        let line = |name: &'static str, text: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .text_color(p.text_secondary)
                .child(icon(name, p.text_tertiary))
                .child(div().min_w_0().truncate().child(text))
        };
        let title = if invite.summary.is_empty() { "Event without a title".to_string() } else { invite.summary.to_string() };
        let (start, end) = match lookup {
            Some(Lookup::Found(Found::Event(event))) => (event.start, event.end),
            _ => (None, None),
        };
        let time = ics::time_text(
            placed(invite.start.as_ref(), start).as_ref(),
            placed(invite.end.as_ref(), end).as_ref(),
        );
        let busy = self.invites.busy.as_deref() == Some(invite.uid.as_str());
        let footer = match answering {
            Answering::Note(note) => div()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(note),
            Answering::Buttons(chosen) => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().mr_1().text_color(p.text_tertiary).child("Going?"))
                .children(BUTTONS.iter().map(|&(answer, id, icon_name, text, key)| {
                    let on = chosen == answer;
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap_2()
                        .h_7()
                        .pl_2()
                        .pr(px(5.))
                        .rounded(theme::RADIUS_6)
                        .border_1()
                        .border_color(if on { p.brand } else { p.border_strong })
                        .when(on, |button| button.bg(p.selected))
                        .text_color(if on { p.text } else { p.text_secondary })
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .cursor_pointer()
                        .when(!on && !busy, |button| button.hover(|style| style.bg(p.hover).text_color(p.text)))
                        .child(icon(icon_name, if on { p.brand } else { p.text_tertiary }))
                        .child(text)
                        .child(kbd(key, p))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.answer_invite(answer, cx);
                        }))
                }))
                .when(busy, |row| row.child(div().text_color(p.text_tertiary).child("Sending…"))),
        };
        Some(
            div()
                .id("invite")
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(theme::RADIUS_8)
                .border_1()
                .border_color(p.border)
                .bg(p.elevated)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(icon(if cancelled { "calendar-x" } else { "calendar" }, p.text_tertiary))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(theme::WEIGHT_MEDIUM)
                                .when(cancelled, |title| title.line_through().text_color(p.text_secondary))
                                .child(title),
                        ),
                )
                .when(!time.is_empty(), |card| card.child(line("clock", time)))
                .when(!invite.location.is_empty(), |card| card.child(line("map-pin", invite.location.clone())))
                .children(people(invite).map(|people| line("users", people)))
                .child(div().pt_1().child(footer)),
        )
    }

    /// The row "Answers to invites" of the settings page.
    pub(super) fn render_calendar_settings(&self, p: Palette) -> Div {
        // Demo mode has the scope, unless a scene took it away.
        let scope = self.invites.scope.or(self.fixture.is_some().then_some(true));
        let (value, help) = match scope {
            Some(true) => (
                "On",
                "Accept, Maybe and Decline on an invite go to Google Calendar, and the organizer gets the answer.",
            ),
            Some(false) => (
                "Off",
                "Sign in again to turn it on. Until then, an invite shows the event without the answer buttons.",
            ),
            None => ("Off", "Fax did not check the permission for Google Calendar yet."),
        };
        let on = scope == Some(true);
        settings::row(if on { "calendar-check" } else { "calendar-off" }, "Answers to invites")
            .help(help)
            .control(div().text_color(if on { p.text } else { p.text_secondary }).child(value))
            .render(p)
    }
}

fn label(answer: Answer) -> &'static str {
    match answer {
        Answer::Accepted => "Accepted",
        Answer::Tentative => "Maybe",
        Answer::Declined => "Declined",
        Answer::NeedsAction => "No answer",
    }
}

/// `Theo Brandt (organizer) · Alex Morgan, Maya Okafor and 3 more`.
fn people(invite: &Invite) -> Option<String> {
    const SHOWN: usize = 3;
    let organizer = invite.organizer.as_ref().filter(|o| !o.label().is_empty());
    let guests: Vec<&str> = invite
        .attendees
        .iter()
        .filter(|a| organizer.is_none_or(|o| o.email.is_empty() || !a.email.eq_ignore_ascii_case(&o.email)))
        .map(|a| a.label())
        .filter(|label| !label.is_empty())
        .collect();
    let mut parts = Vec::new();
    if let Some(organizer) = organizer {
        parts.push(format!("{} (organizer)", organizer.label()));
    }
    if !guests.is_empty() {
        let more = guests.len().saturating_sub(SHOWN) + invite.more;
        let shown = guests[..guests.len().min(SHOWN)].join(", ");
        parts.push(if more > 0 { format!("{shown} and {more} more") } else { shown });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::TestAppContext;

    use super::{API_OFF, Answering, CANCELLED, Lookup, MISSING, NOT_REACHED, Part, SIGN_IN, answering, invite_part, people, placed};
    use crate::calendar::{Event, Failure, Found};
    use crate::gmail::{Attachment, AttachmentBody};
    use crate::ics::{self, Answer, Invite};
    use crate::ui::Fax;
    use crate::ui::test_support::{inbox, open, press};

    const INVITE: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:u1@example.com\r\n\
SUMMARY:Planning\r\nDTSTART:20270312T090000Z\r\n\
ORGANIZER;CN=Theo Brandt:mailto:theo@example.com\r\n\
ATTENDEE;CN=Theo Brandt;PARTSTAT=ACCEPTED:mailto:theo@example.com\r\n\
ATTENDEE;CN=Alex Morgan;PARTSTAT=NEEDS-ACTION:mailto:alex@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn invite(method: &str) -> Invite {
        ics::parse(INVITE.replace("METHOD:REQUEST", method).as_bytes()).unwrap()
    }

    fn event(answer: Answer) -> Lookup {
        Lookup::Found(Found::Event(Event { id: "e".into(), email: "alex@example.com".into(), answer, start: None, end: None }))
    }

    #[test]
    fn a_project_without_the_calendar_api_gets_its_own_note_and_a_network_error_the_old_one() {
        let request = invite("METHOD:REQUEST");
        let off = Lookup::Failed(Failure::Http(403, "accessNotConfigured".into()));
        assert_eq!(answering(&request, Some(true), Some(&off)), Some(Answering::Note(API_OFF)));
        for failure in [Failure::Network, Failure::Http(403, "insufficientPermissions".into()), Failure::Auth, Failure::Parse("eof")] {
            let lookup = Lookup::Failed(failure);
            assert_eq!(answering(&request, Some(true), Some(&lookup)), Some(Answering::Note(NOT_REACHED)));
        }
    }

    #[test]
    fn the_times_of_google_calendar_place_a_zone_without_rules() {
        let wall = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap().and_hms_opt(8, 30, 0).unwrap();
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-10T13:30:00Z").unwrap().to_utc();
        let zone = || "Eastern Standard Time".to_string();
        let local = ics::When::Local(wall, Some(zone()));
        assert_eq!(placed(Some(&local), Some(at)), Some(ics::When::Zoned(at, wall, zone())));
        // Without the event in the calendar, the time stays as it is.
        assert_eq!(placed(Some(&local), None), Some(local.clone()));
        // A floating time, a time in UTC and a day do not change.
        let floating = ics::When::Local(wall, None);
        assert_eq!(placed(Some(&floating), Some(at)), Some(floating.clone()));
        assert_eq!(placed(None, Some(at)), None);
    }

    #[test]
    fn only_a_request_has_buttons_and_a_cancel_has_a_note() {
        let found = event(Answer::NeedsAction);
        let request = invite("METHOD:REQUEST");
        assert_eq!(answering(&request, Some(true), Some(&found)), Some(Answering::Buttons(Answer::NeedsAction)));
        assert_eq!(answering(&invite("METHOD:CANCEL"), Some(true), Some(&found)), Some(Answering::Note(CANCELLED)));
        for method in ["METHOD:REPLY", "METHOD:PUBLISH", "X-NONE:1"] {
            assert_eq!(answering(&invite(method), Some(true), Some(&found)), None, "{method}");
        }
    }

    #[test]
    fn an_old_sign_in_shows_the_event_without_buttons() {
        let request = invite("METHOD:REQUEST");
        let found = event(Answer::Accepted);
        assert_eq!(answering(&request, Some(false), Some(&found)), Some(Answering::Note(SIGN_IN)));
        assert_eq!(answering(&request, Some(false), None), Some(Answering::Note(SIGN_IN)));
    }

    #[test]
    fn an_event_that_is_not_in_the_calendar_has_no_buttons() {
        let request = invite("METHOD:REQUEST");
        let missing = Lookup::Found(Found::Missing);
        assert_eq!(answering(&request, Some(true), Some(&missing)), Some(Answering::Note(MISSING)));
        assert!(matches!(answering(&request, Some(true), Some(&Lookup::Failed(Failure::Network))), Some(Answering::Note(_))));
        assert!(matches!(answering(&request, Some(true), Some(&Lookup::Looking)), Some(Answering::Note(_))));
        let mut instance = request.clone();
        instance.instance = true;
        assert!(matches!(answering(&instance, Some(true), Some(&event(Answer::Accepted))), Some(Answering::Note(_))));
    }

    #[test]
    fn the_participants_line_names_the_organizer_once() {
        assert_eq!(people(&invite("METHOD:REQUEST")).unwrap(), "Theo Brandt (organizer) · Alex Morgan");
        let mut many = invite("METHOD:REQUEST");
        many.more = 2;
        for n in 0..4 {
            many.attendees.push(ics::Person { name: format!("Guest {n}"), email: String::new(), answer: Answer::NeedsAction });
        }
        assert_eq!(
            people(&many).unwrap(),
            "Theo Brandt (organizer) · Alex Morgan, Guest 0, Guest 1 and 4 more"
        );
    }

    #[test]
    fn a_text_calendar_part_comes_before_an_ics_file() {
        let mut thread = crate::ui::test_support::thread("t");
        let part = |id: &str, name: &str, mime: &str| Attachment {
            part_id: id.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 1,
            content_id: None,
            inline: false,
            body: AttachmentBody::Data(Vec::new()),
        };
        thread.messages[0].attachments = vec![part("1", "invite.ics", "application/ics"), part("2", "", "text/calendar")];
        assert_eq!(invite_part(&thread).unwrap().1.part_id, "2");
        thread.messages[0].attachments.truncate(1);
        assert_eq!(invite_part(&thread).unwrap().1.part_id, "1");
        thread.messages[0].attachments.clear();
        assert!(invite_part(&thread).is_none());
    }

    /// The inbox of `inbox` with the invite in a message of thread "b", open,
    /// and the event in the calendar.
    fn with_invite(cx: &mut TestAppContext, demo: bool) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>) {
        let (window, fax) = inbox(cx, demo);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = fax.threads.iter_mut().find(|t| t.id == "b").unwrap();
                thread.messages[0].attachments.push(Attachment {
                    part_id: "9".into(),
                    name: "invite.ics".into(),
                    mime_type: "text/calendar".into(),
                    size: INVITE.len() as u64,
                    content_id: None,
                    inline: false,
                    body: AttachmentBody::Data(INVITE.as_bytes().to_vec()),
                });
                fax.invites.scope = Some(true);
                fax.invites.events.insert("u1@example.com".into(), event(Answer::NeedsAction));
            })
        });
        open(cx, window, "b");
        (window, fax)
    }

    fn answer(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Answer {
        cx.read(|cx| match fax.read(cx).invites.events.get("u1@example.com") {
            Some(Lookup::Found(Found::Event(event))) => event.answer,
            other => panic!("no event: {other:?}"),
        })
    }

    #[gpui_kit::test]
    fn a_failed_answer_shows_the_answer_from_before_again(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, false);
        cx.read(|cx| assert!(matches!(fax.read(cx).invites.parts.values().next(), Some(Part::Read(_)))));
        press(cx, window, "shift-a");
        // The card shows the answer at once.
        assert_eq!(answer(cx, &fax), Answer::Accepted);
        cx.read(|cx| assert_eq!(fax.read(cx).invites.busy.as_deref(), Some("u1@example.com")));
        // A key while the answer is on its way sends nothing more.
        press(cx, window, "shift-n");
        assert_eq!(answer(cx, &fax), Answer::Accepted);
        // Without network, the request fails, and the answer from before returns.
        cx.run_until_parked();
        assert_eq!(answer(cx, &fax), Answer::NeedsAction);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.invites.busy.is_none());
            assert!(fax.status.starts_with("Answer not sent"), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn a_failed_search_runs_again_when_the_thread_opens_again(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, false);
        cx.update(|cx| fax.update(cx, |fax, _| fax.invites.events.insert("u1@example.com".into(), Lookup::Failed(Failure::Network))));
        open(cx, window, "a");
        open(cx, window, "b");
        cx.read(|cx| assert_eq!(fax.read(cx).invites.events.get("u1@example.com"), Some(&Lookup::Looking)));
        // Without network, the search fails again.
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(fax.read(cx).invites.events.get("u1@example.com"), Some(&Lookup::Failed(Failure::Offline))));
    }

    #[gpui_kit::test]
    fn demo_mode_answers_at_once_and_sends_nothing(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| fax.fixture = Some(Vec::new())));
        press(cx, window, "shift-t");
        cx.run_until_parked();
        assert_eq!(answer(cx, &fax), Answer::Tentative);
        cx.read(|cx| assert_eq!(fax.read(cx).status.as_ref(), "Maybe (demo)"));
    }

    #[gpui_kit::test]
    fn an_old_sign_in_has_no_answer_keys(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, false);
        cx.update(|cx| fax.update(cx, |fax, _| fax.invites.scope = Some(false)));
        press(cx, window, "shift-a");
        cx.run_until_parked();
        assert_eq!(answer(cx, &fax), Answer::NeedsAction);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.invites.busy.is_none());
            assert!(fax.status.is_empty(), "{}", fax.status);
        });
    }
}
