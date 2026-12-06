//! Setup. The setup screen shows when no Google OAuth client is configured: the
//! steps in Google Cloud and two fields for the client. The settings dialog (`⌘,`)
//! adds the TypeSafe API key to the keychain, or removes it, and has the update
//! settings of `update.rs`.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, icon, primary_button};
use crate::config::{self, KeySource};
use crate::theme::{self, Palette};

/// A path with `~` for the home folder.
fn shown(path: &std::path::Path) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) if home.components().count() > 1 => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The section of `docs/setup.md` with the steps in Google Cloud.
const GUIDE: &str = "https://github.com/vendurehq/fax/blob/main/docs/setup.md#google-setup";

const STEPS: [&str; 6] = [
    "In the Google Cloud console, create a project.",
    "Enable the Gmail API.",
    "Configure the OAuth consent screen. Use Internal for a Google Workspace organization. \
     Use External in testing for a personal account, and add your address as a test user.",
    "Add the scopes gmail.modify, gmail.settings.basic and userinfo.profile to the consent screen.",
    "Create an OAuth client ID of type Desktop app.",
    "Paste its client ID and client secret here.",
];

#[derive(Default)]
pub(super) struct Setup {
    form: Option<Form>,
    jev: Option<Entity<InputState>>,
    /// Demo mode has no configuration. This is its Jev key.
    pub(super) demo_key: Option<KeySource>,
    /// The dialog of the setup file. See `setup_file.rs`.
    pub(super) file: Option<super::setup_file::Dialog>,
    _events: Vec<Subscription>,
}

struct Form {
    id: Entity<InputState>,
    secret: Entity<InputState>,
}

impl Setup {
    pub(super) fn jev_is_open(&self) -> bool {
        self.jev.is_some()
    }

    pub(super) fn close_jev(&mut self) {
        self.jev = None;
    }

    /// Close the fields of the setup screen.
    pub(super) fn close_form(&mut self) {
        self.form = None;
        self._events.clear();
    }
}

impl Fax {
    /// Show the fields for a Google client. The setup screen shows them while the
    /// configuration has no client.
    pub fn open_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = cx.new(|cx| InputState::new(window, cx).placeholder("Client ID"));
        let secret = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Client secret")
                .masked(true)
        });
        for input in [&id, &secret] {
            let events =
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.save_client(window, cx);
                    }
                });
            self.setup._events.push(events);
        }
        id.update(cx, |input, cx| input.focus(window, cx));
        self.setup.form = Some(Form { id, secret });
        cx.notify();
    }

    fn save_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.setup.form else {
            return;
        };
        let id = form.id.read(cx).value().trim().to_string();
        let secret = form.secret.read(cx).value().trim().to_string();
        if id.is_empty() || secret.is_empty() {
            return self.set_status("Paste the client ID and the client secret", cx);
        }
        // Demo mode writes no file.
        if self.fixture.is_some() {
            return self.set_status("Demo mode saves nothing", cx);
        }
        if let Err(error) = config::save_client(&id, &secret) {
            return self.set_status(format!("Not saved: {error}"), cx);
        }
        self.config = config::load();
        if self.config.is_ok() {
            self.setup.close_form();
            self.focus.focus(window, cx);
            self.set_status("", cx);
        }
        cx.notify();
    }

    /// The setup screen: what is missing, the steps in Google Cloud and the fields.
    pub(super) fn render_setup(&self, problem: &str, p: Palette, cx: &mut Context<Self>) -> Div {
        let steps = STEPS.iter().enumerate().map(|(index, step)| {
            div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(20.))
                        .rounded_full()
                        .bg(p.selected)
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_secondary)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(p.text_secondary)
                        .child(*step),
                )
        });
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(label),
                )
                .child(Input::new(input))
        };
        div()
            .flex()
            .flex_col()
            .gap_5()
            .w(px(480.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(theme::TEXT_TITLE)
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child("Set up a Google client"),
                    )
                    .child(div().text_color(p.text_tertiary).child(format!(
                        "{problem}. Fax needs an OAuth client of your own to read Gmail."
                    ))),
            )
            .child(div().flex().flex_col().gap_3().children(steps))
            .when_some(self.setup.form.as_ref(), |column, form| {
                column
                    .child(field("Client ID", &form.id))
                    .child(field("Client secret", &form.secret))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("setup-guide")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_color(p.text_tertiary)
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(p.text_secondary))
                                    .child("Setup guide")
                                    .child(icon("external-link", p.text_tertiary).size(px(12.)))
                                    .on_click(|_, _, cx| {
                                        // In a capture, the browser would take the focus.
                                        if !crate::focus_guard::in_capture() {
                                            cx.open_url(GUIDE);
                                        }
                                    }),
                            )
                            .child(primary_button("setup-save", "Save", p).on_click(
                                cx.listener(|this, _, window, cx| this.save_client(window, cx)),
                            )),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(format!(
                                "Fax saves the client secret in the macOS keychain and the \
                                 client ID in {}.",
                                shown(&config::path())
                            )),
                    )
                    .child(self.render_setup_import(p, cx))
            })
    }

    /// The source of the Jev key, or `None` without a key.
    pub(super) fn jev_key(&self) -> Option<KeySource> {
        match &self.config {
            Ok(config) => config.jev_key_from,
            Err(_) => self.setup.demo_key,
        }
    }

    /// `⌘,` and "Settings…" in the app menu. Not on the first setup screen.
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on = self.gmail.is_some() || self.config.is_ok();
        if on {
            self.open_jev(window, cx);
        }
        on
    }

    pub(super) fn open_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("TypeSafe API key")
                .masked(true)
        });
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save_jev(window, cx);
            }
        });
        if self.jev_key().is_none() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.setup._events.push(events);
        self.setup.jev = Some(input);
        self.check_blocked(cx);
        cx.notify();
    }

    pub(super) fn close_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.setup.jev = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.setup.jev else {
            return;
        };
        let key = input.read(cx).value().trim().to_string();
        if key.is_empty() || self.jev_key().is_some() {
            return;
        }
        match &mut self.config {
            Ok(config) => {
                if let Err(error) = config::store_jev_key(&key) {
                    return self.set_status(format!("Key not saved: {error}"), cx);
                }
                config.typesafe_api_key = Some(key);
                config.jev_key_from = Some(KeySource::Keychain);
            }
            // Demo mode has no keychain.
            Err(_) => self.setup.demo_key = Some(KeySource::Keychain),
        }
        self.close_jev(window, cx);
        self.set_status("Jev key saved", cx);
        self.triage_unsorted(cx);
    }

    fn remove_jev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.jev_key() != Some(KeySource::Keychain) {
            return;
        }
        match &mut self.config {
            Ok(config) => {
                if let Err(error) = config::delete_jev_key() {
                    return self.set_status(format!("Key not removed: {error}"), cx);
                }
                config.typesafe_api_key = None;
                config.jev_key_from = None;
            }
            Err(_) => self.setup.demo_key = None,
        }
        self.close_jev(window, cx);
        self.set_status("Jev key removed", cx);
    }

    /// The line at the bottom of the sidebar while Jev has no key.
    pub(super) fn render_jev_off(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("jev-off")
            .flex()
            .gap_1()
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.open_jev(window, cx)))
            .child(div().flex_none().child("Jev is off."))
            .child(
                div()
                    .truncate()
                    .text_color(p.text_secondary)
                    .hover(|style| style.text_color(p.text))
                    .child("Add key"),
            )
    }

    /// The Jev dialog. The web view is hidden while it shows.
    pub(super) fn render_jev(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let input = self.setup.jev.as_ref()?;
        let text = |text: String| div().text_color(p.text_secondary).child(text);
        let body = div().flex().flex_col().gap_3().p(px(16.));
        let body = match self.jev_key() {
            None => body
                .child(text(
                    "Jev sorts the inbox into Action required and Everything else. For each \
                     new inbox thread, Fax sends the newest message to api.typesafe.ai."
                        .into(),
                ))
                .child(Input::new(input))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(primary_button("jev-save", "Save to keychain", p).on_click(
                            cx.listener(|this, _, window, cx| this.save_jev(window, cx)),
                        )),
                ),
            Some(KeySource::Keychain) => body
                .child(text("The Jev key is in the macOS keychain.".into()))
                .child(
                    div().flex().justify_end().child(
                        div()
                            .id("jev-remove")
                            .flex()
                            .items_center()
                            .h_7()
                            .px_3()
                            .rounded(theme::RADIUS_6)
                            .bg(p.destructive)
                            .shadow(p.control_shadow())
                            .text_color(p.destructive_foreground)
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.remove_jev(window, cx)),
                            )
                            .child("Remove key")
                            .test_support(),
                    ),
                ),
            Some(source) => body.child(text(format!(
                "The Jev key comes from {}. Change it there.",
                match source {
                    KeySource::Env => "the variable TYPESAFE_API_KEY".to_string(),
                    _ => shown(&config::path()),
                }
            ))),
        };
        let dialog = div()
            .id("jev")
            .flex()
            .flex_col()
            .w(px(440.))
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
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("settings", p.text_tertiary))
                    .child(div().font_weight(theme::WEIGHT_MEDIUM).child("Settings")),
            )
            .child(body)
            .child(self.render_send_settings(p, cx))
            .child(self.render_image_settings(p, cx))
            .child(self.render_notify_settings(p, cx))
            .child(self.render_local_mail_settings(p, cx))
            .child(self.render_setup_file_settings(p, cx))
            .child(self.render_update_settings(p, cx));
        Some(
            div()
                .id("jev-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim)
                .on_click(cx.listener(|this, _, window, cx| this.close_jev(window, cx)))
                .child(dialog),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::STEPS;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, TestAppContext, WindowAppearance, WindowOptions};
    use crate::ui::Fax;
    use crate::theme;
    use crate::ui::test_support::{inbox, press};

    #[test]
    fn the_steps_name_the_client_type_the_scopes_and_both_audiences() {
        let text = STEPS.join(" ");
        for part in [
            "Gmail API",
            "Internal",
            "External",
            "test user",
            "gmail.modify",
            "gmail.settings.basic",
            "userinfo.profile",
            "Desktop app",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }

    fn jev_key(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<crate::config::KeySource> {
        cx.update(|cx| fax.read(cx).jev_key())
    }

    #[gpui_kit::test]
    fn cmd_comma_adds_and_removes_the_jev_key_in_demo_mode(cx: &mut TestAppContext) {
        use crate::config::KeySource;
        let (window, fax) = inbox(cx, true);
        assert_eq!(jev_key(cx, &fax), None);
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| window.input("ts_demo_0000", cx))
            .unwrap();
        press(cx, window, "enter");
        assert_eq!(jev_key(cx, &fax), Some(KeySource::Keychain));
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.setup.jev_is_open());
            assert_eq!(fax.status, "Jev key saved");
        });
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("jev-remove", cx)
        })
            .unwrap();
        assert_eq!(jev_key(cx, &fax), None);
        press(cx, window, "cmd-,");
        press(cx, window, "escape");
        cx.update(|cx| assert!(!fax.read(cx).setup.jev_is_open()));
    }

    #[gpui_kit::test]
    fn a_test_build_keeps_the_jev_key_out_of_the_keychain(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| window.input("ts_demo_0000", cx))
            .unwrap();
        press(cx, window, "enter");
        assert_eq!(jev_key(cx, &fax), None);
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(fax.status.starts_with("Key not saved"), "{}", fax.status);
            assert!(fax.setup.jev_is_open());
        });
    }

    #[gpui_kit::test]
    fn the_setup_screen_saves_no_file_in_a_test_build(cx: &mut TestAppContext) {
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let mut fax = Fax::new(Err("No Google OAuth client".into()), None, window, cx);
                    fax.open_setup(window, cx);
                    fax
                })
            })
            .unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input("123-abc.apps.googleusercontent.com", cx);
        })
        .unwrap();
        press(cx, window, "tab");
        cx.update_window(window, |_, window, cx| window.input("demo-secret", cx))
            .unwrap();
        press(cx, window, "enter");
        cx.update(|cx| {
            let fax = fax.read(cx);
            assert!(fax.config.is_err());
            assert!(fax.status.starts_with("Not saved: A test build"), "{}", fax.status);
        });
    }
}
