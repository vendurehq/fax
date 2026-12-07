//! The settings page (`⌘,`). It takes the place of the list and the thread, and
//! the sidebar stays. Escape, `⌘,`, the back button or a click on a view of the
//! sidebar closes it. The view and the open thread do not change.
//!
//! While the page is open, the keys of the list and the thread do nothing. The
//! keys with `⌘` work: `⌘O` and `⌘S` for the setup file, `⌘⇧U`, `⌘K`, `⌘R` and
//! `⌘⇧I`. A dialog can show above the page.
//!
//! Each setting is a `Row` in the file of its feature. To add a setting, write a
//! render function that returns `row(…).….render(p)`, and add one line to a
//! `section` in `render_settings`.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, HEADER_HEIGHT, icon, icon_button, section_title, with_tip};
use crate::theme::{self, Palette};

/// The state of the open page.
pub(super) struct Page {
    /// The field of the Jev key. See `setup.rs`.
    pub(super) jev: Entity<InputState>,
    _jev_events: Subscription,
    scroll: ScrollHandle,
}

/// One setting: an icon, a title and a control on the right. A help text and
/// other elements show below the title.
pub(super) struct Row {
    icon: &'static str,
    title: SharedString,
    help: Option<SharedString>,
    control: Option<AnyElement>,
    below: Vec<AnyElement>,
}

pub(super) fn row(icon: &'static str, title: impl Into<SharedString>) -> Row {
    Row {
        icon,
        title: title.into(),
        help: None,
        control: None,
        below: Vec::new(),
    }
}

impl Row {
    pub(super) fn help(mut self, text: impl Into<SharedString>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub(super) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    pub(super) fn below(mut self, element: impl IntoElement) -> Self {
        self.below.push(element.into_any_element());
        self
    }

    /// The text below the title starts at the left edge of the title.
    pub(super) fn render(self, p: Palette) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h_7()
                    .child(icon(self.icon, p.text_tertiary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child(self.title),
                    )
                    .children(
                        self.control
                            .map(|control| div().flex().flex_none().items_center().gap_2().child(control)),
                    ),
            )
            .children(self.help.map(|help| {
                div()
                    .pl_7()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(help)
            }))
            .children(self.below.into_iter().map(|element| div().pl_7().child(element)))
    }
}

/// A section title and its rows, with a line between two rows.
fn section(title: &'static str, rows: impl IntoIterator<Item = AnyElement>, p: Palette) -> Div {
    div().flex().flex_col().child(section_title(title, p)).child(
        div()
            .flex()
            .flex_col()
            .rounded(theme::RADIUS_8)
            .border_1()
            .border_color(p.border)
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .when(index > 0, |line| line.border_t_1().border_color(p.border))
                    .child(row)
            })),
    )
}

impl Fax {
    /// `⌘,` and "Settings…" in the app menu open or close the page. Not on the
    /// first setup screen. `true` when the key did something.
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.gmail.is_none() && self.config.is_err() {
            return false;
        }
        if self.settings.is_some() {
            self.close_settings(window, cx);
        } else {
            self.show_settings(window, cx);
        }
        true
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (jev, events) = self.jev_field(window, cx);
        if self.jev_key().is_none() {
            jev.update(cx, |input, cx| input.focus(window, cx));
        }
        self.settings = Some(Page {
            jev,
            _jev_events: events,
            scroll: ScrollHandle::new(),
        });
        self.check_blocked(cx);
        cx.notify();
    }

    /// "Add key" in the sidebar: the page with the field of the Jev key.
    pub(super) fn open_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_none() {
            self.show_settings(window, cx);
        }
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// An empty field for the Jev key. The old field and its text go away.
    pub(super) fn reset_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (jev, events) = self.jev_field(window, cx);
        if let Some(page) = &mut self.settings {
            page.jev = jev;
            page._jev_events = events;
        }
    }

    /// Show the end of the page. Only scenes use it.
    pub(super) fn scroll_settings_to_end(&self) {
        if let Some(page) = &self.settings {
            page.scroll.scroll_to_bottom();
        }
    }

    /// Scroll the settings page to `y` points below its top. For scenes.
    pub(super) fn scroll_settings_to(&self, y: f32) {
        if let Some(page) = &self.settings {
            page.scroll.set_offset(point(px(0.), px(-y)));
        }
    }

    /// The page, or `None` while it is closed.
    pub(super) fn render_settings(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let page = self.settings.as_ref()?;
        let back = icon_button("settings-back", "arrow-left", p)
            .ml(px(-8.))
            .mr_1()
            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx)));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(HEADER_HEIGHT)
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(p.border)
            .child(with_tip(back, "Back", "Esc").test_support())
            .child(div().flex_1().font_weight(theme::WEIGHT_MEDIUM).child("Settings"));
        let column = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(640.))
            .mx_auto()
            .px_6()
            .pb_8()
            .child(section(
                "General",
                [
                    self.render_image_settings(p, cx).into_any_element(),
                    self.render_send_settings(p, cx).into_any_element(),
                    self.render_notify_settings(p, cx).into_any_element(),
                    self.render_sound_settings(p, cx).into_any_element(),
                    self.render_instant_settings(p).into_any_element(),
                    self.render_calendar_settings(p).into_any_element(),
                ],
                p,
            ))
            .child(section("Signatures", self.render_signature_settings(p, cx), p))
            .child(section("Account", [self.render_client_settings(p, cx).into_any_element()], p))
            .child(section("Jev", [self.render_jev_settings(p, cx).into_any_element()], p))
            .child(section(
                "Data",
                [
                    self.render_local_mail_settings(p, cx).into_any_element(),
                    self.render_setup_file_settings(p, cx).into_any_element(),
                ],
                p,
            ))
            .child(section(
                "Updates",
                [
                    self.render_update_settings(p, cx).into_any_element(),
                    self.render_auto_check_settings(p, cx).into_any_element(),
                ],
                p,
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(header)
                .child(
                    div()
                        .id("settings")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&page.scroll)
                        .child(column),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

    use crate::ui::test_support::{inbox, open, press};
    use crate::ui::{Fax, View};

    /// The inbox with the thread "b" open. The Jev key is in the keychain, so
    /// the page gives the focus to no field.
    fn opened(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Fax>) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| fax.setup.demo_key = Some(crate::config::KeySource::Keychain)));
        open(cx, window, "b");
        (window, fax)
    }

    fn state(cx: &mut TestAppContext, fax: &Entity<Fax>) -> (bool, View, Option<String>) {
        cx.update(|cx| {
            let fax = fax.read(cx);
            (fax.settings.is_some(), fax.view.clone(), fax.selected.clone())
        })
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx)
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn escape_and_cmd_comma_return_to_the_view_and_the_open_thread(cx: &mut TestAppContext) {
        let (window, fax) = opened(cx);
        let before = (View::Inbox, Some("b".to_string()));
        press(cx, window, "cmd-,");
        assert!(state(cx, &fax) == (true, before.0.clone(), before.1.clone()));
        press(cx, window, "escape");
        assert!(state(cx, &fax) == (false, before.0.clone(), before.1.clone()));
        press(cx, window, "cmd-,");
        press(cx, window, "cmd-,");
        assert!(state(cx, &fax) == (false, before.0, before.1));
    }

    #[gpui_kit::test]
    fn the_back_button_closes_the_page(cx: &mut TestAppContext) {
        let (window, fax) = opened(cx);
        press(cx, window, "cmd-,");
        click(cx, window, "settings-back");
        assert!(state(cx, &fax) == (false, View::Inbox, Some("b".to_string())));
    }

    /// A click on a view of the sidebar calls `set_view`.
    #[gpui_kit::test]
    fn a_view_change_closes_the_page(cx: &mut TestAppContext) {
        let (window, fax) = opened(cx);
        press(cx, window, "cmd-,");
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Label("SENT".into()), cx)));
        let (open, view, _) = state(cx, &fax);
        assert!(!open);
        assert!(view == View::Label("SENT".into()));
    }

    #[gpui_kit::test]
    fn the_keys_of_the_list_do_nothing_while_the_page_is_open(cx: &mut TestAppContext) {
        let (window, fax) = opened(cx);
        press(cx, window, "cmd-,");
        for key in ["j", "k", "e", "#", "x", "c", "/", "cmd-a"] {
            press(cx, window, key);
        }
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(fax.settings.is_some());
            assert_eq!(fax.selected.as_deref(), Some("b"));
            assert!(fax.selection.is_empty());
            assert!(fax.compose.is_none());
            assert!(!fax.search.is_open());
            assert!(fax.selected_thread().unwrap().has_label("INBOX"));
        });
    }
}
