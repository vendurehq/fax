//! Sounds: one for new mail and one for a sent message. Both are off by
//! default, and the settings page turns them on. The sounds are system sounds
//! of macOS, and AppKit (`NSSound`) plays them. See `docs/notifications.md`.
//!
//! A test build and a capture play no sound.

use gpui_kit::*;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::NSString;

use super::Fax;
use crate::config;
use crate::focus_guard;
use crate::theme::Palette;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sound {
    /// A sync found new mail. `notify.rs` decides when.
    NewMail,
    /// A message went out: Gmail accepted the send, after the Undo Send hold.
    Sent,
}

impl Sound {
    /// The name of a system sound in `/System/Library/Sounds`.
    fn name(self) -> &'static str {
        match self {
            Sound::NewMail => "Tink",
            Sound::Sent => "Pop",
        }
    }
}

/// The settings of the sounds.
#[derive(Default)]
pub(super) struct Sounds {
    /// The setting "New mail" of the row "Sounds".
    pub(super) new_mail: bool,
    /// The setting "Sent" of the row "Sounds".
    pub(super) sent: bool,
    /// The sounds that the app played.
    #[cfg(test)]
    pub(super) played: Vec<Sound>,
}

impl Sounds {
    /// The settings of `config.json`, for a new session.
    pub(super) fn load() -> Self {
        Self {
            new_mail: config::sounds_new_mail(),
            sent: config::sounds_sent(),
            #[cfg(test)]
            played: Vec::new(),
        }
    }

    fn on(&self, sound: Sound) -> bool {
        match sound {
            Sound::NewMail => self.new_mail,
            Sound::Sent => self.sent,
        }
    }

    /// Play the sound. A test build records it, and a capture does nothing.
    fn play(&mut self, sound: Sound) {
        #[cfg(test)]
        self.played.push(sound);
        if available() {
            play_now(sound);
        }
    }
}

/// True when the app can play a sound: not a test build and not a capture.
fn available() -> bool {
    !cfg!(test) && !focus_guard::in_capture()
}

/// Ask AppKit to play the system sound. It does not wait for the end of the
/// sound. Call it on the main thread.
fn play_now(sound: Sound) {
    let name = NSString::from_str(sound.name());
    // SAFETY: AppKit calls on the main thread. `soundNamed:` gives nil for an
    // unknown name, and the app does not keep the object.
    unsafe {
        let player: *mut AnyObject = msg_send![class!(NSSound), soundNamed: &*name];
        if !player.is_null() {
            let _: Bool = msg_send![player, play];
        }
    }
}

impl Fax {
    /// Play the sound when its setting is on.
    pub(super) fn play(&mut self, sound: Sound) {
        if self.notify.sounds.on(sound) {
            self.notify.sounds.play(sound);
        }
    }

    /// Turn a sound on or off. When it comes on, it plays once, so that the
    /// user hears it.
    fn set_sound(&mut self, sound: Sound, on: bool, cx: &mut Context<Self>) {
        let save = match sound {
            Sound::NewMail => config::save_sound_new_mail,
            Sound::Sent => config::save_sound_sent,
        };
        // Demo mode writes no file.
        if self.fixture.is_none()
            && let Err(error) = save(on)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        let sounds = &mut self.notify.sounds;
        match sound {
            Sound::NewMail => sounds.new_mail = on,
            Sound::Sent => sounds.sent = on,
        }
        if on {
            sounds.play(sound);
        }
        cx.notify();
    }

    /// The row "Sounds" of the settings page: one control for each sound.
    pub(super) fn render_sound_settings(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Sounds { new_mail, sent, .. } = self.notify.sounds;
        super::settings::row("volume-2", "Sounds")
            .help("Short macOS sounds. Sent plays when the message goes out, after Undo send.")
            .control(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        super::notify::check("sound-new-mail", "New mail", new_mail, p).on_click(
                            cx.listener(move |this, _, _, cx| this.set_sound(Sound::NewMail, !new_mail, cx)),
                        ),
                    )
                    .child(
                        super::notify::check("sound-sent", "Sent", sent, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_sound(Sound::Sent, !sent, cx))),
                    ),
            )
            .render(p)
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: GPUI's `test` macro would shadow `#[test]`.
    use gpui_kit::TestAppContext;

    use super::{Sound, available};
    use crate::ui::test_support::inbox;

    #[test]
    fn a_test_build_plays_no_sound() {
        assert!(!available());
    }

    #[gpui_kit::test]
    fn the_sounds_are_off_by_default_and_play_only_when_on(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                assert!(!fax.notify.sounds.new_mail && !fax.notify.sounds.sent);
                fax.play(Sound::NewMail);
                fax.play(Sound::Sent);
                assert!(fax.notify.sounds.played.is_empty());
                fax.notify.sounds.sent = true;
                fax.play(Sound::NewMail);
                fax.play(Sound::Sent);
                assert_eq!(fax.notify.sounds.played, [Sound::Sent]);
            })
        });
    }

    #[gpui_kit::test]
    fn a_sound_plays_once_when_it_comes_on_and_a_test_build_saves_no_setting(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.set_sound(Sound::NewMail, true, cx);
                assert!(!fax.notify.sounds.new_mail);
                assert!(fax.status.starts_with("Setting not saved"), "{}", fax.status);
                assert!(fax.notify.sounds.played.is_empty());
                // Demo mode keeps the change in memory.
                fax.fixture = Some(Vec::new());
                fax.set_sound(Sound::NewMail, true, cx);
                fax.set_sound(Sound::Sent, true, cx);
                fax.set_sound(Sound::Sent, false, cx);
                assert!(fax.notify.sounds.new_mail && !fax.notify.sounds.sent);
                assert_eq!(fax.notify.sounds.played, [Sound::NewMail, Sound::Sent]);
            })
        });
    }
}
