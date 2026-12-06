//! The template picker (`⌘⇧T`) of the composer body and the reply box: the
//! templates with a filter, a row that saves the body of the message as a new
//! template, and the prompts to rename and to delete a template. The composer
//! shows it in its layout, because the web view of the body covers each GPUI
//! element in its bounds. The reply box shows it in a dialog.
//!
//! The filter field has the focus. Up and Down move the highlight. Enter inserts
//! the highlighted template, or starts the save on the last row. `⌘R` renames and
//! `⌘D` deletes the highlighted template. Escape goes back from a prompt, and else
//! the host closes the picker.

use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, icon};
use crate::templates::{Template, Templates};
use crate::theme::{self, Palette};

const ROW_HEIGHT: Pixels = px(32.);
/// Rows that show without a scroll.
const ROWS: f32 = 6.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Pick,
    /// The name of a new template.
    Save,
    /// The new name of the template with this index.
    Rename(usize),
    /// The question before a delete.
    Delete(usize),
}

/// What the host does after a key or a click.
pub enum Done {
    /// Close the picker and insert the body of this template at the caret.
    Insert(Template),
    /// Ask the editor for its body. It comes back with `Picker::set_body`.
    Body,
}

pub struct Picker {
    input: Entity<InputState>,
    /// Has the keys while the picker asks before a delete.
    focus: FocusHandle,
    highlight: usize,
    /// The filter of the last change. Only a new filter moves the highlight to the top.
    filter: String,
    mode: Mode,
    /// The body of the editor for a save. `None` until the editor gives it.
    body: Option<String>,
    /// The subject of the message for a save. The composer gives it with the body,
    /// and the reply box gives none.
    subject: String,
    /// Why the last change failed.
    note: Option<String>,
    _events: Subscription,
}

/// The open picker of the host `T`.
pub type Get<T> = fn(&mut T) -> Option<&mut Picker>;
pub type Then<T> = fn(&mut T, Done, &mut Window, &mut Context<T>);

fn templates(cx: &mut App) -> &mut Templates {
    cx.default_global::<Templates>()
}

impl Picker {
    /// Open the picker. The filter takes the keys.
    pub fn open<T: 'static>(window: &mut Window, cx: &mut Context<T>, get: Get<T>, then: Then<T>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter templates…"));
        let events = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
            let Some(picker) = get(this) else {
                return;
            };
            match event {
                InputEvent::Change => {
                    let typed = picker.typed(cx);
                    if picker.mode == Mode::Pick && typed != picker.filter {
                        picker.highlight = 0;
                        picker.filter = typed;
                    }
                    picker.note = None;
                }
                InputEvent::PressEnter { secondary: false, .. } => {
                    if let Some(done) = picker.enter(window, cx) {
                        return then(this, done, window, cx);
                    }
                }
                _ => return,
            }
            cx.notify();
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        Self {
            input,
            focus: cx.focus_handle(),
            highlight: 0,
            filter: String::new(),
            mode: Mode::Pick,
            body: None,
            subject: String::new(),
            note: None,
            _events: events,
        }
    }

    #[cfg(test)]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The body of the editor for the save.
    pub fn set_body(&mut self, body: String) {
        if self.mode == Mode::Save {
            self.body = Some(body);
        }
    }

    /// The subject of the message for the save.
    pub fn set_subject(&mut self, subject: String) {
        if self.mode == Mode::Save {
            self.subject = subject;
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// The indexes of the templates in the list.
    fn rows(&self, cx: &mut App) -> Vec<usize> {
        let filter = self.typed(cx);
        templates(cx).matching(&filter)
    }

    fn enter(&mut self, window: &mut Window, cx: &mut App) -> Option<Done> {
        let name = self.typed(cx);
        let result = match self.mode {
            Mode::Pick => {
                let rows = self.rows(cx);
                return match rows.get(self.highlight) {
                    Some(&index) => templates(cx).get(index).cloned().map(Done::Insert),
                    None => self.save(window, cx),
                };
            }
            // The body comes in a moment. Without it, Enter waits.
            Mode::Save => templates(cx).add(&name, &self.subject, &self.body.clone()?),
            Mode::Rename(index) => templates(cx).rename(index, &name),
            Mode::Delete(index) => templates(cx).remove(index),
        };
        let deleted = matches!(self.mode, Mode::Delete(_));
        match result {
            Ok(()) => {
                self.back(window, cx);
                // The saved or renamed template is highlighted.
                if !deleted {
                    let rows = self.rows(cx);
                    self.highlight = rows
                        .iter()
                        .position(|&index| templates(cx).get(index).is_some_and(|t| t.name == name))
                        .unwrap_or(0);
                }
            }
            Err(error) => self.note = Some(error),
        }
        None
    }

    /// Ask for the name of a new template. The typed filter is the first name.
    fn save(&mut self, window: &mut Window, cx: &mut App) -> Option<Done> {
        self.mode = Mode::Save;
        self.body = None;
        self.subject.clear();
        self.note = None;
        self.prompt("Template name", None, window, cx);
        Some(Done::Body)
    }

    fn rename(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(name) = templates(cx).get(index).map(|t| t.name.clone()) else {
            return;
        };
        self.mode = Mode::Rename(index);
        self.note = None;
        self.prompt("Template name", Some(name), window, cx);
    }

    fn delete(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        if templates(cx).get(index).is_none() {
            return;
        }
        self.mode = Mode::Delete(index);
        self.note = None;
        self.focus.focus(window, cx);
    }

    /// Put the filter field into a prompt: its placeholder, and a new value or
    /// else the typed text.
    fn prompt(&mut self, placeholder: &str, value: Option<String>, window: &mut Window, cx: &mut App) {
        let placeholder = placeholder.to_string();
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            if let Some(value) = value {
                input.set_value(value, window, cx);
            }
            input.focus(window, cx);
        });
    }

    /// Back from a prompt to the list, with an empty filter.
    fn back(&mut self, window: &mut Window, cx: &mut App) {
        self.mode = Mode::Pick;
        self.body = None;
        self.subject.clear();
        self.highlight = 0;
        self.filter.clear();
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder("Filter templates…", window, cx);
            input.focus(window, cx);
        });
    }

    /// Escape in a prompt goes back to the list. It gives `false` in the list: then
    /// the host closes the picker.
    pub fn escape(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.mode == Mode::Pick {
            return false;
        }
        self.note = None;
        self.back(window, cx);
        true
    }

    fn step(&mut self, delta: isize, cx: &mut App) {
        if self.mode != Mode::Pick {
            return;
        }
        // The last row saves.
        let count = self.rows(cx).len() as isize + 1;
        self.highlight = (self.highlight as isize + delta).rem_euclid(count) as usize;
    }

    /// The template of the highlighted row.
    fn highlighted(&self, cx: &mut App) -> Option<usize> {
        (self.mode == Mode::Pick).then(|| self.rows(cx).get(self.highlight).copied())?
    }
}

/// The card of the picker.
pub fn render<T: 'static>(
    id: &'static str,
    picker: &Picker,
    p: Palette,
    cx: &mut Context<T>,
    get: Get<T>,
    then: Then<T>,
) -> Stateful<Div> {
    let card = div()
        .id(id)
        .flex()
        .flex_col()
        .w(px(440.))
        .occlude()
        .rounded(theme::RADIUS_12)
        .bg(p.menu)
        .shadow(p.overlay_shadow())
        .overflow_hidden()
        .on_action(cx.listener(move |this, _: &MoveUp, _, cx| {
            if let Some(picker) = get(this) {
                picker.step(-1, cx);
                cx.notify();
            }
        }))
        .on_action(cx.listener(move |this, _: &MoveDown, _, cx| {
            if let Some(picker) = get(this) {
                picker.step(1, cx);
                cx.notify();
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            let Some(picker) = get(this) else {
                return;
            };
            let keystroke = &event.keystroke;
            let command = keystroke.modifiers.platform && !keystroke.modifiers.shift;
            match (picker.mode, keystroke.key.as_str()) {
                (Mode::Pick, "r") if command => {
                    if let Some(index) = picker.highlighted(cx) {
                        picker.rename(index, window, cx);
                    }
                }
                (Mode::Pick, "d") if command => {
                    if let Some(index) = picker.highlighted(cx) {
                        picker.delete(index, window, cx);
                    }
                }
                (Mode::Delete(_), "enter") => {
                    picker.enter(window, cx);
                }
                (Mode::Delete(_), "escape") => {
                    picker.escape(window, cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
        }));
    let note = picker.note.clone().map(|note| {
        div()
            .id("templates-note")
            .px(px(16.))
            .pb(px(8.))
            .text_color(p.destructive_text)
            .child(note)
            .test_support()
    });
    let header = |child: AnyElement| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(44.))
            .px(px(16.))
            .border_b_1()
            .border_color(p.border)
            .child(icon("file-text", p.text_tertiary))
            .child(div().flex_1().min_w_0().child(child))
    };
    let field = Input::new(&picker.input)
        .appearance(false)
        .px_0()
        .text_size(theme::TEXT_REGULAR)
        .into_any_element();
    let line = |text: String, color: Hsla| div().px(px(16.)).py(px(8.)).text_color(color).child(text);
    match picker.mode {
        Mode::Pick => card
            .child(header(field))
            .child(list(id, picker, p, cx, get, then))
            .children(note)
            .child(hints(&["↵ Insert", "⌘R Rename", "⌘D Delete", "Esc Close"], p)),
        Mode::Save | Mode::Rename(_) => {
            let about = match picker.mode {
                Mode::Rename(index) => {
                    let name = templates(cx).get(index).map(|t| t.name.clone()).unwrap_or_default();
                    format!("Rename the template “{name}”.")
                }
                _ if !picker.subject.is_empty() => {
                    "Save the subject and the text of the message as a template. The signature and the quote stay out."
                        .into()
                }
                _ => "Save the text of the message as a template. The signature and the quote stay out.".into(),
            };
            let subject = (picker.mode == Mode::Save && !picker.subject.is_empty()).then(|| {
                div()
                    .id("templates-subject")
                    .px(px(16.))
                    .pb(px(8.))
                    .truncate()
                    .text_color(p.text_tertiary)
                    .child(format!("Subject: {}", picker.subject))
                    .test_support()
            });
            card.child(header(field))
                .child(line(about, p.text_secondary))
                .children(subject)
                .children(note)
                .child(hints(&["↵ Save", "Esc Back"], p))
        }
        Mode::Delete(index) => {
            let name = templates(cx).get(index).map(|t| t.name.clone()).unwrap_or_default();
            card.track_focus(&picker.focus)
                .child(header(
                    div()
                        .truncate()
                        .text_size(theme::TEXT_REGULAR)
                        .child(format!("Delete the template “{name}”?"))
                        .into_any_element(),
                ))
                .child(line("Fax deletes it from this Mac. There is no Undo.".into(), p.text_secondary))
                .children(note)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .px(px(16.))
                        .pb(px(12.))
                        .child(
                            text_button("templates-cancel", "Cancel")
                                .text_color(p.text_secondary)
                                .hover(|style| style.bg(p.hover).text_color(p.text))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(picker) = get(this) {
                                        picker.escape(window, cx);
                                        cx.notify();
                                    }
                                }))
                                .test_support(),
                        )
                        .child(
                            text_button("templates-delete", "Delete")
                                .bg(p.destructive)
                                .text_color(p.destructive_foreground)
                                .shadow(p.control_shadow())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(picker) = get(this) {
                                        picker.enter(window, cx);
                                        cx.notify();
                                    }
                                }))
                                .test_support(),
                        ),
                )
        }
    }
}

/// The button that opens the picker.
pub(crate) fn button(id: &'static str, p: Palette) -> Stateful<Div> {
    super::with_tip(super::icon_button(id, "file-text", p), "Templates", "⌘⇧T")
}

fn text_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h_7()
        .px_3()
        .rounded(theme::RADIUS_6)
        .font_weight(theme::WEIGHT_MEDIUM)
        .cursor_pointer()
        .child(label)
}

/// The keys of the picker, in one line below it.
fn hints(keys: &[&'static str], p: Palette) -> Div {
    div()
        .flex()
        .gap_3()
        .px(px(16.))
        .py(px(8.))
        .border_t_1()
        .border_color(p.border)
        .text_size(theme::TEXT_MINI)
        .text_color(p.text_tertiary)
        .children(keys.iter().map(|key| div().child(*key)))
}

/// The templates that match the filter and the row that saves.
fn list<T: 'static>(
    id: &'static str,
    picker: &Picker,
    p: Palette,
    cx: &mut Context<T>,
    get: Get<T>,
    then: Then<T>,
) -> Stateful<Div> {
    let rows = picker.rows(cx);
    let none = templates(cx).matching("").is_empty();
    let mut list = div()
        .id(SharedString::from(format!("{id}-list")))
        .flex()
        .flex_col()
        .py(px(4.))
        .max_h(ROW_HEIGHT * (ROWS + 1.) + px(8.))
        .overflow_y_scroll();
    for (row, &index) in rows.iter().enumerate() {
        let Some(template) = templates(cx).get(index).cloned() else {
            continue;
        };
        let highlighted = row == picker.highlight;
        // The subject names the template better than the first line of its body.
        let preview = if template.subject.is_empty() {
            let text = crate::markdown::to_text(&template.body);
            text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").to_string()
        } else {
            format!("Subject: {}", template.subject)
        };
        let action = |name: &'static str, tip_id: &'static str, act: fn(&mut Picker, usize, &mut Window, &mut App)| {
            div()
                .id((tip_id, index))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .hover(|style| style.bg(p.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(picker) = get(this) {
                        act(picker, index, window, cx);
                        cx.notify();
                    }
                }))
                .child(icon(name, p.text_tertiary))
        };
        list = list.child(
            div()
                .id(("template", index))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(highlighted, |item| item.bg(p.selected))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(picker) = get(this)
                        && picker.highlight != row
                    {
                        picker.highlight = row;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener({
                    let template = template.clone();
                    move |this, _, window, cx| then(this, Done::Insert(template.clone()), window, cx)
                }))
                .child(div().flex_none().max_w(px(180.)).truncate().child(template.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text_tertiary).child(preview))
                .when(highlighted, |item| {
                    item.child(action("pencil", "template-rename", Picker::rename))
                        .child(action("trash", "template-delete", Picker::delete))
                })
                .test_support(),
        );
    }
    let empty = if none {
        Some("No templates yet. Write the text in the message, then save it here.")
    } else if rows.is_empty() {
        Some("No template matches")
    } else {
        None
    };
    let save_row = rows.len();
    list.children(empty.map(|text| {
        div()
            .id("templates-empty")
            .px(px(16.))
            .py(px(10.))
            .text_color(p.text_tertiary)
            .child(text)
            .test_support()
    }))
    .child(
        div()
            .id("templates-save")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(ROW_HEIGHT)
            .px(px(12.))
            .mx(px(4.))
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .when(picker.highlight == save_row, |row| row.bg(p.selected))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(picker) = get(this)
                    && picker.highlight != save_row
                {
                    picker.highlight = save_row;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(picker) = get(this) else {
                    return;
                };
                let done = picker.save(window, cx);
                cx.notify();
                if let Some(done) = done {
                    then(this, done, window, cx);
                }
            }))
            .child(div().flex().flex_none().justify_center().size(px(16.)).child(icon("plus", p.text_tertiary)))
            .child(div().flex_1().text_color(p.text_secondary).child("Save message as template"))
            .test_support(),
    )
}

/// The picker of the reply box: a dialog, because GPUI cannot draw above the web
/// view of the mail.
impl Fax {
    pub(super) fn open_reply_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_thread().is_none() || self.templates.is_some() {
            return;
        }
        self.templates = Some(Picker::open(window, cx, |this| this.templates.as_mut(), Self::reply_template_done));
        cx.notify();
    }

    fn reply_template_done(&mut self, done: Done, window: &mut Window, cx: &mut Context<Self>) {
        match done {
            // The thread gives the subject of a reply, so the subject of the template
            // does not go in.
            Done::Insert(template) => {
                self.templates = None;
                self.reply.update(cx, |reply, cx| {
                    reply.focus(window, cx);
                    reply.insert(&template.body, window, cx);
                });
            }
            Done::Body => self.reply.update(cx, |reply, cx| reply.body(cx)),
        }
        cx.notify();
    }

    /// The body of the reply box for a save.
    pub(super) fn reply_template_body(&mut self, body: String) {
        if let Some(picker) = &mut self.templates {
            picker.set_body(body);
        }
    }

    /// Escape: back from a prompt, or close the picker. It gives `false` when no
    /// picker is open.
    pub(super) fn escape_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.templates else {
            return false;
        };
        if !picker.escape(window, cx) {
            self.templates = None;
            self.reply.update(cx, |reply, cx| reply.focus(window, cx));
        }
        cx.notify();
        true
    }

    pub(super) fn render_templates(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let picker = self.templates.as_ref()?;
        Some(
            div()
                .id("templates-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.templates = None;
                    this.reply.update(cx, |reply, cx| reply.focus(window, cx));
                    cx.notify();
                }))
                .child(
                    render("reply-templates", picker, p, cx, |this| this.templates.as_mut(), Self::reply_template_done)
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .test_support(),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Focusable as _, TestAppContext};

    use super::Mode;
    use crate::editor::EditorEvent;
    use crate::templates::{Template, Templates};
    use crate::ui::Fax;
    use crate::ui::test_support::{inbox, input, open, press};

    fn template(name: &str, body: &str) -> Template {
        Template {
            name: name.into(),
            // The reply box does not use the subject of a template.
            subject: format!("Subject of {name}"),
            body: body.into(),
        }
    }

    /// The reply box of thread "a" with `text`, and two templates.
    fn reply(cx: &mut TestAppContext, text: &str) -> (AnyWindowHandle, Entity<Fax>) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| {
            cx.set_global(Templates::with(vec![
                template("Thanks", "Thanks, **Ann**."),
                template("Away", "I am away until Monday."),
            ]))
        });
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, text);
        (window, fax)
    }

    /// The body of the reply box as Markdown.
    fn body(cx: &mut TestAppContext, fax: &Entity<Fax>) -> String {
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        let got: Rc<RefCell<Option<String>>> = Rc::default();
        let _events = cx.update(|cx| {
            let got = got.clone();
            cx.subscribe(&reply, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Body(body) = event {
                    *got.borrow_mut() = Some(body.clone());
                }
            })
        });
        cx.update(|cx| reply.update(cx, |reply, cx| reply.body(cx)));
        got.take().expect("the reply box gives its body")
    }

    fn names(cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            let store = cx.global::<Templates>();
            store.matching("").into_iter().map(|i| store.get(i).unwrap().name.clone()).collect()
        })
    }

    fn mode(cx: &mut TestAppContext, fax: &Entity<Fax>) -> Option<Mode> {
        cx.read(|cx| fax.read(cx).templates.as_ref().map(|picker| picker.mode()))
    }

    fn reply_focused(cx: &mut TestAppContext, window: AnyWindowHandle, fax: &Entity<Fax>) -> bool {
        let reply = cx.read(|cx| fax.read(cx).reply.clone());
        cx.update_window(window, |_, window, cx| reply.focus_handle(cx).contains_focused(window, cx))
            .unwrap()
    }

    #[gpui_kit::test]
    fn the_key_opens_the_picker_and_enter_inserts_at_the_caret(cx: &mut TestAppContext) {
        let (window, fax) = reply(cx, "Hi ");
        press(cx, window, "cmd-shift-t");
        assert_eq!(mode(cx, &fax), Some(Mode::Pick));
        // A dialog: the web views hide.
        assert!(cx.read(|cx| fax.read(cx).dialog_open()));
        input(cx, window, "tha");
        press(cx, window, "enter");
        assert_eq!(mode(cx, &fax), None);
        assert_eq!(body(cx, &fax), "Hi Thanks, **Ann**.");
        assert!(reply_focused(cx, window, &fax));

        // Down moves the highlight. Escape closes and gives the focus back.
        press(cx, window, "cmd-shift-t");
        press(cx, window, "down");
        press(cx, window, "escape");
        assert_eq!(mode(cx, &fax), None);
        assert!(reply_focused(cx, window, &fax));
        input(cx, window, "!");
        assert_eq!(body(cx, &fax), "Hi Thanks, **Ann**.!");

        // The first row is "Away", in the order of the names.
        press(cx, window, "cmd-shift-t");
        press(cx, window, "enter");
        assert_eq!(body(cx, &fax), "Hi Thanks, **Ann**.!I am away until Monday.");
    }

    #[gpui_kit::test]
    fn saves_renames_and_deletes_a_template(cx: &mut TestAppContext) {
        let (window, fax) = reply(cx, "See you **soon**");
        press(cx, window, "cmd-shift-t");
        // Up from the first row goes to the last row, which saves.
        press(cx, window, "up");
        press(cx, window, "enter");
        assert_eq!(mode(cx, &fax), Some(Mode::Save));
        // A taken name stays in the prompt with its reason.
        input(cx, window, "thanks");
        press(cx, window, "enter");
        assert_eq!(mode(cx, &fax), Some(Mode::Save));
        press(cx, window, "cmd-a");
        input(cx, window, "Bye");
        press(cx, window, "enter");
        assert_eq!(mode(cx, &fax), Some(Mode::Pick));
        assert_eq!(names(cx), ["Away", "Bye", "Thanks"]);
        let saved = cx.read(|cx| cx.global::<Templates>().get(1).cloned().unwrap());
        assert_eq!(saved.body, "See you **soon**");
        // The subject of the thread is not a subject of the user.
        assert_eq!(saved.subject, "");

        // The saved template is highlighted. `⌘R` renames it.
        press(cx, window, "cmd-r");
        assert_eq!(mode(cx, &fax), Some(Mode::Rename(1)));
        press(cx, window, "cmd-a");
        input(cx, window, "Later");
        press(cx, window, "enter");
        assert_eq!(names(cx), ["Away", "Later", "Thanks"]);

        // `⌘D` asks first. Escape keeps the template and the picker.
        press(cx, window, "cmd-d");
        assert_eq!(mode(cx, &fax), Some(Mode::Delete(1)));
        press(cx, window, "escape");
        assert_eq!(mode(cx, &fax), Some(Mode::Pick));
        assert_eq!(names(cx).len(), 3);
        press(cx, window, "down");
        press(cx, window, "cmd-d");
        press(cx, window, "enter");
        assert_eq!(names(cx), ["Away", "Thanks"]);
        assert_eq!(mode(cx, &fax), Some(Mode::Pick));

        // The reply box keeps its text.
        press(cx, window, "escape");
        assert_eq!(body(cx, &fax), "See you **soon**");
    }
}
