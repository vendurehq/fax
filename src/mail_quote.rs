//! The trailing quote of a message: the earlier message that a reply quotes
//! at the end of its body. The mail view hides it behind a control.
//!
//! The rules hide less rather than more. Only a quote at the end of the body
//! is hidden. A quote with text of the author after it or between its parts
//! (an inline answer) stays, a forward stays, and a body that is only a
//! quote stays. The detection does not compare the texts of messages.
//!
//! The HTML scan is not a full parser. Where it is not sure that the
//! browser reads a part as markup, it reads the part as text or as a
//! comment, so it finds fewer quotes. A cut is always at the start of a
//! token, so the part before the cut ends outside a tag, a comment and a
//! raw text element.

/// The last words of an attribution line, such as "On 1 Dec, Ann wrote:".
const ATTRIBUTIONS: [&str; 7] = [
    "wrote:",
    "schrieb:",
    "a écrit :",
    "a écrit:",
    "escribió:",
    "ha scritto:",
    "schreef:",
];

/// Texts at the start of a forwarded message.
const FORWARDS: [&str; 2] = ["forwarded message", "begin forwarded message"];

/// Elements whose content is not markup.
const RAW: [&str; 9] = [
    "style", "script", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript",
];

/// Elements that start a new line.
const BLOCKS: [&str; 18] = [
    "div", "p", "br", "hr", "blockquote", "table", "tbody", "tr", "td", "li", "ul", "ol", "pre",
    "h1", "h2", "h3", "h4", "body",
];

#[derive(Debug)]
enum Token<'a> {
    Text(usize, &'a str),
    Tag {
        start: usize,
        name: String,
        close: bool,
        attrs: &'a str,
    },
}

impl Token<'_> {
    fn start(&self) -> usize {
        match self {
            Token::Text(start, _) | Token::Tag { start, .. } => *start,
        }
    }

    fn is(&self, tag: &str) -> bool {
        matches!(self, Token::Tag { name, close: false, .. } if name == tag)
    }
}

fn find_from(html: &str, from: usize, needle: &str) -> Option<usize> {
    html.get(from..)?.find(needle).map(|at| from + at)
}

/// The tokens of `html`. `None` for a `plaintext` element, after which
/// all is text.
fn tokens(html: &str) -> Option<Vec<Token<'_>>> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    let mut text = 0;
    while let Some(lt) = find_from(html, at, "<") {
        let next = bytes.get(lt + 1).copied().unwrap_or(b' ');
        let end_of = |needle: &str, from: usize| {
            find_from(html, from, needle).map_or(html.len(), |end| end + needle.len())
        };
        let end = if html[lt..].starts_with("<!--") {
            end_of("-->", lt + 4)
        } else if html[lt..].starts_with("<![CDATA[") {
            end_of("]]>", lt + 9)
        } else if next == b'!' || next == b'?' || (next == b'/' && !bytes.get(lt + 2).is_some_and(u8::is_ascii_alphabetic)) {
            if next == b'/' && bytes.get(lt + 2) == Some(&b'>') {
                lt + 3
            } else {
                end_of(">", lt + 1)
            }
        } else if next.is_ascii_alphabetic() || next == b'/' {
            let close = next == b'/';
            let name_start = lt + 1 + usize::from(close);
            let name_end = html[name_start..]
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .map_or(html.len(), |end| name_start + end);
            // The end of the tag: the first `>` outside a quoted value.
            let mut quote = None;
            let mut end = html.len();
            for (offset, byte) in bytes[name_end..].iter().enumerate() {
                match (quote, byte) {
                    (None, b'"' | b'\'') => quote = Some(*byte),
                    (Some(q), _) if q == *byte => quote = None,
                    (None, b'>') => {
                        end = name_end + offset + 1;
                        break;
                    }
                    _ => {}
                }
            }
            if text < lt {
                out.push(Token::Text(text, &html[text..lt]));
            }
            let name = html[name_start..name_end].to_ascii_lowercase();
            out.push(Token::Tag {
                start: lt,
                close,
                attrs: &html[name_end..end.max(name_end)],
                name: name.clone(),
            });
            at = end;
            text = end;
            if close {
                continue;
            }
            if name == "plaintext" {
                return None;
            }
            if RAW.contains(&name.as_str()) {
                // Raw text runs to the end tag of the element.
                let lower = html[end..].to_ascii_lowercase();
                let close = lower.find(&format!("</{name}")).map_or(html.len(), |found| end + found);
                at = close;
                text = close;
            }
            continue;
        } else {
            // A `<` that starts no tag is text.
            at = lt + 1;
            continue;
        };
        if text < lt {
            out.push(Token::Text(text, &html[text..lt]));
        }
        // A comment or a declaration: no token, and not text.
        at = end;
        text = end;
    }
    if text < html.len() {
        out.push(Token::Text(text, &html[text..]));
    }
    Some(out)
}

/// The value of the attribute `name` in the raw attributes of a tag.
fn attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(found) = find_from(&lower, from, name) {
        from = found + name.len();
        let before = found.checked_sub(1).map(|i| bytes[i]);
        if !before.is_some_and(|b| b.is_ascii_whitespace() || b == b'"' || b == b'\'' || b == b'/') {
            continue;
        }
        let rest = lower[from..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let start = lower.len() - value.len();
        return Some(match value.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let end = value[1..].find(q).map_or(value.len(), |end| end + 1);
                attrs[start + 1..start + end].to_string()
            }
            _ => {
                let end = value
                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                    .unwrap_or(value.len());
                attrs[start..start + end].to_string()
            }
        });
    }
    None
}

fn has_class(attrs: &str, class: &str) -> bool {
    attr(attrs, "class").is_some_and(|value| value.split_ascii_whitespace().any(|c| c == class))
}

/// The text without spaces and non-breaking spaces.
fn visible(text: &str) -> bool {
    !text
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}')
        .is_empty()
}

fn shows_something(tokens: &[Token]) -> bool {
    tokens.iter().any(|token| match token {
        Token::Text(_, text) => visible(text),
        Token::Tag { name, close: false, .. } => matches!(name.as_str(), "img" | "svg" | "video" | "table"),
        Token::Tag { .. } => false,
    })
}

fn is_attribution(text: &str) -> bool {
    let text = text.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{a0}').to_lowercase();
    let text = text.trim_end_matches("&nbsp;");
    ATTRIBUTIONS.iter().any(|end| text.ends_with(end))
}

fn is_forward(text: &str, subject: &str) -> bool {
    let subject = subject.trim_start().to_lowercase();
    let text = text.to_lowercase();
    subject.starts_with("fwd:") || subject.starts_with("fw:") || FORWARDS.iter().any(|f| text.contains(f))
}

#[derive(Clone, Copy, PartialEq)]
enum Marker {
    /// The quote is this element.
    Element,
    /// The attribution of Thunderbird. The quote is this element and the
    /// next `blockquote type=cite`.
    Prefix,
    /// The quote runs from here to the end of the body (Outlook).
    ToEnd,
}

fn marker(tokens: &[Token], index: usize) -> Option<Marker> {
    let Token::Tag { name, close: false, attrs, .. } = &tokens[index] else {
        return None;
    };
    let name = name.as_str();
    let id = attr(attrs, "id").unwrap_or_default().to_ascii_lowercase();
    if id == "appendonsend" || id == "divrplyfwdmsg" {
        return Some(Marker::ToEnd);
    }
    if matches!(name, "div" | "blockquote") && has_class(attrs, "gmail_quote") {
        return Some(Marker::Element);
    }
    if name == "blockquote" && attr(attrs, "type").is_some_and(|t| t.eq_ignore_ascii_case("cite")) {
        return Some(Marker::Element);
    }
    if name == "div" && has_class(attrs, "yahoo_quoted") {
        return Some(Marker::Element);
    }
    if name == "div" && has_class(attrs, "moz-cite-prefix") {
        return Some(Marker::Prefix);
    }
    // The header block of Outlook: a top border, then From and Sent.
    let style: String = attr(attrs, "style")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if name == "div" && style.contains("border:none") && style.contains("border-top:") {
        let after: String = tokens[index + 1..]
            .iter()
            .filter_map(|t| match t {
                Token::Text(_, text) => Some(*text),
                Token::Tag { .. } => None,
            })
            .take(12)
            .collect();
        if after.contains("From:") && (after.contains("Sent:") || after.contains("Date:")) {
            return Some(Marker::ToEnd);
        }
    }
    None
}

/// The index after the end tag of the element that starts at `index`.
fn element_end(tokens: &[Token], index: usize) -> usize {
    let Token::Tag { name, .. } = &tokens[index] else {
        return index + 1;
    };
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(index) {
        if let Token::Tag { name: other, close, .. } = token
            && other == name
        {
            if *close {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            } else {
                depth += 1;
            }
        }
    }
    tokens.len()
}

/// The token where the quote that starts at `index` really starts: at an
/// attribution line before it, or at the rule of Outlook before it.
fn line_start(tokens: &[Token], index: usize) -> usize {
    let mut i = index;
    // Skip tags and empty text back to the last text.
    while i > 0 {
        match &tokens[i - 1] {
            Token::Text(_, text) if visible(text) => break,
            Token::Tag { name, close: false, .. } if name == "hr" && i == index => return i - 1,
            _ => i -= 1,
        }
    }
    let Some(Token::Text(_, text)) = i.checked_sub(1).map(|t| &tokens[t]) else {
        return index;
    };
    if !is_attribution(text) {
        return index;
    }
    // Go back over inline content to the start of the line.
    while i > 0 {
        match &tokens[i - 1] {
            Token::Tag { name, .. } if BLOCKS.contains(&name.as_str()) => break,
            _ => i -= 1,
        }
    }
    i
}

/// The byte offset where the trailing quote of an HTML body starts.
pub fn html_start(html: &str, subject: &str) -> Option<usize> {
    let tokens = tokens(html)?;
    let first = (0..tokens.len()).find_map(|i| marker(&tokens, i).map(|m| (i, m)))?;
    let (start, end) = match first {
        (i, Marker::Element) => (line_start(&tokens, i), element_end(&tokens, i)),
        (i, Marker::Prefix) => {
            let cite = (i + 1..tokens.len()).find(|&j| {
                tokens[j].is("blockquote") && marker(&tokens, j) == Some(Marker::Element)
            })?;
            (i, element_end(&tokens, cite))
        }
        (i, Marker::ToEnd) => (line_start(&tokens, i), tokens.len()),
    };
    // Line breaks and empty blocks before the quote go with it, so that the
    // text does not end with an empty line.
    let mut start = start;
    while start > 0
        && match &tokens[start - 1] {
            Token::Text(_, text) => !visible(text),
            Token::Tag { name, close: false, .. } => matches!(name.as_str(), "br" | "div" | "p" | "span"),
            Token::Tag { .. } => false,
        }
    {
        start -= 1;
    }
    if shows_something(&tokens[end..]) || !shows_something(&tokens[..start]) {
        return None;
    }
    // Apple Mail writes "Begin forwarded message:" before the quote.
    let text: String = tokens
        .iter()
        .filter_map(|t| match t {
            Token::Text(_, text) => Some(*text),
            Token::Tag { .. } => None,
        })
        .collect();
    if is_forward(&text, subject) {
        return None;
    }
    Some(tokens[start].start())
}

/// The `<style>` elements of `html`, so that a part of the mail can keep the
/// styles of the whole mail.
pub fn styles(html: &str) -> String {
    let Some(tokens) = tokens(html) else {
        return String::new();
    };
    let mut out = String::new();
    for (i, token) in tokens.iter().enumerate() {
        if !token.is("style") {
            continue;
        }
        let close = tokens[i + 1..]
            .iter()
            .find(|t| matches!(t, Token::Tag { name, close: true, .. } if name == "style"));
        if let Some(Token::Tag { start, attrs, .. }) = close {
            out.push_str(&html[token.start()..start + "</style".len() + attrs.len()]);
        }
    }
    out
}

/// The byte offset where the trailing quote of a plain-text body starts: an
/// attribution line, then lines that start with `>` to the end.
pub fn text_start(text: &str, subject: &str) -> Option<usize> {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        lines.push((at, line.trim_end()));
        at += line.len();
    }
    let blank = |line: &str| line.trim().is_empty();
    let mut end = lines.len();
    while end > 0 && blank(lines[end - 1].1) {
        end -= 1;
    }
    let mut first = end;
    while first > 0 && (lines[first - 1].1.starts_with('>') || blank(lines[first - 1].1)) {
        first -= 1;
    }
    while first < end && blank(lines[first].1) {
        first += 1;
    }
    if first == end {
        return None;
    }
    let mut head = first;
    while head > 0 && blank(lines[head - 1].1) {
        head -= 1;
    }
    let attribution = head.checked_sub(1).filter(|&i| is_attribution(lines[i].1))?;
    // An attribution can wrap onto a second line.
    let attribution = match attribution.checked_sub(1) {
        Some(i) if !lines[attribution].1.starts_with("On ") && lines[i].1.starts_with("On ") => i,
        _ => attribution,
    };
    let before = &lines[..attribution];
    if before.iter().any(|(_, line)| line.starts_with('>')) || before.iter().all(|(_, line)| blank(line)) {
        return None;
    }
    let start = lines[attribution].0;
    if is_forward(text, subject) {
        return None;
    }
    Some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden(html: &str) -> Option<&str> {
        html_start(html, "Re: Plan").map(|start| &html[start..])
    }

    #[test]
    fn finds_the_gmail_quote() {
        let html = "<div dir=\"ltr\">Yes, Friday works.</div><br><div class=\"gmail_quote gmail_quote_container\">\
                    <div dir=\"ltr\" class=\"gmail_attr\">On Mon, 1 Dec 2026 at 09:00, Ann Lee &lt;ann@example.com&gt; wrote:<br></div>\
                    <blockquote class=\"gmail_quote\" style=\"margin:0px 0px 0px 0.8ex\">Can we meet?</blockquote></div>\n";
        assert_eq!(hidden(html), Some(&html[html.find("<br><div class=\"gmail_quote").unwrap()..]));
    }

    #[test]
    fn finds_a_gmail_blockquote_with_its_attribution_before_it() {
        let html = "<p>Yes.</p><p>On Mon, <a href=\"mailto:ann@example.com\">Ann</a> wrote:</p>\
                    <blockquote class=\"gmail_quote\">Can we meet?</blockquote>";
        assert_eq!(hidden(html), Some("<p>On Mon, <a href=\"mailto:ann@example.com\">Ann</a> wrote:</p><blockquote class=\"gmail_quote\">Can we meet?</blockquote>"));
    }

    #[test]
    fn finds_the_apple_mail_quote() {
        let html = "<html><body><div>Sounds good.</div><div><br><blockquote type=\"cite\"><div>On 1 Dec 2026, at 09:00, \
                    Ann Lee &lt;ann@example.com&gt; wrote:</div><br><div>Can we meet?</div></blockquote></div></body></html>";
        assert!(hidden(html).unwrap().starts_with("<div><br><blockquote type=\"cite\">"));
        // The older form: the attribution before the blockquote.
        let html = "<div>Sounds good.</div><div><br></div><div>On 1 Dec 2026, Ann Lee wrote:</div><br>\
                    <blockquote type=cite><div>Can we meet?</div></blockquote>";
        assert!(hidden(html).unwrap().starts_with("<div>On 1 Dec 2026, Ann Lee wrote:</div>"));
    }

    #[test]
    fn finds_the_outlook_quotes() {
        let html = "<div>Fine for me.</div><div id=\"appendonsend\"></div><hr style=\"display:inline-block;width:98%\">\
                    <div id=\"divRplyFwdMsg\"><b>From:</b> Ann<br><b>Sent:</b> Monday</div><div>Can we meet?</div>";
        assert!(hidden(html).unwrap().starts_with("<div id=\"appendonsend\">"));
        let html = "<div>Fine.</div><hr><div id=\"divRplyFwdMsg\"><b>From:</b> Ann</div><div>Can we meet?</div>";
        assert!(hidden(html).unwrap().starts_with("<hr><div id=\"divRplyFwdMsg\">"));
        let html = "<p class=MsoNormal>Fine.</p><div style='border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0cm 0cm 0cm'>\
                    <p class=MsoNormal><b>From:</b> Ann Lee<br><b>Sent:</b> Monday<br><b>Subject:</b> Plan</p></div><p>Can we meet?</p>";
        assert!(hidden(html).unwrap().starts_with("<div style='border:none;border-top"));
        // A top border without the header lines is design, not a quote.
        assert_eq!(hidden("<p>Hi</p><div style=\"border:none;border-top:1px solid\">Footer</div>"), None);
    }

    #[test]
    fn finds_the_yahoo_and_thunderbird_quotes() {
        let html = "<div>Yes.</div><div class=\"yahoo_quoted\"><div>On Monday, Ann wrote:</div><div>Can we meet?</div></div>";
        assert!(hidden(html).unwrap().starts_with("<div class=\"yahoo_quoted\">"));
        let html = "<p>Yes.</p><div class=\"moz-cite-prefix\">On 01.12.26 09:00, Ann wrote:<br></div>\
                    <blockquote type=\"cite\" cite=\"mid:x@example.com\">Can we meet?</blockquote><br>";
        assert!(hidden(html).unwrap().starts_with("<div class=\"moz-cite-prefix\">"));
    }

    #[test]
    fn keeps_an_inline_answer() {
        let html = "<div>On Monday, Ann wrote:</div><blockquote type=\"cite\">Can we meet?</blockquote>\
                    <div>Yes, at ten.</div><blockquote type=\"cite\">Who comes?</blockquote>";
        assert_eq!(hidden(html), None);
        // Text after the quote.
        let html = "<div>Yes.</div><div class=\"gmail_quote\">On Mon, Ann wrote:<blockquote>Hi</blockquote></div><p>PS: more</p>";
        assert_eq!(hidden(html), None);
        let text = "On Monday, Ann wrote:\n> Can we meet?\n\nYes, at ten.\n\n> Who comes?\n";
        assert_eq!(text_start(text, "Re: Plan"), None);
    }

    #[test]
    fn keeps_a_forward() {
        let html = "<div>See below.</div><div class=\"gmail_quote\"><div class=\"gmail_attr\">---------- Forwarded message ---------<br>\
                    From: Ann</div><div>The plan</div></div>";
        assert_eq!(hidden(html), None);
        let quoted = "<div>See below.</div><div class=\"gmail_quote\">On Mon, Ann wrote:<blockquote>The plan</blockquote></div>";
        assert!(html_start(quoted, "Re: Plan").is_some());
        assert_eq!(html_start(quoted, "Fwd: Plan"), None);
        assert_eq!(html_start(quoted, "FW: Plan"), None);
        let text = "See below.\n\nBegin forwarded message:\n\nOn Mon, Ann wrote:\n> The plan\n";
        assert_eq!(text_start(text, "Plan"), None);
    }

    #[test]
    fn shows_a_body_that_is_only_a_quote() {
        let html = "<div><br></div><div class=\"gmail_quote\">On Mon, Ann wrote:<blockquote>Hi</blockquote></div>";
        assert_eq!(hidden(html), None);
        assert_eq!(text_start("On Mon, Ann wrote:\n> Hi\n", ""), None);
    }

    #[test]
    fn finds_the_plain_text_quote() {
        let text = "Yes, Friday works.\n\nAlex\n\nOn Mon, 1 Dec 2026 at 09:00, Ann Lee <ann@example.com>\nwrote:\n\n> Can we meet?\n>\n> Ann\n\n";
        let start = text_start(text, "Re: Plan").unwrap();
        assert!(text[start..].starts_with("On Mon, 1 Dec"));
        assert_eq!(text[..start].trim_end(), "Yes, Friday works.\n\nAlex");
        // Quoted lines without an attribution stay.
        assert_eq!(text_start("Good catch.\n\nMaya\n\n> Section 7 says 60 days.", ""), None);
    }

    #[test]
    fn markers_in_comments_and_styles_are_not_markup() {
        assert_eq!(hidden("<p>Hi</p><!-- <div class=\"gmail_quote\">x</div> -->"), None);
        assert_eq!(hidden("<style>.a{}</style><p>Hi</p><textarea><div class=\"gmail_quote\">x</div></textarea>"), None);
        assert_eq!(hidden("<p>Hi</p><plaintext><div class=\"gmail_quote\">x</div>"), None);
        // A quoted `>` in an attribute does not end the tag.
        let html = "<p title=\"a > b\">Hi</p><div class='gmail_quote'>On Mon, Ann wrote:<blockquote>x</blockquote></div>";
        assert!(hidden(html).unwrap().starts_with("<div class='gmail_quote'>"));
    }

    #[test]
    fn keeps_the_styles_of_the_mail() {
        let html = "<style>p{color:red}</style><p>Hi</p><STYLE type=\"text/css\">.q{}</STYLE ><div>x</div>";
        assert_eq!(styles(html), "<style>p{color:red}</style><STYLE type=\"text/css\">.q{}</STYLE >");
    }
}
