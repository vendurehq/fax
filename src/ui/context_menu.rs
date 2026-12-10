//! The context menu of a row of the list: a right click on a row. On a row of the
//! selection, the menu acts on the selected threads. On another row, the click
//! opens that thread first, as a click does, and the menu acts on it.
//!
//! The menu stays in the list column. The mail web view draws above all GPUI
//! content, so a menu over it would be hidden. So the menu does not hide the web
//! view as a dialog does.
//!
//! Up and Down (or `j` and `k`) move the highlight, Enter does the highlighted item,
//! and Escape or a click outside closes the menu. Other keys do nothing while the
//! menu is open.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::{Kind, key_hint};
use super::{Fax, LIST_WIDTH, SIDEBAR_WIDTH, icon, move_actions, read_action, star_action};
use crate::reply::Respond;
use crate::theme::{self, Palette};

const WIDTH: Pixels = px(232.);
const ROW_HEIGHT: Pixels = px(28.);
const SEPARATOR_HEIGHT: Pixels = px(9.);
/// The space between the menu and the edges of the window and of the list.
const MARGIN: Pixels = px(8.);

pub(super) struct Menu {
    /// The thread of the menu, or `None` for the selection.
    thread: Option<String>,
    /// The place of the right click, in the window.
    at: Point<Pixels>,
    /// The index of the highlighted item, among the items without separators.
    highlight: Option<usize>,
}

/// What an item of the menu does.
#[derive(Clone, PartialEq)]
enum Do {
    Respond(Respond),
    Act(Kind),
    Labels,
}

#[derive(Clone)]
struct Item {
    what: Do,
    icon: &'static str,
    label: &'static str,
    key: &'static str,
}

enum Entry {
    Item(Item),
    Separator,
}

fn item(what: Do, icon: &'static str, label: &'static str, key: &'static str) -> Entry {
    Entry::Item(Item { what, icon, label, key })
}

impl From<super::ActionSpec> for Entry {
    fn from(spec: super::ActionSpec) -> Self {
        item(Do::Act(spec.kind), spec.icon, spec.tip, spec.key)
    }
}

impl Fax {
    /// A right click on the row of `id` at `at`.
    pub(super) fn open_context_menu(&mut self, id: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // The rows of Drafts and of Scheduled are drafts. Their own buttons act on them.
        if self.view == super::drafts::view() || self.view == super::View::Scheduled {
            return;
        }
        let thread = if self.selection.contains(id) {
            None
        } else {
            if !self.selection.is_empty() {
                self.selection.clear();
            }
            self.select(id, window, cx);
            Some(id.to_string())
        };
        self.context_menu = Some(Menu { thread, at, highlight: None });
        cx.notify();
    }

    /// Close the menu. False when no menu is open.
    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.context_menu.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// The items of the menu. Empty when its thread is gone.
    fn menu_entries(&self) -> Vec<Entry> {
        let Some(menu) = &self.context_menu else {
            return Vec::new();
        };
        let labels = item(Do::Labels, "tag", "Labels…", "L");
        let Some(id) = &menu.thread else {
            return vec![
                item(Do::Act(Kind::Archive), "archive", "Archive", "E"),
                item(Do::Act(Kind::Spam), "octagon-alert", "Report spam", "!"),
                item(Do::Act(Kind::Delete), "trash", "Delete", "#"),
                Entry::Separator,
                item(Do::Act(Kind::MarkRead), "mail-open", "Mark as read", "⇧I"),
                item(Do::Act(Kind::MarkUnread), "mail", "Mark as unread", "⇧U"),
                item(Do::Act(Kind::Star), "star", "Star", "S"),
                labels,
            ];
        };
        let Some(thread) = self.threads.iter().find(|t| &t.id == id) else {
            return Vec::new();
        };
        let mut entries = vec![
            item(Do::Respond(Respond::Reply), "reply", "Reply", "R"),
            item(Do::Respond(Respond::ReplyAll), "reply-all", "Reply all", "A"),
            item(Do::Respond(Respond::Forward), "forward", "Forward", "F"),
            Entry::Separator,
        ];
        entries.extend(move_actions(thread).into_iter().map(Entry::from));
        entries.push(Entry::Separator);
        entries.push(read_action(thread).into());
        entries.push(star_action(thread).into());
        entries.push(labels);
        entries
    }

    fn menu_items(&self) -> Vec<Item> {
        self.menu_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => Some(item),
                Entry::Separator => None,
            })
            .collect()
    }

    /// A key while the menu is open. True when the menu took it.
    pub(super) fn context_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.context_menu else {
            return false;
        };
        let count = self.menu_items().len();
        let highlight = menu.highlight;
        match key {
            "down" | "j" if count > 0 => {
                let next = highlight.map_or(0, |at| (at + 1) % count);
                self.highlight_item(next, cx);
            }
            "up" | "k" if count > 0 => {
                let next = highlight.map_or(count - 1, |at| (at + count - 1) % count);
                self.highlight_item(next, cx);
            }
            "enter" => {
                if let Some(at) = highlight {
                    self.choose_item(at, window, cx);
                }
            }
            "escape" => {
                self.close_context_menu(cx);
            }
            _ => {}
        }
        true
    }

    fn highlight_item(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.context_menu {
            menu.highlight = Some(at);
            cx.notify();
        }
    }

    /// Do the item `at` of the menu, and close it.
    fn choose_item(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.menu_items().into_iter().nth(at) else {
            return;
        };
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        cx.notify();
        match (item.what, menu.thread) {
            (Do::Respond(Respond::Reply), Some(_)) => self.answer(Respond::Reply, None, false, window, cx),
            (Do::Respond(kind), Some(_)) => self.respond(kind, None, window, cx),
            (Do::Act(kind), Some(id)) => self.act(&id, kind, window, cx),
            (Do::Act(kind), None) => self.bulk_act(kind, window, cx),
            (Do::Labels, _) => self.open_labels(window, cx),
            (Do::Respond(_), None) => {}
        }
    }

    pub(super) fn render_context_menu(&self, window: &Window, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let menu = self.context_menu.as_ref()?;
        let entries = self.menu_entries();
        if entries.is_empty() {
            return None;
        }
        let height = entries
            .iter()
            .map(|entry| match entry {
                Entry::Item(_) => ROW_HEIGHT,
                Entry::Separator => SEPARATOR_HEIGHT,
            })
            .fold(px(8.), |sum, height| sum + height);
        // In the list column, and in the window.
        let right = SIDEBAR_WIDTH + LIST_WIDTH - MARGIN;
        let left = menu.at.x.min(right - WIDTH).max(MARGIN);
        let bottom = window.viewport_size().height - MARGIN;
        let top = menu.at.y.min(bottom - height).max(MARGIN);
        let mut index = 0;
        let rows = entries.into_iter().map(|entry| {
            let Entry::Item(item) = entry else {
                return div().h(SEPARATOR_HEIGHT).flex().items_center().child(div().w_full().h_px().bg(p.border));
            };
            let at = index;
            index += 1;
            let highlighted = menu.highlight == Some(at);
            div()
                .child(
                    div()
                        .id(SharedString::from(format!("menu-{}", item.label)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(ROW_HEIGHT)
                        .px(px(8.))
                        .rounded(theme::RADIUS_6)
                        .cursor_pointer()
                        .when(highlighted, |row| row.bg(p.hover))
                        .hover(|style| style.bg(p.hover))
                        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                            if this.context_menu.as_ref().is_some_and(|menu| menu.highlight != Some(at)) {
                                this.highlight_item(at, cx);
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.choose_item(at, window, cx)))
                        .child(icon(item.icon, p.text_secondary).size(px(14.)))
                        .child(div().flex_1().min_w_0().truncate().child(item.label))
                        .child(key_hint(item.key, p.text_tertiary))
                        .test_support(),
                )
        });
        let list = div()
            .id("context-menu")
            .absolute()
            .left(left)
            .top(top)
            .w(WIDTH)
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(theme::RADIUS_12)
            .border_1()
            .border_color(p.border)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .occlude()
            .children(rows);
        // A click outside closes the menu, and does nothing else.
        let close = |this: &mut Fax, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Fax>| {
            this.close_context_menu(cx);
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(close))
                .on_mouse_down(MouseButton::Right, cx.listener(close))
                .child(list),
        )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, SharedString, TestAppContext};

    use crate::gmail::{INBOX, TRASH};
    use crate::ui::Fax;
    use crate::ui::test_support::{conversation, ids, inbox, open, press, selection};

    fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(SharedString::from(format!("thread-{id}")), cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
        cx.update_window(window, |_, window, cx| {
            window.click(SharedString::from(id.to_string()), cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn labels(cx: &mut TestAppContext, fax: &Entity<Fax>) -> Vec<&'static str> {
        cx.read(|cx| fax.read(cx).menu_items().iter().map(|item| item.label).collect())
    }

    fn is_open(cx: &mut TestAppContext, fax: &Entity<Fax>) -> bool {
        cx.read(|cx| fax.read(cx).context_menu.is_some())
    }

    #[gpui_kit::test]
    fn a_right_click_opens_the_thread_and_its_menu_deletes_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        right_click(cx, window, "b");
        assert!(is_open(cx, &fax));
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("b"));
        assert_eq!(
            labels(cx, &fax),
            ["Reply", "Reply all", "Forward", "Archive", "Report spam", "Delete", "Mark as unread", "Star", "Labels…"]
        );
        click(cx, window, "menu-Delete");
        assert!(!is_open(cx, &fax));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!ids(fax).contains(&"b".to_string()), "{:?}", ids(fax));
            assert_eq!(fax.notice.as_ref().unwrap().text.to_string(), "Conversation moved to Trash");
        });
    }

    /// A reply to a message in the trash puts the thread back in the inbox. The
    /// thread is not in the trash, so the menu deletes it.
    #[gpui_kit::test]
    fn the_menu_deletes_a_thread_with_one_message_in_the_trash(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        cx.update(|cx| fax.update(cx, |fax, _| fax.threads[0].messages[0].label_ids = vec![TRASH.into()]));
        right_click(cx, window, "a");
        assert_eq!(
            labels(cx, &fax),
            ["Reply", "Reply all", "Forward", "Archive", "Report spam", "Delete", "Mark as unread", "Star", "Labels…"]
        );
        click(cx, window, "menu-Delete");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!ids(fax).contains(&"a".to_string()), "{:?}", ids(fax));
            assert_eq!(fax.notice.as_ref().unwrap().text.to_string(), "Conversation moved to Trash");
        });
    }

    #[gpui_kit::test]
    fn the_keys_move_the_highlight_and_enter_does_the_item(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        right_click(cx, window, "a");
        // Down twice, then Up: Reply all.
        press(cx, window, "down");
        press(cx, window, "down");
        press(cx, window, "down");
        press(cx, window, "up");
        // A shortcut key does nothing while the menu is open.
        press(cx, window, "e");
        assert!(cx.read(|cx| fax.read(cx).threads.iter().any(|t| t.id == "a" && t.has_label(INBOX))));
        press(cx, window, "enter");
        assert!(!is_open(cx, &fax));
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()), "Reply all opens the composer");
    }

    #[gpui_kit::test]
    fn escape_and_a_click_outside_close_the_menu(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        right_click(cx, window, "a");
        press(cx, window, "escape");
        assert!(!is_open(cx, &fax));
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("a"), "the thread stays open");
        right_click(cx, window, "a");
        // A click on the Reply button of the thread only closes the menu.
        click(cx, window, "reply");
        assert!(!is_open(cx, &fax));
        assert!(!cx.read(|cx| fax.read(cx).reply_open));
    }

    #[gpui_kit::test]
    fn the_menu_of_a_selected_row_acts_on_the_selection(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "x");
        press(cx, window, "shift-j");
        assert_eq!(selection(cx, &fax), ["a", "b"]);
        right_click(cx, window, "b");
        assert_eq!(
            labels(cx, &fax),
            ["Archive", "Report spam", "Delete", "Mark as read", "Mark as unread", "Star", "Labels…"]
        );
        click(cx, window, "menu-Delete");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(ids(fax), ["c"]);
            assert!(fax.threads.iter().all(|t| !t.has_label(TRASH)));
        });
    }

    #[gpui_kit::test]
    fn a_right_click_on_another_row_clears_the_selection(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "x");
        right_click(cx, window, "c");
        assert!(selection(cx, &fax).is_empty());
        assert_eq!(cx.read(|cx| fax.read(cx).selected.clone()).as_deref(), Some("c"));
        assert_eq!(labels(cx, &fax)[0], "Reply");
    }
}
