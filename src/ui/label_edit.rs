//! Create, rename and delete the user's Gmail labels: the "Labels" part of the
//! sidebar, with its tree of nested names, and the dialogs.
//!
//! A rename and a delete show at once and go back when Gmail refuses them. A
//! create waits for Gmail, because the label has no id before Gmail gives it one.
//! A delete cannot be undone, so its dialog asks first. The `Fax/*` labels of the
//! categories are not in `user_labels`, so these dialogs cannot change them, and
//! no new name can start with `Fax/`.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::{Kind, key_hint};
use super::{Fax, View, dot, icon, icon_button, label_color, primary_button, with_tip};
use crate::gmail::{Gmail, Label, Op, Source};
use crate::theme::{self, Palette};

/// Background and text colors of the Gmail label palette. Gmail accepts only the
/// colors of its palette, and only as a pair.
pub(super) const COLORS: [(&str, &str); 12] = [
    ("#fb4c2f", "#ffffff"),
    ("#ffad47", "#ffffff"),
    ("#fad165", "#000000"),
    ("#16a766", "#ffffff"),
    ("#2da2bb", "#ffffff"),
    ("#4a86e8", "#ffffff"),
    ("#a479e2", "#ffffff"),
    ("#f691b3", "#ffffff"),
    ("#cc3a21", "#ffffff"),
    ("#285bac", "#ffffff"),
    ("#999999", "#ffffff"),
    ("#434343", "#ffffff"),
];

/// Names that Gmail keeps for its own labels, in upper case. Gmail says that the
/// list on its reference page is not complete, so Gmail can refuse other names too.
const RESERVED: [&str; 10] = [
    "INBOX", "SPAM", "TRASH", "UNREAD", "STARRED", "IMPORTANT", "SENT", "DRAFT", "DRAFTS",
    "CHAT",
];

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mode {
    Create,
    /// The id of a user label.
    Rename(String),
    Delete(String),
}

/// The threads that get a new label when Gmail has made it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Apply {
    Thread(String),
    Selection,
    /// The label of the open smart filter editor.
    SmartEditor,
}

pub(super) struct Dialog {
    pub(super) mode: Mode,
    /// The name field. A delete has none.
    input: Option<Entity<InputState>>,
    /// An index into `COLORS`. `None` is no color for a new label, and the color
    /// that the label has for a rename.
    color: Option<usize>,
    pub(super) error: Option<SharedString>,
    /// The name that `error` is about. A change of the name clears the error.
    refused: String,
    /// A create waits for Gmail.
    busy: bool,
    focus: FocusHandle,
    _events: Option<Subscription>,
}

/// The sort key of a label name: its parts in lower case, so that a nested label
/// comes directly after its parent.
pub(super) fn sort_key(name: &str) -> Vec<String> {
    name.split('/').map(str::to_lowercase).collect()
}

/// For each label of the sorted list: its depth in the tree, and the part of its
/// name after its parent. A label whose parent does not exist shows its full name.
pub(super) fn tree(labels: &[Label]) -> Vec<(usize, &str)> {
    let mut depths: HashMap<&str, usize> = HashMap::new();
    labels
        .iter()
        .map(|label| {
            let name = label.name.as_str();
            let parent = name
                .rmatch_indices('/')
                .find_map(|(at, _)| depths.get(&name[..at]).map(|depth| (at, *depth)));
            let (depth, title) = match parent {
                Some((at, depth)) => (depth + 1, &name[at + 1..]),
                None => (0, name),
            };
            depths.insert(name, depth);
            (depth, title)
        })
        .collect()
}

/// The name, without spaces at its ends, or the reason why Gmail or Fax cannot
/// take it. `own` is the id of the label that gets the name, for a rename.
pub(super) fn check_name(name: &str, labels: &[Label], own: Option<&str>) -> Result<String, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.");
    }
    if name.split('/').any(|part| part.trim().is_empty()) {
        return Err("A name cannot start or end with a slash, or have two slashes together.");
    }
    if name.to_lowercase().starts_with("fax/") {
        return Err("Fax keeps its categories under Fax/. Use another name.");
    }
    if RESERVED.contains(&name.to_uppercase().as_str()) || name.starts_with("CATEGORY_") {
        return Err("Gmail keeps this name for its own label.");
    }
    if labels
        .iter()
        .any(|label| label.name.eq_ignore_ascii_case(name) && Some(label.id.as_str()) != own)
    {
        return Err("A label with this name exists.");
    }
    Ok(name.to_string())
}

/// A clear text for an error that Gmail gave for a label.
fn gmail_error(error: &anyhow::Error) -> String {
    let text = error.to_string();
    if text.starts_with("HTTP 409") || text.contains("exists or conflicts") {
        "A label with this name exists in Gmail.".into()
    } else if text.contains("Invalid label name") {
        "Gmail does not accept this name.".into()
    } else {
        text
    }
}

impl Fax {
    fn same_session(&self, session: &Arc<Gmail>) -> bool {
        self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session))
    }

    /// Demo mode and the tests without network change the labels only here.
    fn local_only(&self) -> bool {
        self.config.is_err()
    }

    /// The user label of the open view, for a rename or a delete from the keyboard.
    pub(super) fn view_label(&self) -> Option<String> {
        match &self.view {
            View::Label(id) => self.label(id).map(|label| label.id.clone()),
            _ => None,
        }
    }

    pub(super) fn open_label_dialog(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let current = match &mode {
            Mode::Create => None,
            Mode::Rename(id) | Mode::Delete(id) => Some(self.label(id).cloned()),
        };
        if current.as_ref().is_some_and(Option::is_none) {
            return;
        }
        let current = current.flatten();
        let focus = cx.focus_handle();
        let (input, events) = if matches!(mode, Mode::Delete(_)) {
            focus.focus(window, cx);
            (None, None)
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Label name"));
            if let Some(label) = &current {
                let name = label.name.clone();
                input.update(cx, |input, cx| input.set_value(name, window, cx));
            }
            let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.submit_label_dialog(window, cx),
                    InputEvent::Change => {
                        if let Some(dialog) = &mut this.label_edit
                            && let Some(input) = &dialog.input
                            && *input.read(cx).value() != *dialog.refused
                        {
                            dialog.error = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            (Some(input), Some(events))
        };
        let color = current
            .and_then(|label| label.color)
            .and_then(|color| COLORS.iter().position(|(bg, _)| bg.eq_ignore_ascii_case(&color)));
        self.picker = None;
        self.label_edit = Some(Dialog {
            mode,
            input,
            color,
            error: None,
            refused: String::new(),
            busy: false,
            focus,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn close_label_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.label_edit = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn submit_label_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.label_edit else {
            return;
        };
        if dialog.busy {
            return;
        }
        let color = dialog.color.map(|index| COLORS[index]);
        let name = dialog.input.as_ref().map(|input| input.read(cx).value().to_string());
        match dialog.mode.clone() {
            Mode::Delete(id) => {
                self.close_label_dialog(window, cx);
                self.delete_label(&id, window, cx);
            }
            Mode::Create => {
                match check_name(&name.unwrap_or_default(), &self.user_labels, None) {
                    Ok(name) => self.create_label(name, color, None, window, cx),
                    Err(reason) => self.label_error(reason, cx),
                }
            }
            Mode::Rename(id) => {
                match check_name(&name.unwrap_or_default(), &self.user_labels, Some(&id)) {
                    Ok(name) => {
                        self.close_label_dialog(window, cx);
                        self.rename_label(&id, name, color, cx);
                    }
                    Err(reason) => self.label_error(reason, cx),
                }
            }
        }
    }

    fn label_error(&mut self, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.label_edit {
            dialog.error = Some(reason.into());
            dialog.busy = false;
            dialog.refused = dialog
                .input
                .as_ref()
                .map(|input| input.read(cx).value().to_string())
                .unwrap_or_default();
        }
        cx.notify();
    }

    fn add_label(&mut self, label: Label) {
        self.user_labels.retain(|l| l.id != label.id);
        self.user_labels.push(label);
        self.user_labels.sort_by_key(|label| sort_key(&label.name));
    }

    /// Make the label in Gmail, then add it to `apply`, as Gmail web does. From the
    /// dialog, the dialog waits and shows a refusal. From the picker, the status line
    /// shows it.
    pub(super) fn create_label(
        &mut self,
        name: String,
        color: Option<(&'static str, &'static str)>,
        apply: Option<Apply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if self.local_only() {
            let id = format!("Label_local_{}", self.user_labels.len() + 1);
            let label = Label {
                id,
                name,
                user: true,
                color: color.map(|(bg, _)| bg.to_string()),
            };
            return self.label_created(label, apply, window, cx);
        }
        if let Some(dialog) = &mut self.label_edit {
            dialog.busy = true;
        } else {
            self.set_status("Creating the label…", cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.create_label(&name, color) })
                .await;
            this.update_in(cx, |this, window, cx| {
                if !this.same_session(&session) {
                    return;
                }
                match result {
                    Ok(label) => this.label_created(label, apply, window, cx),
                    Err(error) if this.label_edit.is_some() => this.label_error(gmail_error(&error), cx),
                    Err(error) => this.set_status(format!("Label not created: {}", gmail_error(&error)), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn label_created(&mut self, label: Label, apply: Option<Apply>, window: &mut Window, cx: &mut Context<Self>) {
        let (id, name) = (label.id.clone(), label.name.clone());
        self.add_label(label);
        if self.label_edit.is_some() {
            self.close_label_dialog(window, cx);
        }
        match apply {
            Some(Apply::Thread(thread)) => self.act(&thread, Kind::Label(id), window, cx),
            Some(Apply::Selection) if !self.selection.is_empty() => {
                self.bulk_act(Kind::Label(id), window, cx)
            }
            Some(Apply::SmartEditor) if self.smart.editor.is_some() => {
                self.set_status("", cx);
                if let Some(editor) = &mut self.smart.editor {
                    editor.label = Some(id);
                }
            }
            _ => {
                self.set_status("", cx);
                self.show_notice(format!("Label {name} created"), None, cx);
            }
        }
        cx.notify();
    }

    /// Rename the label, and its nested labels with it, as Gmail web does. The new
    /// names show at once. The labels that Gmail did not rename get their old names
    /// back.
    pub(super) fn rename_label(
        &mut self,
        id: &str,
        name: String,
        color: Option<(&'static str, &'static str)>,
        cx: &mut Context<Self>,
    ) {
        let (Some(gmail), Some(old)) = (self.gmail.clone(), self.label(id).cloned()) else {
            return;
        };
        let color = color.filter(|(bg, _)| old.color.as_deref() != Some(*bg));
        if name == old.name && color.is_none() {
            return;
        }
        let prefix = format!("{}/", old.name);
        let mut changes: Vec<(Label, String)> = vec![(old.clone(), name.clone())];
        if name != old.name {
            changes.extend(self.user_labels.iter().filter_map(|label| {
                let rest = label.name.strip_prefix(&prefix)?;
                Some((label.clone(), format!("{name}/{rest}")))
            }));
        }
        for (label, new_name) in &changes {
            let mut renamed = label.clone();
            renamed.name = new_name.clone();
            if renamed.id == old.id
                && let Some((bg, _)) = color
            {
                renamed.color = Some(bg.into());
            }
            self.add_label(renamed);
        }
        cx.notify();
        if self.local_only() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let jobs: Vec<(String, String)> = changes
                .iter()
                .map(|(label, name)| (label.id.clone(), name.clone()))
                .collect();
            let (done, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut done = Vec::new();
                    for (index, (id, name)) in jobs.iter().enumerate() {
                        let color = if index == 0 { color } else { None };
                        match gmail.rename_label(id, name, color) {
                            Ok(label) => done.push(label),
                            Err(error) => return (done, Some(error)),
                        }
                    }
                    (done, None)
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.same_session(&session) {
                    return;
                }
                this.renamed(&changes, done, error, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Take the answers of a rename. `done` has the labels as Gmail renamed them.
    fn renamed(
        &mut self,
        changes: &[(Label, String)],
        done: Vec<Label>,
        error: Option<anyhow::Error>,
        cx: &mut Context<Self>,
    ) {
        for (old, _) in changes.iter().skip(done.len()) {
            // A sync or a delete can have taken the label out meanwhile.
            if self.label(&old.id).is_some() {
                self.add_label(old.clone());
            }
        }
        for label in done {
            if self.label(&label.id).is_some() {
                self.add_label(label);
            }
        }
        if let Some(error) = error {
            self.set_status(format!("Label not renamed: {}", gmail_error(&error)), cx);
        }
        cx.notify();
    }

    /// Delete the label. Gmail takes it off each conversation, and the conversations
    /// stay. The open view of the label goes to the inbox. When Gmail refuses, the
    /// label and its conversations get it back.
    pub(super) fn delete_label(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(gmail), Some(label)) = (self.gmail.clone(), self.label(id).cloned()) else {
            return;
        };
        self.user_labels.retain(|l| l.id != label.id);
        let stored = self.store.values().map(|stored| &stored.thread);
        let mut had: Vec<String> = self
            .threads
            .iter()
            .chain(stored)
            .chain(self.fixture.iter().flatten())
            .filter(|thread| thread.has_label(id))
            .map(|thread| thread.id.clone())
            .collect();
        had.dedup();
        let remove = [Op::labels(&[], &[id])];
        for thread in &had {
            self.edit(thread, &remove);
        }
        self.lists
            .retain(|(source, _)| !matches!(source, Source::Label(l) if l == id));
        if self.view == View::Label(id.to_string()) {
            self.set_view(View::Inbox, cx);
        }
        self.focus.focus(window, cx);
        self.show_notice(format!("Label {} deleted", label.name), None, cx);
        if self.local_only() {
            return;
        }
        let job = label.id.clone();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.delete_label(&job) })
                .await;
            this.update(cx, |this, cx| {
                if !this.same_session(&session) {
                    return;
                }
                if let Err(error) = result {
                    let undo = [Op::labels(&[&label.id], &[])];
                    for thread in &had {
                        this.edit(thread, &undo);
                    }
                    this.add_label(label);
                    this.notice = None;
                    this.set_status(format!("Label not deleted: {}", gmail_error(&error)), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// "Labels" in the sidebar, with a control to create one, and the labels as a
    /// tree of their names. The open label and the label under the pointer show the
    /// controls to rename and to delete it.
    pub(super) fn render_label_nav(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .pl_2()
            .pt_5()
            .pb_1()
            .text_size(theme::TEXT_MINI)
            .font_weight(theme::WEIGHT_MEDIUM)
            .text_color(p.text_tertiary)
            .child(div().flex_1().child("Labels"))
            .child(with_tip(
                small_button("label-new", "plus", p).on_click(cx.listener(|this, _, window, cx| {
                    this.open_label_dialog(Mode::Create, window, cx)
                })),
                "New label",
                "⇧L",
            ));
        let rows = self
            .user_labels
            .iter()
            .zip(tree(&self.user_labels))
            .map(|(label, (depth, name))| {
                let view = View::Label(label.id.clone());
                let active = self.view == view;
                let (rename, delete) = (label.id.clone(), label.id.clone());
                let group = SharedString::from(format!("label-row-{}", label.id));
                let controls = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(!active, |controls| {
                        controls
                            .opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(1.))
                    })
                    .child(with_tip(
                        small_button(SharedString::from(format!("label-rename-{}", label.id)), "pencil", p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_label_dialog(Mode::Rename(rename.clone()), window, cx)
                            })),
                        "Rename label",
                        "⇧R",
                    ))
                    .child(with_tip(
                        small_button(SharedString::from(format!("label-delete-{}", label.id)), "trash", p)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_label_dialog(Mode::Delete(delete.clone()), window, cx)
                            })),
                        "Delete label",
                        "⇧D",
                    ));
                div()
                    .id(SharedString::from(format!("nav-{}", label.id)))
                    .group(group)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h_7()
                    .pl(px(6.5 + 14. * depth as f32))
                    .pr_1()
                    .rounded(theme::RADIUS_6)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .text_color(if active { p.text } else { p.text_secondary })
                    .when(active, |item| item.bg(p.sidebar_active))
                    .cursor_pointer()
                    .hover(|style| style.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_view(view.clone(), cx)))
                    .child(div().flex().justify_center().w_4().child(dot(label_color(label, p))))
                    .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
                    .child(controls)
            });
        div().flex().flex_col().gap_px().child(title).children(rows)
    }

    /// The dialog to create, rename or delete a label, in the style of the label
    /// picker. The web views are hidden while it shows.
    pub(super) fn render_label_dialog(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let dialog = self.label_edit.as_ref()?;
        let label = match &dialog.mode {
            Mode::Create => None,
            Mode::Rename(id) | Mode::Delete(id) => Some(self.label(id)?),
        };
        let (title, action) = match (&dialog.mode, label) {
            (Mode::Delete(_), Some(label)) => (format!("Delete the label “{}”?", label.name), "Delete"),
            (Mode::Rename(_), _) => ("Rename label".to_string(), "Save"),
            _ => ("New label".to_string(), "Create"),
        };
        let delete = matches!(dialog.mode, Mode::Delete(_));
        let nested = label.map_or(0, |label| {
            let prefix = format!("{}/", label.name);
            self.user_labels.iter().filter(|l| l.name.starts_with(&prefix)).count()
        });
        let body = if delete {
            let mut text = "Gmail takes the label off each conversation that has it. \
                            The conversations stay in your mail. You cannot undo this."
                .to_string();
            if nested > 0 {
                text.push_str(" Its nested labels stay, with their full names.");
            }
            div()
                .px(px(16.))
                .py(px(12.))
                .text_color(p.text_secondary)
                .child(text)
                .into_any_element()
        } else {
            let input = dialog.input.as_ref()?;
            let swatches = COLORS.iter().enumerate().map(|(index, (bg, _))| {
                let color: Hsla = rgb(u32::from_str_radix(&bg[1..], 16).unwrap_or(0)).into();
                let chosen = dialog.color == Some(index);
                div()
                    .id(SharedString::from(format!("label-color-{index}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded_full()
                    .border_2()
                    .border_color(if chosen { p.text } else { transparent_black() })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = &mut this.label_edit {
                            dialog.color = Some(index);
                        }
                        cx.notify();
                    }))
                    .child(div().size(px(14.)).rounded_full().bg(color))
            });
            let none = matches!(dialog.mode, Mode::Create).then(|| {
                let chosen = dialog.color.is_none();
                div()
                    .id("label-color-none")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded_full()
                    .border_2()
                    .border_color(if chosen { p.text } else { transparent_black() })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(dialog) = &mut this.label_edit {
                            dialog.color = None;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_full()
                            .border_1()
                            .border_color(p.text_tertiary),
                    )
            });
            div()
                .flex()
                .flex_col()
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
                                Input::new(input)
                                    .appearance(false)
                                    .px_0()
                                    .text_size(theme::TEXT_REGULAR),
                            ),
                        ),
                )
                .child(
                    div()
                        .px(px(16.))
                        .pt(px(10.))
                        .text_size(theme::TEXT_MINI)
                        .map(|hint| match &dialog.error {
                            Some(error) => hint.text_color(p.destructive_text).child(error.clone()),
                            None => hint
                                .text_color(p.text_tertiary)
                                .child("Use a slash to nest a label, such as Clients/Acme."),
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .px(px(12.))
                        .py(px(10.))
                        .children(none)
                        .children(swatches),
                )
                .into_any_element()
        };
        let confirm = if delete {
            div()
                .id("label-confirm")
                .flex()
                .flex_none()
                .items_center()
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .bg(p.destructive)
                .shadow(p.control_shadow())
                .text_color(p.destructive_foreground)
                .font_weight(theme::WEIGHT_MEDIUM)
                .cursor_pointer()
                .child(action)
        } else {
            primary_button("label-confirm", if dialog.busy { "Creating…" } else { action }, p)
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .border_t_1()
            .border_color(p.border)
            .child(div().flex_1())
            .child(
                div()
                    .id("label-cancel")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h_7()
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .text_color(p.text_tertiary)
                    .cursor_pointer()
                    .hover(|style| style.bg(p.hover).text_color(p.text_secondary))
                    .on_click(cx.listener(|this, _, window, cx| this.close_label_dialog(window, cx)))
                    .child("Cancel")
                    .child(key_hint("Esc", p.text_tertiary)),
            )
            .child(
                confirm
                    .on_click(cx.listener(|this, _, window, cx| this.submit_label_dialog(window, cx))),
            );
        let content = div()
            .id("label-dialog")
            .flex()
            .flex_col()
            .w(px(440.))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .track_focus(&dialog.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let delete = this
                    .label_edit
                    .as_ref()
                    .is_some_and(|dialog| matches!(dialog.mode, Mode::Delete(_)));
                if delete && event.keystroke.key == "enter" {
                    this.submit_label_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(if delete { 0. } else { 10. }))
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child(title),
            )
            .child(body)
            .child(footer);
        Some(
            div()
                .id("label-dialog-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_label_dialog(window, cx)))
                .child(content),
        )
    }
}

/// A small icon button for a sidebar row.
fn small_button(id: impl Into<ElementId>, name: &str, p: Palette) -> Stateful<Div> {
    icon_button(id, name, p).size_5()
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};

    use super::super::test_support::{ids, inbox, label as gmail_label, open, press};
    use super::super::{Fax, View};
    use super::{Mode, check_name, sort_key, tree};
    use crate::gmail::Label;

    fn names(fax: &Fax) -> Vec<String> {
        fax.user_labels.iter().map(|l| l.name.clone()).collect()
    }

    /// Replace the text of the focused field.
    fn retype(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, text: &str) {
        press(cx, window, "cmd-a");
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
    }

    fn show(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, fax: &gpui_kit::Entity<Fax>, view: View) {
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_view(view, cx);
                fax.focus.focus(window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_picker_creates_a_label_and_adds_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "l");
        cx.update_window(window, |_, window, cx| {
            window.input("clients", cx);
            window.render_frame(cx);
            // A label has this name, so there is no row to create it.
            assert!(window.try_find(SharedString::from("pick-create")).is_none());
            window.input(" 2026", cx);
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("pick-create")).is_some());
        })
        .unwrap();
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(names(fax), ["Clients", "clients 2026", "Travel"]);
            let id = &fax.user_labels[1].id;
            assert!(fax.threads[0].has_label(id));
            assert!(fax.picker.is_none());
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label clients 2026 added");
        });
    }

    #[gpui_kit::test]
    fn the_dialog_refuses_a_taken_name_and_creates_a_nested_label(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "shift-l");
        cx.update_window(window, |_, window, cx| window.input("clients", cx))
            .unwrap();
        press(cx, window, "enter");
        cx.read(|cx| {
            let dialog = fax.read(cx).label_edit.as_ref().expect("the dialog stays open");
            assert_eq!(dialog.error.as_deref(), Some("A label with this name exists."));
        });
        retype(cx, window, "Clients/Acme");
        cx.read(|cx| assert!(fax.read(cx).label_edit.as_ref().unwrap().error.is_none()));
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.label_edit.is_none());
            assert_eq!(names(fax), ["Clients", "Clients/Acme", "Travel"]);
            assert_eq!(tree(&fax.user_labels)[1], (1, "Acme"));
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Clients/Acme created");
        });
    }

    #[gpui_kit::test]
    fn a_rename_takes_the_nested_labels_with_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                fax.set_labels(vec![
                    gmail_label("L1", "Clients", true),
                    gmail_label("L3", "Clients/Acme", true),
                    gmail_label("L2", "Travel", true),
                    gmail_label("L0", "Fax/Newsletter", true),
                ])
            })
        });
        show(cx, window, &fax, View::Label("L1".into()));
        press(cx, window, "shift-r");
        retype(cx, window, "Customers");
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.label_edit.is_none());
            assert_eq!(names(fax), ["Customers", "Customers/Acme", "Travel"]);
            // The id stays, so the open view, its title and its list stay.
            assert!(fax.view == View::Label("L1".into()));
            assert_eq!(fax.view_title(&fax.view), "Customers");
            assert_eq!(fax.labels.get("Fax/Newsletter").map(String::as_str), Some("L0"));
        });
    }

    #[gpui_kit::test]
    fn a_refused_rename_gives_the_old_names_back(cx: &mut TestAppContext) {
        let (_, fax) = inbox(cx, false);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.rename_label("L1", "Customers".into(), None, cx);
                assert_eq!(names(fax), ["Customers", "Travel"]);
            })
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(names(fax), ["Clients", "Travel"]);
            assert!(fax.status.starts_with("Label not renamed: "), "{}", fax.status);
        });
    }

    #[gpui_kit::test]
    fn a_delete_asks_first_and_leaves_the_conversations(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| fax.threads[0].messages[0].label_ids.push("L1".into())));
        show(cx, window, &fax, View::Label("L1".into()));
        press(cx, window, "shift-d");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.label_edit.as_ref().map(|d| d.mode.clone()), Some(Mode::Delete("L1".into())));
            assert_eq!(names(fax), ["Clients", "Travel"], "nothing changes before the answer");
        });
        // Escape keeps the label.
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).label_edit.is_none()));
        press(cx, window, "shift-d");
        press(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(names(fax), ["Travel"]);
            assert!(fax.view == View::Inbox);
            assert_eq!(ids(fax), ["a", "b", "c"]);
            assert!(!fax.threads[0].has_label("L1"));
            assert_eq!(fax.notice.as_ref().unwrap().text, "Label Clients deleted");
        });
    }

    #[gpui_kit::test]
    fn a_refused_delete_gives_the_label_back(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.threads[0].messages[0].label_ids.push("L1".into());
                fax.delete_label("L1", window, cx);
                assert_eq!(names(fax), ["Travel"]);
                assert!(!fax.threads[0].has_label("L1"));
            })
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(names(fax), ["Clients", "Travel"]);
            assert!(fax.threads[0].has_label("L1"));
            assert!(fax.status.starts_with("Label not deleted: "), "{}", fax.status);
            assert!(fax.notice.is_none());
        });
    }

    /// A change in Gmail web arrives with the labels of the next sync.
    #[gpui_kit::test]
    fn a_sync_takes_a_rename_and_a_delete_from_another_client(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        show(cx, window, &fax, View::Label("L1".into()));
        press(cx, window, "shift-r");
        cx.update(|cx| {
            fax.update(cx, |fax, _| {
                // Renamed in Gmail web: the id stays.
                fax.set_labels(vec![gmail_label("L1", "Partners", true), gmail_label("L2", "Travel", true)]);
                assert!(fax.view == View::Label("L1".into()));
                assert_eq!(fax.view_title(&fax.view), "Partners");
                assert!(fax.label_edit.is_some());
                // Deleted in Gmail web: the view and the dialog of the label close.
                fax.set_labels(vec![gmail_label("L2", "Travel", true)]);
                assert!(fax.view == View::Inbox);
                assert!(fax.label_edit.is_none());
            })
        });
    }

    #[gpui_kit::test]
    fn the_filters_dialog_opens_and_closes(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        press(cx, window, "shift-f");
        cx.read(|cx| {
            let list = fax.read(cx).filter_list.as_ref().expect("the dialog is open");
            assert_eq!(list.filters.as_ref().map(|f| f.as_ref().map(Vec::len)), Some(Ok(0)));
        });
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).filter_list.is_none()));
    }

    fn label(id: &str, name: &str) -> Label {
        Label {
            id: id.into(),
            name: name.into(),
            user: true,
            color: None,
        }
    }

    fn sorted(names: &[&str]) -> Vec<Label> {
        let mut labels: Vec<Label> = names
            .iter()
            .enumerate()
            .map(|(index, name)| label(&format!("L{index}"), name))
            .collect();
        labels.sort_by_key(|label| sort_key(&label.name));
        labels
    }

    #[test]
    fn nested_labels_come_after_their_parent() {
        let labels = sorted(&["Clients 2", "travel", "Clients/Acme", "Clients", "Clients/Acme/2026", "Old/Kept"]);
        let names: Vec<&str> = labels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            ["Clients", "Clients/Acme", "Clients/Acme/2026", "Clients 2", "Old/Kept", "travel"]
        );
        // "Old" does not exist, so "Old/Kept" shows its full name at the top level.
        assert_eq!(
            tree(&labels),
            [(0, "Clients"), (1, "Acme"), (2, "2026"), (0, "Clients 2"), (0, "Old/Kept"), (0, "travel")]
        );
    }

    #[test]
    fn a_name_that_gmail_or_fax_cannot_take_is_refused() {
        let labels = [label("L1", "Clients"), label("L2", "Travel")];
        assert_eq!(check_name("  Receipts ", &labels, None), Ok("Receipts".into()));
        assert_eq!(check_name("Clients/Acme", &labels, None), Ok("Clients/Acme".into()));
        assert_eq!(check_name(" ", &labels, None), Err("Type a name."));
        for name in ["/Acme", "Clients/", "Clients//Acme", "Clients/ /Acme"] {
            assert!(check_name(name, &labels, None).unwrap_err().contains("slash"), "{name}");
        }
        assert!(check_name("clients", &labels, None).unwrap_err().contains("exists"));
        // A rename can keep the name, and change only its case.
        assert_eq!(check_name("CLIENTS", &labels, Some("L1")), Ok("CLIENTS".into()));
        assert!(check_name("travel", &labels, Some("L1")).is_err());
        for name in ["Inbox", "SPAM", "Starred", "CATEGORY_SOCIAL"] {
            assert!(check_name(name, &labels, None).unwrap_err().contains("Gmail keeps"), "{name}");
        }
        // The labels of the categories of Fax are protected.
        assert!(check_name("Fax/Newsletter", &labels, None).unwrap_err().contains("Fax/"));
        assert!(check_name("fax/new", &labels, None).is_err());
        assert_eq!(check_name("Fax", &labels, None), Ok("Fax".into()));
    }
}
