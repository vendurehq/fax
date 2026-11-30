//! The action log of smart filters in the app (`⇧H`): each change that a filter
//! made in Gmail, newest first, with Undo. See `crate::smart_log`.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::smart::overlay;
use super::{Change, Fax, View, icon, short_date};
use crate::smart::{Act, undo};
use crate::smart_log::Entry;
use crate::theme::{self, Palette};

const ROW_HEIGHT: Pixels = px(52.);

impl Fax {
    /// Write the acts that the filters did on a thread to the log. A thread that
    /// left the inbox leaves an inbox view, except the open thread.
    pub(super) fn log_acts(&mut self, thread: &str, done: &[(u32, Vec<Act>)]) {
        let time = chrono::Utc::now().timestamp();
        for (filter, acts) in done.iter().filter(|(_, acts)| !acts.is_empty()) {
            self.smart.log.add(Entry {
                time,
                filter: *filter,
                thread: thread.to_string(),
                acts: acts.clone(),
                undone: false,
            });
        }
        self.smart.log.save();
        let skipped = done.iter().any(|(_, acts)| acts.contains(&Act::SkipInbox));
        let inbox_view = matches!(
            self.view,
            View::Inbox | View::Action | View::Rest | View::Category(_) | View::Smart(_)
        );
        if skipped && inbox_view && self.selected.as_deref() != Some(thread) {
            self.take_out(thread);
        }
    }

    pub(super) fn open_log(&mut self, cx: &mut Context<Self>) {
        self.smart.log_view = Some(0);
        cx.notify();
    }

    pub(super) fn close_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.smart.log_view = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// `j` and `k` move, Enter undoes the highlighted entry.
    pub(super) fn log_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(highlight) = self.smart.log_view else {
            return;
        };
        let last = self.smart.log.entries.len().saturating_sub(1);
        let highlight = match key {
            "j" | "down" => (highlight + 1).min(last),
            "k" | "up" => highlight.saturating_sub(1),
            "enter" => return self.undo_logged(highlight, cx),
            _ => return,
        };
        self.smart.log_view = Some(highlight);
        cx.notify();
    }

    /// Undo the entry: the labels that it added go, those that it removed come
    /// back. A thread that comes back to the inbox shows there after the next sync.
    pub(super) fn undo_logged(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.smart.log.entries.get_mut(index) else {
            return;
        };
        if entry.undone {
            return;
        }
        entry.undone = true;
        let (thread, (add, remove)) = (entry.thread.clone(), undo(&entry.acts));
        self.smart.log.save();
        // Demo mode keeps the change in the local data, as an action does.
        if self.config.is_err() {
            self.changed(&thread, &Change { add, remove });
        } else {
            self.modify(&thread, add, remove, cx);
        }
        cx.notify();
    }

    /// The words for the acts of an entry, such as "Skipped the inbox, marked as read".
    fn log_text(&self, acts: &[Act]) -> String {
        let words: Vec<String> = acts
            .iter()
            .map(|act| match act {
                Act::Label(id) => {
                    let name = self.label(id).map_or("a label", |l| l.name.as_str());
                    format!("added the label {name}")
                }
                Act::Star => "starred".into(),
                Act::SkipInbox => "skipped the inbox".into(),
                Act::MarkRead => "marked as read".into(),
                Act::Show => String::new(),
            })
            .filter(|w| !w.is_empty())
            .collect();
        let text = words.join(", ");
        let mut chars = text.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    }

    pub(super) fn render_log(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let highlight = self.smart.log_view?;
        let all = self.threads.iter().chain(self.store.values().map(|s| &s.thread));
        let subjects: std::collections::HashMap<&str, &str> =
            all.map(|t| (t.id.as_str(), t.last().subject.as_str())).collect();
        let rows = self.smart.log.entries.iter().enumerate().map(|(index, entry)| {
            let filter = self
                .smart
                .store
                .get(entry.filter)
                .map_or("A deleted filter".to_string(), |f| f.name.clone());
            let subject = subjects
                .get(entry.thread.as_str())
                .map_or("A thread that is not loaded".to_string(), |s| s.to_string());
            let hides = entry.acts.iter().any(Act::hides);
            let action: AnyElement = if entry.undone {
                div()
                    .text_color(p.text_tertiary)
                    .child("Undone")
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("smart-log-undo-{index}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .h_7()
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.undo_logged(index, cx)))
                    .child(icon("undo-2", p.text_secondary))
                    .child("Undo")
                    .into_any_element()
            };
            div()
                .id(SharedString::from(format!("smart-log-{index}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .when(index == highlight, |row| row.bg(p.selected))
                .child(icon(if hides { "eye-off" } else { "sparkles" }, p.text_tertiary))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(subject))
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_secondary)
                                .child(format!("{filter} · {}", self.log_text(&entry.acts))),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(short_date(entry.time * 1000)),
                )
                .child(action)
        });
        let empty = self.smart.log.entries.is_empty();
        let dialog = div()
            .id("smart-log")
            .flex()
            .flex_col()
            .w(px(560.))
            .max_h(px(520.))
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("list", p.text_tertiary))
                    .child(div().flex_1().child("What smart filters did"))
                    .child(
                        div()
                            .text_color(p.text_tertiary)
                            .text_size(theme::TEXT_MINI)
                            .child("↵ undoes the change"),
                    ),
            )
            .child(
                div()
                    .id("smart-log-rows")
                    .flex()
                    .flex_col()
                    .py(px(4.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_color(p.text_tertiary)
                                .child("No smart filter changed a thread yet."),
                        )
                    }),
            );
        Some(
            overlay("smart-log-overlay", p, cx, |this, window, cx| {
                this.close_log(window, cx)
            })
            .child(dialog),
        )
    }
}
