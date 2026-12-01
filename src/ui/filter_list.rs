//! The Filters dialog (`⇧F`): the Gmail filters of the account in plain words,
//! read only. Gmail applies a filter on its server to each new message, so it
//! works in each client and while Fax is closed. Fax creates a filter only from
//! the smart filter editor (`⌘⇧G`), and deletes none.

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::{Fax, icon};
use crate::filters::Filter;
use crate::theme::{self, Palette};

pub(super) struct FilterList {
    /// `None` while the list loads.
    pub(super) filters: Option<Result<Vec<Filter>, String>>,
    focus: FocusHandle,
}

impl Fax {
    pub(super) fn open_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.picker = None;
        // Demo mode shows the filters of the fixture, and sends nothing.
        let local = self.config.is_err().then(|| Ok(self.demo_filters()));
        let loading = local.is_none();
        self.filter_list = Some(FilterList {
            filters: local,
            focus,
        });
        cx.notify();
        if !loading {
            return;
        }
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.filters() })
                .await;
            this.update(cx, |this, cx| {
                let current = this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session));
                if let Some(list) = this.filter_list.as_mut().filter(|_| current) {
                    list.filters = Some(result.map_err(|error| error.to_string()));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The fixture filters in demo mode, and none in the tests. Then the filters
    /// that Fax made in this session.
    fn demo_filters(&self) -> Vec<Filter> {
        let mut filters = if self.fixture.is_some() {
            crate::demo::filters()
        } else {
            Vec::new()
        };
        filters.extend(self.smart.created.iter().cloned());
        filters
    }

    pub(super) fn close_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_list = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_filters(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let list = self.filter_list.as_ref()?;
        let label = |id: &str| self.label(id).map(|label| label.name.clone());
        let line = |text: &'static str| {
            div()
                .px(px(16.))
                .py(px(12.))
                .text_color(p.text_tertiary)
                .child(text)
        };
        let (count, body) = match &list.filters {
            None => (None, line("Loading filters…").into_any_element()),
            Some(Err(error)) => (
                None,
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_color(p.destructive_text)
                    .child(format!("Filters not loaded: {error}"))
                    .into_any_element(),
            ),
            Some(Ok(filters)) if filters.is_empty() => (Some(0), line("No filters").into_any_element()),
            Some(Ok(filters)) => (
                Some(filters.len()),
                div()
                    .id("filter-rows")
                    .flex()
                    .flex_col()
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .py(px(4.))
                    .children(filters.iter().map(|filter| {
                        div()
                            .id(SharedString::from(format!("filter-{}", filter.id)))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .px(px(16.))
                            .py(px(8.))
                            .child(div().text_color(p.text).child(filter.criteria_text()))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(6.))
                                    .text_color(p.text_tertiary)
                                    .child(
                                        div()
                                            .flex_none()
                                            .pt(px(2.))
                                            .child(icon("arrow-right", p.text_quaternary).size_3()),
                                    )
                                    .child(div().flex_1().child(filter.action_text(&label))),
                            )
                    }))
                    .into_any_element(),
            ),
        };
        let dialog = div()
            .id("filters")
            .flex()
            .flex_col()
            .w(px(520.))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .track_focus(&list.focus)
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
                    .child(icon("funnel", p.text_tertiary))
                    .child(div().flex_1().font_weight(theme::WEIGHT_MEDIUM).child("Filters"))
                    .when_some(count, |header, count| {
                        header.child(div().text_color(p.text_tertiary).child(count.to_string()))
                    }),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(div().flex_1().min_w_0().child(
                        "Gmail applies filters to new mail on its server, also while Fax is closed. \
                         To change them, use Gmail on the web.",
                    ))
                    .child(kbd("Esc", p)),
            );
        Some(
            div()
                .id("filters-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_filters(window, cx)))
                .child(dialog),
        )
    }
}
