//! Validate links from other apps before they reach the composer or search.

use std::collections::HashMap;

use gpui_kit::{Context, Window};

use super::Fax;
use crate::compose::{Prefill, Recipient};

const SCHEME: &str = "fax";
const URL_LIMIT: usize = 16 * 1024;
const BODY_LIMIT: usize = 8 * 1024;
const FIELD_LIMIT: usize = 1024;

const REJECTED: &str = "Fax link rejected";
const COMPOSER_OPEN: &str = "Close the composer";
const DIALOG_OPEN: &str = "Close the dialog first";

/// Only the authority form belongs to another app. Mail controls use
/// `fax:<token>/…`.
pub(super) fn handles(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(SCHEME))
}

pub(super) fn is_status(status: &str) -> bool {
    matches!(status, REJECTED | COMPOSER_OPEN | DIALOG_OPEN)
}

#[derive(Debug, PartialEq)]
enum Action {
    Compose(Prefill),
    Search(String),
}

fn parse(url: &str) -> Result<Action, &'static str> {
    if url.len() > URL_LIMIT {
        return Err("size");
    }
    if url.contains('#') {
        return Err("syntax");
    }
    let rest = url
        .split_once("://")
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case(SCHEME))
        .map(|(_, rest)| rest)
        .ok_or("syntax")?;
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    let allowed: &[&str] = match action {
        "compose" => &["to", "cc", "bcc", "subject", "body"],
        "search" => &["q"],
        _ => return Err("action"),
    };
    let mut fields = HashMap::new();
    for pair in query.split('&').filter(|_| !query.is_empty()) {
        let (key, value) = pair.split_once('=').ok_or("syntax")?;
        let key = decode(key)?;
        if !allowed.contains(&key.as_str()) {
            return Err("parameter");
        }
        let value = decode(value)?;
        let body = key == "body";
        if value.len() > if body { BODY_LIMIT } else { FIELD_LIMIT } {
            return Err("size");
        }
        if value.chars().any(|c| {
            (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                && !(body && matches!(c, '\t' | '\r' | '\n'))
        }) {
            return Err("control");
        }
        if fields.insert(key, value).is_some() {
            return Err("duplicate");
        }
    }

    let mut take = |key| fields.remove(key).unwrap_or_default();
    if action == "search" {
        let query = take("q");
        return if query.trim().is_empty() {
            Err("query")
        } else {
            Ok(Action::Search(query))
        };
    }
    Ok(Action::Compose(Prefill {
        to: recipients(&take("to"))?,
        cc: recipients(&take("cc"))?,
        bcc: recipients(&take("bcc"))?,
        subject: take("subject"),
        body: take("body"),
    }))
}

/// Decode each percent escape once. A plus sign is an ordinary byte.
fn decode(value: &str) -> Result<String, &'static str> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let mut hex = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .ok_or("encoding")
            };
            (hex()? * 16 + hex()?) as u8
        } else {
            byte
        };
        decoded.push(byte);
    }
    String::from_utf8(decoded).map_err(|_| "encoding")
}

/// A link accepts comma-separated mailbox addresses without display names.
fn recipients(value: &str) -> Result<Vec<Recipient>, &'static str> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|email| {
            let email = email.trim();
            let (local, domain) = email.split_once('@').ok_or("address")?;
            let atom = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b);
            let label_ok = |label: &str| {
                let alnum = |b: &u8| b.is_ascii_alphanumeric();
                let bytes = label.as_bytes();
                bytes.len() <= 63
                    && bytes.first().is_some_and(alnum)
                    && bytes.last().is_some_and(alnum)
                    && bytes.iter().all(|b| alnum(b) || *b == b'-')
            };
            if email.len() > 254
                || local.len() > 64
                || !local
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(atom))
                || !domain.contains('.')
                || !domain.split('.').all(label_ok)
            {
                return Err("address");
            }
            Ok(Recipient {
                name: String::new(),
                email: email.into(),
            })
        })
        .collect()
}

impl Fax {
    pub(super) fn open_external(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let action = match parse(url) {
            Ok(action) => action,
            Err(reason) => {
                eprintln!("fax: rejected 1 URL action ({reason})");
                return self.set_status(REJECTED, cx);
            }
        };
        if self.gmail.is_none() {
            return self.set_status("Sign in to open Fax links", cx);
        }
        if self.compose.is_some() {
            return self.set_status(COMPOSER_OPEN, cx);
        }
        if self.dialog_open() || self.settings.is_some() {
            return self.set_status(DIALOG_OPEN, cx);
        }
        match action {
            Action::Compose(prefill) => {
                if let Some(view) = self.open_compose(window, cx) {
                    if let Some(compose) = self.compose.as_mut() {
                        compose.unmodified_link = true;
                    }
                    view.update(cx, |composer, cx| composer.prefill(prefill, window, cx));
                }
            }
            Action::Search(query) => self.fill_search(query, window, cx),
        }
        if is_status(&self.status) {
            self.set_status("", cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, BODY_LIMIT, FIELD_LIMIT, Prefill, URL_LIMIT, parse};
    use crate::ui::{
        Fax, View,
        test_support::{inbox, input, press},
    };
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

    #[test]
    fn decodes_once_and_keeps_plus() {
        let Action::Compose(fields) = parse("fax://compose?to=anna+fax%40example.com,bob%40example.com&cc=cy@example.com&bcc=dee@example.com&subject=Test%20%2B+1&body=One%0ATwo%20%2520%20%C3%A9%26%3D%23").unwrap() else {
            panic!("expected compose");
        };
        assert_eq!(
            fields
                .to
                .iter()
                .map(|r| r.email.as_str())
                .collect::<Vec<_>>(),
            ["anna+fax@example.com", "bob@example.com"]
        );
        assert_eq!(fields.cc[0].email, "cy@example.com");
        assert_eq!(fields.bcc[0].email, "dee@example.com");
        assert_eq!(fields.subject, "Test ++1");
        assert_eq!(fields.body, "One\nTwo %20 é&=#");
        assert_eq!(
            parse("fax://compose"),
            Ok(Action::Compose(Prefill::default()))
        );
        assert_eq!(
            parse("FAX://search?%71=a+b"),
            Ok(Action::Search("a+b".into()))
        );
    }

    #[test]
    fn rejects_invalid_actions_and_parameters() {
        for (tail, reason) in [
            ("send", "action"),
            ("compose/", "action"),
            ("compose:1", "action"),
            ("user@compose", "action"),
            ("compose#fragment", "syntax"),
            ("compose?body=value#fragment", "syntax"),
            ("compose?subject", "syntax"),
            ("compose?subject=%", "encoding"),
            ("compose?subject=%+1", "encoding"),
            ("compose?body=%FF", "encoding"),
            ("compose?body=%00", "control"),
            ("compose?subject=a&subject=b", "duplicate"),
            ("compose?to=&%74o=", "duplicate"),
            ("compose?file=/tmp/foo", "parameter"),
            ("compose?attachment=foo", "parameter"),
            ("compose?q=hi", "parameter"),
            ("search?q=hi&body=test", "parameter"),
            ("search?q=a&q=b", "duplicate"),
            ("search", "query"),
            ("search?q=%20", "query"),
            ("search?q=a%0Ab", "control"),
        ] {
            assert_eq!(parse(&format!("fax://{tail}")), Err(reason), "{tail}");
        }
        for field in ["to", "cc", "bcc", "subject"] {
            for line_break in ["%0A", "%0D", "%E2%80%A8", "%E2%80%A9"] {
                assert_eq!(
                    parse(&format!("fax://compose?{field}=a{line_break}b")),
                    Err("control")
                );
            }
        }
        for address in [
            "x",
            "a@b",
            "a@@example.com",
            ".x@example.com",
            "x..y@example.com",
            "x@bad..com",
            "x@-bad.com",
            "x@bad!.com",
            "x@example.com,",
            "x@example.com,y",
        ] {
            assert_eq!(
                parse(&format!("fax://compose?to={address}")),
                Err("address"),
                "{address}"
            );
        }
    }

    #[test]
    fn bounds_encoded_and_decoded_sizes() {
        let subject = "x".repeat(FIELD_LIMIT);
        let body = "x".repeat(BODY_LIMIT);
        assert!(parse(&format!("fax://compose?subject={subject}&body={body}")).is_ok());
        assert_eq!(parse(&format!("fax://compose?body={body}x")), Err("size"));
        for field in ["subject", "to", "cc", "bcc"] {
            assert_eq!(
                parse(&format!("fax://compose?{field}={subject}x")),
                Err("size")
            );
        }
        assert_eq!(parse(&format!("fax://search?q={subject}x")), Err("size"));
        let prefix = "fax://compose?body=";
        let n = URL_LIMIT - prefix.len();
        let body = format!("{}{}", "%78".repeat(n / 3), "x".repeat(n % 3));
        assert!(parse(&format!("{prefix}{body}")).is_ok());
        assert_eq!(parse(&format!("{prefix}{body}x")), Err("size"));
    }

    fn open(cx: &mut TestAppContext, window: AnyWindowHandle, fax: &Entity<Fax>, url: &str) {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.open_urls(vec![url.to_string()], window, cx)
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn compose_fills_fields_without_writes_and_keeps_the_open_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
            })
        });
        let url = "fax://compose?to=anna%40example.com&cc=bob%40example.com&bcc=cy%40example.com&subject=Test+1&body=One%0ATwo";
        open(cx, window, &fax, url);
        let composer = cx.read(|cx| {
            let view = &fax.read(cx).compose.as_ref().unwrap().view;
            assert_eq!(
                view.read(cx).recipients(cx),
                (
                    vec!["anna@example.com".into()],
                    vec!["bob@example.com".into()],
                    "Test+1".into()
                )
            );
            assert!(!view.read(cx).editor().read(cx).is_empty(cx));
            view.clone()
        });
        open(cx, window, &fax, "fax://compose?subject=Other");
        open(cx, window, &fax, "fax://search?q=Other");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(10));
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.compose.as_ref().unwrap().view, composer);
            assert_eq!(composer.read(cx).recipients(cx).2, "Test+1");
            assert!(fax.search.text(cx).is_none());
            assert!(fax.outbox.is_empty());
            assert!(fax.scheduled.schedule.entries().is_empty());
            assert!(fax.demo_drafts_now().is_empty());
            assert_eq!(fax.status, "Close the composer");
        });
        press(cx, window, "escape");
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none());
            assert!(fax.demo_drafts_now().is_empty());
        });

        open(cx, window, &fax, url);
        press(cx, window, "tab");
        press(cx, window, "tab");
        press(cx, window, "tab");
        input(cx, window, " edited");
        press(cx, window, "escape");
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_none());
            let drafts = fax.demo_drafts_now();
            assert_eq!(drafts.len(), 1);
            assert!(drafts[0].1.contains("Bcc: cy@example.com"));
            let opened = crate::gmail::drafts::open_raw(drafts[0].0.clone(), &drafts[0].1);
            assert!(opened.message.subject.contains("edited"));
        });
    }

    #[gpui_kit::test]
    fn search_waits_for_return_and_rejection_preserves_the_field(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, &fax, "fax://search?q=from%3Aanna+tag");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.view == View::Inbox);
            assert!(fax.run.is_none());
            assert_eq!(fax.search.text(cx).as_deref(), Some("from:anna+tag"));
        });
        open(cx, window, &fax, "fax://search?q=bad&file=test");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.search.text(cx).as_deref(), Some("from:anna+tag"));
            assert_eq!(fax.status, "Fax link rejected");
        });
        press(cx, window, "enter");
        cx.read(|cx| assert!(fax.read(cx).view == View::Search("from:anna+tag".into())));
    }

    #[test]
    fn the_mail_view_blocks_action_links_and_keeps_tokenized_controls() {
        use crate::ui::{navigate_mail, open_mail_link_outside};

        for url in [
            "fax://compose?to=x@example.com",
            "fax://search?q=has%3Aattachment",
            "FAX://compose?subject=Example",
        ] {
            // The navigation callback must deny the URL and skip mail controls.
            assert!(!navigate_mail(url.into(), "data:page", |_| {
                panic!("an action link reached the mail controls")
            }));
            // The new-window callback uses this allowlist before it denies.
            assert!(!open_mail_link_outside(url));
        }

        let link = "fax:0123456789abcdef/reply-all/example";
        let mut seen = None;
        assert!(!navigate_mail(link.into(), "data:page", |url| seen = Some(url)));
        assert_eq!(seen.as_deref(), Some(link));
        assert!(!open_mail_link_outside(link));
    }

    #[gpui_kit::test]
    fn app_open_ignores_mail_view_controls(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        open(cx, window, &fax, "fax:0123456789abcdef/reply-all/example");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.status.is_empty());
            assert!(fax.compose.is_none());
            assert!(fax.search.text(cx).is_none());
        });

        open(cx, window, &fax, "fax://compose?subject=Example");
        cx.read(|cx| {
            let fax = fax.read(cx);
            let compose = fax.compose.as_ref().unwrap();
            assert_eq!(compose.view.read(cx).recipients(cx).2, "Example");
        });
    }

    #[gpui_kit::test]
    fn signed_out_and_setup_drop_actions(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        for setup in [false, true] {
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| {
                    fax.gmail = None;
                    if setup {
                        fax.config = Err("Setup".into());
                        fax.open_setup(window, cx);
                    }
                });
            })
            .unwrap();
            open(cx, window, &fax, "fax://compose?subject=Test");
            open(cx, window, &fax, "fax://search?q=Test");
            cx.read(|cx| {
                let fax = fax.read(cx);
                assert!(fax.compose.is_none());
                assert!(fax.search.text(cx).is_none());
                assert_eq!(fax.status, "Sign in to open Fax links");
            });
        }
    }
}
