//! Updates in the UI: the automatic check, the check on demand (`⌘⇧U`), the
//! notice in the sidebar and the section in the settings dialog (`⌘,`).

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::{Fax, icon, icon_button};
use crate::config;
use crate::theme::{self, Palette};
use crate::update::{self, Update, VERSION, Version};

pub(super) struct Updates {
    pub(super) state: State,
    /// The automatic check is on. Demo mode keeps it in memory only.
    pub(super) auto: bool,
    /// The user closed the notice of this version.
    dismissed: Option<Version>,
    _checks: Option<Task<()>>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            state: State::Idle,
            auto: true,
            dismissed: None,
            _checks: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum State {
    Idle,
    Checking,
    Available(Update),
}

impl Fax {
    /// Check at the start and then once in `update::EVERY`, while the setting is
    /// on. `main.rs` calls it for the real app only, not in demo mode.
    pub fn start_updates(&mut self, cx: &mut Context<Self>) {
        self.updates.auto = config::checks_updates();
        self.updates._checks = Some(cx.spawn(async move |this, cx| {
            loop {
                let on = this.update(cx, |this, _| this.updates.auto);
                match on {
                    Ok(true) => {
                        this.update(cx, |this, cx| this.check_updates(false, cx)).ok();
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
                cx.background_executor().timer(update::EVERY).await;
            }
        }));
    }

    /// Ask GitHub for a newer release. `shown` is a check that the user asked
    /// for: the status line tells the result. A private repository gives no
    /// message, and an automatic check never shows an error.
    pub(super) fn check_updates(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.updates.state == State::Checking {
            return;
        }
        // Demo mode sends no request. It offers the next minor version.
        if self.fixture.is_some() {
            let version = Version::running().next_minor();
            self.updates.dismissed = None;
            self.updates.state = State::Available(Update {
                version,
                page: format!("https://github.com/vendurehq/fax/releases/tag/v{version}"),
            });
            return cx.notify();
        }
        if !update::allowed() {
            return;
        }
        self.updates.state = State::Checking;
        if shown {
            self.set_status("Checking for updates…", cx);
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { update::check() }).await;
            this.update(cx, |this, cx| {
                this.updates.state = State::Idle;
                let status = match result {
                    Ok(Some(update)) => {
                        if shown {
                            this.updates.dismissed = None;
                        }
                        this.updates.state = State::Available(update);
                        String::new()
                    }
                    Ok(None) => format!("Fax {VERSION} is the newest version"),
                    Err(error) if error.is::<update::Quiet>() => String::new(),
                    Err(_) => "Fax could not reach GitHub to check for updates".into(),
                };
                if shown {
                    this.set_status(status, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `⌘⇧U`: with an update on offer, open its release page. Else check now.
    pub(super) fn update_key(&mut self, cx: &mut Context<Self>) {
        match &self.updates.state {
            State::Available(_) => self.open_release(cx),
            State::Checking => {}
            State::Idle => self.check_updates(true, cx),
        }
    }

    fn open_release(&mut self, cx: &mut Context<Self>) {
        let State::Available(update) = &self.updates.state else {
            return;
        };
        // In a capture, the browser would take the focus.
        if !crate::focus_guard::in_capture() {
            cx.open_url(&update.page);
        }
    }

    fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if let State::Available(update) = &self.updates.state {
            self.updates.dismissed = Some(update.version);
            cx.notify();
        }
    }

    fn toggle_auto_check(&mut self, cx: &mut Context<Self>) {
        let on = !self.updates.auto;
        // Demo mode writes no file.
        if self.fixture.is_none()
            && let Err(error) = config::save_update_check(on)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        self.updates.auto = on;
        cx.notify();
    }

    /// The notice at the bottom of the sidebar while a newer version is on offer.
    pub(super) fn render_update(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let State::Available(update) = &self.updates.state else {
            return None;
        };
        if self.updates.dismissed == Some(update.version) {
            return None;
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(8.))
                .rounded(theme::RADIUS_6)
                .font_weight(theme::WEIGHT_MEDIUM)
                .cursor_pointer()
                .hover(|style| style.bg(p.hover))
                .child(label)
        };
        Some(
            div()
                .id("update")
                .flex()
                .flex_col()
                .gap(px(6.))
                .mx_2()
                .mb_2()
                .pt(px(10.))
                .pb(px(6.))
                .pl(px(12.))
                .pr(px(6.))
                .rounded(theme::RADIUS_12)
                .border_1()
                .border_color(p.border)
                .bg(p.panel)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon("circle-arrow-down", p.text_secondary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(theme::WEIGHT_MEDIUM)
                                .child(format!("Fax {} is available", update.version)),
                        )
                        .child(
                            icon_button("update-close", "x", p)
                                .size_6()
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(format!("You have {VERSION}.")),
                )
                .child(
                    div().flex().items_center().ml(px(-8.)).child(
                        button("update-notes", "Release notes")
                            .on_click(cx.listener(|this, _, _, cx| this.open_release(cx)))
                            .child(kbd("⌘⇧U", p)),
                    ),
                ),
        )
    }

    /// The updates section of the settings dialog: the version, the automatic
    /// check and the check on demand.
    pub(super) fn render_update_settings(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let auto = self.updates.auto;
        let state = match &self.updates.state {
            State::Available(update) => format!("Fax {} is available.", update.version),
            State::Checking => "Checking…".into(),
            State::Idle => String::new(),
        };
        let checkbox = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .map(|check| {
                if auto {
                    check
                        .border_color(p.primary)
                        .bg(p.primary)
                        .child(icon("check", p.primary_text).size(px(10.)))
                } else {
                    check.border_color(p.control_border).bg(p.panel)
                }
            });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(16.))
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("circle-arrow-down", p.text_tertiary))
                    .child(div().font_weight(theme::WEIGHT_MEDIUM).child("Updates"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text_tertiary)
                            .child(format!("Version {VERSION}")),
                    )
                    .child(
                        div()
                            .id("update-check")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .h_7()
                            .px_3()
                            .rounded(theme::RADIUS_6)
                            .border_1()
                            .border_color(p.control_border)
                            .shadow(p.control_shadow())
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .cursor_pointer()
                            .hover(|style| style.bg(p.hover))
                            .on_click(cx.listener(|this, _, _, cx| this.check_updates(true, cx)))
                            .child("Check now")
                            .child(kbd("⌘⇧U", p)),
                    ),
            )
            .child(
                div()
                    .id("update-auto")
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_color(p.text_secondary)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_auto_check(cx)))
                    .child(checkbox)
                    .child("Check for updates at the start and once a day"),
            )
            .when(!state.is_empty(), |section| {
                section.child(div().text_color(p.text_secondary).child(state))
            })
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(
                        "The check asks api.github.com for the latest release. GitHub sees \
                         your IP address and the version of Fax.",
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::{AppContext, TestAppContext, WindowAppearance, WindowOptions};

    use super::State;
    use crate::ui::Fax;
    use crate::ui::scenes::find;
    use crate::update::Version;

    #[gpui_kit::test]
    fn demo_mode_offers_a_demo_update_and_sends_no_request(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(WindowAppearance::Dark, cx);
        });
        let scene = find("inbox").unwrap();
        let (_, fax) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::demo(scene, None, window, cx))
            })
            .unwrap()
        });
        fax.update(cx, |fax, cx| {
            assert_eq!(fax.updates.state, State::Idle);
            fax.update_key(cx);
            let State::Available(update) = &fax.updates.state else {
                panic!("no demo update");
            };
            assert!(update.version > Version::running());
            fax.dismiss_update(cx);
            assert!(fax.updates.dismissed.is_some());
            // A check on demand shows a dismissed version again.
            fax.check_updates(true, cx);
            assert!(fax.updates.dismissed.is_none());
            fax.toggle_auto_check(cx);
            assert!(!fax.updates.auto);
        });
    }
}
