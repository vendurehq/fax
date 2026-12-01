//! The open and closed messages of a thread, and the open quotes. As in
//! Gmail web, a thread opens with its newest message, its unread messages
//! and its drafts open, and the other messages closed. The state lasts for
//! the session. No file keeps it.
//!
//! The mail view has no script, so its controls are links with the token of
//! the page. A click loads the page again, and the page then shows the
//! message or the quote control of the click at the top (`Folds::anchor`).

use std::collections::{HashMap, HashSet};

use gpui_kit::*;

use super::{Fax, View};
use crate::gmail::{Message, Thread};

/// A control of the mail view: `fax:<token>/<kind>/<message id>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Expand,
    Collapse,
    Quote,
    /// Show or hide each recipient of a message with the address.
    Recipients,
}

/// The control of a link of the page with `token`. A link of the mail itself
/// has no token and gives `None`.
pub fn parse_link(url: &str, token: &str) -> Option<(Control, String)> {
    let (given, rest) = url.strip_prefix("fax:")?.split_once('/')?;
    if token.len() < 16 || given != token {
        return None;
    }
    let (kind, id) = rest.split_once('/')?;
    let control = match kind {
        "expand" => Control::Expand,
        "collapse" => Control::Collapse,
        "quote" => Control::Quote,
        "recipients" => Control::Recipients,
        _ => return None,
    };
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| (control, id.to_string()))
}

#[derive(Default)]
struct Fold {
    /// The messages of the thread when it opened first. A message that
    /// arrived later is open.
    known: HashSet<String>,
    open: HashSet<String>,
    quotes: HashSet<String>,
    /// The messages that show each recipient with the address.
    recipients: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Folds {
    threads: HashMap<String, Fold>,
    /// The id of the element that the next page shows at the top: a
    /// message or a quote control.
    pub(super) anchor: Option<String>,
}

/// The sender or the text of a message contains each word of a search,
/// without its operator. The subject is the same in each message, so it
/// does not count.
fn matches(message: &Message, query: &str) -> bool {
    let text = format!("{} {} {}", message.from_name, message.from_email, message.body).to_lowercase();
    let words: Vec<String> = query
        .split_whitespace()
        .map(|word| word.rsplit(':').next().unwrap_or(word).trim_matches('"').to_lowercase())
        .filter(|word| !word.is_empty())
        .collect();
    !words.is_empty() && words.iter().all(|word| text.contains(word.as_str()))
}

/// The messages that are open when the thread opens: the newest message,
/// the newest of all including a draft, each unread message, each draft,
/// and in the results of a search each message that matches.
fn defaults(thread: &Thread, query: Option<&str>) -> HashSet<String> {
    let newest = [thread.last(), thread.messages.last().unwrap_or(thread.last())];
    thread
        .messages
        .iter()
        .filter(|m| {
            m.unread || m.is_draft() || query.is_some_and(|query| matches(m, query)) || newest.iter().any(|n| n.id == m.id)
        })
        .map(|m| m.id.clone())
        .collect()
}

impl Folds {
    /// The open messages of `thread`.
    pub(super) fn expanded(&self, thread: &Thread) -> HashSet<String> {
        let fold = self.threads.get(&thread.id);
        thread
            .messages
            .iter()
            .filter(|m| fold.is_none_or(|fold| fold.open.contains(&m.id) || !fold.known.contains(&m.id)))
            .map(|m| m.id.clone())
            .collect()
    }

    /// The messages of `thread` that show their quote.
    pub(super) fn quotes(&self, thread: &str) -> HashSet<String> {
        self.threads
            .get(thread)
            .map(|fold| fold.quotes.clone())
            .unwrap_or_default()
    }

    /// The messages of `thread` that show each recipient.
    pub(super) fn recipients(&self, thread: &str) -> HashSet<String> {
        self.threads
            .get(thread)
            .map(|fold| fold.recipients.clone())
            .unwrap_or_default()
    }
}

impl Fax {
    /// The thread `id` opens. The first time in the session, it gets its
    /// open messages. The page shows the first open message that is unread,
    /// or else the newest message. Call it before the thread is marked as read.
    pub(super) fn open_fold(&mut self, id: &str) {
        let query = match &self.view {
            View::Search(query) => Some(query.as_str()),
            _ => None,
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == id) else {
            return;
        };
        self.folds.threads.entry(id.to_string()).or_insert_with(|| Fold {
            known: thread.messages.iter().map(|m| m.id.clone()).collect(),
            open: defaults(thread, query),
            quotes: HashSet::new(),
            recipients: HashSet::new(),
        });
        let expanded = self.folds.expanded(thread);
        let anchor = thread
            .messages
            .iter()
            .find(|m| m.unread && expanded.contains(&m.id))
            .unwrap_or(thread.last());
        self.folds.anchor = Some(format!("m-{}", anchor.id));
    }

    /// A control of the mail view. Links of the mail itself and links of
    /// an older page have another token and do nothing.
    pub(super) fn fold_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some((control, id)) = parse_link(url, &self.files.token) else {
            return;
        };
        let Some(thread) = self.selected_thread() else {
            return;
        };
        if !thread.messages.iter().any(|m| m.id == id) {
            return;
        }
        let closable = self.folds.expanded(thread).len() > 1;
        let thread = thread.id.clone();
        let Some(fold) = self.folds.threads.get_mut(&thread) else {
            return;
        };
        match control {
            Control::Expand => {
                fold.open.insert(id.clone());
            }
            // The only open message stays open.
            Control::Collapse if closable => {
                fold.open.remove(&id);
                fold.known.insert(id.clone());
            }
            Control::Collapse => return,
            Control::Quote => {
                if !fold.quotes.remove(&id) {
                    fold.quotes.insert(id.clone());
                }
            }
            Control::Recipients => {
                if !fold.recipients.remove(&id) {
                    fold.recipients.insert(id.clone());
                }
            }
        }
        self.folds.anchor = Some(match control {
            Control::Quote => format!("q-{id}"),
            Control::Expand | Control::Collapse | Control::Recipients => format!("m-{id}"),
        });
        self.load_mail(cx);
        cx.notify();
    }

    /// Each message of the open thread is open.
    pub(super) fn all_expanded(&self) -> bool {
        self.selected_thread()
            .is_some_and(|thread| self.folds.expanded(thread).len() == thread.messages.len())
    }

    /// `;` or the header button: open each message of the open thread, or,
    /// when each one is open, close all but the newest.
    pub(super) fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let all = self.all_expanded();
        let Some(thread) = self.selected_thread() else {
            return;
        };
        if thread.messages.len() < 2 {
            return;
        }
        let ids: HashSet<String> = thread.messages.iter().map(|m| m.id.clone()).collect();
        let newest = thread.last().id.clone();
        let thread = thread.id.clone();
        let fold = self.folds.threads.entry(thread).or_default();
        fold.open = if all { HashSet::from([newest.clone()]) } else { ids.clone() };
        fold.known = ids;
        self.folds.anchor = Some(format!("m-{newest}"));
        self.load_mail(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui_kit::{Entity, TestAppContext};

    use super::super::Fax;
    use super::super::test_support::{inbox, open, press};
    use super::{Control, defaults, parse_link};
    use crate::gmail::Message;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn only_a_control_of_this_page_acts() {
        let link = format!("fax:{TOKEN}/expand/t-1");
        assert_eq!(parse_link(&link, TOKEN), Some((Control::Expand, "t-1".into())));
        assert_eq!(parse_link(&format!("fax:{TOKEN}/collapse/t-1"), TOKEN), Some((Control::Collapse, "t-1".into())));
        assert_eq!(parse_link(&format!("fax:{TOKEN}/quote/t-1"), TOKEN), Some((Control::Quote, "t-1".into())));
        assert_eq!(parse_link(&format!("fax:{TOKEN}/recipients/t-1"), TOKEN), Some((Control::Recipients, "t-1".into())));
        // Links that a mail can write: no token, a guessed token, an old token.
        assert_eq!(parse_link("fax:/expand/t-1", ""), None);
        assert_eq!(parse_link("fax:guess/expand/t-1", TOKEN), None);
        assert_eq!(parse_link(&link, "fedcba9876543210fedcba9876543210"), None);
        assert_eq!(parse_link(&format!("fax:{TOKEN}/open/t-1"), TOKEN), None);
        assert_eq!(parse_link(&format!("fax:{TOKEN}/quote/t-1/x"), TOKEN), None);
        assert_eq!(parse_link(&format!("fax:{TOKEN}/quote/"), TOKEN), None);
    }

    fn ids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    /// The thread "a" with four messages: read, unread, read, and a draft.
    fn four(cx: &mut TestAppContext, fax: &Entity<Fax>) {
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = fax.threads.iter_mut().find(|t| t.id == "a").expect("a");
                let first = thread.messages[0].clone();
                thread.messages = (1..=4)
                    .map(|n| Message {
                        id: format!("a-{n}"),
                        unread: n == 2,
                        label_ids: if n == 4 { vec![crate::gmail::drafts::DRAFT.into()] } else { first.label_ids.clone() },
                        ..first.clone()
                    })
                    .collect();
            })
        });
    }

    fn expanded(cx: &mut TestAppContext, fax: &Entity<Fax>) -> HashSet<String> {
        cx.read(|cx| {
            let fax = fax.read(cx);
            fax.folds.expanded(fax.selected_thread().expect("a thread"))
        })
    }

    fn follow(cx: &mut TestAppContext, fax: &Entity<Fax>, path: &str) {
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let url = format!("fax:{}/{path}", fax.files.token);
                fax.fold_link(&url, cx)
            })
        });
    }

    #[gpui_kit::test]
    fn a_thread_opens_with_its_newest_unread_and_draft_messages(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        four(cx, &fax);
        open(cx, window, "a");
        assert_eq!(expanded(cx, &fax), ids(&["a-2", "a-3", "a-4"]));
        // The page shows the unread message at the top.
        assert_eq!(cx.read(|cx| fax.read(cx).folds.anchor.clone()), Some("m-a-2".into()));
        // A message that arrives is open, and the others keep their state.
        follow(cx, &fax, "collapse/a-2");
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = fax.threads.iter_mut().find(|t| t.id == "a").expect("a");
                let new = Message { id: "a-5".into(), ..thread.messages[0].clone() };
                thread.messages.push(new);
            })
        });
        assert_eq!(expanded(cx, &fax), ids(&["a-3", "a-4", "a-5"]));
        follow(cx, &fax, "expand/a-1");
        assert_eq!(cx.read(|cx| fax.read(cx).folds.anchor.clone()), Some("m-a-1".into()));
        assert_eq!(expanded(cx, &fax), ids(&["a-1", "a-3", "a-4", "a-5"]));
    }

    #[gpui_kit::test]
    fn the_key_opens_and_closes_all_messages(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        four(cx, &fax);
        open(cx, window, "a");
        press(cx, window, ";");
        assert_eq!(expanded(cx, &fax), ids(&["a-1", "a-2", "a-3", "a-4"]));
        press(cx, window, ";");
        assert_eq!(expanded(cx, &fax), ids(&["a-3"]));
        // The only open message does not close.
        follow(cx, &fax, "collapse/a-3");
        assert_eq!(expanded(cx, &fax), ids(&["a-3"]));
        // A link of the mail has no token.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.fold_link("fax:guess/expand/a-1", cx)));
        follow(cx, &fax, "expand/b-1");
        assert_eq!(expanded(cx, &fax), ids(&["a-3"]));
        // The state stays when the thread opens again in the session.
        open(cx, window, "b");
        open(cx, window, "a");
        assert_eq!(expanded(cx, &fax), ids(&["a-3"]));
    }

    #[gpui_kit::test]
    fn a_quote_opens_and_a_reply_quotes_all_of_the_original(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let html = "<p>Room 3B.</p><div class=\"gmail_quote\">On Tue, Alex wrote:<blockquote>Yes, at ten.</blockquote></div>";
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                let thread = fax.threads.iter_mut().find(|t| t.id == "a").expect("a");
                thread.messages[0].html = Some(html.into());
            })
        });
        open(cx, window, "a");
        follow(cx, &fax, "quote/a-1");
        let quotes = cx.read(|cx| fax.read(cx).folds.quotes("a"));
        assert_eq!(quotes, ids(&["a-1"]));
        assert_eq!(cx.read(|cx| fax.read(cx).folds.anchor.clone()), Some("q-a-1".into()));
        follow(cx, &fax, "quote/a-1");
        assert!(cx.read(|cx| fax.read(cx).folds.quotes("a")).is_empty());
        // The quote of a reply has the part that the view hides.
        let quote = cx.read(|cx| {
            let fax = fax.read(cx);
            let thread = fax.selected_thread().expect("a");
            fax.quote_of("a", thread.last(), crate::reply::Respond::Reply).expect("a quote").0
        });
        assert!(quote.html.contains("On Tue, Alex wrote:<blockquote>Yes, at ten.</blockquote>"), "{}", quote.html);
    }

    #[test]
    fn a_search_opens_the_messages_that_match() {
        let mut thread = crate::demo::fixture()
            .threads
            .into_iter()
            .find(|t| t.id == "contract")
            .expect("contract");
        for message in &mut thread.messages {
            message.unread = false;
        }
        let open = defaults(&thread, Some("legal from:okafor"));
        assert_eq!(open, HashSet::from(["contract-2".to_string()]));
        assert_eq!(defaults(&thread, Some("legal")), HashSet::from(["contract-1".to_string(), "contract-2".to_string()]));
        assert_eq!(defaults(&thread, Some("Contract")), HashSet::from(["contract-0".to_string(), "contract-2".to_string()]));
        assert_eq!(defaults(&thread, None), HashSet::from(["contract-2".to_string()]));
    }
}
