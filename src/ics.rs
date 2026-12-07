//! The calendar part of an invite mail (`text/calendar`, or an `.ics` file).
//! It is hostile input. The parser reads only the properties of the card:
//! `METHOD`, and of the first `VEVENT`: `UID`, `SUMMARY`, `DTSTART`, `DTEND`,
//! `LOCATION`, `ORGANIZER`, `ATTENDEE` with `CN` and `PARTSTAT`, and
//! `RECURRENCE-ID`. Of a `VTIMEZONE`, it reads `TZID`, and of its `STANDARD`
//! and `DAYLIGHT` blocks `DTSTART`, `TZOFFSETFROM`, `TZOFFSETTO` and `RRULE`.
//! It ignores each other property and component, also `DESCRIPTION`, `URL`
//! and `ATTACH`. The values are text only. Fax never opens, loads or runs a
//! value.
//!
//! Time zones: a time with `Z` is UTC, and the card shows it in the local time
//! zone. A time with `TZID` gets its offset from the `VTIMEZONE` of the part,
//! because Fax has no zone database. Fax reads a change of the offset at
//! `DTSTART`, or a yearly `RRULE` with one `BYMONTH` and one `BYDAY` with a
//! number, such as `BYDAY=-1SU`. The card then shows the local time first, and
//! the time in the zone of the event after it. A time with `TZID` and without
//! rules that Fax can read shows as it is, with the name of the zone. A time
//! without `Z` or `TZID` is a floating time and shows as it is.

use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Utc, Weekday};

/// The largest calendar part that Fax reads, in bytes.
pub const MAX_BYTES: usize = 256 * 1024;
/// The longest content line after unfolding, in bytes. A longer line is not
/// read: its property is missing.
pub const MAX_LINE: usize = 8 * 1024;
/// The most content lines that Fax reads. A part with more is refused.
pub const MAX_LINES: usize = 5_000;
/// The most attendees that the card keeps. `Invite::more` counts the others.
pub const MAX_ATTENDEES: usize = 100;
/// The longest text of a value on the card, in characters.
const MAX_TEXT: usize = 300;

/// What the mail asks for (RFC 5546).
#[derive(Clone, Debug, PartialEq)]
pub enum Method {
    /// An invite or a change of an event. Only this shows the answer buttons.
    Request,
    /// The organizer cancelled the event.
    Cancel,
    /// An attendee answered.
    Reply,
    /// Another method, such as `PUBLISH` or `COUNTER`.
    Other,
    /// No `METHOD`: a calendar file, not an invite.
    Missing,
}

/// The answer of an attendee (`PARTSTAT`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    NeedsAction,
    Accepted,
    Tentative,
    Declined,
}

impl Answer {
    fn parse(value: &str) -> Self {
        match value.to_ascii_uppercase().as_str() {
            "ACCEPTED" => Answer::Accepted,
            "TENTATIVE" => Answer::Tentative,
            "DECLINED" => Answer::Declined,
            _ => Answer::NeedsAction,
        }
    }

    /// The value of `responseStatus` in the Google Calendar API.
    pub fn api(self) -> &'static str {
        match self {
            Answer::NeedsAction => "needsAction",
            Answer::Accepted => "accepted",
            Answer::Tentative => "tentative",
            Answer::Declined => "declined",
        }
    }

    /// The answer of a `responseStatus` value. An unknown value has no answer.
    pub fn from_api(value: &str) -> Self {
        match value {
            "accepted" => Answer::Accepted,
            "tentative" => Answer::Tentative,
            "declined" => Answer::Declined,
            _ => Answer::NeedsAction,
        }
    }
}

/// An organizer or an attendee.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    /// `CN`, or empty.
    pub name: String,
    /// The address of a `mailto:` value, or empty.
    pub email: String,
    pub answer: Answer,
}

impl Person {
    /// The name, or else the address.
    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.email } else { &self.name }
    }
}

/// A date or a time of `DTSTART` or `DTEND`.
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    /// `VALUE=DATE`: an event of a whole day.
    Date(NaiveDate),
    /// A time with `Z`.
    Utc(DateTime<Utc>),
    /// A time with `TZID` (the name of the zone), or a floating time (`None`).
    Local(NaiveDateTime, Option<String>),
    /// A time with `TZID` and a known offset: the instant, the time in the zone
    /// of the event, and the name of the zone.
    Zoned(DateTime<Utc>, NaiveDateTime, String),
}

/// The fields of the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub method: Method,
    pub uid: String,
    pub summary: String,
    pub start: Option<When>,
    pub end: Option<When>,
    pub location: String,
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    /// The attendees after the first `MAX_ATTENDEES`.
    pub more: usize,
    /// The event is one changed instance of a repeating event (`RECURRENCE-ID`).
    pub instance: bool,
}

/// Why Fax does not read a calendar part.
#[derive(Debug, PartialEq)]
pub enum Refused {
    TooLarge,
    TooManyLines,
    NoEvent,
}

/// Read the invite of a calendar part.
pub fn parse(bytes: &[u8]) -> Result<Invite, Refused> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    let content = String::from_utf8_lossy(bytes);
    let lines = unfold(&content)?;
    let mut method = Method::Missing;
    let mut invite: Option<Invite> = None;
    // The components from `VCALENDAR` down. Only properties directly in the
    // first `VEVENT` count.
    let mut stack: Vec<String> = Vec::new();
    let mut done = false;
    let mut zones: Vec<Vtimezone> = Vec::new();
    for line in lines.iter().filter_map(|line| line.as_deref()) {
        let Some((name, params, value)) = split(line) else {
            continue;
        };
        match name.as_str() {
            "BEGIN" => {
                let component = value.trim().to_ascii_uppercase();
                if component == "VEVENT" && stack.last().map(String::as_str) == Some("VCALENDAR") && invite.is_none() && !done {
                    invite = Some(Invite {
                        method: Method::Missing,
                        uid: String::new(),
                        summary: String::new(),
                        start: None,
                        end: None,
                        location: String::new(),
                        organizer: None,
                        attendees: Vec::new(),
                        more: 0,
                        instance: false,
                    });
                }
                let place: Vec<&str> = stack.iter().map(String::as_str).collect();
                match (place.as_slice(), component.as_str()) {
                    (["VCALENDAR"], "VTIMEZONE") => zones.push(Vtimezone::default()),
                    (["VCALENDAR", "VTIMEZONE"], "STANDARD" | "DAYLIGHT") => {
                        if let Some(zone) = zones.last_mut() {
                            zone.observances.push(Observance::default());
                        }
                    }
                    _ => {}
                }
                stack.push(component);
                continue;
            }
            "END" => {
                if stack.pop().as_deref() == Some("VEVENT") && stack.len() == 1 && invite.is_some() {
                    done = true;
                }
                continue;
            }
            _ => {}
        }
        let place: Vec<&str> = stack.iter().map(String::as_str).collect();
        match place.as_slice() {
            ["VCALENDAR"] if name == "METHOD" => {
                method = match value.trim().to_ascii_uppercase().as_str() {
                    "REQUEST" => Method::Request,
                    "CANCEL" => Method::Cancel,
                    "REPLY" => Method::Reply,
                    _ => Method::Other,
                };
            }
            ["VCALENDAR", "VTIMEZONE"] if name == "TZID" => {
                if let Some(zone) = zones.last_mut() {
                    zone.id = clean(value);
                }
            }
            ["VCALENDAR", "VTIMEZONE", "STANDARD" | "DAYLIGHT"] => {
                let Some(observance) = zones.last_mut().and_then(|zone| zone.observances.last_mut()) else {
                    continue;
                };
                match name.as_str() {
                    "DTSTART" => observance.start = date_time(value),
                    "TZOFFSETFROM" => observance.from = utc_offset(value),
                    "TZOFFSETTO" => observance.to = utc_offset(value),
                    "RRULE" => observance.rule = Some(value.to_string()),
                    _ => {}
                }
            }
            ["VCALENDAR", "VEVENT"] if !done => {
                let Some(event) = invite.as_mut() else {
                    continue;
                };
                match name.as_str() {
                    "UID" => event.uid = clean(value),
                    "SUMMARY" => event.summary = text(value),
                    "LOCATION" => event.location = text(value),
                    "DTSTART" => event.start = when(&params, value),
                    "DTEND" => event.end = when(&params, value),
                    "RECURRENCE-ID" => event.instance = true,
                    "ORGANIZER" => event.organizer = Some(person(&params, value)),
                    "ATTENDEE" if event.attendees.len() < MAX_ATTENDEES => {
                        event.attendees.push(person(&params, value))
                    }
                    "ATTENDEE" => event.more += 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let mut invite = invite.ok_or(Refused::NoEvent)?;
    invite.method = method;
    for when in [&mut invite.start, &mut invite.end] {
        if let Some(When::Local(wall, Some(id))) = when.clone()
            && let Some(offset) = zones.iter().find(|zone| zone.id == id).and_then(|zone| offset(zone, wall))
            && let Some(utc) = wall.checked_sub_signed(TimeDelta::seconds(offset.into()))
        {
            *when = Some(When::Zoned(Utc.from_utc_datetime(&utc), wall, id));
        }
    }
    Ok(invite)
}

/// A `VTIMEZONE`.
#[derive(Default)]
struct Vtimezone {
    id: String,
    observances: Vec<Observance>,
}

/// A `STANDARD` or `DAYLIGHT` block of a `VTIMEZONE`.
#[derive(Default)]
struct Observance {
    /// The first change to this offset, in the time before the change.
    start: Option<NaiveDateTime>,
    /// The offsets before and after the change, in seconds.
    from: Option<i32>,
    to: Option<i32>,
    /// The text of `RRULE`. Without it, the offset changes once, at `start`.
    rule: Option<String>,
}

/// The UTC offset in seconds of the time `wall` in `zone`: the `TZOFFSETTO` of
/// the last change at or before `wall`. Before the first change, it is the
/// `TZOFFSETFROM` of the first change. `None` when a block has no `DTSTART` or
/// `TZOFFSETTO`, or a rule that Fax does not read.
fn offset(zone: &Vtimezone, wall: NaiveDateTime) -> Option<i32> {
    let mut last: Option<(NaiveDateTime, i32)> = None;
    let mut first: Option<(NaiveDateTime, i32)> = None;
    for observance in &zone.observances {
        let (start, to) = (observance.start?, observance.to?);
        let changes = match &observance.rule {
            None => vec![start],
            Some(rule) => {
                let rule = yearly(rule)?;
                (wall.year() - 1..=wall.year())
                    .filter_map(|year| nth_weekday(year, rule.month, rule.nth, rule.day))
                    .map(|date| date.and_time(start.time()))
                    .filter(|change| *change >= start && rule.until.is_none_or(|until| *change <= until))
                    .collect()
            }
        };
        for change in changes.into_iter().filter(|change| *change <= wall) {
            if last.is_none_or(|(at, _)| change > at) {
                last = Some((change, to));
            }
        }
        if first.is_none_or(|(at, _)| start < at) {
            first = Some((start, observance.from.unwrap_or(to)));
        }
    }
    last.or(first).map(|(_, offset)| offset)
}

/// A yearly change of the offset: the `nth` `day` of `month`, until `until`.
struct Yearly {
    month: u32,
    nth: i32,
    day: Weekday,
    until: Option<NaiveDateTime>,
}

/// An `RRULE` such as `FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU`, with one month and
/// one day with a number. `None` for each other rule.
fn yearly(rule: &str) -> Option<Yearly> {
    let (mut every_year, mut month, mut by_day, mut until) = (false, None, None, None);
    for part in rule.trim().split(';') {
        let (key, value) = part.split_once('=')?;
        let value = value.trim();
        match key.trim().to_ascii_uppercase().as_str() {
            "FREQ" => every_year = value.eq_ignore_ascii_case("YEARLY"),
            "INTERVAL" if value == "1" => {}
            "BYMONTH" => month = value.parse::<u32>().ok().filter(|month| (1..=12).contains(month)),
            "BYDAY" => by_day = Some(value.to_ascii_uppercase()),
            "UNTIL" => until = Some(date_time(value)?),
            "WKST" => {}
            _ => return None,
        }
    }
    let by_day = by_day?;
    let split = by_day.len().checked_sub(2)?;
    let day = match by_day.get(split..)? {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    };
    let nth = by_day.get(..split)?.parse::<i32>().ok().filter(|nth| *nth != 0 && nth.abs() <= 5)?;
    every_year.then_some(Yearly { month: month?, nth, day, until })
}

/// The `nth` `day` of the month, such as the second Sunday (2) or the last
/// Sunday (-1). `None` when the month does not have it.
fn nth_weekday(year: i32, month: u32, nth: i32, day: Weekday) -> Option<NaiveDate> {
    if nth > 0 {
        return NaiveDate::from_weekday_of_month_opt(year, month, day, nth as u8);
    }
    let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1) } else { NaiveDate::from_ymd_opt(year, month + 1, 1) };
    let last = next?.pred_opt()?;
    let back = (last.weekday().num_days_from_monday() + 7 - day.num_days_from_monday()) % 7;
    let date = last.checked_sub_days(Days::new(u64::from(back) + 7 * (nth.unsigned_abs() as u64 - 1)))?;
    (date.month() == month).then_some(date)
}

/// A local time such as `20261210T083000`, or a date such as `20261210` (its
/// end). A `Z` at the end is ignored.
fn date_time(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    let value = value.strip_suffix('Z').unwrap_or(value);
    NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S")
        .ok()
        .or_else(|| NaiveDate::parse_from_str(value, "%Y%m%d").ok()?.and_hms_opt(23, 59, 59))
}

/// An offset such as `+0100`, `-0500` or `+053000`, in seconds.
fn utc_offset(value: &str) -> Option<i32> {
    let value = value.trim();
    let sign = match value.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let digits = &value[1..];
    if !matches!(digits.len(), 4 | 6) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = |at: usize| digits.get(at..at + 2).map_or(0, |pair| pair.parse::<i32>().unwrap_or(0));
    let (hours, minutes, seconds) = (number(0), number(2), number(4));
    (hours < 24 && minutes < 60 && seconds < 60).then_some(sign * (hours * 3600 + minutes * 60 + seconds))
}

/// The content lines, with folded lines joined (RFC 5545 3.1). A line longer
/// than `MAX_LINE` is `None`.
fn unfold(text: &str) -> Result<Vec<Option<String>>, Refused> {
    let mut lines: Vec<Option<String>> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            if let Some(line) = last {
                if line.len() + rest.len() > MAX_LINE {
                    *last = None;
                } else {
                    line.push_str(rest);
                }
            }
            continue;
        }
        if raw.is_empty() {
            continue;
        }
        if lines.len() == MAX_LINES {
            return Err(Refused::TooManyLines);
        }
        lines.push((raw.len() <= MAX_LINE).then(|| raw.to_string()));
    }
    Ok(lines)
}

/// The parameters of a property: each name in upper case, and its value.
type Params = Vec<(String, String)>;

/// The name in upper case, the parameters, and the value.
fn split(line: &str) -> Option<(String, Params, &str)> {
    // The first `:` outside quotes ends the name and the parameters.
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(index, c)| {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(index),
            _ => {}
        }
        None
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = Vec::new();
    let (mut part, mut quoted) = (String::new(), false);
    for c in head.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut part)),
            _ => part.push(c),
        }
    }
    parts.push(part);
    let mut parts = parts.into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|param| {
            let (key, value) = param.split_once('=')?;
            Some((key.trim().to_ascii_uppercase(), value.to_string()))
        })
        .collect();
    Some((name, params, value))
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
}

/// A `TEXT` value without its escapes, on one line.
fn text(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push(' '),
            Some(other) => out.push(other),
            None => {}
        }
    }
    clean(&out)
}

/// Text without control characters and direction marks, with one space
/// between words, at most `MAX_TEXT` characters.
pub(crate) fn clean(value: &str) -> String {
    let words: Vec<&str> = value.split_whitespace().collect();
    let joined = words.join(" ");
    let mut out: String = joined
        .chars()
        .filter(|c| !c.is_control() && !crate::attachments::direction_mark(*c))
        .take(MAX_TEXT + 1)
        .collect();
    if out.chars().count() > MAX_TEXT {
        out = out.chars().take(MAX_TEXT - 1).collect::<String>() + "…";
    }
    out
}

fn person(params: &[(String, String)], value: &str) -> Person {
    let value = value.trim();
    let email = match value.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &value[7..],
        _ => "",
    };
    // An address has one `@` and no space, quote or angle bracket.
    let valid = email.matches('@').count() == 1
        && !email.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\"'(),;:\\".contains(c));
    Person {
        name: param(params, "CN").map(clean).unwrap_or_default(),
        email: if valid { clean(email) } else { String::new() },
        answer: param(params, "PARTSTAT").map(Answer::parse).unwrap_or(Answer::NeedsAction),
    }
}

fn when(params: &[(String, String)], value: &str) -> Option<When> {
    let value = value.trim();
    let date = param(params, "VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE"));
    if date || value.len() == 8 {
        return NaiveDate::parse_from_str(value, "%Y%m%d").ok().map(When::Date);
    }
    if let Some(utc) = value.strip_suffix('Z') {
        let time = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some(When::Utc(Utc.from_utc_datetime(&time)));
    }
    let time = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    let zone = param(params, "TZID").map(clean).filter(|zone| !zone.is_empty());
    Some(When::Local(time, zone))
}

/// The time of the card, such as `Thu 12 Mar 2026, 09:00 – 17:00`, in the local
/// time zone. A time of another zone ends with the time in that zone, such as
/// `(08:30 – 09:00 Eastern Standard Time)`. A time of a zone without an offset
/// ends with the name of the zone.
pub fn time_text(start: Option<&When>, end: Option<&When>) -> String {
    time_text_in(start, end, &Local)
}

/// What follows the time on the card.
enum Suffix {
    /// The name of a zone without an offset.
    Name(String),
    /// The time in the zone of the event, and the name of the zone.
    Event(NaiveDateTime, String),
}

fn time_text_in<Z: TimeZone>(start: Option<&When>, end: Option<&When>, zone: &Z) -> String {
    let Some(start) = start else {
        return String::new();
    };
    // The time in `zone`, and what follows it.
    let shown = |when: &When| match when {
        When::Utc(time) => Some((time.with_timezone(zone).naive_local(), None)),
        When::Zoned(at, wall, name) => {
            Some((at.with_timezone(zone).naive_local(), Some(Suffix::Event(*wall, name.clone()))))
        }
        When::Local(time, name) => Some((*time, name.clone().map(Suffix::Name))),
        When::Date(_) => None,
    };
    match (start, end) {
        (When::Date(first), end) => {
            // The end date of a day event is the day after the event.
            let last = match end {
                Some(When::Date(after)) if *after > *first => after.pred_opt().unwrap_or(*after),
                _ => *first,
            };
            if last == *first { day(*first) } else { format!("{} – {}", day(*first), day(last)) }
        }
        (start, end) => {
            let Some((from, suffix)) = shown(start) else {
                return String::new();
            };
            let to = end.and_then(shown);
            let text = span(from, to.as_ref().map(|(to, _)| *to), true);
            match suffix {
                None => text,
                Some(Suffix::Name(name)) => format!("{text} ({name})"),
                Some(Suffix::Event(wall, _)) if wall == from => text,
                Some(Suffix::Event(wall, name)) => {
                    let end = match to {
                        Some((_, Some(Suffix::Event(end, _)))) => Some(end),
                        _ => None,
                    };
                    format!("{text} ({} {name})", span(wall, end, wall.date() != from.date()))
                }
            }
        }
    }
}

fn day(date: NaiveDate) -> String {
    date.format("%a %-d %b %Y").to_string()
}

/// `Thu 12 Mar 2026, 09:00 – 17:00`, or without the first day `09:00 – 17:00`.
/// An end on another day has its day.
fn span(from: NaiveDateTime, to: Option<NaiveDateTime>, with_day: bool) -> String {
    let start = if with_day {
        format!("{}, {}", day(from.date()), from.format("%H:%M"))
    } else {
        from.format("%H:%M").to_string()
    };
    match to {
        Some(to) if to.date() == from.date() => format!("{start} – {}", to.format("%H:%M")),
        Some(to) if to > from => format!("{start} – {}, {}", day(to.date()), to.format("%H:%M")),
        _ => start,
    }
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;

    const INVITE: &str = "BEGIN:VCALENDAR\r\n\
PRODID:-//Example//Calendar//EN\r\n\
VERSION:2.0\r\n\
METHOD:REQUEST\r\n\
BEGIN:VTIMEZONE\r\n\
TZID:Europe/Berlin\r\n\
BEGIN:STANDARD\r\n\
TZOFFSETTO:+0100\r\n\
END:STANDARD\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\n\
DTSTART;TZID=Europe/Berlin:20270312T090000\r\n\
DTEND;TZID=Europe/Berlin:20270312T103000\r\n\
UID:abc123@example.com\r\n\
ORGANIZER;CN=Theo Brandt:mailto:theo.brandt@example.com\r\n\
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=\r\n \
 TRUE;CN=Alex Morgan;X-NUM-GUESTS=0:mailto:alex.morgan@example.com\r\n\
ATTENDEE;PARTSTAT=ACCEPTED;CN=\"Brandt, Theo\":mailto:theo.brandt@example.com\r\n\
SUMMARY:Spring workshop\\, planning\r\n\
LOCATION:Old library\\, room 2\r\n\
DESCRIPTION:<script>alert(1)</script><a href=\"javascript:alert(1)\">Join</a>\r\n\
URL:https://example.com/track\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
SUMMARY:Alarm text\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    fn with(method: &str) -> String {
        INVITE.replace("METHOD:REQUEST", method)
    }

    #[test]
    fn a_valid_invite_gives_the_fields_of_the_card() {
        let invite = parse(INVITE.as_bytes()).unwrap();
        assert_eq!(invite.method, Method::Request);
        assert_eq!(invite.uid, "abc123@example.com");
        assert_eq!(invite.summary, "Spring workshop, planning");
        assert_eq!(invite.location, "Old library, room 2");
        let start = NaiveDate::from_ymd_opt(2027, 3, 12).unwrap().and_hms_opt(9, 0, 0).unwrap();
        assert_eq!(invite.start, Some(When::Local(start, Some("Europe/Berlin".into()))));
        let organizer = invite.organizer.clone().unwrap();
        assert_eq!((organizer.name.as_str(), organizer.email.as_str()), ("Theo Brandt", "theo.brandt@example.com"));
        assert_eq!(invite.attendees.len(), 2);
        assert!(!invite.instance);
        assert_eq!(
            time_text(invite.start.as_ref(), invite.end.as_ref()),
            "Fri 12 Mar 2027, 09:00 – 10:30 (Europe/Berlin)"
        );
    }

    #[test]
    fn folded_lines_are_joined_and_quoted_parameters_keep_their_separators() {
        let invite = parse(INVITE.as_bytes()).unwrap();
        // The parameter `RSVP=TRUE` was folded into two lines.
        let alex = &invite.attendees[0];
        assert_eq!((alex.name.as_str(), alex.email.as_str(), alex.answer), ("Alex Morgan", "alex.morgan@example.com", Answer::NeedsAction));
        let theo = &invite.attendees[1];
        assert_eq!((theo.name.as_str(), theo.answer), ("Brandt, Theo", Answer::Accepted));
        // A tab also folds, and LF without CR also ends a line.
        let tab = INVITE.replace("\r\n", "\n").replace("SUMMARY:Spring workshop\\, planning", "SUMMARY:Spring\n\t workshop");
        assert_eq!(parse(tab.as_bytes()).unwrap().summary, "Spring workshop");
    }

    #[test]
    fn the_summary_of_an_alarm_and_the_description_are_not_read() {
        let invite = parse(INVITE.as_bytes()).unwrap();
        assert_ne!(invite.summary, "Alarm text");
        let all = format!("{invite:?}");
        assert!(!all.contains("script") && !all.contains("javascript:") && !all.contains("https://example.com/track"));
    }

    #[test]
    fn each_method_is_read_and_a_missing_method_is_missing() {
        assert_eq!(parse(with("METHOD:CANCEL").as_bytes()).unwrap().method, Method::Cancel);
        assert_eq!(parse(with("METHOD:REPLY").as_bytes()).unwrap().method, Method::Reply);
        assert_eq!(parse(with("METHOD:PUBLISH").as_bytes()).unwrap().method, Method::Other);
        assert_eq!(parse(with("X-NOTHING:1").as_bytes()).unwrap().method, Method::Missing);
        // A `METHOD` in the event is not the method of the calendar.
        let inside = with("X-NOTHING:1").replace("UID:abc", "METHOD:REQUEST\r\nUID:abc");
        assert_eq!(parse(inside.as_bytes()).unwrap().method, Method::Missing);
    }

    #[test]
    fn a_part_above_the_size_limit_is_refused() {
        let mut big = INVITE.to_string();
        big.push_str(&"X".repeat(MAX_BYTES));
        assert_eq!(parse(big.as_bytes()), Err(Refused::TooLarge));
    }

    #[test]
    fn a_huge_line_is_not_read_and_the_rest_is() {
        let long = format!("SUMMARY:{}", "A".repeat(MAX_LINE));
        let text = INVITE.replace("SUMMARY:Spring workshop\\, planning", &long);
        let invite = parse(text.as_bytes()).unwrap();
        assert_eq!(invite.summary, "");
        assert_eq!(invite.uid, "abc123@example.com");
        // A long line in folded pieces is not read either.
        let pieces = format!("SUMMARY:{}", vec!["B".repeat(70); 200].join("\r\n "));
        let text = INVITE.replace("SUMMARY:Spring workshop\\, planning", &pieces);
        assert_eq!(parse(text.as_bytes()).unwrap().summary, "");
        // A text below the line limit is cut on the card.
        let text = INVITE.replace("Spring workshop\\, planning", &"C".repeat(1_000));
        assert_eq!(parse(text.as_bytes()).unwrap().summary.chars().count(), MAX_TEXT);
    }

    #[test]
    fn too_many_lines_are_refused() {
        let lines = "X-A:1\r\n".repeat(MAX_LINES);
        let text = INVITE.replace("URL:", &format!("{lines}URL:"));
        assert_eq!(parse(text.as_bytes()), Err(Refused::TooManyLines));
    }

    #[test]
    fn many_attendees_are_counted_above_the_limit() {
        let many: String = (0..MAX_ATTENDEES + 25)
            .map(|n| format!("ATTENDEE;CN=Guest {n}:mailto:guest{n}@example.com\r\n"))
            .collect();
        let text = INVITE.replace("SUMMARY:", &format!("{many}SUMMARY:"));
        let invite = parse(text.as_bytes()).unwrap();
        assert_eq!(invite.attendees.len(), MAX_ATTENDEES);
        assert_eq!(invite.more, 27);
    }

    #[test]
    fn missing_fields_give_empty_values_and_no_event_is_refused() {
        let bare = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let invite = parse(bare.as_bytes()).unwrap();
        assert_eq!((invite.uid.as_str(), invite.summary.as_str(), invite.start.clone(), invite.organizer.clone()), ("", "", None, None));
        assert_eq!(time_text(None, None), "");
        let none = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n";
        assert_eq!(parse(none.as_bytes()), Err(Refused::NoEvent));
        // A `VEVENT` outside the calendar is not read.
        assert_eq!(parse(b"BEGIN:VEVENT\r\nUID:x\r\nEND:VEVENT\r\n"), Err(Refused::NoEvent));
        assert_eq!(parse(b""), Err(Refused::NoEvent));
        assert_eq!(parse(&[0xff, 0xfe, 0x00, 0x01]), Err(Refused::NoEvent));
    }

    #[test]
    fn hostile_values_stay_text_and_bad_addresses_are_dropped() {
        let text = INVITE
            .replace("SUMMARY:Spring workshop\\, planning", "SUMMARY:<img src=x onerror=alert(1)>\u{202e}gnp.exe\u{7}")
            .replace("CN=Theo Brandt:mailto:theo.brandt@example.com", "CN=Theo Brandt:javascript:alert(1)")
            .replace("LOCATION:Old library\\, room 2", "LOCATION:https://evil.example.com/meet");
        let invite = parse(text.as_bytes()).unwrap();
        // The text stays as it is, as text. The card never renders HTML.
        assert_eq!(invite.summary, "<img src=x onerror=alert(1)>gnp.exe");
        assert_eq!(invite.organizer.unwrap().email, "");
        // A URL is text on the card. Fax does not make it a link.
        assert_eq!(invite.location, "https://evil.example.com/meet");
        let bad = parse(INVITE.replace("mailto:alex.morgan@example.com", "mailto:a@b@c\"<x>").as_bytes()).unwrap();
        assert_eq!(bad.attendees[0].email, "");
    }

    #[test]
    fn bad_dates_are_missing_and_each_date_form_is_read() {
        let bad = INVITE.replace("DTSTART;TZID=Europe/Berlin:20270312T090000", "DTSTART:20271345T990000");
        assert_eq!(parse(bad.as_bytes()).unwrap().start, None);
        let utc = INVITE.replace("DTSTART;TZID=Europe/Berlin:20270312T090000", "DTSTART:20270312T080000Z");
        let start = parse(utc.as_bytes()).unwrap().start.unwrap();
        let expected = Utc.with_ymd_and_hms(2027, 3, 12, 8, 0, 0).unwrap();
        assert_eq!(start, When::Utc(expected));
        // A time in UTC shows in the local zone.
        let local = expected.with_timezone(&Local);
        assert!(time_text(Some(&start), None).ends_with(&local.format("%H:%M").to_string()));
        let floating = INVITE.replace("DTSTART;TZID=Europe/Berlin:", "DTSTART:");
        assert!(matches!(parse(floating.as_bytes()).unwrap().start, Some(When::Local(_, None))));
        let day = INVITE
            .replace("DTSTART;TZID=Europe/Berlin:20270312T090000", "DTSTART;VALUE=DATE:20270312")
            .replace("DTEND;TZID=Europe/Berlin:20270312T103000", "DTEND;VALUE=DATE:20270314");
        let invite = parse(day.as_bytes()).unwrap();
        assert_eq!(time_text(invite.start.as_ref(), invite.end.as_ref()), "Fri 12 Mar 2027 – Sat 13 Mar 2027");
        let one = day.replace("20270314", "20270313");
        let invite = parse(one.as_bytes()).unwrap();
        assert_eq!(time_text(invite.start.as_ref(), invite.end.as_ref()), "Fri 12 Mar 2027");
    }

    #[test]
    fn a_changed_instance_of_a_repeating_event_is_marked() {
        let text = INVITE.replace("UID:abc", "RECURRENCE-ID;TZID=Europe/Berlin:20270312T090000\r\nUID:abc");
        assert!(parse(text.as_bytes()).unwrap().instance);
    }

    #[test]
    fn the_answers_map_to_the_calendar_api() {
        for answer in [Answer::NeedsAction, Answer::Accepted, Answer::Tentative, Answer::Declined] {
            assert_eq!(Answer::from_api(answer.api()), answer);
        }
        assert_eq!(Answer::parse("delegated"), Answer::NeedsAction);
    }

    /// The `VTIMEZONE` that Outlook and Zoom send for New York, with a Windows
    /// name and rules from the year 1601.
    const EASTERN: &str = "BEGIN:VTIMEZONE\r\n\
TZID:Eastern Standard Time\r\n\
BEGIN:STANDARD\r\n\
DTSTART:16010101T020000\r\n\
TZOFFSETFROM:-0400\r\n\
TZOFFSETTO:-0500\r\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\r\n\
END:STANDARD\r\n\
BEGIN:DAYLIGHT\r\n\
DTSTART:16010101T020000\r\n\
TZOFFSETFROM:-0500\r\n\
TZOFFSETTO:-0400\r\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\r\n\
END:DAYLIGHT\r\n\
END:VTIMEZONE\r\n";

    /// Central Europe, with a negative `BYDAY` and the `VTIMEZONE` after the event.
    const CENTRAL: &str = "BEGIN:VTIMEZONE\r\n\
TZID:W. Europe Standard Time\r\n\
BEGIN:DAYLIGHT\r\n\
DTSTART:19810329T020000\r\n\
TZOFFSETFROM:+0100\r\n\
TZOFFSETTO:+0200\r\n\
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\n\
END:DAYLIGHT\r\n\
BEGIN:STANDARD\r\n\
DTSTART:19961027T030000\r\n\
TZOFFSETFROM:+0200\r\n\
TZOFFSETTO:+0100\r\n\
RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\n\
END:STANDARD\r\n\
END:VTIMEZONE\r\n";

    /// An invite at `start` and `end` in `zone`, with the `VTIMEZONE` blocks
    /// `before` and `after` the event.
    fn zoned(before: &str, after: &str, zone: &str, start: &str, end: &str) -> Invite {
        let text = format!(
            "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n{before}BEGIN:VEVENT\r\nUID:z@example.com\r\n\
DTSTART;TZID=\"{zone}\":{start}\r\nDTEND;TZID={zone}:{end}\r\nEND:VEVENT\r\n{after}END:VCALENDAR\r\n"
        );
        parse(text.as_bytes()).unwrap()
    }

    /// The instant of a `When::Zoned`.
    fn instant(when: Option<&When>) -> DateTime<Utc> {
        match when {
            Some(When::Zoned(at, _, _)) => *at,
            other => panic!("not resolved: {other:?}"),
        }
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn a_windows_zone_with_standard_and_daylight_time_gives_the_instant() {
        let at = |start: &str| instant(zoned(EASTERN, "", "Eastern Standard Time", start, start).start.as_ref());
        // Standard time, -05:00.
        assert_eq!(at("20261210T083000"), utc(2026, 12, 10, 13, 30));
        assert_eq!(at("20270115T083000"), utc(2027, 1, 15, 13, 30));
        // Daylight time, -04:00.
        assert_eq!(at("20270715T083000"), utc(2027, 7, 15, 12, 30));
        // Both sides of the change on Sunday 14 March 2027 (the second Sunday).
        assert_eq!(at("20270313T100000"), utc(2027, 3, 13, 15, 0));
        assert_eq!(at("20270315T100000"), utc(2027, 3, 15, 14, 0));
        // Both sides of the change on Sunday 7 November 2027 (the first Sunday).
        assert_eq!(at("20271106T100000"), utc(2027, 11, 6, 14, 0));
        assert_eq!(at("20271108T100000"), utc(2027, 11, 8, 15, 0));
    }

    #[test]
    fn a_negative_byday_counts_from_the_end_of_the_month() {
        let at = |start: &str| instant(zoned("", CENTRAL, "W. Europe Standard Time", start, start).start.as_ref());
        // The last Sunday of March 2027 is the 28th, of October 2027 the 31st.
        assert_eq!(at("20270327T120000"), utc(2027, 3, 27, 11, 0));
        assert_eq!(at("20270329T120000"), utc(2027, 3, 29, 10, 0));
        assert_eq!(at("20271030T120000"), utc(2027, 10, 30, 10, 0));
        assert_eq!(at("20271101T120000"), utc(2027, 11, 1, 11, 0));
        assert_eq!(at("20270115T120000"), utc(2027, 1, 15, 11, 0));
    }

    #[test]
    fn the_card_shows_the_local_time_first_and_the_time_of_the_event_zone_after() {
        let invite = zoned(EASTERN, "", "Eastern Standard Time", "20261210T083000", "20261210T090000");
        let text = |offset: i32| {
            let zone = FixedOffset::east_opt(offset * 3600).unwrap();
            time_text_in(invite.start.as_ref(), invite.end.as_ref(), &zone)
        };
        assert_eq!(text(1), "Thu 10 Dec 2026, 14:30 – 15:00 (08:30 – 09:00 Eastern Standard Time)");
        // Another day in the local zone: the time of the event zone has its day.
        assert_eq!(text(13), "Fri 11 Dec 2026, 02:30 – 03:00 (Thu 10 Dec 2026, 08:30 – 09:00 Eastern Standard Time)");
        // The same time in the local zone: no second time.
        assert_eq!(text(-5), "Thu 10 Dec 2026, 08:30 – 09:00");
    }

    #[test]
    fn a_zone_without_rules_a_floating_time_and_a_day_stay_as_they_are() {
        // No `VTIMEZONE`: the text of the zone, as before.
        let bare = zoned("", "", "Eastern Standard Time", "20261210T083000", "20261210T090000");
        let wall = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap().and_hms_opt(8, 30, 0).unwrap();
        assert_eq!(bare.start, Some(When::Local(wall, Some("Eastern Standard Time".into()))));
        let utc_zone = FixedOffset::east_opt(0).unwrap();
        assert_eq!(
            time_text_in(bare.start.as_ref(), bare.end.as_ref(), &utc_zone),
            "Thu 10 Dec 2026, 08:30 – 09:00 (Eastern Standard Time)"
        );
        // A rule that Fax does not read, and a block without `DTSTART`.
        let odd = EASTERN.replace("BYDAY=2SU;BYMONTH=3", "BYMONTHDAY=8,9,10,11,12,13,14;BYDAY=SU;BYMONTH=3");
        assert!(matches!(zoned(&odd, "", "Eastern Standard Time", "20261210T083000", "20261210T090000").start, Some(When::Local(..))));
        assert!(matches!(parse(INVITE.as_bytes()).unwrap().start, Some(When::Local(..))));
        // Another `TZID` than the one of the `VTIMEZONE`.
        assert!(matches!(zoned(EASTERN, "", "Pacific Standard Time", "20261210T083000", "20261210T090000").start, Some(When::Local(..))));
        // A floating time and a day do not change.
        let floating = INVITE.replace("DTSTART;TZID=Europe/Berlin:", "DTSTART:").replace("DTEND;TZID=Europe/Berlin:", "DTEND:");
        let invite = parse(floating.as_bytes()).unwrap();
        assert_eq!(time_text_in(invite.start.as_ref(), invite.end.as_ref(), &utc_zone), "Fri 12 Mar 2027, 09:00 – 10:30");
        let day = format!(
            "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n{EASTERN}BEGIN:VEVENT\r\nUID:d@example.com\r\n\
DTSTART;VALUE=DATE:20261210\r\nDTEND;VALUE=DATE:20261211\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let invite = parse(day.as_bytes()).unwrap();
        assert_eq!(invite.start, Some(When::Date(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap())));
        assert_eq!(time_text_in(invite.start.as_ref(), invite.end.as_ref(), &utc_zone), "Thu 10 Dec 2026");
    }
}
