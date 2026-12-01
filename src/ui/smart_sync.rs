//! Sync of smart filters in the app (`⇧Y`): the dialog, the review of a change
//! from another Mac, the unclear state and "Turn off sync". See `crate::smart_sync`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::smart::overlay;
use super::{Fax, icon, primary_button};
use crate::smart_sync::{
    self, Candidate, Change, GmailBox, LABEL, MEMORY_LABEL, Mailbox, MemoryBox, Outcome, Shared,
    SharedActions, Side, SyncState, TurnOff,
};
use crate::theme::{self, Palette};

/// What the sync dialog shows.
pub(super) enum SyncView {
    Main,
    Review {
        candidate: Candidate,
        choices: HashMap<u32, Side>,
    },
    Unclear,
    /// The plan of "Turn off sync", with the time of each record in it. `None`
    /// while it loads.
    TurnOff(Option<(TurnOff, Vec<Option<i64>>)>),
}

#[derive(Default)]
pub(super) struct SyncPanel {
    pub(super) state: SyncState,
    /// A review or an unclear state that waits for the user.
    pub(super) found: Option<Outcome>,
    pub(super) view: Option<SyncView>,
    busy: bool,
    again: bool,
    /// The first step of the session ran.
    started: bool,
    /// The time of the last step without a question, such as `14:02`.
    last: Option<String>,
    /// The id of the label of the records, once known.
    label: Arc<Mutex<Option<String>>>,
    /// Demo mode and the tests: the records in memory.
    memory: Option<Arc<MemoryBox>>,
}

type Work<T> = Box<dyn FnOnce(&dyn Mailbox, &mut SyncState) -> Result<T> + Send>;
type Done<T> = Box<dyn FnOnce(&mut Fax, Result<T>, &mut Context<Fax>)>;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The time of a record, such as `30 Nov, 14:02`.
fn when(time: i64) -> String {
    chrono::DateTime::from_timestamp(time, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%-d %b, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

impl Fax {
    /// The records: in memory in demo mode and the tests, else in Gmail. Gmail needs
    /// the address of the user, which the first load of the labels gives.
    fn sync_mailbox(&mut self) -> Option<Arc<dyn Mailbox + Send + Sync>> {
        if self.config.is_err() {
            let memory = self.smart.sync.memory.get_or_insert_with(Default::default);
            return Some(memory.clone());
        }
        let gmail = self.gmail.clone().filter(|_| !self.me.is_empty())?;
        let label = self.smart.sync.label.clone();
        if label.lock().unwrap().is_none() {
            *label.lock().unwrap() = self.labels.get(LABEL).cloned();
        }
        Some(Arc::new(GmailBox {
            gmail,
            me: self.me.clone(),
            label,
        }))
    }

    /// Run `work` on the records in the background, then `done`. Demo mode runs it
    /// at once, so that a scene shows the result.
    fn run_sync<T: Send + 'static>(
        &mut self,
        work: Work<T>,
        done: Done<T>,
        cx: &mut Context<Self>,
    ) {
        if self.smart.sync.busy {
            return;
        }
        let Some(mailbox) = self.sync_mailbox() else {
            return;
        };
        let mut state = self.smart.sync.state.clone();
        self.smart.sync.busy = true;
        if self.config.is_err() {
            let result = work(mailbox.as_ref(), &mut state);
            return self.sync_done(state, result, done, cx);
        }
        let session = self.gmail.clone();
        cx.spawn(async move |this, cx| {
            let (state, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = work(mailbox.as_ref(), &mut state);
                    (state, result)
                })
                .await;
            this.update(cx, |this, cx| {
                let current = match (&this.gmail, &session) {
                    (Some(now), Some(then)) => Arc::ptr_eq(now, then),
                    _ => false,
                };
                if current {
                    this.sync_done(state, result, done, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Why a restart for an update must wait: a sync step that runs writes a
    /// record before it saves the state, and the editor holds changes that are
    /// not saved.
    pub(super) fn smart_blocks_restart(&self) -> Option<&'static str> {
        if self.smart.sync.busy {
            return Some("Wait until the smart filters are synced, then restart");
        }
        self.smart
            .editor
            .is_some()
            .then_some("Save or close the smart filter first, then restart")
    }

    fn sync_done<T>(
        &mut self,
        state: SyncState,
        result: Result<T>,
        done: Done<T>,
        cx: &mut Context<Self>,
    ) {
        self.smart.sync.busy = false;
        self.smart.sync.state = state;
        self.smart.sync.state.save();
        done(self, result, cx);
        if std::mem::take(&mut self.smart.sync.again) {
            self.sync_smart(cx);
        }
        cx.notify();
    }

    /// One step of the sync, when it is on: read the records, and write the local
    /// filters when this Mac has the head. A change from another Mac waits for
    /// the user.
    pub(super) fn sync_smart(&mut self, cx: &mut Context<Self>) {
        if !self.smart.sync.state.on {
            return;
        }
        if self.smart.sync.busy {
            self.smart.sync.again = true;
            return;
        }
        let here = smart_sync::shared(&self.smart.store.filters);
        let time = now();
        self.run_sync(
            Box::new(move |mailbox, state| smart_sync::step(mailbox, state, here, time)),
            Box::new(|this, result, cx| match result {
                Ok(Outcome::Off) => {}
                Ok(Outcome::Synced) => {
                    this.smart.sync.found = None;
                    this.smart.sync.last = Some(chrono::Local::now().format("%H:%M").to_string());
                }
                Ok(outcome) => this.smart.sync.found = Some(outcome),
                Err(error) => this.set_status(format!("Smart filters not synced: {error}"), cx),
            }),
            cx,
        );
    }

    /// The first step of a session, after the address of the user is known.
    pub(super) fn start_sync(&mut self, cx: &mut Context<Self>) {
        if !self.smart.sync.started && !self.me.is_empty() {
            self.smart.sync.started = true;
            self.sync_smart(cx);
        }
    }

    pub(super) fn open_sync(&mut self, cx: &mut Context<Self>) {
        self.smart.sync.view = Some(SyncView::Main);
        self.sync_smart(cx);
        cx.notify();
    }

    pub(super) fn close_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.smart.sync.view = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// `Esc`: back to the first page of the dialog, then close it.
    pub(super) fn escape_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.smart.sync.view {
            Some(SyncView::Main) | None => self.close_sync(window, cx),
            Some(_) => {
                self.smart.sync.view = Some(SyncView::Main);
                cx.notify();
            }
        }
    }

    fn turn_on_sync(&mut self, cx: &mut Context<Self>) {
        self.smart.sync.state.on = true;
        self.smart.sync.state.save();
        self.sync_smart(cx);
        cx.notify();
    }

    /// Show the change that waits, or the records of the unclear state.
    fn review_sync(&mut self, cx: &mut Context<Self>) {
        self.smart.sync.view = match &self.smart.sync.found {
            Some(Outcome::Review(candidate)) => Some(SyncView::Review {
                candidate: candidate.clone(),
                choices: HashMap::new(),
            }),
            Some(Outcome::Unclear { .. }) => Some(SyncView::Unclear),
            _ => return,
        };
        cx.notify();
    }

    fn review_candidate(&mut self, candidate: Candidate, cx: &mut Context<Self>) {
        self.smart.sync.view = Some(SyncView::Review {
            candidate,
            choices: HashMap::new(),
        });
        cx.notify();
    }

    fn choose(&mut self, id: u32, side: Side, cx: &mut Context<Self>) {
        if let Some(SyncView::Review { choices, .. }) = &mut self.smart.sync.view {
            choices.insert(id, side);
            cx.notify();
        }
    }

    /// The changes of the record in review, against the filters of this Mac.
    fn sync_changes(&self, candidate: &Candidate) -> Vec<Change> {
        let here = smart_sync::shared(&self.smart.store.filters);
        smart_sync::changes(
            &self.smart.sync.state.base,
            &here,
            &candidate.record.filters,
        )
    }

    /// Accept the record in review. Its changes become active on this Mac, except
    /// hiding actions, which wait for the editor.
    fn accept_sync(&mut self, cx: &mut Context<Self>) {
        let Some(SyncView::Review { candidate, choices }) = &self.smart.sync.view else {
            return;
        };
        let (candidate, choices) = (candidate.clone(), choices.clone());
        let here = smart_sync::shared(&self.smart.store.filters);
        let base = &self.smart.sync.state.base;
        if smart_sync::merge(base, &here, &candidate.record.filters, &choices).is_none() {
            return;
        }
        let time = now();
        self.run_sync(
            Box::new(move |mailbox, state| {
                smart_sync::accept(mailbox, state, &here, &candidate, &choices, time)
            }),
            Box::new(|this, result, cx| match result {
                Ok(merged) => {
                    this.smart.store.filters =
                        smart_sync::apply(&this.smart.store.filters, &merged);
                    this.smart.sync.found = None;
                    this.smart.sync.view = Some(SyncView::Main);
                    this.set_status("Smart filters of the other Mac accepted", cx);
                    this.smart_changed(cx);
                }
                Err(error) => this.set_status(format!("Not accepted: {error}"), cx),
            }),
            cx,
        );
    }

    /// Decline a record, or a message with the label that is not a record. Fax does
    /// not read it again and does not trash it.
    fn decline_sync(&mut self, message: String, cx: &mut Context<Self>) {
        smart_sync::decline(&mut self.smart.sync.state, &message);
        self.smart.sync.state.save();
        self.smart.sync.found = None;
        self.smart.sync.view = Some(SyncView::Main);
        self.sync_smart(cx);
        cx.notify();
    }

    /// Find the records that "Turn off sync" trashes, and show them before it does.
    fn ask_turn_off(&mut self, cx: &mut Context<Self>) {
        if !self.smart.sync.state.on {
            return;
        }
        self.smart.sync.view = Some(SyncView::TurnOff(None));
        self.run_sync(
            Box::new(|mailbox, state| {
                let plan = smart_sync::turn_off_plan(mailbox, state)?;
                let times = plan
                    .trash
                    .iter()
                    .map(|id| {
                        let stored = mailbox.get(id).ok()?;
                        smart_sync::parse(&stored.body)
                            .ok()
                            .map(|(record, _)| record.time)
                    })
                    .collect();
                Ok((plan, times))
            }),
            Box::new(|this, result, cx| match result {
                Ok(plan) => this.smart.sync.view = Some(SyncView::TurnOff(Some(plan))),
                Err(error) => {
                    this.smart.sync.view = Some(SyncView::Main);
                    this.set_status(format!("Sync not turned off: {error}"), cx);
                }
            }),
            cx,
        );
        cx.notify();
    }

    fn turn_off_sync(&mut self, cx: &mut Context<Self>) {
        let Some(SyncView::TurnOff(Some((plan, _)))) = &self.smart.sync.view else {
            return;
        };
        let plan = plan.clone();
        self.run_sync(
            Box::new(move |mailbox, state| smart_sync::turn_off(mailbox, state, &plan)),
            Box::new(|this, result, cx| match result {
                Ok(()) => {
                    this.smart.sync.found = None;
                    this.smart.sync.last = None;
                    this.smart.sync.view = Some(SyncView::Main);
                    this.set_status("Sync is off. The smart filters stay on this Mac.", cx);
                }
                Err(error) => this.set_status(format!("Sync not turned off: {error}"), cx),
            }),
            cx,
        );
    }

    /// Keys while the dialog shows: Enter does the main action, `d` declines the
    /// change in review, and `t` turns sync off.
    pub(super) fn sync_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match (&self.smart.sync.view, key) {
            (Some(SyncView::Main), "enter") if !self.smart.sync.state.on => self.turn_on_sync(cx),
            (Some(SyncView::Main), "enter") => self.review_sync(cx),
            (Some(SyncView::Main), "t") => self.ask_turn_off(cx),
            (Some(SyncView::Review { .. }), "enter") => self.accept_sync(cx),
            (Some(SyncView::Review { candidate, .. }), "d") => {
                let message = candidate.message.clone();
                self.decline_sync(message, cx);
            }
            (Some(SyncView::Unclear), "enter") => {
                if let Some(candidate) = self.unclear_candidates().into_iter().next() {
                    self.review_candidate(candidate, cx);
                }
            }
            (Some(SyncView::TurnOff(Some(_))), "enter") => self.turn_off_sync(cx),
            _ => {}
        }
    }

    /// The records of the unclear state, without the record that this Mac knows.
    fn unclear_candidates(&self) -> Vec<Candidate> {
        let Some(Outcome::Unclear { candidates, .. }) = &self.smart.sync.found else {
            return Vec::new();
        };
        let known = self.smart.sync.state.known.as_ref();
        candidates
            .iter()
            .filter(|c| known.is_none_or(|k| k.id != c.record.id))
            .cloned()
            .collect()
    }

    // ---- demo ----

    /// Demo mode: sync on, with the records of another Mac. `kind` is `on` (in
    /// sync), `remote` (a change waits), `conflict` (this Mac changed the same
    /// filter) or `fork` (two heads).
    pub(super) fn demo_sync(&mut self, kind: &str, cx: &mut Context<Self>) {
        let memory = Arc::new(MemoryBox::default());
        self.smart.sync.memory = Some(memory.clone());
        self.smart.sync.state.on = true;
        self.sync_smart(cx);
        let Some(known) = self.smart.sync.state.known.clone().filter(|_| kind != "on") else {
            return;
        };
        let mut there = smart_sync::shared(&self.smart.store.filters);
        if let Some(trips) = there.first_mut() {
            trips.description = "Bookings, flights, hotels and check-in for my trips.".into();
        }
        there.push(Shared {
            id: 7,
            name: "Receipts".into(),
            description: "Receipts and invoices from shops and cafés.".into(),
            examples: Vec::new(),
            actions: SharedActions {
                skip_inbox: true,
                ..SharedActions::default()
            },
            mode: crate::smart::Mode::On,
        });
        if kind == "conflict"
            && let Some(trips) = self.smart.store.filters.first_mut()
        {
            trips.set_text("Trips", "Flights and trains for my trips.");
        }
        let time = now() - 600;
        let record = smart_sync::new_record(std::slice::from_ref(&known), time, there.clone());
        if let Ok((text, _)) = smart_sync::body(&record) {
            memory.put(&[MEMORY_LABEL], &text);
        }
        if kind == "fork" {
            there.truncate(1);
            let other = smart_sync::new_record(&[known], time + 60, there);
            if let Ok((text, _)) = smart_sync::body(&other) {
                memory.put(&[MEMORY_LABEL], &text);
            }
        }
        self.sync_smart(cx);
    }

    // ---- render ----

    /// The line in the sidebar when a change of the sync waits.
    pub(super) fn render_sync_notice(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = match self.smart.sync.found.as_ref()? {
            Outcome::Review(_) => "A sync change waits.",
            Outcome::Unclear { .. } => "Sync needs you.",
            _ => return None,
        };
        Some(
            div()
                .id("smart-sync-notice")
                .flex()
                .gap_1()
                .px_2()
                .pb_1()
                .cursor_pointer()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(text)
                .child(
                    div()
                        .text_color(p.text_secondary)
                        .hover(|style| style.text_color(p.text))
                        .child("Review"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_sync(cx);
                    this.review_sync(cx);
                }))
                .into_any_element(),
        )
    }

    /// A filter in plain words: its description, then mode and actions.
    fn describe(&self, filter: &Shared) -> (String, String) {
        let mut parts = vec![match filter.mode {
            crate::smart::Mode::On => "On".to_string(),
            crate::smart::Mode::Preview => "Preview".to_string(),
            crate::smart::Mode::Off => "Off".to_string(),
        }];
        if let Some(label) = &filter.actions.label {
            let name = self
                .label(label)
                .map_or("a label that is not here", |l| l.name.as_str());
            parts.push(format!("label {name}"));
        }
        for (on, text) in [
            (filter.actions.star, "star"),
            (filter.actions.skip_inbox, "skip the inbox"),
            (filter.actions.mark_read, "mark as read"),
        ] {
            if on {
                parts.push(text.into());
            }
        }
        parts.push(match filter.examples.len() {
            1 => "1 example".to_string(),
            count => format!("{count} examples"),
        });
        (filter.description.clone(), parts.join(" · "))
    }

    fn render_version(&self, title: &'static str, filter: Option<&Shared>, p: Palette) -> Div {
        let body = match filter {
            None => div().text_color(p.text_tertiary).child("No filter"),
            Some(filter) => {
                let (description, details) = self.describe(filter);
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(theme::WEIGHT_MEDIUM)
                            .child(filter.name.clone()),
                    )
                    .child(div().text_color(p.text_secondary).child(description))
                    .child(
                        div()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(details),
                    )
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(title),
            )
            .child(body)
    }

    fn choice_chip(
        &self,
        id: SharedString,
        text: &'static str,
        on: bool,
        p: Palette,
    ) -> Stateful<Div> {
        div()
            .id(id)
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
            .child(text)
    }

    fn text_button(&self, id: &'static str, text: &'static str, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .h_7()
            .px_3()
            .rounded(theme::RADIUS_6)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .child(text)
    }

    fn render_sync_main(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let sync = &self.smart.sync;
        let explain = format!(
            "Sync puts your smart filters into one message in your Gmail account, so that \
             Fax on your other Macs can use them. The message has the label “{LABEL}”, and \
             it is not in the inbox. It holds the names, descriptions, example ids and \
             actions of the filters, and no mail text. Each other Mac shows each change for \
             your review before it uses it."
        );
        let mut page = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_color(p.text_secondary).child(explain));
        if !sync.state.on {
            return page.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        primary_button("smart-sync-on", "Turn on sync", p)
                            .on_click(cx.listener(|this, _, _, cx| this.turn_on_sync(cx))),
                    )
                    .child(kbd("↵", p)),
            );
        }
        let status = match (&sync.found, &sync.last) {
            (Some(Outcome::Review(candidate)), _) => format!(
                "A change from another Mac, from {}, waits for your review.",
                when(candidate.record.time)
            ),
            (Some(Outcome::Unclear { .. }), _) => {
                "Fax found sync messages that do not form one line of changes, or a message \
                 that it cannot read. It changed nothing, trashed nothing and wrote nothing."
                    .to_string()
            }
            _ if sync.busy => "On. Fax reads the sync message…".to_string(),
            (_, Some(last)) => format!("On. In sync at {last}."),
            _ => "On.".to_string(),
        };
        let waiting = sync.found.is_some();
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(
                    if waiting {
                        "cloud-alert"
                    } else {
                        "cloud-check"
                    },
                    p.text_tertiary,
                ))
                .child(div().flex_1().child(status)),
        );
        page.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    self.text_button("smart-sync-off", "Turn off sync…", p)
                        .on_click(cx.listener(|this, _, _, cx| this.ask_turn_off(cx))),
                )
                .child(kbd("T", p))
                .child(div().flex_1())
                .when(waiting, |row| {
                    row.child(
                        primary_button("smart-sync-review", "Review", p)
                            .on_click(cx.listener(|this, _, _, cx| this.review_sync(cx))),
                    )
                    .child(kbd("↵", p))
                }),
        )
    }

    fn render_sync_review(
        &self,
        candidate: &Candidate,
        choices: &HashMap<u32, Side>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let changes = self.sync_changes(candidate);
        let ready = changes
            .iter()
            .all(|c| !c.conflict || choices.contains_key(&c.id));
        let rows = changes.into_iter().map(|change| {
            let kind = match (&change.here, &change.there) {
                (None, Some(_)) => "Added on the other Mac",
                (Some(_), None) => "Removed on the other Mac",
                _ if change.conflict => "Changed on both Macs. Choose one.",
                _ => "Changed on the other Mac",
            };
            let hides = change.there.as_ref().is_some_and(Shared::hides);
            let id = change.id;
            div()
                .flex()
                .flex_col()
                .gap_2()
                .py(px(10.))
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .text_color(p.text_secondary)
                        .child(kind),
                )
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(self.render_version("This Mac", change.here.as_ref(), p))
                        .child(self.render_version("Other Mac", change.there.as_ref(), p)),
                )
                .when(change.conflict, |row| {
                    let chosen = choices.get(&id).copied();
                    row.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                self.choice_chip(
                                    format!("smart-sync-here-{id}").into(),
                                    "Keep this Mac's",
                                    chosen == Some(Side::Here),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.choose(id, Side::Here, cx),
                                )),
                            )
                            .child(
                                self.choice_chip(
                                    format!("smart-sync-there-{id}").into(),
                                    "Use the other Mac's",
                                    chosen == Some(Side::There),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.choose(id, Side::There, cx),
                                )),
                            ),
                    )
                })
                .when(hides, |row| {
                    row.child(
                        div()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(
                                "Skip the inbox and mark as read stay off on this Mac until you \
                                 save the filter in its editor here.",
                            ),
                    )
                })
        });
        let message = candidate.message.clone();
        div()
            .flex()
            .flex_col()
            .child(div().text_color(p.text_secondary).pb_2().child(format!(
                "A change from another Mac, from {}. Nothing of it runs here before you accept it.",
                when(candidate.record.time)
            )))
            .child(
                div()
                    .id("smart-sync-changes")
                    .flex()
                    .flex_col()
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        self.text_button("smart-sync-decline", "Decline", p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.decline_sync(message.clone(), cx)
                            })),
                    )
                    .child(kbd("D", p))
                    .child(div().flex_1())
                    .child(
                        primary_button("smart-sync-accept", "Accept", p)
                            .when(!ready, |button| button.opacity(0.5).cursor_default())
                            .on_click(cx.listener(|this, _, _, cx| this.accept_sync(cx))),
                    )
                    .child(kbd("↵", p)),
            )
    }

    fn render_sync_unclear(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let broken = match &self.smart.sync.found {
            Some(Outcome::Unclear { broken, .. }) => broken.clone(),
            _ => Vec::new(),
        };
        let row = |id: SharedString, text: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .py(px(8.))
                .border_t_1()
                .border_color(p.border)
                .child(div().flex_1().min_w_0().child(text))
        };
        let records = self
            .unclear_candidates()
            .into_iter()
            .enumerate()
            .map(|(index, c)| {
                let count = match c.record.filters.len() {
                    1 => "1 filter".to_string(),
                    count => format!("{count} filters"),
                };
                let text = format!("Sync message of {}, with {count}", when(c.record.time));
                row(format!("smart-sync-record-{index}").into(), text).child(
                    self.text_button_owned(format!("smart-sync-open-{index}"), "Review", p)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.review_candidate(c.clone(), cx)),
                        ),
                )
            });
        let mails = broken.into_iter().enumerate().map(|(index, message)| {
            row(
                format!("smart-sync-broken-{index}").into(),
                "A message with the label that is not a sync message of Fax".into(),
            )
            .child(
                self.text_button_owned(format!("smart-sync-ignore-{index}"), "Ignore", p)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.decline_sync(message.clone(), cx)),
                    ),
            )
        });
        div()
            .flex()
            .flex_col()
            .child(div().text_color(p.text_secondary).pb_2().child(
                "Review each message, then accept or decline it. Fax trashes none of them. \
                 A message that you ignore stays in Gmail.",
            ))
            .children(records)
            .children(mails)
    }

    fn text_button_owned(&self, id: String, text: &'static str, p: Palette) -> Stateful<Div> {
        div()
            .id(SharedString::from(id))
            .flex()
            .flex_none()
            .items_center()
            .h_7()
            .px_3()
            .rounded(theme::RADIUS_6)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .child(text)
    }

    fn render_sync_turn_off(
        &self,
        plan: Option<&(TurnOff, Vec<Option<i64>>)>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some((plan, times)) = plan else {
            return div()
                .text_color(p.text_tertiary)
                .child("Fax looks for the sync messages of this Mac…");
        };
        let items = times.iter().map(|time| {
            let text = match time {
                Some(time) => format!("• Sync message of {}", when(*time)),
                None => "• A sync message of this Mac".to_string(),
            };
            div().child(text)
        });
        let label = if plan.delete_label {
            format!("Then Fax deletes the label “{LABEL}”, because no other message has it.")
        } else {
            format!("The label “{LABEL}” stays, because other messages have it.")
        };
        let what = if plan.trash.is_empty() {
            "No sync message of this Mac is in Gmail now.".to_string()
        } else {
            format!(
                "Fax moves {} to the Trash of Gmail. Gmail deletes it from there after 30 days.",
                if plan.trash.len() == 1 {
                    "this message"
                } else {
                    "these messages"
                }
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(what)
            .children(items)
            .child(div().text_color(p.text_secondary).child(label))
            .child(
                div()
                    .text_color(p.text_secondary)
                    .child("The smart filters stay on this Mac."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_2()
                    .child(div().flex_1())
                    .child(kbd("Esc", p))
                    .child(div().text_color(p.text_tertiary).mr_2().child("Cancel"))
                    .child(
                        primary_button("smart-sync-off-confirm", "Trash and turn off", p)
                            .on_click(cx.listener(|this, _, _, cx| this.turn_off_sync(cx))),
                    )
                    .child(kbd("↵", p)),
            )
    }

    pub(super) fn render_sync(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let view = self.smart.sync.view.as_ref()?;
        let (title, body) = match view {
            SyncView::Main => ("Sync smart filters", self.render_sync_main(p, cx)),
            SyncView::Review { candidate, choices } => (
                "Review a change",
                self.render_sync_review(candidate, choices, p, cx),
            ),
            SyncView::Unclear => ("Sync messages to review", self.render_sync_unclear(p, cx)),
            SyncView::TurnOff(plan) => (
                "Turn off sync",
                self.render_sync_turn_off(plan.as_ref(), p, cx),
            ),
        };
        let dialog = div()
            .id("smart-sync")
            .flex()
            .flex_col()
            .gap_3()
            .w(px(600.))
            .p_5()
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("cloud", p.text_tertiary))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .child(title),
                    )
                    .child(kbd("Esc", p)),
            )
            .child(body);
        Some(
            overlay("smart-sync-overlay", p, cx, |this, window, cx| {
                this.close_sync(window, cx)
            })
            .child(dialog),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use crate::ui::View;
    use crate::ui::test_support::{inbox, press};
    use gpui_kit::AppContext as _;

    #[gpui_kit::test]
    fn a_sync_that_runs_or_an_open_editor_blocks_the_restart(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        let restart = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                fax.update(cx, |fax, cx| {
                    fax.update_key(cx);
                    fax.status.to_string()
                })
            })
        };
        let filter = cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.fixture = Some(Vec::new());
                fax.demo_update("installed", cx);
                fax.demo_smart_filters(cx);
                fax.smart.store.filters[0].id
            })
        });
        // A sync step writes a record, then saves the state. A restart between
        // the two leaves a record that this Mac does not know as its own.
        cx.update(|cx| fax.update(cx, |fax, _| fax.smart.sync.busy = true));
        assert_eq!(restart(cx), "Wait until the smart filters are synced, then restart");
        cx.update(|cx| fax.update(cx, |fax, _| fax.smart.sync.busy = false));

        // The editor holds changes that are not saved.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Smart(filter), cx)));
        press(cx, window, "shift-m");
        assert!(cx.read(|cx| fax.read(cx).smart.editor.is_some()));
        assert_eq!(restart(cx), "Save or close the smart filter first, then restart");
        press(cx, window, "escape");
        assert_eq!(restart(cx), "Demo mode does not restart");
    }

    #[gpui_kit::test]
    fn a_sync_change_waits_for_review_and_its_hiding_actions_wait_for_the_editor(
        cx: &mut TestAppContext,
    ) {
        use crate::smart::{Act, decide};
        use crate::smart_sync::Outcome;
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_smart_filters(cx);
                fax.demo_sync("remote", cx);
            })
        });
        // The change of the other Mac is not active before the user accepts it.
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(matches!(fax.smart.sync.found, Some(Outcome::Review(_))));
            assert!(fax.smart.store.get(7).is_none());
        });
        press(cx, window, "shift-y");
        press(cx, window, "enter");
        assert!(cx.read(|cx| matches!(
            fax.read(cx).smart.sync.view,
            Some(crate::ui::smart_sync::SyncView::Review { .. })
        )));
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.smart.sync.found.is_none());
            let receipts = fax.smart.store.get(7).unwrap();
            assert!(receipts.unconfirmed);
            // Its skip of the inbox waits for the editor on this Mac.
            assert_eq!(decide(receipts, Some(0.99), true), [Act::Show]);
        });
        press(cx, window, "escape");
        assert!(cx.read(|cx| fax.read(cx).smart.sync.view.is_none()));
        cx.update(|cx| fax.update(cx, |fax, cx| fax.set_view(View::Smart(7), cx)));
        press(cx, window, "shift-m");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.save_editor(window, cx))
        })
        .unwrap();
        cx.read(|cx| {
            let receipts = fax.read(cx).smart.store.get(7).unwrap();
            assert!(!receipts.unconfirmed);
            assert_eq!(
                decide(receipts, Some(0.99), true),
                [Act::Show, Act::SkipInbox]
            );
        });
    }

    #[gpui_kit::test]
    fn a_concurrent_edit_needs_a_choice_and_a_decline_changes_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.demo_smart_filters(cx);
                fax.demo_sync("conflict", cx);
            })
        });
        let before = cx.read(|cx| fax.read(cx).smart.store.filters.clone());
        press(cx, window, "shift-y");
        press(cx, window, "enter");
        // Without a choice for "Trips", Enter accepts nothing.
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(matches!(
                fax.smart.sync.view,
                Some(crate::ui::smart_sync::SyncView::Review { .. })
            ));
            assert_eq!(fax.smart.store.filters, before);
        });
        press(cx, window, "d");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.smart.store.filters, before);
            assert!(fax.smart.sync.found.is_none());
            assert_eq!(fax.smart.sync.state.declined.len(), 1);
        });
    }
}
