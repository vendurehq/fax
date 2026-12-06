//! Remote images of mail. The setting "Show images in mails" (on by default)
//! decides if an open thread loads its remote images. The image button of
//! the thread header changes this for the open thread only. A thread in Spam,
//! a test build and a capture load no remote image.
//!
//! On a dark page, HTML mail shows with dark colors (`mail_html.rs`). The
//! colors button of the thread header shows the original colors of the open
//! thread, and a second click shows the dark colors again.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, icon, icon_button, with_tip};
use crate::config;
use crate::gmail::{SPAM, Thread};
use crate::theme::{self, Palette};

/// `chosen`: the state of the image button of the thread. `offline`: the
/// app must make no request.
fn allowed(chosen: bool, thread: &Thread, offline: bool) -> bool {
    chosen && !offline && !thread.has_label(SPAM)
}

impl Fax {
    /// Whether the page of `thread` permits remote images.
    pub(super) fn remote_images(&self, thread: &Thread) -> bool {
        let offline = cfg!(test) || crate::focus_guard::in_capture();
        allowed(self.images, thread, offline)
    }

    /// Change the setting. The open thread follows at once.
    pub(super) fn set_show_images(&mut self, on: bool, cx: &mut Context<Self>) {
        // Demo mode writes no file.
        if self.fixture.is_none()
            && let Err(error) = config::save_show_images(on)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        self.show_images = on;
        self.images = on;
        self.load_mail(cx);
        cx.notify();
    }

    /// The thread shows the original colors of its HTML mail.
    pub(super) fn original_colors(&self, thread: &Thread) -> bool {
        self.original_colors.as_deref() == Some(thread.id.as_str())
    }

    /// The colors button of the thread header. Only a dark page with HTML
    /// mail has it: the light page shows the original colors.
    pub(super) fn colors_button(&self, thread: &Thread, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !p.is_dark() || thread.messages.iter().all(|m| m.html.is_none()) {
            return None;
        }
        let original = self.original_colors(thread);
        let (icon_name, tip) = if original {
            ("moon", "Show dark colors")
        } else {
            ("palette", "Show original colors")
        };
        Some(with_tip(
            icon_button("colors", icon_name, p)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_colors(cx))),
            tip,
            "",
        ))
    }

    /// Show the original colors of the open thread, or the dark colors again.
    pub(super) fn toggle_colors(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.original_colors = if self.original_colors.as_ref() == Some(&id) { None } else { Some(id) };
        self.load_mail(cx);
        cx.notify();
    }

    /// The image row of the settings dialog.
    pub(super) fn render_image_settings(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.show_images;
        let checkbox = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .map(|check| {
                if on {
                    check
                        .border_color(p.primary)
                        .bg(p.primary)
                        .child(icon("check", p.primary_text).size(px(10.)))
                } else {
                    check.border_color(p.control_border).bg(p.panel)
                }
            });
        // One row, so that the dialog stays in the window.
        div()
            .id("show-images")
            .flex()
            .items_center()
            .gap_2()
            .p(px(16.))
            .border_t_1()
            .border_color(p.border)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.set_show_images(!on, cx)))
            .child(icon("image", p.text_tertiary))
            .child(
                div()
                    .flex_1()
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child("Show images in mails"),
            )
            .child(checkbox)
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::{AppContext as _, TestAppContext, WindowOptions};

    use super::{Fax, Thread, allowed};
    use crate::demo;
    use crate::gmail::{SPAM, TRASH};

    fn labeled(label: &str) -> Thread {
        let mut thread = demo::hostile();
        thread.messages[0].label_ids.push(label.into());
        thread
    }

    #[test]
    fn spam_and_an_offline_build_load_no_remote_image() {
        let thread = demo::hostile();
        assert!(allowed(true, &thread, false));
        assert!(!allowed(false, &thread, false));
        assert!(!allowed(true, &thread, true));
        assert!(!allowed(true, &labeled(SPAM), false));
        // Trash follows the setting.
        assert!(allowed(true, &labeled(TRASH), false));
        assert!(!allowed(false, &labeled(TRASH), false));
    }

    #[gpui_kit::test]
    fn a_test_build_asks_for_no_remote_image(cx: &mut TestAppContext) {
        let fax = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(gpui_kit::WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Err("No client".into()), None, window, cx))
            })
            .unwrap()
            .1
        });
        cx.read_entity(&fax, |fax, _| {
            assert!(fax.show_images && fax.images);
            assert!(!fax.remote_images(&demo::hostile()));
        });
    }

    #[gpui_kit::test]
    fn the_original_colors_are_for_the_open_thread_only(cx: &mut TestAppContext) {
        let fax = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(gpui_kit::WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::new(Err("No client".into()), None, window, cx))
            })
            .unwrap()
            .1
        });
        let (festival, hostile) = (demo::festival(), demo::hostile());
        cx.update_entity(&fax, |fax, cx| {
            fax.selected = Some(festival.id.clone());
            fax.toggle_colors(cx);
            assert!(fax.original_colors(&festival) && !fax.original_colors(&hostile));
            fax.toggle_colors(cx);
            assert!(!fax.original_colors(&festival));
        });
    }
}
