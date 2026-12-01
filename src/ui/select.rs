//! The selection of several conversations in the list. `x` toggles the open row,
//! Shift with `j`/`k` or the arrows extends a range, Shift-click selects a range,
//! ⌘-click toggles one row, `⌘A` selects each row of the view that has data, and
//! Escape clears it. The selection is a set of thread ids of the open view. A sync and
//! a page keep it, an id that leaves the view leaves it, and a view change clears it.

use std::collections::HashSet;

use gpui_kit::*;

use super::{Fax, Row};

#[derive(Default)]
pub(super) struct Selection {
    ids: HashSet<String>,
    /// The row where a range starts.
    anchor: Option<String>,
    /// The ids that were selected before the range started.
    base: HashSet<String>,
    /// The other end of the range: the row that Shift with `j` or `k` moves.
    head: Option<String>,
}

impl Selection {
    pub(super) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.ids.len()
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Select or deselect one row. A range starts there.
    fn toggle(&mut self, id: &str) {
        if !self.ids.remove(id) {
            self.ids.insert(id.to_string());
        }
        self.base = self.ids.clone();
        self.base.remove(id);
        self.anchor = Some(id.to_string());
        self.head = Some(id.to_string());
    }

    /// Select the range from the anchor to `id` in `order`, the rows top to bottom. The
    /// rows that were selected before the range stay selected. Without an anchor in
    /// `order`, the range starts at `from`, or else at `id`.
    fn range_to(&mut self, order: &[String], from: Option<&str>, id: &str) {
        let at = |id: &str| order.iter().position(|o| o == id);
        let Some(end) = at(id) else {
            return;
        };
        let anchor = match self.anchor.as_deref().and_then(at) {
            Some(anchor) => anchor,
            None => {
                self.base = self.ids.clone();
                let start = from.and_then(at).unwrap_or(end);
                self.anchor = Some(order[start].clone());
                start
            }
        };
        self.head = Some(id.to_string());
        self.ids = self.base.clone();
        let (low, high) = (anchor.min(end), anchor.max(end));
        self.ids.extend(order[low..=high].iter().cloned());
    }

    /// Move the head of the range by `delta` rows. The first move starts at `from`, the
    /// open row. The result is the new head.
    fn extend(&mut self, order: &[String], from: Option<&str>, delta: isize) -> Option<String> {
        let at = |id: &str| order.iter().position(|o| o == id);
        let head = self.head.as_deref().and_then(at).or_else(|| from.and_then(at));
        let Some(head) = head else {
            let first = order.first()?.clone();
            self.range_to(order, None, &first);
            return Some(first);
        };
        let next = head.saturating_add_signed(delta).min(order.len() - 1);
        let id = order[next].clone();
        self.range_to(order, Some(&order[head]), &id);
        Some(id)
    }

    fn all(&mut self, order: &[String]) {
        *self = Self::default();
        self.ids = order.iter().cloned().collect();
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Keep the ids for which `keep` is true.
    pub(super) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.ids.retain(|id| keep(id));
        self.base.retain(|id| keep(id));
        for end in [&mut self.anchor, &mut self.head] {
            if end.as_deref().is_some_and(|id| !keep(id)) {
                *end = None;
            }
        }
    }
}

impl Fax {
    /// The ids of the thread rows that have data, top to bottom, as the list shows them.
    pub(super) fn order(&self) -> Vec<String> {
        self.rows()
            .iter()
            .filter_map(|row| match row {
                Row::Thread(_, Some(index)) => Some(self.threads[*index].id.clone()),
                _ => None,
            })
            .collect()
    }

    /// The selected threads, top to bottom.
    pub(super) fn selected_threads(&self) -> Vec<&crate::gmail::Thread> {
        self.threads
            .iter()
            .filter(|t| self.selection.contains(&t.id))
            .collect()
    }

    /// `x`: select or deselect the open row.
    pub(super) fn toggle_open(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.toggle_row(&id, cx);
        }
    }

    pub(super) fn toggle_row(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selection.toggle(id);
        cx.notify();
    }

    /// Shift with `j` or `k`: extend the range. It does not open the threads, so that it
    /// loads no bodies and marks nothing as read.
    pub(super) fn extend_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let order = self.order();
        let from = self.selected.clone();
        let Some(head) = self.selection.extend(&order, from.as_deref(), delta) else {
            return;
        };
        let row = self.rows().iter().position(|row| {
            matches!(row, Row::Thread(_, Some(index)) if self.threads[*index].id == head)
        });
        if let Some(row) = row {
            self.list.scroll_to_reveal_item(row);
        }
        self.scrolled(cx);
        cx.notify();
    }

    /// A click on a row. ⌘ toggles it, Shift selects the range to it, and a plain click
    /// clears the selection and opens the thread.
    pub(super) fn click_row(
        &mut self,
        id: &str,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if modifiers.platform {
            return self.toggle_row(id, cx);
        }
        if modifiers.shift {
            let (order, from) = (self.order(), self.selected.clone());
            self.selection.range_to(&order, from.as_deref(), id);
            return cx.notify();
        }
        if !self.selection.is_empty() {
            self.selection.clear();
            cx.notify();
        }
        self.select(id, window, cx);
    }

    /// `⌘A`: each row of the view that has data. Rows of pages that did not load are
    /// not selected.
    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        let order = self.order();
        self.selection.all(&order);
        cx.notify();
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        cx.notify();
    }

    /// Drop the ids that are no longer listed in the open view.
    pub(super) fn keep_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        let listed: HashSet<&str> = self.listed.iter().map(|r| r.id.as_str()).collect();
        self.selection.retain(|id| listed.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::ui::View;
    use crate::ui::test_support::{fetched, inbox, listed, names, open, press, refs, refs_of, run, selection};

    fn order(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn sorted(selection: &Selection) -> Vec<String> {
        let mut ids: Vec<String> = selection.ids.iter().cloned().collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_range_grows_and_shrinks_from_its_anchor() {
        let rows = order(&["a", "b", "c", "d", "e"]);
        let mut selection = Selection::default();
        // The first Shift-move starts at the open row.
        assert_eq!(selection.extend(&rows, Some("b"), 1).as_deref(), Some("c"));
        assert_eq!(sorted(&selection), ["b", "c"]);
        selection.extend(&rows, Some("b"), 1);
        assert_eq!(sorted(&selection), ["b", "c", "d"]);
        // Back toward the anchor, the range gets smaller, then grows above it.
        selection.extend(&rows, Some("b"), -1);
        selection.extend(&rows, Some("b"), -1);
        selection.extend(&rows, Some("b"), -1);
        assert_eq!(sorted(&selection), ["a", "b"]);
        // It stops at the ends.
        assert_eq!(selection.extend(&rows, Some("b"), -1).as_deref(), Some("a"));
    }

    #[test]
    fn a_toggle_keeps_the_rows_and_starts_a_new_range() {
        let rows = order(&["a", "b", "c", "d", "e"]);
        let mut selection = Selection::default();
        selection.toggle("a");
        selection.toggle("d");
        // A Shift-click selects from the last toggled row and keeps "a".
        selection.range_to(&rows, Some("a"), "e");
        assert_eq!(sorted(&selection), ["a", "d", "e"]);
        selection.range_to(&rows, Some("a"), "c");
        assert_eq!(sorted(&selection), ["a", "c", "d"]);
        selection.toggle("c");
        assert_eq!(sorted(&selection), ["a", "d"]);
    }

    #[test]
    fn a_shift_click_without_an_anchor_starts_at_the_open_row() {
        let rows = order(&["a", "b", "c", "d"]);
        let mut selection = Selection::default();
        selection.range_to(&rows, Some("b"), "d");
        assert_eq!(sorted(&selection), ["b", "c", "d"]);
        let mut none = Selection::default();
        none.range_to(&rows, None, "c");
        assert_eq!(sorted(&none), ["c"]);
    }

    #[test]
    fn ids_that_leave_the_view_leave_the_selection() {
        let rows = order(&["a", "b", "c"]);
        let mut selection = Selection::default();
        selection.all(&rows);
        assert_eq!(selection.len(), 3);
        selection.retain(|id| id != "b");
        assert_eq!(sorted(&selection), ["a", "c"]);
        selection.toggle("a");
        selection.retain(|id| id != "a");
        assert!(selection.anchor.is_none() && selection.head.is_none());
        // A range from a row that left starts at the open row again.
        selection.range_to(&order(&["c", "d"]), Some("c"), "d");
        assert_eq!(sorted(&selection), ["c", "d"]);
    }

    #[gpui_kit::test]
    fn a_range_goes_over_the_page_boundary_and_loads_no_thread(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let all = names(0..60);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                let data = all.iter().map(|id| fetched(id, "1", false)).collect();
                fax.set_listed(refs_of(&all), data, cx);
                fax.next_page = Some("p3".into());
                fax.select("t048", window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        for _ in 0..3 {
            press(cx, window, "shift-down");
        }
        // The first page ends at t049. "Older" has the second page.
        assert_eq!(selection(cx, &fax), names(48..52));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.selected.as_deref(), Some("t048"));
            assert!(!fax.loading.contains("t050"), "a range loads no bodies");
        });
        press(cx, window, "shift-k");
        assert_eq!(selection(cx, &fax), names(48..51));
        // ⌘A selects the loaded rows only, and the panel says so.
        press(cx, window, "cmd-a");
        assert_eq!(selection(cx, &fax).len(), 60);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("bulk-clear")).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_selection_survives_a_sync_and_clears_on_a_view_change(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.click_row("a", gpui_kit::Modifiers::command(), window, cx);
                fax.click_row("c", gpui_kit::Modifiers::command(), window, cx);
                // A sync where "a" left the view and "d" is new.
                fax.set_listed(
                    vec![listed("d", "1"), listed("b", "1"), listed("c", "2")],
                    vec![fetched("d", "1", true), fetched("c", "2", true)],
                    cx,
                );
                assert_eq!(fax.selection.len(), 1);
                assert!(fax.selection.contains("c"));
                // A Shift-click selects the range from the last toggled row.
                fax.click_row("d", gpui_kit::Modifiers::shift(), window, cx);
                assert_eq!(fax.selection.len(), 3);
                // A plain click opens a thread and clears the selection.
                fax.click_row("b", gpui_kit::Modifiers::default(), window, cx);
                assert!(fax.selection.is_empty());
                assert_eq!(fax.selected.as_deref(), Some("b"));
                fax.select_all(cx);
                fax.set_view(View::Label("L1".into()), cx);
                assert!(fax.selection.is_empty());
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn escape_closes_the_picker_then_clears_the_selection_then_leaves_a_search(
        cx: &mut TestAppContext,
    ) {
        let (window, fax) = inbox(cx, true);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.set_view(View::Search("subject".into()), cx);
                fax.take_page(run(fax), &session, Ok((refs(&["a", "b", "c"]), None)), cx);
                let mut labeled = fetched("a", "1", true);
                labeled.thread.messages[0].label_ids.push("L1".into());
                fax.place(vec![labeled]);
            })
        })
        .unwrap();
        open(cx, window, "a");
        press(cx, window, "x");
        press(cx, window, "shift-j");
        press(cx, window, "l");
        // "Clients" (L1) is on "a" only. Enter adds it to "b", and again removes it from both.
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.threads[..2].iter().all(|t| t.has_label("L1")));
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Clients added to 1 conversation");
        });
        press(cx, window, "enter");
        cx.read(|cx| assert!(fax.read(cx).threads.iter().all(|t| !t.has_label("L1"))));
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.picker.is_none());
            assert_eq!(fax.selection.len(), 2);
        });
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.selection.is_empty());
            assert!(matches!(fax.view, View::Search(_)));
        });
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).view == View::Inbox));
    }
}
