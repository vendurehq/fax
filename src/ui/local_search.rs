//! The local part of the search palette (`⌘K`): a word index of the threads that the
//! app has in memory, and a matcher for a query. Each word of a query must be the start
//! of a word in the sender, the subject or the text of a thread, without case and
//! without diacritics. The operators that local data can answer filter the threads. A
//! query with another operator is for Gmail only.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::gmail::{self, SPAM, STARRED, TRASH, Thread};

/// The most local results that the palette shows.
pub(super) const LIMIT: usize = 30;
/// The tier of a result that only Gmail found. It comes after each local tier.
pub(super) const GMAIL: u8 = 3;
/// The most values that a completion of an operator shows.
const SUGGESTIONS: usize = 5;

/// The operators that the local search and Gmail both accept: the text that a
/// completion puts into the field, what the operator does, and an example.
pub(super) const OPERATORS: [(&str, &str, &str); 10] = [
    ("from:", "Sender", "from:anna"),
    ("to:", "Recipient", "to:ben"),
    ("subject:", "Word in the subject", "subject:invoice"),
    ("has:attachment", "Has a file", ""),
    ("is:unread", "Not read", ""),
    ("is:starred", "Starred", ""),
    ("label:", "Label", "label:clients"),
    ("in:", "Inbox, sent, drafts, spam, trash or anywhere", "in:sent"),
    ("after:", "On or after a date", "after:2026/01/01"),
    ("before:", "Before a date", "before:2026/02/01"),
];
/// The values of `in:` that a completion shows.
const PLACES: [&str; 7] = ["inbox", "sent", "starred", "drafts", "spam", "trash", "anywhere"];

/// Lower case without diacritics, for the Latin letters. A combining mark is removed.
pub(super) fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
            'ď' | 'đ' | 'ð' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
            'ĥ' | 'ħ' => "h",
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
            'ĵ' => "j",
            'ķ' => "k",
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
            'ŕ' | 'ŗ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
            'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
            'ŵ' => "w",
            'ý' | 'ÿ' | 'ŷ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            'ß' => "ss",
            'æ' => "ae",
            'œ' => "oe",
            'þ' => "th",
            '\u{300}'..='\u{36f}' => "",
            c => {
                out.push(c);
                continue;
            }
        };
        out.push_str(plain);
    }
    out
}

/// The folded words of a text: the runs of letters and digits.
pub(super) fn words(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// A label name as `label:` writes it: folded, with `-` between the words.
fn slug(name: &str) -> String {
    words(name).join("-")
}

/// A query of the palette.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Query {
    /// The free words.
    pub words: Vec<String>,
    pub from: Vec<String>,
    to: Vec<String>,
    pub subject: Vec<String>,
    unread: bool,
    starred: bool,
    attachment: bool,
    /// `label:` names, as `slug` gives them.
    labels: Vec<String>,
    /// The label ids of `in:`.
    places: Vec<&'static str>,
    /// The query names spam, trash or `in:anywhere`, so these threads count.
    spam_trash: bool,
    /// `after:` and `before:`, in milliseconds: the start of the day in local time.
    after: Option<i64>,
    before: Option<i64>,
    /// The operators that the local search applies, as the key and the value.
    pub tokens: Vec<(String, String)>,
    /// The query has a part that local data cannot answer.
    pub gmail_only: bool,
}

impl Query {
    pub(super) fn parse(text: &str) -> Self {
        let mut query = Query {
            spam_trash: gmail::query_places(text)
                .iter()
                .any(|place| ["spam", "trash", "anywhere"].contains(&place.as_str())),
            ..Query::default()
        };
        for term in text.split_whitespace() {
            if term.starts_with('-')
                || term.contains(['"', '(', ')', '{', '}'])
                || term == "OR"
                || term == "AND"
            {
                query.gmail_only = true;
                continue;
            }
            let operator = term
                .split_once(':')
                .filter(|(key, _)| !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic() || c == '_'));
            let Some((key, value)) = operator else {
                query.words.extend(words(term));
                continue;
            };
            // An operator without a value is still being typed.
            if value.is_empty() {
                continue;
            }
            let key = key.to_lowercase();
            let value_lower = value.to_lowercase();
            match (key.as_str(), value_lower.as_str()) {
                ("from" | "to", "me") => query.gmail_only = true,
                ("from", _) => query.from.extend(words(value)),
                ("to", _) => query.to.extend(words(value)),
                ("subject", _) => query.subject.extend(words(value)),
                ("is", "unread") => query.unread = true,
                ("is", "starred") => query.starred = true,
                ("has", "attachment") => query.attachment = true,
                ("label", _) => query.labels.push(slug(value)),
                ("in", "anywhere") => {}
                ("in", place) => match place_label(place) {
                    Some(label) => query.places.push(label),
                    None => query.gmail_only = true,
                },
                ("after" | "before", date) => match day_start(date) {
                    Some(time) if key == "after" => query.after = Some(query.after.map_or(time, |t| t.max(time))),
                    Some(time) => query.before = Some(query.before.map_or(time, |t| t.min(time))),
                    None => query.gmail_only = true,
                },
                _ => query.gmail_only = true,
            }
            if !query.gmail_only {
                query.tokens.push((key, value.to_string()));
            }
        }
        query
    }

    /// The query asks for nothing yet.
    pub(super) fn is_empty(&self) -> bool {
        *self == Query {
            spam_trash: self.spam_trash,
            tokens: self.tokens.clone(),
            ..Query::default()
        }
    }
}

/// The start of the day `date` (`2026/01/31` or `2026-01-31`) in local time, in
/// milliseconds. Gmail takes other forms too: these are for Gmail only.
fn day_start(date: &str) -> Option<i64> {
    let day = chrono::NaiveDate::parse_from_str(date, "%Y/%m/%d")
        .or_else(|_| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d"))
        .ok()?;
    Some(day.and_hms_opt(0, 0, 0)?.and_local_timezone(chrono::Local).earliest()?.timestamp_millis())
}

/// The label id of a place of `in:`.
fn place_label(place: &str) -> Option<&'static str> {
    Some(match place {
        "inbox" => "INBOX",
        "sent" => "SENT",
        "starred" => STARRED,
        "draft" | "drafts" => gmail::drafts::DRAFT,
        "spam" => SPAM,
        "trash" => TRASH,
        _ => return None,
    })
}

/// A thread of the index. Each list of words is sorted and has no duplicates.
struct Entry {
    id: String,
    date: i64,
    /// The dates of the messages.
    dates: Vec<i64>,
    unread: bool,
    starred: bool,
    attachment: bool,
    label_ids: Vec<String>,
    label_names: Vec<String>,
    sender: Vec<String>,
    to: Vec<String>,
    subject: Vec<String>,
    /// The snippets and the bodies that are loaded.
    text: Vec<String>,
}

fn sorted(mut words: Vec<String>) -> Vec<String> {
    words.sort_unstable();
    words.dedup();
    words
}

/// A word of `words` starts with `prefix`. The sorted order puts such words together,
/// right at or after the place of `prefix`.
fn has_prefix(words: &[String], prefix: &str) -> bool {
    let at = words.partition_point(|word| word.as_str() < prefix);
    words.get(at).is_some_and(|word| word.starts_with(prefix))
}

impl Entry {
    fn new(thread: &Thread, label_names: &HashMap<&str, &str>) -> Self {
        let (mut sender, mut to, mut subject, mut text) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut label_ids: Vec<String> = Vec::new();
        for message in &thread.messages {
            sender.extend(words(&message.from_name));
            sender.extend(words(&message.from_email));
            to.extend(words(&message.to));
            to.extend(words(&message.cc));
            subject.extend(words(&message.subject));
            text.extend(words(&message.snippet));
            text.extend(words(&message.body));
            label_ids.extend(message.label_ids.iter().cloned());
        }
        let label_ids = sorted(label_ids);
        let label_names = label_ids
            .iter()
            .map(|id| slug(label_names.get(id.as_str()).copied().unwrap_or(id)))
            .collect();
        Entry {
            id: thread.id.clone(),
            date: thread.last().date,
            dates: thread.messages.iter().map(|message| message.date).collect(),
            unread: thread.unread(),
            starred: thread.starred(),
            attachment: thread.has_attachment(),
            label_ids,
            label_names,
            sender: sorted(sender),
            to: sorted(to),
            subject: sorted(subject),
            text: sorted(text),
        }
    }

    fn has_label(&self, id: &str) -> bool {
        self.label_ids.iter().any(|label| label == id)
    }

    /// The tier of the thread for `query`, or `None` when it does not match. The tier
    /// is the worst field that a free word matches: 0 for the sender, 1 for the
    /// subject, 2 for the text.
    fn tier(&self, query: &Query) -> Option<u8> {
        if !query.spam_trash && (self.has_label(SPAM) || self.has_label(TRASH)) {
            return None;
        }
        let filters = (!query.unread || self.unread)
            && (!query.starred || self.starred)
            && (!query.attachment || self.attachment)
            && query.places.iter().all(|place| self.has_label(place))
            && query.labels.iter().all(|name| self.label_names.contains(name))
            && query.from.iter().all(|word| has_prefix(&self.sender, word))
            && query.to.iter().all(|word| has_prefix(&self.to, word))
            && query.subject.iter().all(|word| has_prefix(&self.subject, word))
            && self.dates.iter().any(|&date| {
                query.after.is_none_or(|after| date >= after) && query.before.is_none_or(|before| date < before)
            });
        if !filters {
            return None;
        }
        let mut tier = 0;
        for word in &query.words {
            let field = if has_prefix(&self.sender, word) {
                0
            } else if has_prefix(&self.subject, word) {
                1
            } else if has_prefix(&self.text, word) {
                2
            } else {
                return None;
            };
            tier = tier.max(field);
        }
        Some(tier)
    }
}

/// A result row: a thread and its rank.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hit {
    pub id: String,
    pub tier: u8,
    pub date: i64,
}

/// The words of the threads in memory. The palette makes it when it opens, so a key
/// press reads only the index.
#[derive(Default)]
pub(super) struct Index {
    entries: Vec<Entry>,
    /// The senders, once for each address, for the values of `from:` and `to:`.
    people: Vec<Person>,
    /// The user labels, as `label:` writes them.
    labels: Vec<String>,
}

struct Person {
    name: String,
    email: String,
    /// The sorted words of the name and of the address.
    words: Vec<String>,
}

impl Index {
    /// The index of `threads`. `label_names` gives the name of a label id. A label
    /// without a name has its id as the name, as `INBOX`.
    pub(super) fn new<'a>(threads: impl Iterator<Item = &'a Thread>, label_names: &HashMap<&str, &str>) -> Self {
        let mut index = Index {
            labels: sorted(label_names.values().map(|name| slug(name)).collect()),
            ..Index::default()
        };
        let mut seen = HashSet::new();
        for thread in threads {
            for message in &thread.messages {
                if !message.from_email.is_empty() && seen.insert(message.from_email.to_lowercase()) {
                    index.people.push(Person {
                        name: message.from_name.clone(),
                        email: message.from_email.clone(),
                        words: sorted([words(&message.from_name), words(&message.from_email)].concat()),
                    });
                }
            }
            index.entries.push(Entry::new(thread, label_names));
        }
        index
    }

    /// The threads that match, the best tier first, then the newest. At most `LIMIT`.
    pub(super) fn search(&self, query: &Query) -> Vec<Hit> {
        if query.is_empty() || query.gmail_only {
            return Vec::new();
        }
        let mut hits: Vec<Hit> = self
            .entries
            .iter()
            .filter_map(|entry| {
                Some(Hit {
                    id: entry.id.clone(),
                    tier: entry.tier(query)?,
                    date: entry.date,
                })
            })
            .collect();
        hits.sort_by_key(|hit| (hit.tier, std::cmp::Reverse(hit.date)));
        hits.truncate(LIMIT);
        hits
    }
}

/// A row that completes the last word of the query.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Completion {
    /// The text that replaces the last word.
    pub insert: String,
    /// What the operator does, or the name of a sender.
    pub detail: String,
    pub example: &'static str,
}

/// The completions of the last word of `value`, the text of the field. An empty field
/// gives each operator. A word that starts the name of an operator gives the operator,
/// and an operator gives the values that start with its value: the senders for `from:`
/// and `to:`, the user labels for `label:`.
pub(super) fn complete(value: &str, index: &Index) -> Vec<Completion> {
    let operator = |(insert, detail, example): (&str, &str, &'static str)| Completion {
        insert: insert.to_string(),
        detail: detail.to_string(),
        example,
    };
    if value.trim().is_empty() {
        return OPERATORS.into_iter().map(operator).collect();
    }
    if value.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let last = value.split_whitespace().last().unwrap_or_default().to_lowercase();
    let Some((key, part)) = last.split_once(':') else {
        if last.chars().count() < 2 {
            return Vec::new();
        }
        return OPERATORS
            .into_iter()
            .filter(|(insert, ..)| insert.starts_with(&last) && *insert != last)
            .map(operator)
            .collect();
    };
    let value = |insert: String, detail: &str| Completion {
        insert: format!("{key}:{insert} "),
        detail: detail.to_string(),
        example: "",
    };
    let values: Vec<Completion> = match key {
        "from" | "to" => {
            let wanted = words(part);
            index
                .people
                .iter()
                .filter(|person| wanted.iter().all(|word| has_prefix(&person.words, word)))
                .map(|person| value(person.email.clone(), &person.name))
                .collect()
        }
        "label" => {
            let wanted = slug(part);
            index
                .labels
                .iter()
                .filter(|label| label.starts_with(&wanted))
                .map(|label| value(label.clone(), ""))
                .collect()
        }
        "in" => PLACES.iter().filter(|place| place.starts_with(part)).map(|place| value(place.to_string(), "")).collect(),
        "is" => ["unread", "starred"].iter().filter(|v| v.starts_with(part)).map(|v| value(v.to_string(), "")).collect(),
        "has" => ["attachment"].iter().filter(|v| v.starts_with(part)).map(|v| value(v.to_string(), "")).collect(),
        _ => Vec::new(),
    };
    values
        .into_iter()
        .filter(|completion| completion.insert.trim_end() != last)
        .take(SUGGESTIONS)
        .collect()
}

/// `value` with its last word replaced by `insert`.
pub(super) fn apply(value: &str, insert: &str) -> String {
    let start = value.trim_end_matches(|c: char| !c.is_whitespace()).len();
    format!("{}{insert}", &value[..start])
}

/// The byte ranges of the words of `text` that a word of `query` starts.
pub(super) fn marks(text: &str, query: &[&String]) -> Vec<Range<usize>> {
    let mut marks = Vec::new();
    if query.is_empty() {
        return marks;
    }
    let mut start = None;
    for (at, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        let in_word = c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c);
        match (in_word, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                let word = fold(&text[from..at]);
                if query.iter().any(|q| word.starts_with(q.as_str())) {
                    marks.push(from..at);
                }
                start = None;
            }
            _ => {}
        }
    }
    marks
}

/// Add the results of Gmail to the rows. A thread that a row has already shows once.
/// The new rows go after the local rows, newest first, so no row moves: the row at
/// each index stays where it is, and the selected row stays under the cursor.
pub(super) fn merge(rows: &mut Vec<Hit>, gmail: Vec<Hit>) {
    let mut new: Vec<Hit> = gmail
        .into_iter()
        .filter(|hit| !rows.iter().any(|row| row.id == hit.id))
        .collect();
    new.sort_by_key(|hit| std::cmp::Reverse(hit.date));
    new.dedup_by(|a, b| a.id == b.id);
    rows.extend(new);
}

/// The line of the thread that shows the first free word, from the newest message: a
/// snippet first, then a line of a body. Without a match, the snippet of the newest
/// message.
pub(super) fn excerpt(thread: &Thread, query: &Query) -> String {
    let shows = |line: &str| {
        let line_words = sorted(words(line));
        query.words.iter().any(|word| has_prefix(&line_words, word))
    };
    for message in thread.messages.iter().rev() {
        let lines = std::iter::once(message.snippet.as_str()).chain(message.body.lines());
        if let Some(line) = lines.map(str::trim).find(|line| !line.is_empty() && shows(line)) {
            return line.to_string();
        }
    }
    thread.last().snippet.clone()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::gmail::Message;

    fn message(from: (&str, &str), subject: &str, snippet: &str, labels: &[&str], date: i64) -> Message {
        Message {
            id: format!("{subject}-{date}"),
            from_name: from.0.into(),
            from_email: from.1.into(),
            to: "Alex Morgan <alex.morgan@example.com>".into(),
            cc: String::new(),
            bcc: String::new(),
            subject: subject.into(),
            date,
            snippet: snippet.into(),
            body: String::new(),
            html: None,
            unread: false,
            label_ids: labels.iter().map(|l| l.to_string()).collect(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }
    }

    fn thread(id: &str, messages: Vec<Message>) -> Thread {
        Thread {
            id: id.into(),
            messages,
        }
    }

    fn threads() -> Vec<Thread> {
        let maya = ("Maya Okafor", "maya.okafor@example.com");
        let andres = ("Andrés Molina", "andres.molina@example.com");
        let theo = ("Theo Brandt", "theo.brandt@example.com");
        let mut unread = message(maya, "Contract review", "Section 7 has the new payment terms", &["INBOX", "L1"], 30);
        unread.unread = true;
        unread.has_attachment = true;
        vec![
            thread("contract", vec![unread]),
            thread("launch", vec![message(andres, "Three questions about the shop launch", "Can Maya check the copy?", &["INBOX"], 20)]),
            thread("maya-subject", vec![message(theo, "Notes for Maya", "The notes are ready", &["INBOX", STARRED], 10)]),
            thread("junk", vec![message(maya, "Maya wins a prize", "Click here", &[SPAM], 40)]),
            thread("old", vec![message(theo, "Budget", "Maya asked about the budget", &["SENT"], 5)]),
        ]
    }

    fn search(text: &str) -> Vec<String> {
        let threads = threads();
        let names = HashMap::from([("L1", "Clients/Acme Corp")]);
        let index = Index::new(threads.iter(), &names);
        index.search(&Query::parse(text)).into_iter().map(|hit| hit.id).collect()
    }

    #[test]
    fn folds_case_and_diacritics() {
        assert_eq!(fold("Andrés Øster STRAßE Łódź"), "andres oster strasse lodz");
        // A decomposed `é`: the letter and a combining mark.
        assert_eq!(fold("Ande\u{301}s"), "andes");
        assert_eq!(words("maya.okafor@example.com, Re: Q4!"), ["maya", "okafor", "example", "com", "re", "q4"]);
    }

    #[test]
    fn each_word_must_start_a_word() {
        assert_eq!(search("andres"), ["launch"]);
        assert_eq!(search("ANDRÉS shop"), ["launch"]);
        assert_eq!(search("paym"), ["contract"]);
        // Inside a word is no match.
        assert!(search("ayment").is_empty());
        // Each word must match.
        assert!(search("maya zebra").is_empty());
    }

    #[test]
    fn ranks_sender_then_subject_then_text_then_date() {
        // Sender: contract. Subject: maya-subject. Text: launch and old, newest first.
        // Spam is left out.
        assert_eq!(search("maya"), ["contract", "maya-subject", "launch", "old"]);
    }

    #[test]
    fn operators_filter_the_local_threads() {
        assert_eq!(search("from:maya"), ["contract"]);
        assert_eq!(search("from:theo maya"), ["maya-subject", "old"]);
        assert_eq!(search("to:alex.morgan@example.com notes"), ["maya-subject"]);
        assert_eq!(search("subject:notes"), ["maya-subject"]);
        assert_eq!(search("is:unread"), ["contract"]);
        assert_eq!(search("is:starred"), ["maya-subject"]);
        assert_eq!(search("has:attachment"), ["contract"]);
        assert_eq!(search("label:clients-acme-corp"), ["contract"]);
        assert_eq!(search("label:Clients/Acme-Corp maya"), ["contract"]);
        assert_eq!(search("in:sent"), ["old"]);
        assert_eq!(search("in:inbox budget").len(), 0);
        // Spam counts when the query names it.
        assert_eq!(search("in:spam"), ["junk"]);
        assert_eq!(search("in:anywhere prize"), ["junk"]);
        assert!(search("prize").is_empty());
        // An operator without a value is still being typed.
        assert_eq!(search("andres from:"), ["launch"]);
    }

    #[test]
    fn other_operators_are_for_gmail_only() {
        for text in [
            "maya before:yesterday",
            "newer_than:2d",
            "-maya",
            "\"payment terms\"",
            "from:(maya)",
            "maya OR theo",
            "from:me",
            "in:chats",
            "is:important",
            "has:drive",
        ] {
            let query = Query::parse(text);
            assert!(query.gmail_only, "{text}");
            assert!(search(text).is_empty(), "{text}");
        }
        assert!(!Query::parse("10:30 maya").gmail_only);
        assert!(Query::parse("  ").is_empty());
        assert!(Query::parse("in:anywhere").is_empty());
    }

    #[test]
    fn after_and_before_compare_the_dates_of_the_messages() {
        let day = |date: &str| day_start(date).unwrap();
        let mut threads = threads();
        // The contract has an old and a new message. The launch starts at midnight.
        let mut old = threads[0].messages[0].clone();
        old.date = day("2026/01/05");
        threads[0].messages[0].date = day("2026/03/10") + 3_600_000;
        threads[0].messages.insert(0, old);
        threads[1].messages[0].date = day("2026-02-01");
        let index = Index::new(threads.iter(), &HashMap::new());
        let search = |text: &str| -> Vec<String> { index.search(&Query::parse(text)).into_iter().map(|hit| hit.id).collect() };
        assert_eq!(search("after:2026/02/01"), ["contract", "launch"]);
        assert_eq!(search("before:2026/02/01"), ["contract", "maya-subject", "old"]);
        assert_eq!(search("after:2026/02/01 before:2026/03/01"), ["launch"]);
        assert_eq!(search("after:2026/01/06 before:2026/01/31"), Vec::<String>::new());
        assert_eq!(Query::parse("after:2026/02/01").tokens, [("after".to_string(), "2026/02/01".to_string())]);
    }

    #[test]
    fn tokens_are_the_operators_that_apply() {
        let query = Query::parse("From:Maya has:attachment halden label:clients");
        let tokens: Vec<(&str, &str)> = query.tokens.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(tokens, [("from", "Maya"), ("has", "attachment"), ("label", "clients")]);
        // An unknown or invalid operator is no token, and an empty value is none yet.
        assert!(Query::parse("is:important").tokens.is_empty());
        assert!(Query::parse("before:soon").tokens.is_empty());
        assert!(Query::parse("from:").tokens.is_empty());
        assert!(Query::parse("10:30").tokens.is_empty());
    }

    fn inserts(value: &str) -> Vec<String> {
        let threads = threads();
        let names = HashMap::from([("L1", "Clients/Acme Corp"), ("L2", "Travel")]);
        let index = Index::new(threads.iter(), &names);
        complete(value, &index).into_iter().map(|c| c.insert).collect()
    }

    #[test]
    fn completes_operators_and_their_values() {
        // An empty field shows each operator.
        assert_eq!(inserts("").len(), OPERATORS.len());
        assert_eq!(inserts("maya fr"), ["from:"]);
        assert_eq!(inserts("IS"), ["is:unread", "is:starred"]);
        assert_eq!(inserts("ha"), ["has:attachment"]);
        // One letter, a word after a space and a complete operator give no completion.
        assert!(inserts("f").is_empty());
        assert!(inserts("fr ").is_empty());
        assert!(inserts("has:attachment").is_empty());
        assert!(inserts("frog").is_empty());
        // Values from local data: senders once each, labels, places.
        assert_eq!(inserts("from:may"), ["from:maya.okafor@example.com "]);
        assert_eq!(inserts("to:okafor"), ["to:maya.okafor@example.com "]);
        assert_eq!(inserts("from:").len(), 3);
        assert_eq!(inserts("label:cl"), ["label:clients-acme-corp "]);
        assert_eq!(inserts("in:s"), ["in:sent ", "in:starred ", "in:spam "]);
        assert_eq!(inserts("is:u"), ["is:unread "]);
        assert!(inserts("before:2").is_empty());
    }

    #[test]
    fn a_completion_replaces_the_last_word() {
        assert_eq!(apply("halden fr", "from:"), "halden from:");
        assert_eq!(apply("", "is:unread"), "is:unread");
        assert_eq!(apply("from:may", "from:maya.okafor@example.com "), "from:maya.okafor@example.com ");
    }

    #[test]
    fn marks_the_words_that_the_query_starts() {
        let query = [&"maya".to_string(), &"pay".to_string()];
        let text = "Máya Okafor: payment, Mayan repays";
        let marked: Vec<&str> = marks(text, &query).into_iter().map(|range| &text[range]).collect();
        assert_eq!(marked, ["Máya", "payment", "Mayan"]);
        assert!(marks(text, &[]).is_empty());
    }

    fn hit(id: &str, tier: u8, date: i64) -> Hit {
        Hit {
            id: id.into(),
            tier,
            date,
        }
    }

    #[test]
    fn a_merge_adds_new_rows_after_the_local_rows_and_moves_none() {
        let mut rows = vec![hit("a", 0, 5), hit("b", 2, 9)];
        let selected = 1;
        merge(&mut rows, vec![hit("c", GMAIL, 1), hit("b", GMAIL, 9), hit("d", GMAIL, 7), hit("d", GMAIL, 7)]);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        // No duplicate. The new rows are newest first, after the local rows.
        assert_eq!(ids, ["a", "b", "d", "c"]);
        // The row under the cursor is the same thread.
        assert_eq!(rows[selected].id, "b");
        assert_eq!(rows[1].tier, 2);
    }

    #[test]
    fn the_excerpt_shows_the_line_with_the_match() {
        let mut thread = threads().remove(0);
        thread.messages[0].body = "Hi Alex,\n\nThe draft for Halden is in the folder.\nThanks".into();
        assert_eq!(excerpt(&thread, &Query::parse("halden")), "The draft for Halden is in the folder.");
        assert_eq!(excerpt(&thread, &Query::parse("paym")), "Section 7 has the new payment terms");
        assert_eq!(excerpt(&thread, &Query::parse("from:maya")), "Section 7 has the new payment terms");
    }

    /// The speed target: a key press gives the new local list in less than 16 ms with
    /// 5,000 threads in memory, each with a body. Invented data only. A test cannot
    /// check a wall-clock limit on a loaded machine, so it compares the key press with
    /// a scan of all bodies in the same run: the load slows both. A search that scans
    /// the bodies at each key press fails it.
    #[test]
    fn a_key_press_searches_5000_threads_much_faster_than_a_scan_of_the_bodies() {
        const VOCABULARY: [&str; 24] = [
            "budget", "contract", "review", "meeting", "launch", "design", "invoice", "travel",
            "report", "draft", "plan", "team", "client", "project", "update", "notes", "agenda",
            "schedule", "offer", "payment", "folder", "summary", "question", "deadline",
        ];
        let threads: Vec<Thread> = (0..5_000)
            .map(|n| {
                let word = |k: usize| VOCABULARY[(n * 7 + k * 13) % VOCABULARY.len()];
                let body = (0..120).map(&word).collect::<Vec<_>>().join(" ");
                let from = (format!("Person {n}"), format!("person{n}@example.com"));
                let mut message = message((&from.0, &from.1), &format!("{} {} {n}", word(1), word(2)), &body[..80], &["INBOX"], n as i64);
                message.body = body;
                thread(&format!("t{n}"), vec![message])
            })
            .collect();
        let start = Instant::now();
        let index = Index::new(threads.iter(), &HashMap::new());
        let build = start.elapsed();
        let mut slowest = Duration::ZERO;
        let mut slowest_marks = Duration::ZERO;
        // The queries of a user who types "person 42 budget re", one key at a time. The
        // other tests run at the same time, so each key press counts its best of 5 runs.
        let typed = "person 42 budget re";
        for end in 1..=typed.len() {
            let mut best = Duration::MAX;
            for _ in 0..5 {
                let start = Instant::now();
                let hits = index.search(&Query::parse(&typed[..end]));
                best = best.min(start.elapsed());
                std::hint::black_box(hits);
            }
            slowest = slowest.max(best);
            // The marks of the rows: the sender, the subject and the snippet of each.
            let query = Query::parse(&typed[..end]);
            let hits = index.search(&query);
            let wanted: Vec<&String> = query.words.iter().collect();
            let start = Instant::now();
            for hit in &hits {
                let message = threads[hit.id[1..].parse::<usize>().unwrap()].last();
                for text in [&message.from_name, &message.subject, &message.snippet] {
                    std::hint::black_box(marks(text, &wanted));
                }
            }
            slowest_marks = slowest_marks.max(start.elapsed());
        }
        // The scan of all bodies for one word, also the best of 5 runs.
        let mut scan = Duration::MAX;
        for _ in 0..5 {
            let start = Instant::now();
            let found = threads.iter().filter(|t| t.messages.iter().any(|m| fold(&m.body).contains("budget"))).count();
            scan = scan.min(start.elapsed());
            std::hint::black_box(found);
        }
        eprintln!(
            "local search: index of 5000 threads in {build:?}, slowest key press {slowest:?}, marks of the rows {slowest_marks:?}, scan of the bodies {scan:?}"
        );
        assert!(slowest * 10 < scan, "slowest key press {slowest:?}, scan of the bodies {scan:?}");
    }
}
