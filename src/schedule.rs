//! Schedule Send. The Gmail API has no send time, so Fax sends a scheduled
//! message itself, when it runs at that time.
//!
//! - A scheduled message is a Gmail draft. The record (`scheduled.json`) has the
//!   draft id, the id of its message at the time of the schedule, the send time in
//!   UTC and the From address. It has no subject, no recipient and no body.
//! - Before the send, Fax reads the draft. When its message id changed or the draft
//!   is gone, a different client changed, sent or deleted it, and Fax does not send.
//! - Fax marks the entry as `sending` before the send request. After a result that
//!   is not known, it reads the draft again before it tries again: a sent draft is
//!   gone. So Fax never sends a message two times.
//! - A message that is late by more than `LATE`, such as after a start or after the
//!   Mac woke from sleep, waits for the user.
//!
//! The rules here have no clock and no requests: the app gives the time `now` in
//! Unix seconds, and the results of its requests.

use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;

use chrono::{DateTime, Datelike, Duration, NaiveTime, Offset, TimeZone};
use serde::{Deserialize, Serialize};

/// The longest delay after the send time at which Fax sends without a question.
pub const LATE: i64 = 15 * 60;
/// The longest wait between two checks of the time. So a check comes soon after a
/// change of the clock or a wake from sleep.
pub const CHECK: i64 = 30;
/// The largest number of entries in `scheduled.json`.
const MAX_ENTRIES: usize = 100;
/// The longest id that the record accepts.
const MAX_ID: usize = 64;
/// The largest send time that the record accepts: the year 3000.
const MAX_TIME: i64 = 32_503_680_000;

/// One scheduled message in `scheduled.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The Gmail draft id.
    pub draft: String,
    /// The id of the message of the draft after the last save of Fax.
    pub message: String,
    /// The send time, in Unix seconds (UTC).
    pub at: i64,
    /// The send-as address of the From header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The send request started, and Fax does not know its result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sending: bool,
}

/// Why the schedule did not take a time.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Past,
    /// A request for this message runs now.
    Busy,
    Full,
    Invalid,
}

/// Why a message waits for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Late by more than `LATE`.
    Late,
    /// The send failed with this error. The message is still a draft.
    Failed(String),
}

/// What to do after Fax read the draft of a due message.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Send it now. Call `sending` first.
    Send,
    /// It is late by more than `LATE`. It waits for the user.
    Ask,
    /// A different client changed, sent or deleted the draft. Fax does not send it.
    Changed,
    /// The send with the unknown result went: the draft is gone.
    Sent,
}

/// A Gmail id has letters, digits, `-` and `_` only.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid(entry: &Entry) -> bool {
    valid_id(&entry.draft)
        && valid_id(&entry.message)
        && (0..MAX_TIME).contains(&entry.at)
        && entry
            .from
            .as_deref()
            .is_none_or(crate::compose::valid_email)
}

/// The scheduled messages. Without a path, as in demo mode, in a capture and in
/// tests, nothing goes to disk.
#[derive(Default)]
pub struct Schedule {
    /// In the order of their send times.
    entries: Vec<Entry>,
    /// A request runs for these drafts: a read or a send.
    busy: HashSet<String>,
    /// The messages that wait for the user, in the order that they came.
    asked: Vec<(String, Ask)>,
    path: Option<PathBuf>,
}

impl Schedule {
    /// The record of the user. A test build and a capture get a record without a
    /// path, so that they cannot read, write or delete the file of the user.
    pub fn load() -> Self {
        if cfg!(test) || crate::focus_guard::in_capture() {
            return Self::default();
        }
        Self::load_from(crate::config::dir().join("scheduled.json"))
    }

    /// A file that does not parse, that has an unknown field or a bad value, gives
    /// no entries. The next save replaces it.
    fn load_from(path: PathBuf) -> Self {
        let entries: Vec<Entry> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(|entries: &Vec<Entry>| {
                entries.len() <= MAX_ENTRIES && entries.iter().all(valid)
            })
            .unwrap_or_default();
        let mut schedule = Self {
            entries,
            path: Some(path),
            ..Self::default()
        };
        schedule.entries.sort_by_key(|e| e.at);
        schedule
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, draft: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.draft == draft)
    }

    /// The first message that waits for the user, and why.
    pub fn asked(&self) -> Option<(&Entry, &Ask)> {
        let (draft, ask) = self.asked.first()?;
        Some((self.get(draft)?, ask))
    }

    pub fn is_asked(&self, draft: &str) -> bool {
        self.asked.iter().any(|(d, _)| d == draft)
    }

    /// Schedule a message. A new time for a draft replaces its old one.
    pub fn add(&mut self, entry: Entry, now: i64) -> Result<(), Refused> {
        if !valid(&entry) {
            return Err(Refused::Invalid);
        }
        if entry.at <= now {
            return Err(Refused::Past);
        }
        if self.get(&entry.draft).is_some() {
            self.free(&entry.draft)?;
            self.entries.retain(|e| e.draft != entry.draft);
        } else if self.entries.len() >= MAX_ENTRIES {
            return Err(Refused::Full);
        }
        self.asked.retain(|(d, _)| *d != entry.draft);
        self.entries.push(entry);
        self.entries.sort_by_key(|e| e.at);
        self.save();
        Ok(())
    }

    /// The drafts to read now: the due messages, and the sends with an unknown
    /// result. A message that is late by more than `LATE` waits for the user.
    pub fn due(&mut self, now: i64) -> Vec<String> {
        let mut due = Vec::new();
        for entry in &self.entries {
            if self.busy.contains(&entry.draft) || self.asked.iter().any(|(d, _)| *d == entry.draft)
            {
                continue;
            }
            if entry.sending || (entry.at <= now && now - entry.at <= LATE) {
                due.push(entry.draft.clone());
            } else if entry.at <= now {
                self.asked.push((entry.draft.clone(), Ask::Late));
            }
        }
        self.busy.extend(due.iter().cloned());
        due
    }

    /// The draft of a due message as Gmail has it: the id of its message, or `None`
    /// when it is gone.
    pub fn checked(&mut self, draft: &str, found: Option<&str>, now: i64) -> Option<Verdict> {
        let entry = self.entries.iter_mut().find(|e| e.draft == draft)?;
        let verdict = match found {
            None if entry.sending => Verdict::Sent,
            Some(message) if message == entry.message => {
                let was_sending = std::mem::replace(&mut entry.sending, false);
                let late = now - entry.at > LATE;
                if late {
                    self.busy.remove(draft);
                    self.asked.push((draft.to_string(), Ask::Late));
                }
                if was_sending || late {
                    self.save();
                }
                return Some(if late { Verdict::Ask } else { Verdict::Send });
            }
            _ => Verdict::Changed,
        };
        self.remove(draft);
        Some(verdict)
    }

    /// The send request starts now.
    pub fn sending(&mut self, draft: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.draft == draft) {
            entry.sending = true;
            self.save();
        }
    }

    pub fn sent(&mut self, draft: &str) {
        self.remove(draft);
    }

    /// The send failed, and Gmail did not send it.
    pub fn failed(&mut self, draft: &str, error: String) {
        self.busy.remove(draft);
        if let Some(entry) = self.entries.iter_mut().find(|e| e.draft == draft) {
            entry.sending = false;
            self.asked.push((draft.to_string(), Ask::Failed(error)));
            self.save();
        }
    }

    /// Fax does not know if Gmail sent it, such as after a timeout. The next check
    /// reads the draft before it tries again.
    pub fn unsure(&mut self, draft: &str) {
        self.busy.remove(draft);
    }

    /// A read of the draft failed. The next check tries again.
    pub fn unread(&mut self, draft: &str) {
        self.busy.remove(draft);
    }

    /// The message stays a draft and is not sent. Not while a request runs.
    pub fn cancel(&mut self, draft: &str) -> Result<(), Refused> {
        self.free(draft)?;
        self.remove(draft);
        Ok(())
    }

    /// A new send time in the future.
    pub fn change(&mut self, draft: &str, at: i64, now: i64) -> Result<(), Refused> {
        self.free(draft)?;
        if at <= now {
            return Err(Refused::Past);
        }
        self.set_time(draft, at)
    }

    /// Send it at the next check, also when it is late.
    pub fn send_now(&mut self, draft: &str, now: i64) -> Result<(), Refused> {
        self.free(draft)?;
        self.set_time(draft, now)
    }

    /// The seconds until the next check, or `None` when no message waits for its time.
    pub fn next(&self, now: i64) -> Option<i64> {
        self.entries
            .iter()
            .filter(|e| !self.busy.contains(&e.draft) && !self.is_asked(&e.draft))
            .map(|e| if e.sending { 0 } else { e.at - now })
            .min()
            .map(|wait| wait.clamp(1, CHECK))
    }

    /// Forget each entry, at a sign-out. The messages stay drafts.
    pub fn clear(&mut self) {
        let had = !self.entries.is_empty();
        *self = Self {
            path: self.path.take(),
            ..Self::default()
        };
        if had {
            self.save();
        }
    }

    /// Write to a new file with mode 0600, then rename it. An empty record removes
    /// the file.
    fn save(&self) {
        use std::os::unix::fs::OpenOptionsExt;

        let Some(path) = &self.path else {
            return;
        };
        if self.entries.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&self.entries) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let temporary = path.with_extension("json.new");
        let _ = std::fs::remove_file(&temporary);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()));
        if written.is_ok() {
            let _ = std::fs::rename(&temporary, path);
        }
    }

    /// `Busy` while a request runs for the draft or its send result is not known.
    fn free(&self, draft: &str) -> Result<(), Refused> {
        match self.get(draft) {
            None => Err(Refused::Invalid),
            Some(entry) if entry.sending || self.busy.contains(draft) => Err(Refused::Busy),
            Some(_) => Ok(()),
        }
    }

    fn set_time(&mut self, draft: &str, at: i64) -> Result<(), Refused> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.draft == draft)
            .ok_or(Refused::Invalid)?;
        entry.at = at;
        self.asked.retain(|(d, _)| d != draft);
        self.entries.sort_by_key(|e| e.at);
        self.save();
        Ok(())
    }

    fn remove(&mut self, draft: &str) {
        self.busy.remove(draft);
        self.asked.retain(|(d, _)| d != draft);
        let before = self.entries.len();
        self.entries.retain(|e| e.draft != draft);
        if self.entries.len() != before {
            self.save();
        }
    }
}

/// A quick choice of the picker: its name and its time.
pub type Choice<Tz> = (&'static str, DateTime<Tz>);

/// The quick choices at `now`: tomorrow at 08:00, today at 13:00 before 13:00, and
/// Monday at 08:00 when that is not tomorrow.
pub fn choices<Tz: TimeZone>(now: &DateTime<Tz>) -> Vec<Choice<Tz>> {
    let today = now.date_naive();
    let at = |days: i64, hour: u32| {
        let time = NaiveTime::from_hms_opt(hour, 0, 0)?;
        now.timezone()
            .from_local_datetime(&(today + Duration::days(days)).and_time(time))
            .earliest()
    };
    let mut choices = Vec::new();
    choices.extend(at(1, 8).map(|time| ("Tomorrow morning", time)));
    if now.time() < NaiveTime::from_hms_opt(13, 0, 0).expect("a valid time") {
        choices.extend(at(0, 13).map(|time| ("This afternoon", time)));
    }
    let monday = 7 - i64::from(now.weekday().num_days_from_monday());
    if monday > 1 {
        choices.extend(at(monday, 8).map(|time| ("Monday morning", time)));
    }
    choices
}

/// The time of a typed date and time, `2026-12-04 09:30`, in the zone of `now`. It
/// must be after `now`.
pub fn parse<Tz: TimeZone>(text: &str, now: &DateTime<Tz>) -> Result<DateTime<Tz>, &'static str> {
    let naive = chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M")
        .map_err(|_| "Type the date and time as YYYY-MM-DD HH:MM")?;
    let time = now
        .timezone()
        .from_local_datetime(&naive)
        .earliest()
        .ok_or("This time does not exist in the time zone of the Mac")?;
    if time <= *now {
        return Err("This time has passed");
    }
    Ok(time)
}

/// A send time for the user, near `now` with a day name: `Today, 13:00`,
/// `Tomorrow, 08:00`, `Mon 7 Dec, 08:00`, or `7 Dec 2027, 08:00` in another year.
pub fn label<Tz: TimeZone>(at: &DateTime<Tz>, now: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let days = (at.date_naive() - now.date_naive()).num_days();
    let day = match days {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        _ if at.year() == now.year() => at.format("%a %-d %b").to_string(),
        _ => at.format("%-d %b %Y").to_string(),
    };
    format!("{day}, {}", at.format("%H:%M"))
}

/// The zone of a time as an offset from UTC: `UTC`, `UTC+1`, `UTC-3:30`.
pub fn zone<Tz: TimeZone>(at: &DateTime<Tz>) -> String {
    let seconds = at.offset().fix().local_minus_utc();
    let (sign, hours, minutes) = (
        if seconds < 0 { '-' } else { '+' },
        seconds.abs() / 3600,
        seconds.abs() % 3600 / 60,
    );
    match (hours, minutes) {
        (0, 0) => "UTC".to_string(),
        (hours, 0) => format!("UTC{sign}{hours}"),
        (hours, minutes) => format!("UTC{sign}{hours}:{minutes:02}"),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use chrono::FixedOffset;

    use super::*;

    /// 2026-12-01 09:30 UTC, a Tuesday.
    const NOW: i64 = 1_796_117_400;

    fn entry(draft: &str, at: i64) -> Entry {
        Entry {
            draft: draft.into(),
            message: format!("{draft}-m1"),
            at,
            from: None,
            sending: false,
        }
    }

    fn with(entries: &[Entry]) -> Schedule {
        let mut schedule = Schedule::default();
        for entry in entries {
            schedule.add(entry.clone(), NOW).unwrap();
        }
        schedule
    }

    #[test]
    fn a_time_in_the_past_is_refused() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.add(entry("r-1", NOW), NOW), Err(Refused::Past));
        assert_eq!(
            schedule.add(entry("r-1", NOW - 60), NOW),
            Err(Refused::Past)
        );
        assert_eq!(
            schedule.add(entry("bad id", NOW + 60), NOW),
            Err(Refused::Invalid)
        );
        let mut bad_from = entry("r-1", NOW + 60);
        bad_from.from = Some("not an address".into());
        assert_eq!(schedule.add(bad_from, NOW), Err(Refused::Invalid));
        assert!(schedule.entries().is_empty());
    }

    #[test]
    fn sends_on_time() {
        let mut schedule = with(&[entry("r-1", NOW + 600)]);
        assert_eq!(schedule.next(NOW), Some(CHECK));
        assert_eq!(schedule.next(NOW + 590), Some(10));
        assert!(schedule.due(NOW + 599).is_empty());
        assert_eq!(schedule.due(NOW + 600), ["r-1"]);
        // A read runs: the next check does not start a second one.
        assert!(schedule.due(NOW + 630).is_empty());
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m1"), NOW + 601),
            Some(Verdict::Send)
        );
        schedule.sending("r-1");
        assert!(schedule.get("r-1").unwrap().sending);
        schedule.sent("r-1");
        assert!(schedule.entries().is_empty());
        assert_eq!(schedule.next(NOW + 700), None);
    }

    #[test]
    fn sends_when_late_within_the_limit() {
        let mut schedule = with(&[entry("r-1", NOW + 600)]);
        let now = NOW + 600 + LATE;
        assert_eq!(schedule.due(now), ["r-1"]);
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m1"), now),
            Some(Verdict::Send)
        );
        assert!(schedule.asked().is_none());
    }

    #[test]
    fn asks_when_late_over_the_limit() {
        let mut schedule = with(&[entry("r-1", NOW + 600)]);
        let now = NOW + 600 + LATE + 1;
        assert!(schedule.due(now).is_empty());
        let (asked, why) = schedule.asked().unwrap();
        assert_eq!((asked.draft.as_str(), why), ("r-1", &Ask::Late));
        // It does not send later on its own.
        assert!(schedule.due(now + 3600).is_empty());
        assert_eq!(schedule.next(now), None);
        // A read that took long counts too.
        let mut schedule = schedule_with_read("r-2", NOW + 600);
        assert_eq!(
            schedule.checked("r-2", Some("r-2-m1"), NOW + 600 + LATE + 1),
            Some(Verdict::Ask)
        );
        assert!(schedule.is_asked("r-2"));
        // The user says "Send now".
        schedule.send_now("r-2", NOW + 7200).unwrap();
        assert!(schedule.asked().is_none());
        assert_eq!(schedule.due(NOW + 7200), ["r-2"]);
        assert_eq!(
            schedule.checked("r-2", Some("r-2-m1"), NOW + 7201),
            Some(Verdict::Send)
        );
    }

    fn schedule_with_read(draft: &str, at: i64) -> Schedule {
        let mut schedule = with(&[entry(draft, at)]);
        assert_eq!(schedule.due(at), [draft]);
        schedule
    }

    #[test]
    fn does_not_send_a_changed_draft() {
        let mut schedule = schedule_with_read("r-1", NOW + 600);
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m2"), NOW + 600),
            Some(Verdict::Changed)
        );
        assert!(schedule.entries().is_empty());
    }

    #[test]
    fn does_not_send_a_deleted_draft() {
        let mut schedule = schedule_with_read("r-1", NOW + 600);
        assert_eq!(
            schedule.checked("r-1", None, NOW + 600),
            Some(Verdict::Changed)
        );
        assert!(schedule.entries().is_empty());
        assert_eq!(schedule.checked("r-1", None, NOW + 600), None);
    }

    #[test]
    fn cancel_keeps_the_draft_and_sends_nothing() {
        let mut schedule = with(&[entry("r-1", NOW + 600), entry("r-2", NOW + 900)]);
        schedule.cancel("r-1").unwrap();
        assert_eq!(schedule.due(NOW + 900), ["r-2"]);
        // Not while a request runs.
        assert_eq!(schedule.cancel("r-2"), Err(Refused::Busy));
        schedule.checked("r-2", Some("r-2-m1"), NOW + 900);
        schedule.sending("r-2");
        schedule.unsure("r-2");
        assert_eq!(schedule.cancel("r-2"), Err(Refused::Busy));
        assert_eq!(schedule.entries().len(), 1);
    }

    #[test]
    fn a_new_time_replaces_the_old_one() {
        let mut schedule = with(&[entry("r-1", NOW + 600), entry("r-2", NOW + 900)]);
        schedule.change("r-1", NOW + 1200, NOW).unwrap();
        assert_eq!(schedule.entries()[0].draft, "r-2");
        assert!(schedule.due(NOW + 900) == ["r-2"]);
        assert!(schedule.due(NOW + 1199).is_empty());
        assert_eq!(schedule.change("r-1", NOW, NOW), Err(Refused::Past));
        assert_eq!(schedule.change("r-2", NOW + 2000, NOW), Err(Refused::Busy));
        // A late message gets a new time and waits again.
        let mut schedule = with(&[entry("r-3", NOW + 60)]);
        let late = NOW + 60 + LATE + 60;
        assert!(schedule.due(late).is_empty());
        assert!(schedule.is_asked("r-3"));
        schedule.change("r-3", late + 600, late).unwrap();
        assert!(schedule.asked().is_none());
        assert_eq!(schedule.due(late + 600), ["r-3"]);
        // A new schedule of the same draft replaces the entry.
        let mut schedule = with(&[entry("r-4", NOW + 60)]);
        schedule.add(entry("r-4", NOW + 120), NOW).unwrap();
        assert_eq!(schedule.entries(), [entry("r-4", NOW + 120)]);
    }

    #[test]
    fn two_messages_at_one_time() {
        let mut schedule = with(&[entry("r-1", NOW + 600), entry("r-2", NOW + 600)]);
        let mut due = schedule.due(NOW + 600);
        due.sort();
        assert_eq!(due, ["r-1", "r-2"]);
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m1"), NOW + 600),
            Some(Verdict::Send)
        );
        assert_eq!(
            schedule.checked("r-2", Some("r-2-m1"), NOW + 600),
            Some(Verdict::Send)
        );
        schedule.sending("r-1");
        schedule.sending("r-2");
        schedule.sent("r-2");
        assert_eq!(schedule.entries().len(), 1);
    }

    #[test]
    fn a_clock_that_jumps_back_sends_nothing_two_times() {
        let mut schedule = with(&[entry("r-1", NOW + 600)]);
        // Back by one hour: the message waits longer.
        assert!(schedule.due(NOW - 3600).is_empty());
        assert_eq!(schedule.next(NOW - 3600), Some(CHECK));
        assert_eq!(schedule.due(NOW + 600), ["r-1"]);
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m1"), NOW + 600),
            Some(Verdict::Send)
        );
        schedule.sending("r-1");
        // The clock goes back while the send runs: no second send starts.
        assert!(schedule.due(NOW - 3600).is_empty());
        assert!(schedule.due(NOW + 600).is_empty());
        schedule.sent("r-1");
        assert!(schedule.due(NOW + 600).is_empty());
        // A time in the past of the clock that went back is not late.
        let mut schedule = with(&[entry("r-2", NOW + 600)]);
        assert!(schedule.due(NOW).is_empty());
        assert!(schedule.asked().is_none());
    }

    #[test]
    fn an_unknown_result_reads_the_draft_before_a_retry() {
        let mut schedule = schedule_with_read("r-1", NOW + 600);
        schedule.checked("r-1", Some("r-1-m1"), NOW + 600);
        schedule.sending("r-1");
        schedule.unsure("r-1");
        assert!(schedule.get("r-1").unwrap().sending);
        // The next check reads the draft, also before the send time of a clock that went back.
        assert_eq!(schedule.due(NOW), ["r-1"]);
        // The draft is still there with its message: Gmail did not send it.
        assert_eq!(
            schedule.checked("r-1", Some("r-1-m1"), NOW + 630),
            Some(Verdict::Send)
        );
        assert!(!schedule.get("r-1").unwrap().sending);
        schedule.sending("r-1");
        schedule.unsure("r-1");
        // The draft is gone: Gmail sent it. No retry.
        assert_eq!(schedule.due(NOW + 660), ["r-1"]);
        assert_eq!(
            schedule.checked("r-1", None, NOW + 660),
            Some(Verdict::Sent)
        );
        assert!(schedule.entries().is_empty());
    }

    #[test]
    fn a_failed_send_or_read_waits() {
        let mut schedule = schedule_with_read("r-1", NOW + 600);
        schedule.unread("r-1");
        assert_eq!(schedule.due(NOW + 630), ["r-1"]);
        schedule.checked("r-1", Some("r-1-m1"), NOW + 630);
        schedule.sending("r-1");
        schedule.failed("r-1", "HTTP 400".into());
        let (asked, why) = schedule.asked().unwrap();
        assert_eq!(
            (asked.draft.as_str(), why),
            ("r-1", &Ask::Failed("HTTP 400".into()))
        );
        assert!(!asked.sending);
        assert!(schedule.due(NOW + 700).is_empty());
        schedule.cancel("r-1").unwrap();
        assert!(schedule.asked().is_none());
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-scheduled-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_test_build_has_no_file() {
        let mut schedule = Schedule::load();
        assert!(schedule.path.is_none());
        schedule.add(entry("r-1", NOW + 60), NOW).unwrap();
        assert_eq!(schedule.entries().len(), 1);
    }

    #[test]
    fn quit_and_start_keeps_the_schedule_with_ids_and_times_only() {
        let file = directory("save").join("data/scheduled.json");
        let mut schedule = Schedule::load_from(file.clone());
        let mut billing = entry("r-1", NOW + 600);
        billing.from = Some("billing@example.com".into());
        schedule.add(billing, NOW).unwrap();
        schedule.add(entry("r-2", NOW + 60), NOW).unwrap();
        assert_eq!(schedule.due(NOW + 60), ["r-2"]);
        schedule.checked("r-2", Some("r-2-m1"), NOW + 60);
        schedule.sending("r-2");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            format!(
                r#"[{{"draft":"r-2","message":"r-2-m1","at":{},"sending":true}},{{"draft":"r-1","message":"r-1-m1","at":{},"from":"billing@example.com"}}]"#,
                NOW + 60,
                NOW + 600
            )
        );
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!file.with_extension("json.new").exists());

        // The app quit while the send ran. At the start, Fax reads that draft first.
        let mut started = Schedule::load_from(file.clone());
        assert_eq!(started.entries(), schedule.entries());
        assert_eq!(started.due(NOW + 120), ["r-2"]);
        assert_eq!(started.checked("r-2", None, NOW + 120), Some(Verdict::Sent));
        // A start after the time, late by more than the limit: Fax asks.
        let mut late = Schedule::load_from(file.clone());
        late.sent("r-2");
        assert!(late.due(NOW + 600 + LATE + 1).is_empty());
        assert!(late.is_asked("r-1"));
        late.cancel("r-1").unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn a_bad_file_gives_no_entries() {
        let dir = directory("bad");
        let good = r#"{"draft": "r-1", "message": "m-1", "at": 1796117400"#;
        for text in [
            format!("[{good}"),
            format!("[{good}, \"subject\": \"Hi\"}}]"),
            format!("[{good}, \"from\": \"Ann <ann@example.com>\"}}]"),
            r#"[{"draft": "../x", "message": "m-1", "at": 1}]"#.into(),
            r#"[{"draft": "r-1", "message": "", "at": 1}]"#.into(),
            r#"[{"draft": "r-1", "message": "m-1", "at": -1}]"#.into(),
            r#"[{"draft": "r-1", "message": "m-1", "at": 99999999999999}]"#.into(),
            format!("{good}}}"),
        ] {
            let file = dir.join("scheduled.json");
            std::fs::write(&file, &text).unwrap();
            assert!(Schedule::load_from(file).entries().is_empty(), "{text}");
        }
        let file = dir.join("scheduled.json");
        std::fs::write(&file, format!("[{good}}}]")).unwrap();
        assert_eq!(Schedule::load_from(file.clone()).entries().len(), 1);
        let many: Vec<Entry> = (0..=MAX_ENTRIES as i64)
            .map(|n| entry(&format!("r-{n}"), NOW + n))
            .collect();
        std::fs::write(&file, serde_json::to_vec(&many).unwrap()).unwrap();
        assert!(Schedule::load_from(file).entries().is_empty());
    }

    #[test]
    fn a_full_schedule_refuses_a_new_message() {
        let mut schedule = Schedule::default();
        for n in 0..MAX_ENTRIES as i64 {
            schedule
                .add(entry(&format!("r-{n}"), NOW + 60 + n), NOW)
                .unwrap();
        }
        assert_eq!(
            schedule.add(entry("r-new", NOW + 60), NOW),
            Err(Refused::Full)
        );
        // A new time for a message in the schedule is not a new entry.
        schedule.add(entry("r-0", NOW + 6000), NOW).unwrap();
        assert_eq!(schedule.entries().len(), MAX_ENTRIES);
    }

    fn at(zone: &FixedOffset, text: &str) -> DateTime<FixedOffset> {
        zone.from_local_datetime(
            &chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn the_quick_choices() {
        let vienna = FixedOffset::east_opt(3600).unwrap();
        let names = |now: &str| -> Vec<(&'static str, String)> {
            choices(&at(&vienna, now))
                .into_iter()
                .map(|(name, time)| (name, time.format("%a %Y-%m-%d %H:%M").to_string()))
                .collect()
        };
        // Tuesday morning.
        assert_eq!(
            names("2026-12-01 09:30"),
            [
                ("Tomorrow morning", "Wed 2026-12-02 08:00".into()),
                ("This afternoon", "Tue 2026-12-01 13:00".into()),
                ("Monday morning", "Mon 2026-12-07 08:00".into()),
            ]
        );
        // After 13:00 there is no afternoon choice.
        assert_eq!(names("2026-12-01 13:00").len(), 2);
        // On Sunday, Monday morning is tomorrow morning.
        assert_eq!(
            names("2026-12-06 20:00"),
            [("Tomorrow morning", "Mon 2026-12-07 08:00".into())]
        );
        // On Monday, Monday morning is in a week.
        assert_eq!(
            names("2026-12-07 14:00")[1],
            ("Monday morning", "Mon 2026-12-14 08:00".into())
        );
    }

    #[test]
    fn a_typed_time_is_local_and_in_the_future() {
        let vienna = FixedOffset::east_opt(3600).unwrap();
        let now = at(&vienna, "2026-12-01 09:30");
        let time = parse(" 2026-12-04 09:30 ", &now).unwrap();
        assert_eq!(time, at(&vienna, "2026-12-04 09:30"));
        assert_eq!(time.timestamp(), 1_796_373_000);
        assert_eq!(
            parse("2026-12-01 9:45", &now).unwrap(),
            at(&vienna, "2026-12-01 09:45")
        );
        assert!(parse("2026-12-01 09:30", &now).is_err());
        assert!(parse("2026-11-30 10:00", &now).is_err());
        assert!(parse("tomorrow", &now).is_err());
        assert!(parse("2026-13-01 10:00", &now).is_err());
        assert!(parse("", &now).is_err());
    }

    #[test]
    fn the_label_of_a_time() {
        let vienna = FixedOffset::east_opt(3600).unwrap();
        let now = at(&vienna, "2026-12-01 09:30");
        let label = |text: &str| label(&at(&vienna, text), &now);
        assert_eq!(label("2026-12-01 13:00"), "Today, 13:00");
        assert_eq!(label("2026-12-02 08:00"), "Tomorrow, 08:00");
        assert_eq!(label("2026-12-07 08:00"), "Mon 7 Dec, 08:00");
        assert_eq!(label("2026-11-30 08:00"), "Yesterday, 08:00");
        assert_eq!(label("2027-01-04 08:00"), "4 Jan 2027, 08:00");
        assert_eq!(zone(&now), "UTC+1");
        assert_eq!(
            zone(&now.with_timezone(&FixedOffset::west_opt(12_600).unwrap())),
            "UTC-3:30"
        );
        assert_eq!(zone(&now.with_timezone(&chrono::Utc)), "UTC");
    }
}
