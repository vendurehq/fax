//! Address book built from the recipients of sent mail, for autocomplete.

use std::collections::HashMap;

use crate::gmail::parse_address;

#[derive(Clone, Debug, PartialEq)]
pub struct Contact {
    pub name: String,
    pub email: String,
}

struct Entry {
    contact: Contact,
    /// How often the address occurs in the headers.
    count: usize,
}

pub struct Contacts {
    entries: Vec<Entry>,
}

/// Split an address list at the commas that are outside quotes and angle brackets.
fn split_list(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut escaped, mut angle) = (0, false, false, false);
    for (i, c) in list.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' if !quoted && !angle => {
                parts.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    parts
}

impl Contacts {
    /// Each header is the raw value of one To, Cc or Bcc header. The address `me` is dropped.
    pub fn from_headers(headers: impl IntoIterator<Item = String>, me: &str) -> Contacts {
        let me = me.trim().to_lowercase();
        let mut by_email: HashMap<String, Entry> = HashMap::new();
        for header in headers {
            for part in split_list(&header) {
                let (name, email) = parse_address(part);
                let key = email.to_lowercase();
                if !email.contains('@') || key == me {
                    continue;
                }
                let entry = by_email.entry(key).or_insert_with(|| Entry {
                    contact: Contact {
                        name: String::new(),
                        email,
                    },
                    count: 0,
                });
                if entry.contact.name.is_empty() {
                    entry.contact.name = name;
                }
                entry.count += 1;
            }
        }
        Contacts {
            entries: by_email.into_values().collect(),
        }
    }

    /// Contacts whose email, email domain or a word of the name starts with `query`.
    /// A match on the start of the email or the name comes first, then the more frequent
    /// address, then the email.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Contact> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(bool, &Entry, String)> = Vec::new();
        for entry in &self.entries {
            let email = entry.contact.email.to_lowercase();
            let name = entry.contact.name.to_lowercase();
            let domain = email.split_once('@').map_or("", |(_, domain)| domain);
            let best = email.starts_with(&query) || name.starts_with(&query);
            let other = domain.starts_with(&query)
                || name
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word.starts_with(&query));
            if best || other {
                hits.push((best, entry, email));
            }
        }
        hits.sort_by(|a, b| {
            (!a.0, std::cmp::Reverse(a.1.count), &a.2).cmp(&(
                !b.0,
                std::cmp::Reverse(b.1.count),
                &b.2,
            ))
        });
        hits.into_iter()
            .take(limit)
            .map(|(_, entry, _)| entry.contact.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contacts(headers: &[&str], me: &str) -> Contacts {
        Contacts::from_headers(headers.iter().map(|h| h.to_string()), me)
    }

    fn emails(found: Vec<Contact>) -> Vec<String> {
        found.into_iter().map(|c| c.email).collect()
    }

    #[test]
    fn parses_quoted_commas_and_bare_addresses() {
        let book = contacts(
            &["\"Lee, Ann\" <ann@example.com>, bob@example.com, Cy <cy@example.com>"],
            "me@example.com",
        );
        assert_eq!(
            book.search("ann", 10),
            [Contact {
                name: "Lee, Ann".into(),
                email: "ann@example.com".into()
            }]
        );
        assert_eq!(book.search("bob", 10)[0].name, "");
        assert_eq!(emails(book.search("c", 10)), ["cy@example.com"]);
        assert_eq!(book.entries.len(), 3);
    }

    #[test]
    fn merges_duplicates_by_lowercase_email() {
        let book = contacts(
            &[
                "ann@example.com",
                "Ann Lee <ANN@example.com>",
                "\"Other Name\" <ann@example.com>",
            ],
            "me@example.com",
        );
        assert_eq!(book.entries.len(), 1);
        assert_eq!(book.entries[0].count, 3);
        assert_eq!(book.entries[0].contact.name, "Ann Lee");
        assert_eq!(book.entries[0].contact.email, "ann@example.com");
    }

    #[test]
    fn drops_the_own_address() {
        let book = contacts(&["Me <Me@Example.com>, ann@example.com"], "me@example.com");
        assert_eq!(emails(book.search("me", 10)), Vec::<String>::new());
        assert_eq!(emails(book.search("ann", 10)), ["ann@example.com"]);
    }

    #[test]
    fn ranks_prefix_matches_then_frequency_then_email() {
        let book = contacts(
            &[
                "Zed Mark <zed@mark.org>",
                "Marta Kay <zz@example.com>",
                "mark@example.com",
                "Bo <mark2@example.com>",
                "Bo <mark2@example.com>",
                "Al Smark <al@smark.com>",
                "Al Smark <al@smark.com>",
                "Al Smark <al@smark.com>",
            ],
            "me@example.com",
        );
        // The first three start with the query in the email or the first name. They sort by
        // count, then by email. Zed matches on the second name word and comes last.
        assert_eq!(
            emails(book.search("MAR", 10)),
            [
                "mark2@example.com",
                "mark@example.com",
                "zz@example.com",
                "zed@mark.org",
            ]
        );
        assert_eq!(emails(book.search("mar", 2)).len(), 2);
        assert!(book.search("", 10).is_empty());
        // Domain prefix.
        assert_eq!(emails(book.search("smark", 10)), ["al@smark.com"]);
    }
}
