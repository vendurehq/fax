//! The recipients of a message in the mail view: one line below the sender,
//! such as `to Maya Okafor, Theo Brandt, cc me +2`, and the full list with the
//! addresses behind it.
//!
//! Names and addresses come from the headers of the mail, so they are hostile
//! text. The HTML here escapes each one. The mail view has no script, so the
//! line is a link of the page, as the other controls (`ui::fold`).

use crate::attachments::{decode_words, direction_mark};
use crate::compose::{Recipient, parse_address, split_addresses};
use crate::gmail::Message;
use crate::mail_html::escape;

/// The characters of names that the line of an open message shows before `+N`.
const LINE_CHARS: usize = 72;
/// The same for the row of a closed message.
const ROW_CHARS: usize = 32;

/// The recipients of one `To`, `Cc` or `Bcc` header. The names are decoded
/// (RFC 2047). An item that is not an address goes away, and a group
/// (`Team: ann@example.com, bob@example.com;`) gives its members.
pub fn parse(header: &str) -> Vec<Recipient> {
    split_addresses(header)
        .iter()
        .filter_map(|part| parse_address(without_group(part)))
        .map(|r| Recipient {
            name: decode_words(&r.name)
                .chars()
                .filter(|c| !c.is_control() && !direction_mark(*c))
                .collect::<String>()
                .trim()
                .to_string(),
            email: r.email,
        })
        .collect()
}

/// The part after the name of a group: `Team: ann@example.com` gives
/// `ann@example.com`. A colon in quotes or in angle brackets does not count.
fn without_group(part: &str) -> &str {
    let mut quoted = false;
    for (i, c) in part.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '<' if !quoted => break,
            ':' if !quoted => return &part[i + 1..],
            _ => {}
        }
    }
    part
}

/// The recipients of `message` by header. A header without a recipient
/// goes away. Only the copy of a message that the user sent has a `Bcc`.
pub fn sections(message: &Message) -> Vec<(&'static str, Vec<Recipient>)> {
    [("to", &message.to), ("cc", &message.cc), ("bcc", &message.bcc)]
        .into_iter()
        .map(|(kind, header)| (kind, parse(header)))
        .filter(|(_, list)| !list.is_empty())
        .collect()
}

/// The name of a recipient on the line: `me` for the address of the
/// account, else the display name, else the address.
pub fn label<'a>(recipient: &'a Recipient, me: &str) -> &'a str {
    if !me.is_empty() && recipient.email.eq_ignore_ascii_case(me) {
        "me"
    } else if recipient.name.is_empty() {
        &recipient.email
    } else {
        &recipient.name
    }
}

/// The text of the line and the number of recipients that it does not
/// show. The names that fit in `budget` characters show, in order. The first
/// name always shows.
pub fn line(sections: &[(&'static str, Vec<Recipient>)], me: &str, budget: usize) -> (String, usize) {
    let (mut used, mut hidden) = (0, 0);
    let mut parts = Vec::new();
    for (kind, list) in sections {
        let mut names = Vec::new();
        for recipient in list {
            let name = label(recipient, me);
            let cost = name.chars().count() + 2 + if names.is_empty() { kind.len() + 1 } else { 0 };
            if hidden == 0 && (used == 0 || used + cost <= budget) {
                used += cost;
                names.push(name);
            } else {
                hidden += 1;
            }
        }
        if !names.is_empty() {
            parts.push(format!("{kind} {}", names.join(", ")));
        }
    }
    (parts.join(", "), hidden)
}

/// `Name <address>`, or the address alone.
fn full(recipient: &Recipient) -> String {
    if recipient.name.is_empty() {
        recipient.email.clone()
    } else {
        format!("{} <{}>", recipient.name, recipient.email)
    }
}

/// The line of an open message, below its header. `href` is its control,
/// which shows or hides each recipient with the address. With `open`, the
/// list shows below the line. Empty when the message has no recipient.
pub fn html(message: &Message, me: &str, open: bool, href: &str) -> String {
    let sections = sections(message);
    if sections.is_empty() {
        return String::new();
    }
    let (text, hidden) = line(&sections, me, LINE_CHARS);
    let list: String = sections
        .iter()
        .map(|(kind, list)| {
            let names: Vec<String> = list.iter().map(|r| escape(&full(r))).collect();
            format!("<div>{kind}</div><div>{}</div>", names.join(", "))
        })
        .collect();
    let list = if open { format!("<div class=\"all\">{list}</div>") } else { String::new() };
    format!(
        "<div class=\"to{}\"><a href=\"{href}\" title=\"{}\"><span class=\"line\">{}</span>{}\
         <svg viewBox=\"0 0 24 24\"><path d=\"m6 9 6 6 6-6\"/></svg></a>{list}</div>",
        if open { " shown" } else { "" },
        if open { "Hide recipients" } else { "Show all recipients" },
        escape(&text),
        more(hidden),
    )
}

/// The recipients in the row of a closed message, after the name.
pub fn row(message: &Message, me: &str) -> String {
    let (text, hidden) = line(&sections(message), me, ROW_CHARS);
    if text.is_empty() {
        return String::new();
    }
    format!("<div class=\"rcpt\"><span class=\"line\">{}</span>{}</div>", escape(&text), more(hidden))
}

fn more(hidden: usize) -> String {
    if hidden == 0 {
        String::new()
    } else {
        format!("<span class=\"more\">+{hidden}</span>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(name: &str, email: &str) -> Recipient {
        Recipient {
            name: name.into(),
            email: email.into(),
        }
    }

    #[test]
    fn parses_names_and_bare_addresses() {
        assert_eq!(
            parse("Maya Okafor <maya@example.com>, \"Brandt, Theo\" <theo@example.com>, sam@example.com"),
            [r("Maya Okafor", "maya@example.com"), r("Brandt, Theo", "theo@example.com"), r("", "sam@example.com")]
        );
        assert_eq!(parse(""), []);
    }

    #[test]
    fn decodes_encoded_words() {
        assert_eq!(
            parse("=?utf-8?Q?J=C3=BCrgen_M=C3=BCller?= <jm@example.com>, =?UTF-8?B?w4lsaXNl?= <e@example.com>"),
            [r("Jürgen Müller", "jm@example.com"), r("Élise", "e@example.com")]
        );
    }

    #[test]
    fn reads_a_group_and_drops_broken_items() {
        assert_eq!(
            parse("Team: Ann Lee <ann@example.com>, bob@example.com;, undisclosed-recipients:;"),
            [r("Ann Lee", "ann@example.com"), r("", "bob@example.com")]
        );
        assert_eq!(parse("Ann Lee, <no address>, x@, \"Bob\" <bob@example.com"), []);
        // A colon in quotes is part of the name.
        assert_eq!(parse("\"Re: Ann\" <ann@example.com>"), [r("Re: Ann", "ann@example.com")]);
    }

    #[test]
    fn removes_control_and_direction_characters_from_a_name() {
        assert_eq!(parse("\"Ann\u{202e}moc.evil\" <ann@example.com>"), [r("Annmoc.evil", "ann@example.com")]);
    }

    #[test]
    fn the_account_is_me() {
        let account = r("Alex Morgan", "Alex.Morgan@example.com");
        assert_eq!(label(&account, "alex.morgan@example.com"), "me");
        assert_eq!(label(&r("", "sam@example.com"), "alex.morgan@example.com"), "sam@example.com");
        assert_eq!(label(&r("Sam", "sam@example.com"), ""), "Sam");
    }

    #[test]
    fn the_line_shows_the_names_that_fit_and_counts_the_rest() {
        let sections = vec![
            ("to", vec![r("Maya Okafor", "maya@example.com"), r("Theo Brandt", "theo@example.com")]),
            ("cc", vec![r("", "me@example.com")]),
            ("bcc", vec![r("Sam Rivera", "sam@example.com")]),
        ];
        assert_eq!(
            line(&sections, "me@example.com", 100),
            ("to Maya Okafor, Theo Brandt, cc me, bcc Sam Rivera".to_string(), 0)
        );
        assert_eq!(line(&sections, "me@example.com", 30), ("to Maya Okafor, Theo Brandt".to_string(), 2));
        // The first name shows also when it is longer than the budget.
        assert_eq!(line(&sections, "", 4), ("to Maya Okafor".to_string(), 3));
        // After the first name that does not fit, no later name shows.
        let sections = vec![("to", vec![r("A very long name indeed", "a@example.com"), r("Long name two", "b@example.com"), r("C", "c@example.com")])];
        assert_eq!(line(&sections, "", 30), ("to A very long name indeed".to_string(), 2));
    }

    fn message(to: &str, cc: &str, bcc: &str) -> Message {
        Message {
            id: "m".into(),
            from_name: String::new(),
            from_email: "me@example.com".into(),
            to: to.into(),
            cc: cc.into(),
            bcc: bcc.into(),
            subject: String::new(),
            date: 0,
            snippet: String::new(),
            body: String::new(),
            html: None,
            unread: false,
            label_ids: Vec::new(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }
    }

    #[test]
    fn the_html_escapes_names_and_addresses() {
        let html = html(&message("\"<b>Ann</b>\" <ann@example.com>", "", "me@example.com"), "me@example.com", true, "fax:t/recipients/m");
        assert!(html.contains("<span class=\"line\">to &lt;b&gt;Ann&lt;/b&gt;, bcc me</span>"), "{html}");
        assert!(html.contains("<div>to</div><div>&lt;b&gt;Ann&lt;/b&gt; &lt;ann@example.com&gt;</div>"), "{html}");
        assert!(html.contains("<div>bcc</div><div>me@example.com</div>"), "{html}");
        assert!(!html.contains("<b>"));
    }

    #[test]
    fn many_recipients_end_in_a_count() {
        let to: Vec<String> = (1..=9).map(|n| format!("Person Number{n} <p{n}@example.com>")).collect();
        let message = message(&to.join(", "), "", "");
        let closed = html(&message, "", false, "fax:t/recipients/m");
        assert!(closed.contains("<span class=\"more\">+"), "{closed}");
        assert!(closed.contains("<a href=\"fax:t/recipients/m\" title=\"Show all recipients\">"), "{closed}");
        assert!(!closed.contains("@example.com"), "the line has no address");
        let open = html(&message, "", true, "fax:t/recipients/m");
        assert_eq!(open.matches("@example.com").count(), 9, "the full list has each address");
    }

    #[test]
    fn no_recipient_gives_no_line() {
        let empty = message("", "", "");
        assert_eq!(row(&empty, ""), "");
        assert_eq!(html(&empty, "", true, "fax:t/recipients/m"), "");
    }
}
