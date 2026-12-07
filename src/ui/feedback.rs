//! Feedback: a small dialog (`⌘⇧I`) that opens a new issue of the Fax
//! repository in the browser. The app has no GitHub token and calls no
//! GitHub API. It opens `issues/new` with the issue form
//! `.github/ISSUE_TEMPLATE/feedback.yml` and fills its fields with query
//! parameters. The user reads the issue and creates it in GitHub with their
//! own account.
//!
//! GitHub fills a field of an issue form from the query parameter with the
//! `id` of the field, and `title` fills the title:
//! <https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/creating-an-issue#creating-an-issue-from-a-url-query>
//! and the `id` key in
//! <https://docs.github.com/en/communities/using-templates-to-encourage-useful-issues-and-pull-requests/syntax-for-githubs-form-schema#keys>.
//!
//! The text stays in the dialog for the session after a close, so that a
//! close by accident loses nothing. The app writes no file for it.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::key_hint;
use super::{Fax, SYSTEM_VIEWS, View, icon, primary_button};
use crate::theme::{self, Palette};

const NEW_ISSUE: &str = "https://github.com/vendurehq/fax/issues/new";
/// The file name of the issue form in `.github/ISSUE_TEMPLATE`.
const TEMPLATE: &str = "feedback.yml";
/// The longest URL that the app opens, in bytes. GitHub gives no number,
/// only "414 URI Too Long" above its limit. RFC 9110, section 4.1,
/// recommends support for 8000 octets. Without a GitHub session, GitHub
/// sends the user to the login page with the URL in `return_to`, encoded
/// again: each `%XX` becomes `%25XX`, so the URL can grow by 5/3. 4000
/// bytes stay below 8000 after this second encoding.
const MAX_URL: usize = 4000;
/// The longest issue title without the prefix of the kind, in characters.
const MAX_TITLE: usize = 80;
/// The text of the feedback field when the feedback is too long for the URL.
const PASTE: &str = "Paste the feedback here. Fax put it on the pasteboard.";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Kind {
    Bug,
    Idea,
    #[default]
    Other,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Bug, Kind::Idea, Kind::Other];

    fn name(self) -> &'static str {
        match self {
            Kind::Bug => "Bug",
            Kind::Idea => "Idea",
            Kind::Other => "Other",
        }
    }
}

#[derive(Default)]
pub(super) struct Feedback {
    /// The text area. It stays after a close, with its text.
    pub(super) input: Option<Entity<TextareaState>>,
    /// The system data of the open dialog. `None` while the dialog is closed.
    system: Option<SharedString>,
    pub(super) kind: Kind,
    /// The last URL that a submit made. A test build and a capture open
    /// nothing, so the tests and the scenes read it here.
    pub(super) opened: Option<String>,
    _events: Option<Subscription>,
}

impl Feedback {
    pub(super) fn is_open(&self) -> bool {
        self.system.is_some()
    }
}

/// The URL of the new issue, and whether the feedback was too long for it.
#[derive(Debug, PartialEq)]
pub(super) struct Link {
    pub(super) url: String,
    pub(super) long: bool,
}

/// The issue title: the kind, and the first line of the feedback, cut at a
/// word to at most `MAX_TITLE` characters.
pub(super) fn title(kind: Kind, text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let line = if chars.len() <= MAX_TITLE {
        line.to_string()
    } else {
        // Room for the ellipsis.
        let head = &chars[..MAX_TITLE - 1];
        let end = if chars[MAX_TITLE - 1].is_whitespace() {
            head.len()
        } else {
            head.iter().rposition(|c| c.is_whitespace()).filter(|&at| at > 0).unwrap_or(head.len())
        };
        let cut: String = head[..end].iter().collect();
        format!("{}…", cut.trim_end())
    };
    format!("{}: {line}", kind.name())
}

/// Percent-encode each byte except the unreserved characters of RFC 3986.
pub(super) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The URL of a new issue with the feedback and the system data. When the
/// URL is longer than `MAX_URL`, the feedback field asks the user to paste.
pub(super) fn link(kind: Kind, text: &str, system: &str) -> Link {
    let text = text.trim();
    let make = |feedback: &str| {
        format!(
            "{NEW_ISSUE}?template={TEMPLATE}&title={}&feedback={}&system={}",
            encode(&title(kind, text)),
            encode(feedback),
            encode(system),
        )
    };
    let url = make(text);
    if url.len() <= MAX_URL {
        return Link { url, long: false };
    }
    Link { url: make(PASTE), long: true }
}

/// The system data: the Fax version, the macOS version, the architecture,
/// the appearance and the kind of the open view. Nothing else.
pub(super) fn system(macos: &str, dark: bool, view: &str) -> String {
    format!(
        "Fax {} · macOS {macos} · {} · {} · {view}",
        crate::update::VERSION,
        std::env::consts::ARCH,
        if dark { "dark" } else { "light" },
    )
}

/// The macOS version, such as "15.1", from `sysctl`. No process, no file.
fn macos() -> String {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    // SAFETY: the name is a C string, and `len` is the size of `buf`.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return "unknown".into();
    }
    String::from_utf8_lossy(&buf[..len]).trim_end_matches('\0').to_string()
}

/// A submit opens no browser and touches no pasteboard in a test build or a
/// capture.
fn may_open() -> bool {
    !cfg!(test) && !crate::focus_guard::in_capture()
}

impl Fax {
    /// The kind of the open view, never a label name or a query.
    pub(super) fn view_kind(&self) -> String {
        if self.gmail.is_none() {
            return "setup".into();
        }
        let view = match &self.view {
            View::Inbox => "inbox",
            View::Action => "action required",
            View::Rest => "everything else",
            View::Category(_) => "category",
            View::Label(id) => SYSTEM_VIEWS
                .iter()
                .find(|(system, ..)| system == id)
                .map_or("label", |(_, name, _)| name),
            View::All => "all mail",
            View::Search(_) => "search",
            View::Smart(_) => "smart filter",
            View::Scheduled => "scheduled",
        }
        .to_lowercase();
        if self.selected_thread().is_some() {
            format!("{view}, thread open")
        } else {
            view
        }
    }

    /// Open the dialog. GPUI cannot draw above the web view of the composer,
    /// so the key does nothing while the composer is open.
    pub(super) fn open_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.is_some() {
            return;
        }
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        self.feedback.system = Some(system(&macos(), dark, &self.view_kind()).into());
        let input = match &self.feedback.input {
            Some(input) => input.clone(),
            None => {
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(5, 12)
                        .placeholder("What works badly, or what do you want?")
                });
                let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { secondary: true, .. } = event {
                        this.submit_feedback(window, cx);
                    }
                    cx.notify();
                });
                self.feedback.input = Some(input.clone());
                self.feedback._events = Some(events);
                input
            }
        };
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Close the dialog. The text stays for the next open.
    pub(super) fn close_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.feedback.system = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn feedback_text(&self, cx: &App) -> String {
        self.feedback
            .input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// Open the new issue in the browser. A feedback that is too long for the
    /// URL goes on the pasteboard.
    fn submit_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(system) = self.feedback.system.clone() else {
            return;
        };
        let text = self.feedback_text(cx);
        if text.trim().is_empty() {
            return;
        }
        let link = link(self.feedback.kind, &text, &system);
        if may_open() {
            if link.long {
                cx.write_to_clipboard(ClipboardItem::new_string(text.trim().to_string()));
            }
            cx.open_url(&link.url);
        }
        self.feedback.opened = Some(link.url);
        if let Some(input) = &self.feedback.input {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.feedback.kind = Kind::default();
        self.close_feedback(window, cx);
        // The status line is narrow.
        self.set_status(if link.long { "Paste in GitHub" } else { "Opened in GitHub" }, cx);
    }

    pub(super) fn render_feedback(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let system = self.feedback.system.clone()?;
        let input = self.feedback.input.as_ref()?;
        let text = self.feedback_text(cx);
        let long = link(self.feedback.kind, &text, &system).long;
        let kinds = Kind::ALL.map(|kind| {
            let on = self.feedback.kind == kind;
            div()
                .id(SharedString::from(format!("feedback-kind-{}", kind.name().to_lowercase())))
                .flex()
                .items_center()
                .h_6()
                .px_2()
                .rounded(theme::RADIUS_6)
                .text_size(theme::TEXT_MINI)
                .cursor_pointer()
                .map(|chip| {
                    if on {
                        chip.bg(p.selected).text_color(p.text).font_weight(theme::WEIGHT_MEDIUM)
                    } else {
                        chip.text_color(p.text_tertiary).hover(|s| s.bg(p.hover))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.feedback.kind = kind;
                    cx.notify();
                }))
                .child(kind.name())
                .test_support()
        });
        let note = |name: &'static str, text: &'static str, color: Hsla| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon(name, color))
                .child(text)
        };
        let notes = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(16.))
            .py(px(10.))
            .text_size(theme::TEXT_MINI)
            .text_color(p.text_tertiary)
            .child(
                div()
                    .id("feedback-system")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("info", p.text_tertiary))
                    .child(div().flex_1().min_w_0().truncate().child(format!("Sent along: {system}"))),
            )
            .child(note(
                "globe",
                "The feedback becomes a public issue on GitHub. You create it there.",
                p.text_tertiary,
            ))
            .when(long, |notes| {
                notes.child(
                    div()
                        .id("feedback-long")
                        .text_color(p.text_secondary)
                        .child(note(
                            "clipboard",
                            "Too long for the link: Fax copies the text, and you paste it in GitHub.",
                            p.text_secondary,
                        ))
                        .test_support(),
                )
            });
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .pl(px(4.))
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child("Esc keeps the text until you quit."),
            )
            .child(
                div()
                    .id("feedback-cancel")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h_7()
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .text_color(p.text_tertiary)
                    .cursor_pointer()
                    .hover(|style| style.bg(p.hover).text_color(p.text_secondary))
                    .on_click(cx.listener(|this, _, window, cx| this.close_feedback(window, cx)))
                    .child("Cancel")
                    .child(key_hint("Esc", p.text_tertiary)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child("⌘↵"),
                    )
                    .child(
                        primary_button("feedback-submit", "Open in GitHub", p)
                            .when(text.trim().is_empty(), |button| button.opacity(0.5))
                            .on_click(cx.listener(|this, _, window, cx| this.submit_feedback(window, cx)))
                            .test_support(),
                    ),
            );
        let content = div()
            .id("feedback-dialog")
            .flex()
            .flex_col()
            .w(px(480.))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .child(div().flex_1().font_weight(theme::WEIGHT_MEDIUM).child("Send feedback"))
                    .children(kinds),
            )
            .child(
                // The text area has an inner inset of about 10 px, so the
                // text lines up with the title.
                div()
                    .px(px(6.))
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(Textarea::new(input).appearance(false).text_size(theme::TEXT_REGULAR)),
            )
            .child(notes)
            .child(footer);
        Some(
            div()
                .id("feedback-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_feedback(window, cx)))
                .child(content),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};

    use super::super::test_support::{inbox, press};
    use super::super::{Fax, View};
    use super::{Kind, MAX_URL, NEW_ISSUE, PASTE, encode, link, system, title};

    const SYSTEM: &str = "Fax 0.2.1 · macOS 15.1 · aarch64 · dark · inbox";

    /// The value of the query parameter `name`, decoded.
    fn param(url: &str, name: &str) -> String {
        let query = url.split_once('?').unwrap().1;
        let value = query
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .unwrap();
        decode(value)
    }

    fn decode(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_short_feedback_fills_each_field_of_the_form() {
        let got = link(Kind::Idea, "Dark sidebar\nThe sidebar is too bright.", SYSTEM);
        assert!(!got.long);
        assert_eq!(
            got.url,
            format!(
                "{NEW_ISSUE}?template=feedback.yml&title=Idea%3A%20Dark%20sidebar\
                 &feedback=Dark%20sidebar%0AThe%20sidebar%20is%20too%20bright.\
                 &system=Fax%200.2.1%20%C2%B7%20macOS%2015.1%20%C2%B7%20aarch64%20%C2%B7%20dark%20%C2%B7%20inbox"
            )
        );
    }

    #[test]
    fn each_special_character_survives_the_url() {
        let text = "a & b # c + d % e = f ? g / h\r\n🙂 Ünïcödé 日本語 Привет\ttab \"q\" 'q' <x>";
        let got = link(Kind::Bug, text, SYSTEM);
        // No raw character that a URL query gives a meaning to.
        let query = got.url.split_once('?').unwrap().1;
        for c in [' ', '#', '+', '"', '<', '\n', '\r', '\t', '?', '/'] {
            assert!(!query.contains(c), "{c:?} in {query}");
        }
        assert_eq!(query.matches('&').count(), 3, "only the separators");
        assert_eq!(param(&got.url, "feedback"), text);
        assert_eq!(param(&got.url, "system"), SYSTEM);
        assert_eq!(encode("🙂"), "%F0%9F%99%82");
        assert_eq!(encode("&#+%"), "%26%23%2B%25");
        assert_eq!(encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn a_long_feedback_asks_to_paste_and_keeps_the_url_short() {
        let text = format!("First line\n{}", "word ".repeat(1000));
        let got = link(Kind::Bug, &text, SYSTEM);
        assert!(got.long);
        assert!(got.url.len() <= MAX_URL);
        assert_eq!(param(&got.url, "feedback"), PASTE);
        assert_eq!(param(&got.url, "title"), "Bug: First line");
        // Emoji encode to 12 bytes each, so fewer of them fit.
        assert!(link(Kind::Bug, &"🙂".repeat(300), SYSTEM).long);
        assert!(!link(Kind::Bug, &"🙂".repeat(200), SYSTEM).long);
    }

    #[test]
    fn the_title_is_the_first_line_cut_at_a_word() {
        assert_eq!(title(Kind::Bug, "\n  Crash on start  \nmore"), "Bug: Crash on start");
        assert_eq!(title(Kind::Other, ""), "Other: ");
        let long = "The list scrolls to the top after each sync and I lose my place in a long inbox view";
        let got = title(Kind::Idea, long);
        let line = got.strip_prefix("Idea: ").unwrap();
        assert!(line.chars().count() <= 80, "{line}");
        assert_eq!(line, "The list scrolls to the top after each sync and I lose my place in a long inbox…");
        // A word of 100 letters is cut inside the word.
        let word = "a".repeat(100);
        assert_eq!(title(Kind::Bug, &word).chars().count(), "Bug: ".len() + 80);
        // Exactly 80 characters stay whole.
        let exact = "b".repeat(80);
        assert_eq!(title(Kind::Bug, &exact), format!("Bug: {exact}"));
        // Non-Latin text counts in characters, not bytes.
        let cyrillic = "слово ".repeat(20);
        assert!(title(Kind::Bug, &cyrillic).chars().count() <= "Bug: ".len() + 80);
    }

    #[test]
    fn the_system_data_has_only_its_five_parts() {
        let got = system("15.1", false, "search");
        let parts: Vec<&str> = got.split(" · ").collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], format!("Fax {}", crate::update::VERSION));
        assert_eq!(parts[1], "macOS 15.1");
        assert_eq!(parts[2], std::env::consts::ARCH);
        assert_eq!(parts[3], "light");
        assert_eq!(parts[4], "search");
    }

    fn opened(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<String> {
        cx.read(|cx| fax.read(cx).feedback.opened.clone())
    }

    fn is_open(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> bool {
        cx.read(|cx| fax.read(cx).feedback.is_open())
    }

    fn type_text(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, text: &str) {
        cx.update_window(window, |_, window, cx| {
            window.input(text, cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn no_account_or_thread_data_gets_into_the_system_data(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = "secret.person@example.com".into();
                fax.me_name = "Secret Person".into();
                fax.select("a", window, cx);
            });
        })
        .unwrap();
        press(cx, window, "cmd-shift-i");
        let (line, subject) = cx.read(|cx| {
            let fax = fax.read(cx);
            let subject = fax.selected_thread().map(|t| t.last().subject.clone());
            (fax.feedback.system.clone().unwrap().to_string(), subject)
        });
        assert!(line.ends_with(" · inbox, thread open"), "{line}");
        for secret in ["secret", "Secret", "boss", "example.com", "Clients", "Travel", "from:"] {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
        if let Some(subject) = subject.filter(|s| !s.is_empty()) {
            assert!(!line.contains(&subject));
        }
        // A search and a user label give the kind, not the query or the name.
        press(cx, window, "escape");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(View::Search("from:boss@example.com Clients".into()), cx)
            });
        })
        .unwrap();
        cx.read(|cx| assert_eq!(fax.read(cx).view_kind(), "search"));
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("L1".into()), cx));
        })
        .unwrap();
        cx.read(|cx| assert_eq!(fax.read(cx).view_kind(), "label"));
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("SENT".into()), cx));
        })
        .unwrap();
        cx.read(|cx| assert_eq!(fax.read(cx).view_kind(), "sent"));
    }

    #[gpui_kit::test]
    fn the_keys_open_submit_and_close_the_dialog(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "cmd-shift-i");
        assert!(is_open(cx, &fax));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(SharedString::from("feedback-submit"));
        })
        .unwrap();
        // An empty feedback opens nothing.
        press(cx, window, "cmd-enter");
        assert!(is_open(cx, &fax));
        assert_eq!(opened(cx, &fax), None);
        type_text(cx, window, "Sync is slow & odd #1");
        cx.update_window(window, |_, window, cx| window.click(SharedString::from("feedback-kind-bug"), cx))
            .unwrap();
        press(cx, window, "cmd-enter");
        assert!(!is_open(cx, &fax));
        let url = opened(cx, &fax).expect("the submit records the URL");
        assert_eq!(param(&url, "title"), "Bug: Sync is slow & odd #1");
        assert_eq!(param(&url, "feedback"), "Sync is slow & odd #1");
        assert_eq!(cx.opened_url(), None, "a test build opens no browser");
        // The text and the kind go after a submit.
        press(cx, window, "cmd-shift-i");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.feedback_text(cx), "");
            assert_eq!(fax.feedback.kind, Kind::Other);
        });
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
    }

    #[gpui_kit::test]
    fn the_text_stays_after_a_close(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "cmd-shift-i");
        type_text(cx, window, "Half a thought");
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
        assert_eq!(opened(cx, &fax), None, "a close opens nothing");
        press(cx, window, "cmd-shift-i");
        assert!(is_open(cx, &fax));
        cx.read(|cx| assert_eq!(fax.read(cx).feedback_text(cx), "Half a thought"));
    }

    #[gpui_kit::test]
    fn the_key_does_nothing_while_the_composer_is_open(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "c");
        press(cx, window, "cmd-shift-i");
        assert!(!is_open(cx, &fax));
    }

    fn act(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, action: impl gpui_kit::Action) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(action), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn the_menu_item_opens_the_dialog_but_not_over_the_composer(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(crate::menu::set);
        press(cx, window, "c");
        act(cx, window, crate::menu::SendFeedback);
        assert!(!is_open(cx, &fax));
        cx.update_window(window, |_, _, cx| fax.update(cx, |fax, cx| fax.close_composer(cx)))
            .unwrap();
        act(cx, window, crate::menu::SendFeedback);
        assert!(is_open(cx, &fax));
    }

    #[gpui_kit::test]
    fn cmd_shift_i_runs_one_time_with_the_menu_keys(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(crate::menu::set);
        // The keys that GPUI also gave to the menu action.
        let menu = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = menu.clone();
        let _keys = cx.update(|cx| {
            cx.observe_keystrokes(move |event, _, _| {
                if event.action.as_ref().is_some_and(|a| a.partial_eq(&crate::menu::SendFeedback)) {
                    count.set(count.get() + 1);
                }
            })
        });
        press(cx, window, "cmd-shift-i");
        assert!(is_open(cx, &fax));
        assert_eq!(menu.get(), 0, "the key handler runs, and the menu action does not");
        type_text(cx, window, "One");
        cx.read(|cx| assert_eq!(fax.read(cx).feedback_text(cx), "One"));
    }

    #[gpui_kit::test]
    fn a_long_feedback_shows_the_notice(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "cmd-shift-i");
        let long = "x".repeat(MAX_URL);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let input = fax.feedback.input.clone().unwrap();
                input.update(cx, |input, cx| input.set_value(long.clone(), window, cx));
            });
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("feedback-long")).is_some());
        })
        .unwrap();
        press(cx, window, "cmd-enter");
        let url = opened(cx, &fax).unwrap();
        assert_eq!(param(&url, "feedback"), PASTE);
        // A test build opens no browser and touches no pasteboard.
        assert_eq!(cx.opened_url(), None);
        assert!(cx.read_from_clipboard().is_none());
    }
}
