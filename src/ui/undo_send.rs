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
