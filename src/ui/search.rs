//! Search (`/`): a field in the header of the list. Enter sends the query to Gmail
//! unchanged, as the `q` of `threads.list`. The results are a view of their own.
//! Escape leaves the field. On the list of the results, Escape goes back to the view
//! before the search.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::actions::key_hint;
use super::{Fax, View, icon, icon_button, with_tip};
use crate::gmail::{Source, Thread};
use crate::theme::{self, Palette};

#[derive(Default)]
pub(super) struct Search {
    field: Option<Field>,
    /// The view before the first search, for the way back.
    pub(super) back: Option<View>,
    /// The query that Gmail did not accept.
    refused: Option<String>,
}

struct Field {
    input: Entity<InputState>,
    _events: Subscription,
}

impl Search {
    pub(super) fn is_open(&self) -> bool {
        self.field.is_some()
    }

    /// The text in the open field.
    #[cfg(test)]
    pub(super) fn text(&self, cx: &App) -> Option<String> {
        Some(self.field.as_ref()?.input.read(cx).value().to_string())
    }

    /// A list of `source` arrived, so Gmail accepted its query.
    pub(super) fn listed(&mut self, source: &Source) {
        if let Source::Search(query) = source
            && self.refused.as_ref() == Some(query)
        {
            self.refused = None;
        }
    }

    /// The list of `source` failed. Gmail answers 400 to a query that it does not accept.
    pub(super) fn failed(&mut self, source: &Source, error: &anyhow::Error) {
        if let Source::Search(query) = source
            && error.to_string().starts_with("HTTP 400")
        {
            self.refused = Some(query.clone());
        }
    }
}

impl Fax {
    /// Open the search field. In the results of a search, it has the query.
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.field.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search mail…"));
            if let View::Search(query) = &self.view {
                let query = query.clone();
                input.update(cx, |input, cx| input.set_value(query, window, cx));
            }
            let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.run_search(cx);
                }
            });
            self.search.field = Some(Field {
                input,
                _events: events,
            });
        }
        if let Some(field) = &self.search.field {
            field.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// Fill the search field. Only a Return in the field runs the query.
    pub(super) fn fill_search(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx);
        if let Some(field) = &self.search.field {
            field.input.update(cx, |input, cx| input.set_value(query, window, cx));
        }
    }

    /// Show the results of the query in the field. The field stays open, so that a
    /// query that Gmail refuses can be corrected.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(field) = &self.search.field else {
            return;
        };
        let query = field.input.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        if !matches!(self.view, View::Search(_)) {
            self.search.back = Some(self.view.clone());
        }
        self.search.refused = None;
        if self.view == View::Search(query.clone()) {
            return self.sync(cx);
        }
        self.set_view(View::Search(query), cx);
    }

    /// Leave the search field. The list keeps the results.
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.field = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Go back from the results to the view before the search.
    pub(super) fn leave_search(&mut self, cx: &mut Context<Self>) {
        let back = self.search.back.take().unwrap_or(View::Inbox);
        self.search.refused = None;
        self.set_view(back, cx);
    }

    /// The back button in the header of the results.
    pub(super) fn render_back(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !matches!(self.view, View::Search(_)) || self.search.is_open() {
            return None;
        }
        let button = icon_button("search-back", "arrow-left", p)
            .ml(px(-8.))
            .mr_1()
            .on_click(cx.listener(|this, _, _, cx| this.leave_search(cx)));
        Some(with_tip(button, "Back", "Esc"))
    }

    /// The title of the list, or the search field while it is open.
    pub(super) fn render_title(&self, p: Palette) -> Div {
        let Some(field) = &self.search.field else {
            return div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .font_weight(theme::WEIGHT_MEDIUM)
                .child(div().min_w_0().truncate().child(self.view_title(&self.view)))
                .children(self.list_count().map(|count| {
                    div()
                        .flex_none()
                        .font_weight(theme::WEIGHT_NORMAL)
                        .text_color(p.text_tertiary)
                        .child(count.to_string())
                }));
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .ml(px(-6.))
            .mr_1()
            .h_7()
            .px(px(6.))
            .rounded(theme::RADIUS_8)
            .border_1()
            .border_color(p.border)
            .bg(p.field)
            .child(icon("search", p.text_tertiary))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&field.input)
                        .appearance(false)
                        .px_0()
                        .text_size(theme::TEXT_SMALL),
                ),
            )
            .child(key_hint("Esc", p.text_tertiary))
    }

    /// The search button of the header, while the field is closed.
    pub(super) fn render_search_button(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.search.is_open() {
            return None;
        }
        let button = icon_button("search", "search", p)
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)));
        Some(with_tip(button, "Search", "/"))
    }

    /// The icon and the text of an empty list.
    pub(super) fn empty_text(&self) -> (&'static str, SharedString) {
        match &self.view {
            View::Search(query) if self.search.refused.as_ref() == Some(query) => {
                ("search-x", "Gmail did not accept this search".into())
            }
            View::Search(_) => ("search", "No conversations match this search".into()),
            _ => ("inbox", "No mail here".into()),
        }
    }
}

/// Demo mode has no Gmail search. A thread of the fixture matches a query when each
/// word of it, without its operator, is in the sender, the subject or a body.
pub(super) fn demo_matches(source: &Source, thread: &Thread) -> bool {
    let Source::Search(query) = source else {
        return true;
    };
    let text = thread
        .messages
        .iter()
        .map(|m| format!("{} {} {} {}", m.from_name, m.from_email, m.subject, m.body))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    query
        .split_whitespace()
        .filter(|term| !term.starts_with("in:") && !term.starts_with("label:"))
        .map(|term| term.rsplit(':').next().unwrap_or(term).trim_matches('"'))
        .all(|word| text.contains(&word.to_lowercase()))
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::{AppContext as _, TestAppContext};
    use crate::ui::View;
    use crate::ui::test_support::{inbox, input, press, run};

    #[gpui_kit::test]
    fn a_search_runs_from_its_field_and_goes_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("L1".into()), cx))
        })
        .unwrap();
        press(cx, window, "/");
        cx.read(|cx| {
            let fax = fax.read(cx);
            let text = fax.search.text(cx).expect("the field is open");
            assert_eq!(text, "", "the key is not typed");
        });
        input(cx, window, "from:ann \"open point\"");
        press(cx, window, "enter");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let query = "from:ann \"open point\"".to_string();
                assert!(fax.view == View::Search(query.clone()));
                assert_eq!(fax.view_title(&fax.view), "Search: from:ann \"open point\"");
                assert_eq!(fax.run.as_ref().unwrap().source, crate::ui::Source::Search(query));
                // Gmail refuses the query. The field stays open and says why.
                let session = fax.gmail.clone().unwrap();
                let refused = anyhow::anyhow!("HTTP 400: Invalid query");
                fax.take_page(run(fax), &session, Err(refused), cx);
                assert_eq!(fax.status, "HTTP 400: Invalid query");
                assert!(fax.search.is_open());
                assert_eq!(fax.empty_text().1, "Gmail did not accept this search");
            })
        })
        .unwrap();
        // The query is changed and runs again. An empty result is calm.
        input(cx, window, " x");
        press(cx, window, "enter");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.take_page(run(fax), &session, Ok((Vec::new(), None)), cx);
                assert!(fax.threads.is_empty() && fax.run.is_none());
                assert_eq!(fax.empty_text().1, "No conversations match this search");
            })
        })
        .unwrap();
        // Escape leaves the field and keeps the results. The next one goes back.
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.search.is_open());
            assert!(matches!(fax.view, View::Search(_)));
        });
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).view == View::Label("L1".into())));
    }
}
