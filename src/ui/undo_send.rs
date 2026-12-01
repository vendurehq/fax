//! Undo Send in the app: the notice and its keys, the notice at the start after a
//! hold that the app did not finish, and the row in the settings. The hold itself
//! is part of the draft job (`drafts.rs`), and its rules are in `crate::hold`.

use std::time::Duration;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::Reopen;
use super::{Fax, drafts};
use crate::config;
use crate::hold;
use crate::theme::{self, Palette};

/// How long the notice of a failed send or of an unsent message at the start shows.
const OPEN_TIME: Duration = Duration::from_secs(30);

impl Fax {
    /// The notice of a held message: "Undo" for the time of the hold `hold`, or
    /// "Open" after a failed send.
    pub(super) fn show_held_notice(&mut self, id: u64, text: String, hold: Option<Duration>, cx: &mut Context<Self>) {
        let (reopen, time) = match hold {
            Some(hold) => (Reopen::Undo(id), hold + Duration::from_secs(1)),
            None => (Reopen::Open(id), OPEN_TIME),
        };
        self.show_notice_for(text, None, time, cx);
        if let Some(notice) = &mut self.notice {
            notice.reopen = Some(reopen);
        }
        cx.notify();
    }

    pub(super) fn reopen(&mut self, reopen: Reopen, window: &mut Window, cx: &mut Context<Self>) {
        match reopen {
            Reopen::Undo(id) | Reopen::Open(id) => self.undo_send(id, window, cx),
            Reopen::Drafts => {
                self.notice = None;
                self.set_view(drafts::view(), cx);
            }
            Reopen::Unschedule | Reopen::Scheduled => self.reopen_scheduled(window, cx),
        }
    }

    /// `z` undoes a send in the hold, and `o` opens the message of the notice. It
    /// gives `true` when the key was for the notice.
    pub(super) fn reopen_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(reopen) = self.notice.as_ref().and_then(|notice| notice.reopen) else {
            return false;
        };
        let fits = matches!(
            (key, reopen),
            ("z", Reopen::Undo(_) | Reopen::Unschedule) | ("o", Reopen::Open(_) | Reopen::Drafts | Reopen::Scheduled)
        );
        if fits {
            self.reopen(reopen, window, cx);
        }
        fits
    }

    /// At the start: the app closed while a message was in the hold. Fax did not
    /// send it, and it is a draft.
    pub(super) fn unsent_at_start(&mut self, cx: &mut Context<Self>) {
        let count = self.drafts.held.take().len();
        if count == 0 {
            return;
        }
        let text = match count {
            1 => "A message was not sent. It is in Drafts".to_string(),
            n => format!("{n} messages were not sent. They are in Drafts"),
        };
        self.show_notice_for(text, None, OPEN_TIME, cx);
        if let Some(notice) = &mut self.notice {
            notice.reopen = Some(Reopen::Drafts);
        }
        cx.notify();
    }

    fn set_undo_send(&mut self, seconds: u64, cx: &mut Context<Self>) {
        // Demo mode writes no file.
        if self.fixture.is_none()
            && let Err(error) = config::save_undo_send(seconds)
        {
            return self.set_status(format!("Setting not saved: {error}"), cx);
        }
        self.drafts.undo_send = seconds;
        cx.notify();
    }

    /// The Undo Send row of the settings dialog.
    pub(super) fn render_send_settings(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let choices = hold::CHOICES.map(|seconds| {
            let on = self.drafts.undo_send == seconds;
            let text = match seconds {
                0 => "Off".to_string(),
                s => format!("{s} s"),
            };
            div()
                .id(SharedString::from(format!("undo-send-{seconds}")))
                .flex()
                .flex_none()
                .items_center()
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .border_1()
                .cursor_pointer()
                .map(|chip| {
                    if on {
                        chip.border_color(p.brand).bg(p.selected).text_color(p.text)
                    } else {
                        chip.border_color(p.control_border)
                            .text_color(p.text_secondary)
                            .hover(|s| s.bg(p.hover))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_undo_send(seconds, cx)))
                .child(text)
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
                    .child(super::icon("undo-2", p.text_tertiary))
                    .child(div().font_weight(theme::WEIGHT_MEDIUM).child("Undo send")),
            )
            .child(div().flex().gap_2().children(choices))
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(
                        "After ⌘↵, Fax waits this long before it sends, and Z takes the message \
                         back. Fax does not send it if it quits in this time.",
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::oauth;
    use crate::ui::test_support::{demo_drafts, inbox, input, outbox, press};

    #[gpui_kit::test]
    fn undo_send_holds_the_message_as_a_draft_and_brings_it_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
            })
        });
        let send = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(SharedString::from("compose-send"), cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        let reopen = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).notice.as_ref().and_then(|n| n.reopen));
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        send(cx);
        // The composer closes, the message is a draft, and nothing went out.
        assert!(cx.read(|cx| fax.read(cx).compose.is_none()));
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        assert!(outbox(cx, &fax).is_empty());
        assert!(matches!(reopen(cx), Some(crate::ui::actions::Reopen::Undo(_))));

        // Undo: the message is back in the composer, with its draft.
        press(cx, window, "z");
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["ann@example.com"]);
        cx.executor().advance_clock(std::time::Duration::from_secs(11));
        cx.run_until_parked();
        assert!(outbox(cx, &fax).is_empty());
        assert_eq!(demo_drafts(cx, &fax).len(), 1);

        // At the end of the hold, the message goes. Demo mode has no network, so
        // the send fails, the draft stays, and Open brings the message back.
        send(cx);
        cx.executor().advance_clock(std::time::Duration::from_secs(9));
        cx.run_until_parked();
        assert!(outbox(cx, &fax).is_empty());
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(outbox(cx, &fax).len(), 1);
        assert_eq!(demo_drafts(cx, &fax).len(), 1);
        assert!(matches!(reopen(cx), Some(crate::ui::actions::Reopen::Open(_))));
        press(cx, window, "o");
        assert!(cx.read(|cx| fax.read(cx).compose.is_some()));
    }

    #[gpui_kit::test]
    fn a_held_message_stays_when_its_save_needs_the_new_scope(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_drafts(false, cx);
                fax.drafts.undo_send = 10;
                fax.demo_save_error(Some(oauth::NEW_PERMISSION));
            })
        });
        press(cx, window, "c");
        input(cx, window, "ann@example.com,");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-send"), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(10));
        cx.run_until_parked();
        // The composer closed for the hold. The message is only in its job, so the
        // failed save does not end the session, and Open brings the message back.
        let reopen = cx.read(|cx| fax.read(cx).notice.as_ref().and_then(|n| n.reopen));
        assert!(matches!(reopen, Some(crate::ui::actions::Reopen::Open(_))), "{reopen:?}");
        press(cx, window, "o");
        let (to, _, _) = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.read(cx).recipients(cx));
        assert_eq!(to, ["ann@example.com"]);
    }

    #[gpui_kit::test]
    fn a_hold_that_the_app_did_not_finish_shows_at_the_start(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.drafts.held.add("r-1", 1);
                fax.unsent_at_start(cx);
            })
        });
        let notice = cx.read(|cx| fax.read(cx).notice.as_ref().map(|n| (n.text.to_string(), n.reopen)));
        assert_eq!(
            notice,
            Some(("A message was not sent. It is in Drafts".into(), Some(crate::ui::actions::Reopen::Drafts)))
        );
        assert!(cx.read(|cx| fax.read(cx).drafts.held.entries().is_empty()));
    }
}
