//! The empty inbox: a calm state in place of the list when the last sync of
//! the inbox ended without an error and listed no thread. It does not show
//! while the first sync loads, after a failed sync or in another view. While a
//! later sync runs, it stays, so that a check for new mail does not show
//! loading rows.

use gpui_kit::*;

use super::{Fax, INBOX, View, icon};
use crate::theme::{self, Palette};

impl Fax {
    /// A sync of the open view ended. `ok`: without an error.
    pub(super) fn sync_ended(&mut self, ok: bool) {
        self.inbox_zero = ok && self.loaded == INBOX && self.listed.is_empty();
    }

    /// The list shows the empty inbox.
    pub(super) fn shows_inbox_zero(&self) -> bool {
        self.inbox_zero && self.view == View::Inbox && self.listed.is_empty()
    }
}

pub(super) fn render(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .px_6()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size_12()
                .rounded_full()
                .bg(p.hover)
                .child(icon("mail-check", p.text_tertiary).size_6()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(div().font_weight(theme::WEIGHT_MEDIUM).text_color(p.text).child("Inbox zero"))
                .child(
                    div()
                        .text_color(p.text_tertiary)
                        .child("Nothing in your inbox. New mail shows here."),
                ),
        )
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::TestAppContext;

    use crate::ui::test_support::{inbox, listed, run};
    use crate::ui::{Fax, View};

    /// Start a sync of the open view. The list did not arrive yet.
    fn start(fax: &mut Fax, cx: &mut gpui_kit::Context<Fax>) {
        fax.sync(cx);
        assert!(fax.run.as_ref().is_some_and(|run| run.wanted.is_none()));
    }

    /// The list of the sync arrives with these threads, or with an error.
    fn arrive(fax: &mut Fax, result: anyhow::Result<Vec<&str>>, cx: &mut gpui_kit::Context<Fax>) {
        let session = fax.gmail.clone().unwrap();
        let refs = result.map(|ids| ids.iter().map(|id| listed(id, "1")).collect());
        fax.take_list(run(fax), &session, refs, cx);
    }

    #[gpui_kit::test]
    fn the_empty_inbox_shows_only_after_a_sync_that_listed_no_thread(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                // The inbox has threads.
                assert!(!fax.shows_inbox_zero());
                start(fax, cx);
                arrive(fax, Ok(vec![]), cx);
                assert!(fax.run.is_none() && fax.listed.is_empty());
                assert!(fax.shows_inbox_zero());
                // A check for new mail keeps it while it runs.
                start(fax, cx);
                assert!(fax.shows_inbox_zero());
                // A failed sync removes it.
                arrive(fax, Err(anyhow::anyhow!("HTTP 500")), cx);
                assert!(!fax.shows_inbox_zero());
                start(fax, cx);
                arrive(fax, Ok(vec![]), cx);
                assert!(fax.shows_inbox_zero());
                // New mail removes it.
                start(fax, cx);
                arrive(fax, Ok(vec!["n"]), cx);
                assert!(!fax.shows_inbox_zero());
            })
        });
    }

    #[gpui_kit::test]
    fn another_empty_view_shows_no_empty_inbox(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                start(fax, cx);
                arrive(fax, Ok(vec![]), cx);
                assert!(fax.shows_inbox_zero());
                fax.set_view(View::Label("L1".into()), cx);
                arrive(fax, Ok(vec![]), cx);
                assert!(fax.run.is_none() && fax.listed.is_empty());
                assert!(!fax.shows_inbox_zero());
                // Back in the inbox, the list loads: loading rows, not the empty inbox.
                fax.set_view(View::Inbox, cx);
                assert!(fax.run.is_some() && fax.listed.is_empty());
                assert!(!fax.shows_inbox_zero());
            })
        });
    }
}
