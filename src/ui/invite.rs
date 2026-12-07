//! The invite card of the open thread. A message with a calendar part
//! (`text/calendar`, or an `.ics` file) shows the event below the subject:
//! title, time, place and participants. The mail view is a web view with
//! JavaScript off, so the card is GPUI.
//!
//! The card has three parts: a tile with the date, the event, and the agenda
//! of the day of the event. When the card is narrow, the agenda goes below the
//! event.
//!
//! Only `METHOD:REQUEST` shows the answer control: Yes (`⇧A`), Maybe (`⇧T`)
//! and No (`⇧N`), and "Add note…" (`⇧C`). `METHOD:CANCEL` shows the card with
//! a note and no control. A `REPLY`, another method or no method shows no card:
//! the part is then a file of the mail.
//!
//! An answer changes the card at once. When Google Calendar refuses it, the
//! card shows the answer from before again, and the status line tells why. The
//! note goes with the answer. See `calendar.rs` for the requests. Demo mode
//! sends nothing and shows the events of `demo::agenda`.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::{Fax, icon, settings};
use crate::calendar::{self, Event, Failure, Found, Item, Span};
use crate::{attachments, demo};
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
    /// The agenda of the day of each invite, by message id.
    pub(super) agendas: HashMap<String, Agenda>,
    /// The open field of the note.
    pub(super) note: Option<NoteField>,
}

/// The events of the day of an invite.
pub(super) enum Agenda {
    Loading,
    Ready(Arc<Vec<Item>>),
    Failed,
}

/// The field of the note to the organizer.
pub(super) struct NoteField {
    /// The `UID` of the invite.
    uid: String,
    input: Entity<InputState>,
    _events: Subscription,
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

/// A row of the agenda.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    /// "All day", or the start in the local zone, such as "09:30".
    pub(super) time: String,
    pub(super) title: String,
    pub(super) kind: RowKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RowKind {
    /// The event of the invite.
    Invite,
    /// An event that blocks a part of the time of the invite.
    Conflict,
    Other,
}

/// The time of the invite. A floating time is in `zone`. `None` when a time
/// has a zone without a known offset.
pub(super) fn invite_span<Z: TimeZone>(start: Option<&ics::When>, end: Option<&ics::When>, zone: &Z) -> Option<Span> {
    use ics::When;
    let instant = |when: &When| match when {
        When::Utc(at) | When::Zoned(at, _, _) => Some(*at),
        When::Local(wall, None) => zone.from_local_datetime(wall).earliest().map(|at| at.to_utc()),
        When::Local(_, Some(_)) | When::Date(_) => None,
    };
    match start? {
        When::Date(first) => {
            let after = match end {
                Some(When::Date(after)) if after > first => *after,
                _ => first.succ_opt()?,
            };
            Some(Span::Days(*first, after))
        }
        start => {
            let from = instant(start)?;
            let to = end.and_then(instant).unwrap_or(from);
            Some(Span::Time(from, to.max(from)))
        }
    }
}

/// The day of the agenda: the first day of the invite in `zone`.
pub(super) fn agenda_day<Z: TimeZone>(span: Span, zone: &Z) -> NaiveDate {
    match span {
        Span::Days(first, _) => first,
        Span::Time(from, _) => from.with_timezone(zone).date_naive(),
    }
}

/// The start of `day` and the start of the next day in `zone`. A midnight in
/// the gap of a change of the clock takes the offset of UTC.
pub(super) fn day_bounds<Z: TimeZone>(day: NaiveDate, zone: &Z) -> (DateTime<Utc>, DateTime<Utc>) {
    let midnight = |day: NaiveDate| {
        let wall = day.and_time(chrono::NaiveTime::MIN);
        zone.from_local_datetime(&wall).earliest().map_or_else(|| wall.and_utc(), |at| at.to_utc())
    };
    (midnight(day), midnight(day.succ_opt().unwrap_or(day)))
}

/// True when two times overlap. A time without length is one instant.
/// Times that only touch do not overlap.
fn overlaps(a: (DateTime<Utc>, DateTime<Utc>), b: (DateTime<Utc>, DateTime<Utc>)) -> bool {
    let instant = chrono::TimeDelta::seconds(1);
    a.0 < b.1.max(b.0 + instant) && b.0 < a.1.max(a.0 + instant)
}

/// The agenda of the day of the invite `span`: the events of whole days first,
/// then the events in the order of their start. The invite is one of the rows.
/// A free event is never a conflict, and an invite of whole days has none.
pub(super) fn rows<Z: TimeZone>(items: &[Item], uid: &str, title: &str, span: Span, zone: &Z) -> Vec<Row> {
    const ALL_DAY: &str = "All day";
    let day = agenda_day(span, zone);
    let (from, to) = day_bounds(day, zone);
    let clock = |at: DateTime<Utc>| at.max(from).with_timezone(zone).naive_local().format("%H:%M").to_string();
    let invite = Row { time: String::new(), title: title.to_string(), kind: RowKind::Invite };
    let mut days = Vec::new();
    let mut times = Vec::new();
    match span {
        Span::Days(..) => days.push(Row { time: ALL_DAY.into(), ..invite }),
        Span::Time(start, _) => times.push((start, Row { time: clock(start), ..invite })),
    }
    for item in items.iter().filter(|item| uid.is_empty() || item.uid != uid) {
        match item.span {
            Span::Days(first, after) if first <= day && day < after => {
                days.push(Row { time: ALL_DAY.into(), title: item.title.clone(), kind: RowKind::Other });
            }
            Span::Time(start, end) if start < to && (end > from || start >= from) => {
                let conflict = match span {
                    Span::Time(a, b) => !item.free && overlaps((start, end), (a, b)),
                    Span::Days(..) => false,
                };
                let kind = if conflict { RowKind::Conflict } else { RowKind::Other };
                times.push((start, Row { time: clock(start), title: item.title.clone(), kind }));
            }
            _ => {}
        }
    }
    // A stable sort keeps the invite before an event with the same start.
    times.sort_by_key(|(start, row)| (*start, row.kind != RowKind::Invite));
    days.into_iter().chain(times.into_iter().map(|(_, row)| row)).collect()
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

/// The labels and keys of the segments of the answer control.
const BUTTONS: [(Answer, &str, &str, &str); 3] = [
    (Answer::Accepted, "invite-accept", "Yes", "⇧A"),
    (Answer::Tentative, "invite-maybe", "Maybe", "⇧T"),
    (Answer::Declined, "invite-decline", "No", "⇧N"),
];

/// The most guests that the card names. A chip counts the others.
const GUESTS_SHOWN: usize = 6;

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
            self.find_event(&message, cx);
            return self.load_agenda(&message, cx);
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
        self.load_agenda(message, cx);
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
            let event = Event {
                id: format!("demo-{}", invite.uid),
                email: self.me.clone(),
                answer,
                start: None,
                end: None,
                optional: false,
                comment: String::new(),
            };
            self.invites.events.insert(invite.uid.clone(), Lookup::Found(Found::Event(event)));
            return cx.notify();
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let uid = invite.uid.clone();
        let message = message.to_string();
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
                // A zone without rules gets its offset from the event.
                this.load_agenda(&message, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The time of `invite`, with the times of its event in the calendar.
    fn span_of(&self, invite: &Invite) -> Option<Span> {
        let (start, end) = match self.invites.events.get(&invite.uid) {
            Some(Lookup::Found(Found::Event(event))) => (event.start, event.end),
            _ => (None, None),
        };
        let (start, end) = (placed(invite.start.as_ref(), start), placed(invite.end.as_ref(), end));
        invite_span(start.as_ref(), end.as_ref(), &chrono::Local)
    }

    /// Get the events of the day of the invite of `message`, once per session.
    /// A failed request runs again when the thread opens again. It needs the
    /// scope of the answers and the time of the invite.
    fn load_agenda(&mut self, message: &str, cx: &mut Context<Self>) {
        let Some(Part::Read(invite)) = self.invites.parts.get(message) else {
            return;
        };
        let invite = invite.clone();
        let known = matches!(self.invites.agendas.get(message), Some(Agenda::Loading | Agenda::Ready(_)));
        if invite.method != Method::Request || self.invites.scope != Some(true) || known {
            return;
        }
        let Some(span) = self.span_of(&invite) else {
            return;
        };
        let message = message.to_string();
        if self.fixture.is_some() {
            self.invites.agendas.insert(message, Agenda::Ready(Arc::new(demo::agenda(span))));
            return cx.notify();
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let (from, to) = day_bounds(agenda_day(span, &chrono::Local), &chrono::Local);
        self.invites.agendas.insert(message.clone(), Agenda::Loading);
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let day = cx
                .background_executor()
                .spawn(async move { calendar::day(gmail.auth().map_err(|_| Failure::Offline)?, from, to) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                let agenda = match day {
                    Ok(items) => Agenda::Ready(Arc::new(items)),
                    Err(failure) => {
                        eprintln!("fax: calendar agenda failed: {failure}");
                        Agenda::Failed
                    }
                };
                this.invites.agendas.insert(message, agenda);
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

    /// `⇧A`, `⇧T`, `⇧N` and `⇧C` on the open thread. True when the key was for
    /// an invite with the answer control.
    pub(super) fn invite_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let answer = match key {
            "a" => Answer::Accepted,
            "t" => Answer::Tentative,
            "n" => Answer::Declined,
            "c" => return self.open_invite_note(window, cx),
            _ => return false,
        };
        self.answer_invite(answer, window, cx)
    }

    /// The invite of the open thread and its event, when the card has the
    /// answer control.
    fn answerable(&self) -> Option<(Arc<Invite>, Event)> {
        let invite = self.open_invite()?;
        let lookup = self.invites.events.get(&invite.uid);
        let Some(Answering::Buttons(_)) = answering(&invite, self.invites.scope, lookup) else {
            return None;
        };
        let Some(Lookup::Found(Found::Event(event))) = lookup.cloned() else {
            return None;
        };
        Some((invite, event))
    }

    /// Open the field of the note, with the note that the calendar has. True
    /// when the invite has the answer control.
    fn open_invite_note(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((invite, event)) = self.answerable() else {
            return false;
        };
        if self.invites.note.as_ref().is_some_and(|note| note.uid == invite.uid) {
            if let Some(note) = &self.invites.note {
                note.input.update(cx, |input, cx| input.focus(window, cx));
            }
            return true;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Note to the organizer"));
        input.update(cx, |input, cx| {
            input.set_value(event.comment.clone(), window, cx);
            input.focus(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.send_invite_note(window, cx);
            }
        });
        self.invites.note = Some(NoteField { uid: invite.uid.clone(), input, _events: events });
        cx.notify();
        true
    }

    /// Enter in the field of the note: send the note with the answer of the
    /// user. Without an answer, the status line asks for one.
    fn send_invite_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, event)) = self.answerable() else {
            return;
        };
        if event.answer == Answer::NeedsAction {
            return self.set_status("Choose Yes, Maybe or No to send the note.", cx);
        }
        self.answer_invite(event.answer, window, cx);
    }

    /// Escape in the field of the note closes it. True when it was open.
    pub(super) fn close_invite_note(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.invites.note.take().is_none() {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Send `answer` for the invite of the open thread, with the text of the
    /// open field of the note, or else the note from before. The card shows
    /// both at once. True when the invite has the answer control.
    pub(super) fn answer_invite(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((invite, event)) = self.answerable() else {
            return false;
        };
        let uid = invite.uid.clone();
        let (before, note_before) = (event.answer, event.comment.clone());
        let note = match &self.invites.note {
            Some(field) if field.uid == uid => field.input.read(cx).value().trim().to_string(),
            _ => note_before.clone(),
        };
        if self.invites.busy.is_some() {
            return true;
        }
        self.close_invite_note(window, cx);
        if before == answer && note == note_before {
            return true;
        }
        let set = |this: &mut Fax, answer: Answer, note: &str| {
            if let Some(Lookup::Found(Found::Event(event))) = this.invites.events.get_mut(&uid) {
                event.answer = answer;
                event.comment = note.to_string();
            }
        };
        set(self, answer, &note);
        let name = label(answer);
        if self.fixture.is_some() {
            self.set_status(format!("{name} (demo)"), cx);
            return true;
        }
        let Some(gmail) = self.gmail.clone() else {
            set(self, before, &note_before);
            return true;
        };
        self.invites.busy = Some(uid.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let sent = note.clone();
            let result = cx
                .background_executor()
                .spawn(async move { calendar::answer(gmail.auth()?, &event, answer, &sent) })
                .await;
            this.update(cx, |this, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                this.invites.busy = None;
                match result {
                    Ok(()) => this.set_status(name, cx),
                    Err(error) => {
                        if let Some(Lookup::Found(Found::Event(event))) = this.invites.events.get_mut(&uid) {
                            event.answer = before;
                            event.comment = note_before;
                        }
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
        let event = match lookup {
            Some(Lookup::Found(Found::Event(event))) => Some(event),
            _ => None,
        };
        let time = ics::time_text(
            placed(invite.start.as_ref(), event.and_then(|e| e.start)).as_ref(),
            placed(invite.end.as_ref(), event.and_then(|e| e.end)).as_ref(),
        );
        let span = self.span_of(invite);
        let busy = self.invites.busy.as_deref() == Some(invite.uid.as_str());
        let note_field = self.invites.note.as_ref().filter(|note| note.uid == invite.uid);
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
                .child(
                    div()
                        .flex()
                        .h_7()
                        .rounded(theme::RADIUS_8)
                        .border_1()
                        .border_color(p.border_strong)
                        .overflow_hidden()
                        .children(BUTTONS.iter().enumerate().map(|(index, &(answer, id, text, key))| {
                            let on = chosen == answer;
                            div()
                                .id(id)
                                .flex()
                                .items_center()
                                .gap_1()
                                .h_full()
                                .pl(px(8.))
                                .pr(px(4.))
                                .when(index > 0, |segment| segment.border_l_1().border_color(p.border_strong))
                                .when(on, |segment| segment.bg(p.selected))
                                .text_color(if on { p.text } else { p.text_secondary })
                                .font_weight(if on { theme::WEIGHT_SEMIBOLD } else { theme::WEIGHT_MEDIUM })
                                .cursor_pointer()
                                .when(!on && !busy, |segment| segment.hover(|style| style.bg(p.hover).text_color(p.text)))
                                .child(text)
                                .child(kbd(key, p))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.answer_invite(answer, window, cx);
                                }))
                        })),
                )
                .when(note_field.is_none(), |row| {
                    let text = if event.is_some_and(|e| !e.comment.is_empty()) { "Edit note…" } else { "Add note…" };
                    row.child(
                        div()
                            .id("invite-note")
                            .flex()
                            .items_center()
                            .gap_2()
                            .h_7()
                            .pl_2()
                            .pr(px(5.))
                            .rounded(theme::RADIUS_8)
                            .text_color(p.text_secondary)
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .cursor_pointer()
                            .when(!busy, |button| button.hover(|style| style.bg(p.hover).text_color(p.text)))
                            .child(icon("message-square-text", p.text_tertiary))
                            .child(text)
                            .child(kbd("⇧C", p))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_invite_note(window, cx);
                            })),
                    )
                })
                .when(busy, |row| row.child(div().text_color(p.text_tertiary).child("Sending…"))),
        };
        let event_part = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .when(span.is_none(), |row| {
                        row.child(icon(if cancelled { "calendar-x" } else { "calendar" }, p.text_tertiary))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .when(cancelled, |title| title.line_through().text_color(p.text_secondary))
                            .child(title.clone()),
                    ),
            )
            // The time wraps: the time in the zone of the event is at its end.
            .when(!time.is_empty(), |card| {
                card.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .text_color(p.text_secondary)
                        .child(div().flex().items_center().h(px(20.)).child(icon("clock", p.text_tertiary)))
                        .child(div().min_w_0().child(time)),
                )
            })
            .when(!invite.location.is_empty(), |card| card.child(line("map-pin", invite.location.clone())))
            .children(render_guests(invite, &self.me, event, p))
            .when(event.is_some_and(|e| e.optional), |card| {
                card.child(line("user-round", "Your attendance is optional".to_string()))
            })
            .child(div().pt_1().child(footer))
            .children(note_field.map(|note| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Input::new(&note.input).h(px(28.)).text_size(theme::TEXT_SMALL))
                    .child(
                        div()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child("↵ sends it with your answer"),
                    )
            }))
            .when_some(event.filter(|e| note_field.is_none() && !e.comment.is_empty()), |card, event| {
                card.child(line("message-square-text", format!("Your note: {}", event.comment)))
            });
        let agenda = match (span, self.invites.agendas.get(&message.id)) {
            (Some(span), Some(agenda)) => Some(render_agenda(agenda, invite, &title, span, p)),
            _ => None,
        };
        Some(
            div()
                .id("invite")
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .p_3()
                .rounded(theme::RADIUS_8)
                .border_1()
                .border_color(p.border)
                .bg(p.elevated)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .min_w_0()
                        // Room for the tile and the answer control. The agenda
                        // gets about 38% of a wide card. A narrower card puts
                        // the agenda below.
                        .flex_grow(62.)
                        .flex_basis(px(292.))
                        .children(span.map(|span| date_tile(agenda_day(span, &chrono::Local), cancelled, p)))
                        .child(event_part),
                )
                .children(agenda),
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

/// The organizer first, then the guests, each with the answer of the invite.
/// The answer of the user comes from the calendar (`mine`). The second value
/// counts the guests after `GUESTS_SHOWN`.
pub(super) fn guests<'a>(invite: &'a Invite, me: &str, mine: Option<Answer>) -> (Vec<(&'a str, Answer, bool)>, usize) {
    let is_me = |email: &str| !email.is_empty() && email.eq_ignore_ascii_case(me);
    let answer_of = |person: &ics::Person| match mine {
        Some(answer) if is_me(&person.email) => answer,
        _ => person.answer,
    };
    let organizer = invite.organizer.as_ref().filter(|o| !o.label().is_empty());
    let same = |a: &ics::Person, b: &ics::Person| !b.email.is_empty() && a.email.eq_ignore_ascii_case(&b.email);
    let mut people: Vec<(&str, Answer, bool)> = organizer
        .map(|o| {
            let entry = invite.attendees.iter().find(|a| same(a, o));
            (o.label(), entry.map_or(Answer::Accepted, answer_of), true)
        })
        .into_iter()
        .collect();
    let others = invite
        .attendees
        .iter()
        .filter(|a| organizer.is_none_or(|o| !same(a, o)))
        .filter(|a| !a.label().is_empty());
    let mut more = invite.more;
    for person in others {
        if people.len() < GUESTS_SHOWN + usize::from(organizer.is_some()) {
            people.push((person.label(), answer_of(person), false));
        } else {
            more += 1;
        }
    }
    (people, more)
}

/// The people of the invite as chips, each with a badge for the answer.
fn render_guests(invite: &Invite, me: &str, event: Option<&Event>, p: Palette) -> Option<Div> {
    let (people, more) = guests(invite, event.map_or(me, |e| e.email.as_str()), event.map(|e| e.answer));
    if people.is_empty() {
        return None;
    }
    let chip = || {
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(22.))
            .px(px(6.))
            .rounded(theme::RADIUS_6)
            .bg(p.selected)
            .text_size(theme::TEXT_MINI)
            .text_color(p.text_secondary)
    };
    let badge = |answer: Answer| {
        let (name, color) = match answer {
            Answer::Accepted => ("circle-check", p.green),
            Answer::Tentative => ("circle-question-mark", p.text_tertiary),
            Answer::Declined => ("circle-x", p.destructive_text),
            Answer::NeedsAction => ("circle-dashed", p.text_quaternary),
        };
        icon(name, color).size(px(12.))
    };
    Some(
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(div().flex().items_center().h(px(22.)).child(icon("users", p.text_tertiary)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .min_w_0()
                    .children(people.into_iter().map(|(name, answer, organizer)| {
                        chip()
                            .child(badge(answer))
                            .child(div().text_color(p.text).child(name.to_string()))
                            .when(organizer, |chip| chip.child("· organizer"))
                    }))
                    .when(more > 0, |row| row.child(chip().child(format!("{more} more")))),
            ),
    )
}

/// The tile with the day of the month and the short month.
fn date_tile(day: NaiveDate, cancelled: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .w(px(44.))
        .pt(px(5.))
        .pb(px(6.))
        .rounded(theme::RADIUS_8)
        .border_1()
        .border_color(p.border)
        .bg(p.panel)
        .child(
            div()
                .text_size(theme::TEXT_MICRO)
                .font_weight(theme::WEIGHT_SEMIBOLD)
                .text_color(p.text_tertiary)
                .child(day.format("%b").to_string().to_uppercase()),
        )
        .child(
            div()
                .text_size(theme::TEXT_TITLE)
                .line_height(px(26.))
                .font_weight(theme::WEIGHT_SEMIBOLD)
                .text_color(if cancelled { p.text_secondary } else { p.text })
                .child(day.format("%-d").to_string()),
        )
}

/// The agenda of the day of the invite: the heading, then the rows.
fn render_agenda(agenda: &Agenda, invite: &Invite, title: &str, span: Span, p: Palette) -> Stateful<Div> {
    let day = agenda_day(span, &chrono::Local);
    let note = |text: &'static str| div().px_2().text_size(theme::TEXT_MINI).text_color(p.text_tertiary).child(text);
    let column = div()
        .id("invite-agenda")
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .flex_grow(38.)
        .flex_basis(px(220.))
        .child(
            div()
                .px_2()
                .pb_1()
                .font_weight(theme::WEIGHT_MEDIUM)
                .child(day.format("%A, %-d %B").to_string()),
        );
    match agenda {
        Agenda::Loading => column.child(note("Loading your day…")),
        Agenda::Failed => column.child(note("Fax could not load your calendar for this day.")),
        Agenda::Ready(items) => {
            let rows = rows(items, &invite.uid, title, span, &chrono::Local);
            let alone = rows.len() == 1;
            column
                .children(rows.into_iter().map(|row| agenda_row(row, p)))
                .when(alone, |column| column.child(note("No other events")))
        }
    }
}

/// A row of the agenda: a bar in the color of the kind, the time and the title.
/// The invite has a hatched fill, a conflict is red, and the other events
/// have the accent color.
fn agenda_row(row: Row, p: Palette) -> Div {
    let color = match row.kind {
        RowKind::Conflict => p.red,
        RowKind::Invite | RowKind::Other => p.blue,
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(24.))
        .pl_1()
        .pr_2()
        .rounded(theme::RADIUS_6)
        .text_size(theme::TEXT_MINI)
        .map(|row_div| match row.kind {
            RowKind::Invite => row_div.bg(pattern_slash(color.opacity(0.45), 2., 4.)),
            RowKind::Conflict | RowKind::Other => row_div.bg(color.opacity(0.14)),
        })
        .child(div().flex_none().w(px(3.)).h(px(14.)).rounded_full().bg(color))
        .child(
            div()
                .flex_none()
                .min_w(px(44.))
                .text_color(if row.kind == RowKind::Conflict { p.destructive_text } else { p.text_tertiary })
                .child(row.time),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .when(row.kind == RowKind::Invite, |title| title.font_weight(theme::WEIGHT_MEDIUM))
                .child(if row.title.is_empty() { "Event without a title".to_string() } else { row.title }),
        )
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::{AppContext as _, TestAppContext};

    use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};

    use super::{
        API_OFF, Answering, CANCELLED, Lookup, MISSING, NOT_REACHED, Part, RowKind, SIGN_IN, agenda_day, answering,
        day_bounds, guests, invite_part, invite_span, placed, rows,
    };
    use crate::calendar::{Event, Failure, Found, Item, Span};
    use crate::gmail::{Attachment, AttachmentBody};
    use crate::ics::{self, Answer, Invite};
    use crate::ui::Fax;
    use crate::ui::test_support::{inbox, input, open, press};

    const INVITE: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:u1@example.com\r\n\
SUMMARY:Planning\r\nDTSTART:20270312T090000Z\r\n\
ORGANIZER;CN=Theo Brandt:mailto:theo@example.com\r\n\
ATTENDEE;CN=Theo Brandt;PARTSTAT=ACCEPTED:mailto:theo@example.com\r\n\
ATTENDEE;CN=Alex Morgan;PARTSTAT=NEEDS-ACTION:mailto:alex@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn invite(method: &str) -> Invite {
        ics::parse(INVITE.replace("METHOD:REQUEST", method).as_bytes()).unwrap()
    }

    fn event(answer: Answer) -> Lookup {
        Lookup::Found(Found::Event(Event {
            id: "e".into(),
            email: "alex@example.com".into(),
            answer,
            start: None,
            end: None,
            optional: false,
            comment: String::new(),
        }))
    }

    /// Berlin in winter.
    fn cet() -> FixedOffset {
        FixedOffset::east_opt(3600).unwrap()
    }

    /// 14 January 2027 at `h:m` in Berlin.
    fn at(h: u32, m: u32) -> chrono::DateTime<Utc> {
        cet().with_ymd_and_hms(2027, 1, 14, h, m, 0).unwrap().to_utc()
    }

    fn item(uid: &str, title: &str, span: Span, free: bool) -> Item {
        Item { uid: uid.into(), title: title.into(), span, free }
    }

    fn timed(title: &str, from: (u32, u32), to: (u32, u32)) -> Item {
        item(&format!("{title}@example.com"), title, Span::Time(at(from.0, from.1), at(to.0, to.1)), false)
    }

    #[test]
    fn the_invite_span_uses_the_instant_and_a_floating_time_is_local() {
        let wall = NaiveDate::from_ymd_opt(2027, 1, 14).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let utc = ics::When::Utc(at(10, 0));
        let end = ics::When::Zoned(at(11, 30), wall, "Europe/Berlin".into());
        assert_eq!(invite_span(Some(&utc), Some(&end), &cet()), Some(Span::Time(at(10, 0), at(11, 30))));
        // A floating time is in the zone of the Mac.
        let floating = ics::When::Local(wall, None);
        assert_eq!(invite_span(Some(&floating), None, &cet()), Some(Span::Time(at(10, 0), at(10, 0))));
        // A zone without an offset has no instant.
        let named = ics::When::Local(wall, Some("Somewhere".into()));
        assert_eq!(invite_span(Some(&named), None, &cet()), None);
        // An end before the start is the start.
        assert_eq!(invite_span(Some(&end), Some(&utc), &cet()), Some(Span::Time(at(11, 30), at(11, 30))));
        // Whole days: the end date is the day after the last day.
        let day = |d| NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
        let first = ics::When::Date(day(14));
        assert_eq!(invite_span(Some(&first), None, &cet()), Some(Span::Days(day(14), day(15))));
        assert_eq!(invite_span(Some(&first), Some(&ics::When::Date(day(16))), &cet()), Some(Span::Days(day(14), day(16))));
        assert_eq!(invite_span(None, None, &cet()), None);
    }

    #[test]
    fn the_day_of_the_agenda_is_the_local_day_of_the_start() {
        // 23:30 in Berlin is 22:30 UTC, and 00:30 in Berlin is the next day.
        let late = cet().with_ymd_and_hms(2027, 1, 14, 23, 30, 0).unwrap().to_utc();
        let early = cet().with_ymd_and_hms(2027, 1, 15, 0, 30, 0).unwrap().to_utc();
        let day = |d| NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
        assert_eq!(agenda_day(Span::Time(late, late), &cet()), day(14));
        assert_eq!(agenda_day(Span::Time(early, early), &cet()), day(15));
        assert_eq!(agenda_day(Span::Days(day(14), day(16)), &cet()), day(14));
        assert_eq!(day_bounds(day(14), &cet()), (at(0, 0), cet().with_ymd_and_hms(2027, 1, 15, 0, 0, 0).unwrap().to_utc()));
    }

    #[test]
    fn the_agenda_is_in_order_with_whole_days_first_and_the_invite_marked() {
        let day = |d| NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
        let items = [
            timed("Daily standup", (8, 30), (8, 45)),
            item("freeze@example.com", "Release freeze", Span::Days(day(13), day(16)), false),
            timed("Retro", (15, 0), (16, 0)),
            // The event of the invite itself shows once, as the invite.
            item("u1@example.com", "Planning (calendar copy)", Span::Time(at(10, 0), at(11, 30)), false),
            // Events of other days do not show.
            item("y@example.com", "Yesterday", Span::Days(day(13), day(14)), false),
            timed("Tomorrow", (0, 0), (0, 0)),
        ];
        let mut items = items.to_vec();
        items[5].span = Span::Time(at(0, 0) + chrono::TimeDelta::days(1), at(1, 0) + chrono::TimeDelta::days(1));
        let agenda = rows(&items, "u1@example.com", "Planning", Span::Time(at(10, 0), at(11, 30)), &cet());
        let shown: Vec<(&str, &str, RowKind)> = agenda.iter().map(|r| (r.time.as_str(), r.title.as_str(), r.kind)).collect();
        assert_eq!(
            shown,
            [
                ("All day", "Release freeze", RowKind::Other),
                ("08:30", "Daily standup", RowKind::Other),
                ("10:00", "Planning", RowKind::Invite),
                ("15:00", "Retro", RowKind::Other),
            ]
        );
    }

    #[test]
    fn an_overlap_is_a_conflict_and_an_event_that_ends_at_the_start_is_not() {
        let invite = Span::Time(at(10, 0), at(11, 30));
        let items = [
            timed("Ends at the start", (9, 0), (10, 0)),
            timed("Starts at the end", (11, 30), (12, 0)),
            timed("Overlaps the end", (11, 0), (12, 0)),
            timed("Inside", (10, 15), (10, 45)),
            timed("Around", (9, 0), (13, 0)),
            item("free@example.com", "Free and inside", Span::Time(at(10, 0), at(11, 0)), true),
            timed("No length inside", (10, 30), (10, 30)),
        ];
        let agenda = rows(&items, "u1@example.com", "Planning", invite, &cet());
        let kind = |title: &str| agenda.iter().find(|r| r.title == title).map(|r| r.kind);
        assert_eq!(kind("Ends at the start"), Some(RowKind::Other));
        assert_eq!(kind("Starts at the end"), Some(RowKind::Other));
        assert_eq!(kind("Overlaps the end"), Some(RowKind::Conflict));
        assert_eq!(kind("Inside"), Some(RowKind::Conflict));
        assert_eq!(kind("Around"), Some(RowKind::Conflict));
        assert_eq!(kind("Free and inside"), Some(RowKind::Other));
        assert_eq!(kind("No length inside"), Some(RowKind::Conflict));
        // An invite without an end is one instant: an event that holds it is a conflict.
        let point = rows(&items, "u1@example.com", "Planning", Span::Time(at(10, 0), at(10, 0)), &cet());
        let kind = |title: &str| point.iter().find(|r| r.title == title).map(|r| r.kind);
        assert_eq!(kind("Ends at the start"), Some(RowKind::Other));
        assert_eq!(kind("Around"), Some(RowKind::Conflict));
        assert_eq!(kind("Inside"), Some(RowKind::Other));
    }

    #[test]
    fn an_event_from_the_day_before_starts_at_midnight_and_a_whole_day_invite_has_no_conflict() {
        let night = item("n@example.com", "Night shift", Span::Time(at(0, 0) - chrono::TimeDelta::hours(2), at(9, 0)), false);
        let agenda = rows(std::slice::from_ref(&night), "u1@example.com", "Planning", Span::Time(at(8, 0), at(9, 0)), &cet());
        assert_eq!((agenda[0].time.as_str(), agenda[0].kind), ("00:00", RowKind::Conflict));
        let day = |d| NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
        let all_day = rows(&[night], "u1@example.com", "Offsite", Span::Days(day(14), day(15)), &cet());
        let shown: Vec<(&str, RowKind)> = all_day.iter().map(|r| (r.title.as_str(), r.kind)).collect();
        assert_eq!(shown, [("Offsite", RowKind::Invite), ("Night shift", RowKind::Other)]);
        assert_eq!(all_day[0].time, "All day");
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
    fn the_guests_have_the_organizer_once_first_and_the_answer_of_the_user_from_the_calendar() {
        let request = invite("METHOD:REQUEST");
        assert_eq!(
            guests(&request, "alex@example.com", None),
            (vec![("Theo Brandt", Answer::Accepted, true), ("Alex Morgan", Answer::NeedsAction, false)], 0)
        );
        // The calendar has the newer answer of the user.
        let (people, _) = guests(&request, "ALEX@example.com", Some(Answer::Tentative));
        assert_eq!(people[1], ("Alex Morgan", Answer::Tentative, false));
        let mut many = invite("METHOD:REQUEST");
        many.more = 2;
        for n in 0..7 {
            many.attendees.push(ics::Person { name: format!("Guest {n}"), email: String::new(), answer: Answer::Declined });
        }
        let (people, more) = guests(&many, "alex@example.com", None);
        assert_eq!(people.len(), 1 + super::GUESTS_SHOWN);
        assert_eq!(people[6], ("Guest 4", Answer::Declined, false));
        assert_eq!(more, 2 + 2);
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

    fn note(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> String {
        cx.read(|cx| match fax.read(cx).invites.events.get("u1@example.com") {
            Some(Lookup::Found(Found::Event(event))) => event.comment.clone(),
            other => panic!("no event: {other:?}"),
        })
    }

    #[gpui_kit::test]
    fn the_note_goes_with_the_answer_and_the_card_keeps_it(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| fax.fixture = Some(Vec::new())));
        press(cx, window, "shift-c");
        cx.read(|cx| assert!(fax.read(cx).invites.note.is_some()));
        // The keys of the answers type into the field.
        input(cx, window, "Late by 5 minutes");
        press(cx, window, "enter");
        // Without an answer, Enter asks for one and keeps the field.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.invites.note.is_some());
            assert_eq!(fax.status.as_ref(), "Choose Yes, Maybe or No to send the note.");
        });
        assert_eq!(answer(cx, &fax), Answer::NeedsAction);
        // A click on Maybe sends the answer with the note and closes the field.
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| assert!(fax.answer_invite(Answer::Tentative, window, cx)))
        })
        .unwrap();
        assert_eq!(answer(cx, &fax), Answer::Tentative);
        assert_eq!(note(cx, &fax), "Late by 5 minutes");
        cx.read(|cx| assert!(fax.read(cx).invites.note.is_none()));
        // Enter in the field sends a changed note with the answer from before.
        press(cx, window, "shift-c");
        input(cx, window, ", sorry");
        press(cx, window, "enter");
        assert_eq!(answer(cx, &fax), Answer::Tentative);
        assert_eq!(note(cx, &fax), "Late by 5 minutes, sorry");
        // Escape closes the field and keeps the note.
        press(cx, window, "shift-c");
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).invites.note.is_none()));
        assert_eq!(note(cx, &fax), "Late by 5 minutes, sorry");
    }

    #[gpui_kit::test]
    fn a_failed_answer_also_takes_the_note_back(cx: &mut TestAppContext) {
        let (window, fax) = with_invite(cx, false);
        press(cx, window, "shift-c");
        input(cx, window, "See you there");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.answer_invite(Answer::Accepted, window, cx))
        })
        .unwrap();
        assert_eq!(note(cx, &fax), "See you there");
        // Without network, the request fails.
        cx.run_until_parked();
        assert_eq!((answer(cx, &fax), note(cx, &fax)), (Answer::NeedsAction, String::new()));
    }

    #[gpui_kit::test]
    fn the_agenda_needs_the_scope_and_a_failed_day_runs_again_on_the_next_open(cx: &mut TestAppContext) {
        use super::Agenda;
        let (window, fax) = with_invite(cx, false);
        // A test build sends no request, so the day fails.
        cx.run_until_parked();
        cx.read(|cx| assert!(matches!(fax.read(cx).invites.agendas.values().next(), Some(Agenda::Failed))));
        open(cx, window, "a");
        open(cx, window, "b");
        cx.read(|cx| assert!(matches!(fax.read(cx).invites.agendas.values().next(), Some(Agenda::Loading))));
        cx.run_until_parked();
        // Without the scope, Fax asks for no day.
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.invites.agendas.clear();
                fax.invites.scope = Some(false);
            })
        });
        open(cx, window, "a");
        open(cx, window, "b");
        cx.run_until_parked();
        cx.read(|cx| assert!(fax.read(cx).invites.agendas.is_empty()));
    }

    #[gpui_kit::test]
    fn demo_mode_shows_the_agenda_of_the_fixture(cx: &mut TestAppContext) {
        use super::Agenda;
        let (window, fax) = with_invite(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.fixture = Some(Vec::new());
                fax.invites.agendas.clear();
            })
        });
        open(cx, window, "a");
        open(cx, window, "b");
        cx.read(|cx| match fax.read(cx).invites.agendas.values().next() {
            Some(Agenda::Ready(items)) => assert_eq!(items.len(), 4),
            _ => panic!("no agenda"),
        });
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
