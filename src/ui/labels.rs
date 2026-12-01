//! The label picker (`l`): the user's own labels, with a filter. Enter adds or
//! removes the highlighted label, Escape closes the picker. With a selection, it
//! changes the selected threads. A label that only some of them have shows a dash,
//! and Enter adds it to the others. When no label has the typed name, the last row
//! creates a label with that name and adds it, as in Gmail web.

use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::Kind;
use super::label_edit::{self, Apply};
use super::{Fax, dot, icon, label_color};
use crate::gmail::Label;
use crate::theme::{self, Palette};

/// Rows that show without a scroll.
const ROWS: f32 = 8.;
const ROW_HEIGHT: Pixels = px(32.);

pub(super) struct Picker {
    /// The thread that the picker changes, or `None` for the selection.
    thread: Option<String>,
    input: Entity<InputState>,
    highlight: usize,
    _events: Subscription,
}

impl Fax {
    pub(super) fn open_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let thread = if self.selection.is_empty() {
            let Some(thread) = self.selected.clone() else {
                return;
            };
            Some(thread)
        } else {
            None
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter labels…"));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(picker) = &mut this.picker {
                        picker.highlight = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let highlight = this.picker.as_ref().map_or(0, |picker| picker.highlight);
                    if let Some(label) = this.picker_labels(cx).get(highlight) {
                        let id = label.id.clone();
                        this.toggle_label(id, window, cx);
                    } else if this.picker_new(cx).is_some() {
                        this.create_from_picker(window, cx);
                    }
                }
                _ => {}
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.picker = Some(Picker {
            thread,
            input,
            highlight: 0,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn close_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The labels that match the filter, in the order of the sidebar.
    pub(super) fn picker_labels(&self, cx: &App) -> Vec<&Label> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let filter = picker.input.read(cx).value().to_lowercase();
        self.user_labels
            .iter()
            .filter(|label| label.name.to_lowercase().contains(filter.trim()))
            .collect()
    }

    /// The typed name, when no label has it. Its row comes after the labels.
    pub(super) fn picker_new(&self, cx: &App) -> Option<String> {
        let picker = self.picker.as_ref()?;
        let name = picker.input.read(cx).value().trim().to_string();
        let taken = self.user_labels.iter().any(|l| l.name.eq_ignore_ascii_case(&name));
        (!name.is_empty() && !taken).then_some(name)
    }

    /// Create the label of the typed name and add it to the threads of the picker. A
    /// name that Gmail or Fax cannot take shows its reason in the status line.
    fn create_from_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(name), Some(picker)) = (self.picker_new(cx), &self.picker) else {
            return;
        };
        let apply = match &picker.thread {
            Some(thread) => Apply::Thread(thread.clone()),
            None => Apply::Selection,
        };
        match label_edit::check_name(&name, &self.user_labels, None) {
            Ok(name) => {
                self.close_labels(window, cx);
                self.create_label(name, None, Some(apply), window, cx);
            }
            Err(reason) => self.set_status(reason, cx),
        }
    }

    fn toggle_label(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.picker.as_ref().map(|picker| picker.thread.clone()) else {
            return;
        };
        let Some(thread) = thread else {
            self.bulk_act(Kind::Label(id), window, cx);
            // Without the label, the threads can leave the list of the label view.
            if self.selection.is_empty() {
                self.close_labels(window, cx);
            }
            return;
        };
        self.act(&thread, Kind::Label(id), window, cx);
        // Without the label, the thread can leave the list of the label view.
        if !self.threads.iter().any(|t| t.id == thread) {
            self.close_labels(window, cx);
        }
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.picker_labels(cx).len() + usize::from(self.picker_new(cx).is_some());
        if let Some(picker) = &mut self.picker
            && count > 0
        {
            picker.highlight = picker.highlight.saturating_add_signed(delta).min(count - 1);
            cx.notify();
        }
    }

    /// A dialog in the style of the Vendure command palette. The web view is hidden while
    /// it shows, because GPUI cannot draw above it.
    pub(super) fn render_labels(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let picker = self.picker.as_ref()?;
        let threads = match &picker.thread {
            Some(id) => vec![self.threads.iter().find(|t| &t.id == id)?],
            None => self.selected_threads(),
        };
        let labels = self.picker_labels(cx);
        let new = self.picker_new(cx).map(|name| {
            div()
                .id("pick-create")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(picker.highlight == labels.len(), |row| row.bg(p.selected))
                .hover(|style| style.bg(p.hover))
                .on_click(cx.listener(|this, _, window, cx| this.create_from_picker(window, cx)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_center()
                        .size(px(16.))
                        .child(icon("plus", p.text_tertiary)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_secondary)
                        .child(format!("Create label “{name}”")),
                )
                .test_support()
        });
        let rows = labels.iter().enumerate().map(|(index, label)| {
            let id = label.id.clone();
            let with = threads.iter().filter(|t| t.has_label(&label.id)).count();
            let checked = with > 0 && with == threads.len();
            let mixed = with > 0 && !checked;
            div()
                .id(SharedString::from(format!("pick-{}", label.id)))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(index == picker.highlight, |row| row.bg(p.selected))
                .hover(|style| style.bg(p.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_label(id.clone(), window, cx)
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(16.))
                        .rounded(px(4.))
                        .border_1()
                        .map(|check| {
                            if checked || mixed {
                                let mark = if checked { "check" } else { "minus" };
                                check
                                    .border_color(p.primary)
                                    .bg(p.primary)
                                    .child(icon(mark, p.primary_text).size(px(12.)))
                            } else {
                                check.border_color(p.control_border)
                            }
                        }),
                )
                .child(dot(label_color(label, p)))
                .child(div().flex_1().min_w_0().truncate().child(label.name.clone()))
                .test_support()
        });
        let list = div()
            .id("label-list")
            .flex()
            .flex_col()
            .py(px(4.))
            .max_h(ROW_HEIGHT * ROWS + px(8.))
            .overflow_y_scroll()
            .children(rows)
            .when(labels.is_empty() && new.is_none(), |list| {
                list.child(
                    div()
                        .h(ROW_HEIGHT)
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .text_color(p.text_tertiary)
                        .child("No labels"),
                )
            })
            .children(new);
        let dialog = div()
            .id("labels")
            .flex()
            .flex_col()
            .w(px(440.))
            .h_auto()
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_highlight(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_highlight(1, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("tag", p.text_tertiary))
                    .child(
                        div().flex_1().child(
                            Input::new(&picker.input)
                                .appearance(false)
                                .px_0()
                                .text_size(theme::TEXT_REGULAR),
                        ),
                    ),
            )
            .child(list);
        Some(
            div()
                .id("labels-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_labels(window, cx)))
                .child(dialog),
        )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::ui::test_support::{inbox, open, press};

    #[gpui_kit::test]
    fn the_label_picker_toggles_a_label(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "l");
        cx.update_window(window, |_, window, cx| {
            window.input("tra", cx);
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("pick-L2")).is_some());
            assert!(window.try_find(SharedString::from("pick-L1")).is_none());
        })
        .unwrap();
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.threads[0].has_label("L2"));
            assert!(fax.picker.is_some(), "the picker stays open");
        });
        press(cx, window, "enter");
        assert!(cx.read(|cx| !fax.read(cx).threads[0].has_label("L2")));
        press(cx, window, "escape");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.picker.is_none());
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Travel removed");
        });
        // The root has the focus again, so keys work.
        press(cx, window, "s");
        assert!(cx.read(|cx| fax.read(cx).threads[0].starred()));
    }
}
