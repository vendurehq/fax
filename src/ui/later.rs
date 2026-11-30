//! The picker of "Send later" (`⌘⇧↵`): quick choices, a field for a date and a
//! time, and the limits of a scheduled send. The composer shows it in its layout,
//! because the web view of the body covers each GPUI element in its bounds. The
//! reply box and a new time of a scheduled message show it in a dialog.
//!
//! The typed text has the focus. Up and Down move the highlight over the quick
//! choices. Enter takes the typed time, or the highlighted choice when the field is
//! empty.

use chrono::{DateTime, Local, TimeZone};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::schedule::{self, Choice};
use crate::theme::{self, Palette};

/// The line about the limits of a scheduled send.
pub const LIMITS: &str =
    "Fax sends this when it is open at that time. Gmail on the web and on the phone show it as a draft.";

const ROW_HEIGHT: Pixels = px(32.);

/// The time `now`, in Unix seconds, in the time zone of the Mac.
pub fn local(now: i64) -> DateTime<Local> {
    Local.timestamp_opt(now, 0).single().unwrap_or_else(Local::now)
}

pub struct Picker {
    input: Entity<InputState>,
    highlight: usize,
    now: DateTime<Local>,
    choices: Vec<Choice<Local>>,
    /// Enter found no valid time in the field.
    failed: bool,
    /// Gets the focus back when the picker closes.
    previous: Option<FocusHandle>,
    _events: Subscription,
}

/// The open picker of the host `T`.
pub type Get<T> = fn(&mut T) -> Option<&mut Picker>;
/// The user chose a time, in Unix seconds.
pub type Pick<T> = fn(&mut T, i64, &mut Window, &mut Context<T>);

impl Picker {
    /// Open the picker at the time `now`. The field takes the keys.
    pub fn open<T: 'static>(now: i64, window: &mut Window, cx: &mut Context<T>, get: Get<T>, pick: Pick<T>) -> Self {
        let now = local(now);
        let example = (now + chrono::Duration::days(1)).format("%Y-%m-%d 09:00").to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(example));
        let events = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
            let Some(picker) = get(this) else {
                return;
            };
            match event {
                InputEvent::Change => picker.failed = false,
                InputEvent::PressEnter { .. } => match picker.chosen(cx) {
                    Ok(at) => return pick(this, at, window, cx),
                    Err(_) => picker.failed = true,
                },
                _ => return,
            }
            cx.notify();
        });
        let previous = window.focused(cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        Self {
            input,
            highlight: 0,
            choices: schedule::choices(&now),
            now,
            failed: false,
            previous,
            _events: events,
        }
    }

    /// Give the focus back to where it was before the picker opened.
    pub fn close(self, window: &mut Window, cx: &mut App) {
        if let Some(previous) = self.previous {
            previous.focus(window, cx);
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// The typed time, or else the highlighted choice.
    fn chosen(&self, cx: &App) -> Result<i64, &'static str> {
        let typed = self.typed(cx);
        if !typed.is_empty() {
            return schedule::parse(&typed, &self.now).map(|time| time.timestamp());
        }
        self.choices
            .get(self.highlight)
            .map(|(_, time)| time.timestamp())
            .ok_or("No time")
    }

    fn step(&mut self, delta: isize) {
        let count = self.choices.len().max(1) as isize;
        self.highlight = (self.highlight as isize + delta).rem_euclid(count) as usize;
    }
}

/// The card of the picker.
pub fn render<T: 'static>(
    id: &'static str,
    picker: &Picker,
    p: Palette,
    cx: &mut Context<T>,
    get: Get<T>,
    pick: Pick<T>,
) -> Stateful<Div> {
    let typed = picker.typed(cx);
    let rows = picker.choices.iter().enumerate().map(|(index, (name, time))| {
        let at = time.timestamp();
        div()
            .id((id, index))
            .flex()
            .items_center()
            .gap_2()
            .h(ROW_HEIGHT)
            .px_2()
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .when(index == picker.highlight && typed.is_empty(), |row| row.bg(p.selected))
            .hover(|row| row.bg(p.hover))
            .on_click(cx.listener(move |this, _, window, cx| pick(this, at, window, cx)))
            .child(div().flex_1().child(*name))
            .child(
                div()
                    .text_color(p.text_tertiary)
                    .child(schedule::label(time, &picker.now)),
            )
    });
    let result = (!typed.is_empty()).then(|| match schedule::parse(&typed, &picker.now) {
        Ok(time) => (schedule::label(&time, &picker.now), p.text_secondary),
        Err(error) if picker.failed => (error.to_string(), p.destructive_text),
        Err(error) => (error.to_string(), p.text_tertiary),
    });
    div()
        .id(id)
        .flex()
        .flex_col()
        .w(px(340.))
        .p(px(4.))
        .occlude()
        .rounded(theme::RADIUS_12)
        .bg(p.menu)
        .shadow(p.overlay_shadow())
        .on_action(cx.listener(move |this, _: &MoveUp, _, cx| {
            if let Some(picker) = get(this) {
                picker.step(-1);
                cx.notify();
            }
        }))
        .on_action(cx.listener(move |this, _: &MoveDown, _, cx| {
            if let Some(picker) = get(this) {
                picker.step(1);
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .px_2()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(div().flex_1().child("Send later"))
                .child(schedule::zone(&picker.now)),
        )
        .children(rows)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .mt_1()
                .px_2()
                .pt_2()
                .pb_1()
                .border_t_1()
                .border_color(p.border)
                .child(div().text_color(p.text_secondary).child("Date and time"))
                .child(Input::new(&picker.input).h(px(28.)).text_size(theme::TEXT_SMALL))
                .children(result.map(|(text, color)| {
                    div()
                        .id("later-result")
                        .text_size(theme::TEXT_MINI)
                        .text_color(color)
                        .child(text)
                        .test_support()
                })),
        )
        .child(
            div()
                .px_2()
                .pt_1()
                .pb_2()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(LIMITS),
        )
}
