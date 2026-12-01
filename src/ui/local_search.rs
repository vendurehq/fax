//! The local part of the search palette (`⌘K`): a word index of the threads that the
//! app has in memory, and a matcher for a query. Each word of a query must be the start
//! of a word in the sender, the subject or the text of a thread, without case and
//! without diacritics. The operators that local data can answer filter the threads. A
//! query with another operator is for Gmail only.

use std::collections::HashMap;

use crate::gmail::{self, SPAM, STARRED, TRASH, Thread};

/// The most local results that the palette shows.
pub(super) const LIMIT: usize = 30;
/// The tier of a result that only Gmail found. It comes after each local tier.
pub(super) const GMAIL: u8 = 3;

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
    from: Vec<String>,
    to: Vec<String>,
    subject: Vec<String>,
    unread: bool,
    starred: bool,
    attachment: bool,
    /// `label:` names, as `slug` gives them.
    labels: Vec<String>,
    /// The label ids of `in:`.
    places: Vec<&'static str>,
    /// The query names spam, trash or `in:anywhere`, so these threads count.
    spam_trash: bool,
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
                .filter(|(key, _)| !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic()));
            let Some((key, value)) = operator else {
                query.words.extend(words(term));
                continue;
            };
            // An operator without a value is still being typed.
            if value.is_empty() {
                continue;
            }
            let value_lower = value.to_lowercase();
            match (key.to_lowercase().as_str(), value_lower.as_str()) {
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
                _ => query.gmail_only = true,
            }
        }
        query
    }

    /// The query asks for nothing yet.
    pub(super) fn is_empty(&self) -> bool {
        *self == Query {
            spam_trash: self.spam_trash,
            ..Query::default()
        }
    }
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
            && query.subject.iter().all(|word| has_prefix(&self.subject, word));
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
}

impl Index {
    /// The index of `threads`. `label_names` gives the name of a label id. A label
    /// without a name has its id as the name, as `INBOX`.
    pub(super) fn new<'a>(threads: impl Iterator<Item = &'a Thread>, label_names: &HashMap<&str, &str>) -> Self {
        Index {
            entries: threads.map(|thread| Entry::new(thread, label_names)).collect(),
        }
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
            "maya before:2026/01/01",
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
    /// 5,000 threads in memory, each with a body. Invented data only.
    #[test]
    fn a_key_press_searches_5000_threads_in_less_than_16_ms() {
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
        }
        eprintln!("local search: index of 5000 threads in {build:?}, slowest key press {slowest:?}");
        assert!(slowest < Duration::from_millis(16), "slowest key press {slowest:?}");
    }
}
