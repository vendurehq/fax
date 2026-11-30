//! Markdown from the composer, converted to the HTML and plain-text parts
//! of a mail. The HTML uses plain tags with inline styles, because mail
//! clients drop style sheets and classes.

use markdown::ParseOptions;
use markdown::mdast::{List, Node};

const CODE_FONT: &str = "font-family:Menlo,Consolas,monospace;font-size:90%";

fn parse(markdown: &str) -> Node {
    // Only MDX syntax can fail to parse, and GFM has no MDX.
    markdown::to_mdast(markdown, &ParseOptions::gfm()).expect("GFM parses any input")
}

pub fn to_html(markdown: &str) -> String {
    let mut out = String::new();
    html_nodes(
        parse(markdown).children().into_iter().flatten(),
        false,
        &mut out,
    );
    out
}

pub fn to_text(markdown: &str) -> String {
    text_blocks(parse(markdown).children().map_or(&[], Vec::as_slice)).join("\n\n")
}

/// A mail has no base URL, so a link without a scheme, such as
/// `example.com`, goes nowhere. Give it `https:`, or `mailto:` for an
/// address.
fn href(url: &str) -> String {
    let scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    });
    if scheme || url.is_empty() || url.starts_with(['#', '/']) {
        url.to_string()
    } else if url.contains('@') {
        format!("mailto:{url}")
    } else {
        format!("https://{url}")
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html_nodes<'a>(nodes: impl IntoIterator<Item = &'a Node>, tight: bool, out: &mut String) {
    for node in nodes {
        html_node(node, tight, out);
    }
}

/// `tight` is set inside the items of a tight list, whose paragraphs
/// have no `<p>`.
fn html_node(node: &Node, tight: bool, out: &mut String) {
    let children = |out: &mut String| html_nodes(node.children().into_iter().flatten(), false, out);
    let wrap = |out: &mut String, open: &str, close: &str| {
        out.push_str(open);
        children(out);
        out.push_str(close);
    };
    match node {
        Node::Paragraph(_) if tight => children(out),
        Node::Paragraph(_) => wrap(out, "<p style=\"margin:0 0 12px\">", "</p>"),
        Node::Heading(heading) => {
            let size = match heading.depth {
                1 => 22,
                2 => 18,
                _ => 16,
            };
            let level = heading.depth;
            let open = format!("<h{level} style=\"margin:16px 0 8px;font-size:{size}px\">");
            wrap(out, &open, &format!("</h{level}>"));
        }
        Node::Blockquote(_) => wrap(
            out,
            "<blockquote style=\"margin:0 0 12px;padding-left:12px;border-left:3px solid #d0d0d0;color:#555555\">",
            "</blockquote>",
        ),
        Node::List(list) => html_list(list, out),
        Node::Code(code) => {
            out.push_str(&format!(
                "<pre style=\"margin:0 0 12px;padding:8px 12px;background:#f4f4f5;border-radius:4px;white-space:pre-wrap\"><code style=\"{CODE_FONT}\">"
            ));
            out.push_str(&escape(&code.value));
            out.push_str("</code></pre>");
        }
        Node::ThematicBreak(_) => {
            out.push_str("<hr style=\"border:none;border-top:1px solid #dddddd;margin:16px 0\">")
        }
        Node::Table(_) => wrap(
            out,
            "<table style=\"border-collapse:collapse;margin:0 0 12px\">",
            "</table>",
        ),
        Node::TableRow(_) => wrap(out, "<tr>", "</tr>"),
        Node::TableCell(_) => wrap(
            out,
            "<td style=\"border:1px solid #dddddd;padding:4px 8px\">",
            "</td>",
        ),
        Node::Strong(_) => wrap(out, "<strong>", "</strong>"),
        Node::Emphasis(_) => wrap(out, "<em>", "</em>"),
        Node::Delete(_) => wrap(out, "<del>", "</del>"),
        Node::InlineCode(code) => {
            out.push_str(&format!(
                "<code style=\"{CODE_FONT};background:#f4f4f5;padding:1px 4px;border-radius:3px\">"
            ));
            out.push_str(&escape(&code.value));
            out.push_str("</code>");
        }
        Node::Link(link) => wrap(
            out,
            &format!("<a href=\"{}\">", escape(&href(&link.url))),
            "</a>",
        ),
        Node::Image(image) => out.push_str(&format!(
            "<img src=\"{}\" alt=\"{}\" style=\"max-width:100%\">",
            escape(&image.url),
            escape(&image.alt)
        )),
        Node::Break(_) => out.push_str("<br>"),
        Node::Text(text) => out.push_str(&escape(&text.value)),
        // Raw HTML shows as the text the user typed.
        Node::Html(html) => out.push_str(&escape(&html.value)),
        Node::Definition(_) => {}
        _ => children(out),
    }
}

fn html_list(list: &List, out: &mut String) {
    let tag = if list.ordered { "ol" } else { "ul" };
    out.push_str(&format!("<{tag}"));
    if let Some(start) = list.start.filter(|start| list.ordered && *start != 1) {
        out.push_str(&format!(" start=\"{start}\""));
    }
    out.push_str(" style=\"margin:0 0 12px;padding-left:24px\">");
    for item in &list.children {
        out.push_str("<li>");
        if let Node::ListItem(item) = item {
            match item.checked {
                Some(true) => out.push_str("☑ "),
                Some(false) => out.push_str("☐ "),
                None => {}
            }
        }
        html_nodes(item.children().into_iter().flatten(), !list.spread, out);
        out.push_str("</li>");
    }
    out.push_str(&format!("</{tag}>"));
}

fn text_blocks(nodes: &[Node]) -> Vec<String> {
    nodes.iter().filter_map(text_block).collect()
}

fn text_block(node: &Node) -> Option<String> {
    Some(match node {
        Node::Blockquote(quote) => text_blocks(&quote.children)
            .join("\n\n")
            .lines()
            .map(|line| {
                if line.is_empty() {
                    ">".into()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Node::List(list) => text_list(list),
        Node::Code(code) => code.value.clone(),
        Node::ThematicBreak(_) => "---".into(),
        Node::Table(table) => table
            .children
            .iter()
            .map(|row| {
                let cells = row.children().map_or(&[][..], Vec::as_slice);
                cells
                    .iter()
                    .map(inline_text)
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Node::Definition(_) => return None,
        node => inline_text(node),
    })
}

fn text_list(list: &List) -> String {
    let mut items = Vec::new();
    for (index, item) in list.children.iter().enumerate() {
        let mut marker = if list.ordered {
            format!("{}. ", list.start.unwrap_or(1) as usize + index)
        } else {
            "- ".into()
        };
        if let Node::ListItem(item) = item {
            match item.checked {
                Some(true) => marker.push_str("[x] "),
                Some(false) => marker.push_str("[ ] "),
                None => {}
            }
        }
        let body = text_blocks(item.children().map_or(&[], Vec::as_slice)).join(if list.spread {
            "\n\n"
        } else {
            "\n"
        });
        let indent = " ".repeat(marker.chars().count());
        let mut lines = body.lines();
        let mut text = format!("{marker}{}", lines.next().unwrap_or_default());
        for line in lines {
            text.push('\n');
            if !line.is_empty() {
                text.push_str(&indent);
                text.push_str(line);
            }
        }
        items.push(text);
    }
    items.join(if list.spread { "\n\n" } else { "\n" })
}

fn inline_text(node: &Node) -> String {
    match node {
        Node::Text(text) => text.value.clone(),
        Node::InlineCode(code) => code.value.clone(),
        Node::Html(html) => html.value.clone(),
        Node::Break(_) => "\n".into(),
        Node::Image(image) => image.alt.clone(),
        Node::Link(link) => {
            let text: String = link.children.iter().map(inline_text).collect();
            let url = href(&link.url);
            let bare = url.strip_prefix("mailto:").unwrap_or(&url);
            if text == bare || text == link.url {
                text
            } else {
                format!("{text} ({url})")
            }
        }
        node => node
            .children()
            .into_iter()
            .flatten()
            .map(inline_text)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{to_html, to_text};

    #[test]
    fn inline_formats() {
        let markdown = "Hi **bold**, *italic*, `a < b` and [docs](https://example.com/?a=1&b=\"2\").";
        assert_eq!(
            to_html(markdown),
            "<p style=\"margin:0 0 12px\">Hi <strong>bold</strong>, <em>italic</em>, \
             <code style=\"font-family:Menlo,Consolas,monospace;font-size:90%;background:#f4f4f5;padding:1px 4px;border-radius:3px\">a &lt; b</code> \
             and <a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">docs</a>.</p>"
        );
        assert_eq!(
            to_text(markdown),
            "Hi bold, italic, a < b and docs (https://example.com/?a=1&b=\"2\")."
        );
    }

    #[test]
    fn a_link_without_a_scheme_gets_one() {
        assert_eq!(
            to_html("[docs](example.com/a) and [Ann](ann@example.com)"),
            "<p style=\"margin:0 0 12px\"><a href=\"https://example.com/a\">docs</a> \
             and <a href=\"mailto:ann@example.com\">Ann</a></p>"
        );
        assert_eq!(
            to_text("[docs](example.com/a)"),
            "docs (https://example.com/a)"
        );
    }

    #[test]
    fn a_link_with_its_url_as_text_shows_once() {
        assert_eq!(to_text("<https://example.com>"), "https://example.com");
        assert_eq!(to_text("<ann@example.com>"), "ann@example.com");
    }

    #[test]
    fn headings() {
        assert_eq!(
            to_html("# One\n\n## Two\n\n### Three"),
            "<h1 style=\"margin:16px 0 8px;font-size:22px\">One</h1>\
             <h2 style=\"margin:16px 0 8px;font-size:18px\">Two</h2>\
             <h3 style=\"margin:16px 0 8px;font-size:16px\">Three</h3>"
        );
        assert_eq!(to_text("# One\n\n## Two"), "One\n\nTwo");
    }

    #[test]
    fn lists() {
        let markdown = "- one\n- two\n  - nested\n\n3. three\n4. four";
        assert_eq!(
            to_html(markdown),
            "<ul style=\"margin:0 0 12px;padding-left:24px\"><li>one</li><li>two\
             <ul style=\"margin:0 0 12px;padding-left:24px\"><li>nested</li></ul></li></ul>\
             <ol start=\"3\" style=\"margin:0 0 12px;padding-left:24px\"><li>three</li><li>four</li></ol>"
        );
        assert_eq!(
            to_text(markdown),
            "- one\n- two\n  - nested\n\n3. three\n4. four"
        );
    }

    #[test]
    fn block_quotes() {
        assert_eq!(
            to_html("> quoted\n>\n> more"),
            "<blockquote style=\"margin:0 0 12px;padding-left:12px;border-left:3px solid #d0d0d0;color:#555555\">\
             <p style=\"margin:0 0 12px\">quoted</p><p style=\"margin:0 0 12px\">more</p></blockquote>"
        );
        assert_eq!(to_text("> quoted\n>\n> more"), "> quoted\n>\n> more");
    }

    #[test]
    fn code_blocks() {
        let markdown = "```rust\nif a < b {}\n```";
        assert_eq!(
            to_html(markdown),
            "<pre style=\"margin:0 0 12px;padding:8px 12px;background:#f4f4f5;border-radius:4px;white-space:pre-wrap\">\
             <code style=\"font-family:Menlo,Consolas,monospace;font-size:90%\">if a &lt; b {}</code></pre>"
        );
        assert_eq!(to_text(markdown), "if a < b {}");
    }

    #[test]
    fn raw_html_is_escaped() {
        let markdown = "<script>alert(1)</script>\n\nHi <b onclick=\"x\">there</b>";
        let html = to_html(markdown);
        assert!(!html.contains("<script") && !html.contains("<b "), "{html}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{html}"
        );
        assert!(
            html.contains("Hi &lt;b onclick=&quot;x&quot;&gt;there&lt;/b&gt;"),
            "{html}"
        );
        assert_eq!(
            to_text(markdown),
            "<script>alert(1)</script>\n\nHi <b onclick=\"x\">there</b>"
        );
    }
}
