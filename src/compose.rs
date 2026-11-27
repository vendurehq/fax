//! The dialog for a new message. It takes its contacts and the signature as
//! plain inputs and reports the finished message as a `ComposerEvent`.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::Icon;
use gpui_kit::component::input::{
    Backspace, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, OutdentInline,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use markdown_editor::{
    BlockEditor, BlockEditorEvent, BlockEditorState, BlockKind, BlockPosition, BlockSelection,
    EditOrigin, EditorCommand, MarkChange, MarkKind, MarkState, SubmitPolicy,
};

use crate::markdown;
use crate::signature::Signature;
use crate::theme::{self, Palette, palette};

const SUGGESTIONS: usize = 6;
const PADDING_X: Pixels = px(24.);
const LABEL_WIDTH: Pixels = px(40.);
/// Height of one line of chips, and of the address inputs.
const CHIP_HEIGHT: Pixels = px(24.);
/// Side padding of a text button. A button at the edge of a row moves out
/// by this much, so that its text lines up with the other text.
const BUTTON_PADDING: Pixels = px(6.);

#[derive(Clone, Debug, PartialEq)]
pub struct Recipient {
    pub name: String,
    pub email: String,
}

/// The message to send. Each address is `email` or `Name <email>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ComposerEvent {
    Send(Outgoing),
    Close,
}

/// Contacts that match the typed text, best match first.
pub type Suggest = Rc<dyn Fn(&str) -> Vec<Recipient>>;

/// Registers the key bindings of the body editor. Call once after
/// `gpui_kit::init`.
pub fn init(cx: &mut App) {
    markdown_editor::init(cx);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    To,
    Cc,
    Bcc,
}

const FIELDS: [Field; 3] = [Field::To, Field::Cc, Field::Bcc];

impl Field {
    fn label(self) -> &'static str {
        match self {
            Field::To => "To",
            Field::Cc => "Cc",
            Field::Bcc => "Bcc",
        }
    }
}

struct AddressField {
    input: Entity<InputState>,
    chips: Vec<Recipient>,
    /// The text holds an address that is not valid.
    invalid: bool,
    shown: bool,
}

struct Popup {
    field: Field,
    items: Vec<Recipient>,
    selected: usize,
}

struct Confirm {
    focus: FocusHandle,
    /// Gets the focus back when the user keeps editing.
    previous: Option<FocusHandle>,
}

struct LinkPrompt {
    input: Entity<InputState>,
    _enter: Subscription,
}

pub struct Composer {
    suggest: Suggest,
    fields: [AddressField; 3],
    subject: Entity<InputState>,
    body: Entity<BlockEditorState>,
    body_scroll: ScrollHandle,
    signature: Option<Signature>,
    popup: Option<Popup>,
    link: Option<LinkPrompt>,
    /// Set while the dialog asks whether to discard the message.
    confirm: Option<Confirm>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(
        suggest: Suggest,
        signature: Option<Signature>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fields = FIELDS.map(|field| AddressField {
            input: cx.new(|cx| InputState::new(window, cx)),
            chips: Vec::new(),
            invalid: false,
            shown: field == Field::To,
        });
        let subject = cx.new(|cx| InputState::new(window, cx).placeholder("Subject"));
        let body_scroll = ScrollHandle::new();
        let body = cx.new(|cx| {
            let mut body =
                BlockEditorState::new(window, cx).with_submit_policy(SubmitPolicy::ModifiedEnter);
            body.set_scroll_handle(body_scroll.clone());
            body
        });

        let mut subscriptions = Vec::new();
        for (field, state) in FIELDS.into_iter().zip(&fields) {
            subscriptions.push(cx.subscribe_in(
                &state.input,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    this.address_event(field, event, window, cx)
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &subject,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.send(window, cx),
                InputEvent::PressEnter { .. } => {
                    this.body.update(cx, |body, cx| body.focus(window, cx));
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &body,
            window,
            |this, _, event: &BlockEditorEvent, window, cx| match event {
                BlockEditorEvent::Changed { origin, .. } => {
                    if *origin == EditOrigin::Typing {
                        this.body.update(cx, apply_underscore_rule);
                    }
                    cx.notify()
                }
                BlockEditorEvent::SubmitRequested => this.send(window, cx),
                BlockEditorEvent::EditLinkRequested { url } => {
                    this.open_link(url.clone(), window, cx)
                }
                _ => {}
            },
        ));

        fields[0]
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        Self {
            suggest,
            fields,
            subject,
            body,
            body_scroll,
            signature,
            popup: None,
            link: None,
            confirm: None,
            _subscriptions: subscriptions,
        }
    }

    fn field(&mut self, field: Field) -> &mut AddressField {
        &mut self.fields[field as usize]
    }

    /// Scroll the body to `fraction` of its range. The demo scenes use it.
    pub fn scroll_body(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let max = self.body_scroll.max_offset().y;
        self.body_scroll.set_offset(point(px(0.), -max * fraction));
        cx.notify();
    }

    fn address_event(
        &mut self,
        field: Field,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.take_addresses(field, false, window, cx);
                self.update_popup(field, cx);
            }
            InputEvent::PressEnter {
                secondary: true, ..
            } => self.send(window, cx),
            InputEvent::PressEnter { .. } => {
                if !self.accept(field, window, cx) {
                    self.take_addresses(field, true, window, cx);
                }
            }
            InputEvent::Blur => {
                self.take_addresses(field, true, window, cx);
                if self
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.field == field)
                {
                    self.popup = None;
                }
            }
            InputEvent::Focus => {}
        }
        cx.notify();
    }

    /// Turn each complete address in the text of `field` into a chip.
    /// Without `all`, the text after the last separator is still being
    /// typed and stays.
    fn take_addresses(&mut self, field: Field, all: bool, window: &mut Window, cx: &mut App) {
        let state = self.field(field);
        let text = state.input.read(cx).value().to_string();
        let mut parts = split_addresses(&text);
        let rest = if all {
            String::new()
        } else {
            parts.pop().unwrap_or_default()
        };
        let mut kept = Vec::new();
        let chips = state.chips.len();
        for part in parts
            .iter()
            .map(|part| part.trim())
            .filter(|part| !part.is_empty())
        {
            match parse_address(part) {
                Some(recipient) => state.chips.push(recipient),
                None => kept.push(part.to_string()),
            }
        }
        state.invalid = !kept.is_empty();
        // Rewrite the text only when it lost an address, so the caret
        // stays where it is while the user fixes a typo.
        if state.chips.len() > chips {
            let rest = rest.trim_start();
            if !rest.is_empty() {
                kept.push(rest.to_string());
            }
            let value = kept.join(", ");
            state
                .input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn update_popup(&mut self, field: Field, cx: &App) {
        let text = self.fields[field as usize].input.read(cx).value();
        let query = split_addresses(&text).pop().unwrap_or_default();
        let query = query.trim();
        let mut items = if query.is_empty() {
            Vec::new()
        } else {
            (self.suggest)(query)
        };
        items.truncate(SUGGESTIONS);
        self.popup = (!items.is_empty()).then_some(Popup {
            field,
            items,
            selected: 0,
        });
    }

    /// Add the selected suggestion of `field`. False if no popup is open.
    fn accept(&mut self, field: Field, window: &mut Window, cx: &mut App) -> bool {
        let Some(popup) = self.popup.take_if(|popup| popup.field == field) else {
            return false;
        };
        let state = self.field(field);
        state.chips.push(popup.items[popup.selected].clone());
        // Keep the text before the query, which holds invalid addresses only.
        let text = state.input.read(cx).value().to_string();
        let mut parts = split_addresses(&text);
        parts.pop();
        let kept: Vec<&str> = parts
            .iter()
            .map(|part| part.trim())
            .filter(|part| !part.is_empty())
            .collect();
        state.invalid = !kept.is_empty();
        let value = kept.join(", ");
        state
            .input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        true
    }

    // The handlers below run in the capture phase, before the input sees
    // the action. They stop it only when they use it.

    fn move_selection(&mut self, field: Field, delta: isize, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.as_mut().filter(|popup| popup.field == field) {
            let count = popup.items.len() as isize;
            popup.selected = (popup.selected as isize + delta).rem_euclid(count) as usize;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn remove_last_chip(&mut self, field: Field, cx: &mut Context<Self>) {
        let state = self.field(field);
        if state.input.read(cx).value().is_empty() && state.chips.pop().is_some() {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn show(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.field(field);
        state.shown = true;
        state.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Move the focus along To, Cc, Bcc, Subject and the body.
    fn tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let mut inputs: Vec<Entity<InputState>> = self
            .fields
            .iter()
            .filter(|field| field.shown)
            .map(|field| field.input.clone())
            .collect();
        inputs.push(self.subject.clone());
        let current = inputs
            .iter()
            .position(|input| input.focus_handle(cx).contains_focused(window, cx))
            .unwrap_or(inputs.len());
        let next = (current as isize + delta).rem_euclid(inputs.len() as isize + 1) as usize;
        match inputs.get(next) {
            Some(input) => input.update(cx, |input, cx| input.focus(window, cx)),
            None => self.body.update(cx, |body, cx| body.focus(window, cx)),
        }
    }

    fn open_link(
        &mut self,
        url: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://")
                .default_value(url.unwrap_or_default())
        });
        let enter = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let url = input.read(cx).value().to_string();
                this.link = None;
                this.body.update(cx, |body, cx| {
                    let end = insert_link_text(body, url.trim(), cx);
                    // An empty URL removes the link.
                    body.set_link(Some(&url), cx);
                    if let Some(end) = end {
                        let _ = body.set_selection(BlockSelection::caret(end), cx);
                    }
                    body.focus(window, cx);
                });
                cx.notify();
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.link = Some(LinkPrompt {
            input,
            _enter: enter,
        });
        cx.notify();
    }

    /// Replace the body with Markdown. The demo scenes use it.
    pub fn set_body(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.body.update(cx, |body, cx| {
            body.set_source(markdown, cx)
                .expect("the scene body is valid Markdown")
        });
        cx.notify();
    }

    fn has_content(&self, cx: &App) -> bool {
        self.fields
            .iter()
            .any(|field| !field.chips.is_empty() || !field.input.read(cx).value().trim().is_empty())
            || !self.subject.read(cx).value().trim().is_empty()
            || !self.body.read(cx).source().trim().is_empty()
    }

    fn has_recipient(&self, cx: &App) -> bool {
        self.fields.iter().any(|field| {
            !field.chips.is_empty()
                || split_addresses(&field.input.read(cx).value())
                    .iter()
                    .any(|part| parse_address(part).is_some())
        })
    }

    /// Escape closes the innermost open thing, then the dialog.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.take().is_some() {
            // The popup is closed.
        } else if self.link.take().is_some() {
            self.body.update(cx, |body, cx| body.focus(window, cx));
        } else if let Some(confirm) = self.confirm.take() {
            if let Some(previous) = confirm.previous {
                previous.focus(window, cx);
            }
        } else {
            self.close(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_content(cx) {
            return cx.emit(ComposerEvent::Close);
        }
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        focus.focus(window, cx);
        self.confirm = Some(Confirm { focus, previous });
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in FIELDS {
            self.take_addresses(field, true, window, cx);
        }
        cx.notify();
        if !self.has_recipient(cx) || self.fields.iter().any(|field| field.invalid) {
            return;
        }
        let addresses = |field: &AddressField| field.chips.iter().map(address).collect();
        let source = self.body.read(cx).source();
        let mut text = markdown::to_text(&source);
        let mut html = markdown::to_html(&source);
        if let Some(signature) = &self.signature {
            text.push_str("\n\n-- \n");
            text.push_str(&signature.text);
            html.push_str("<br><div>");
            html.push_str(&signature.html);
            html.push_str("</div>");
        }
        cx.emit(ComposerEvent::Send(Outgoing {
            to: addresses(&self.fields[0]),
            cc: addresses(&self.fields[1]),
            bcc: addresses(&self.fields[2]),
            subject: self.subject.read(cx).value().trim().to_string(),
            text,
            html,
        }));
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let shortcut = keystroke.modifiers.platform && keystroke.modifiers.shift;
        match keystroke.key.as_str() {
            "escape" => self.escape(window, cx),
            "c" if shortcut => self.show(Field::Cc, window, cx),
            "b" if shortcut => self.show(Field::Bcc, window, cx),
            "enter"
                if self
                    .confirm
                    .as_ref()
                    .is_some_and(|c| c.focus.is_focused(window)) =>
            {
                cx.emit(ComposerEvent::Close)
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// With no selection and no link at the caret, a link has no text. Then
/// insert the URL as its text and select it, so that `set_link` links it.
/// Return the end of the inserted text.
fn insert_link_text(
    body: &mut BlockEditorState,
    url: &str,
    cx: &mut Context<BlockEditorState>,
) -> Option<BlockPosition> {
    let BlockSelection::Text { anchor, head } = body.selection().clone() else {
        return None;
    };
    if url.is_empty() || anchor != head || body.link_at_caret().is_some() {
        return None;
    }
    let mut caret = body.capture_caret().ok()?;
    body.replace_captured(&mut caret, url, cx).ok()?;
    let end = BlockPosition::new(head.block, head.offset + url.len());
    body.set_selection(
        BlockSelection::Text {
            anchor: BlockPosition::new(head.block, head.offset),
            head: end,
        },
        cx,
    )
    .ok()?;
    Some(end)
}

/// Split at commas, semicolons and line breaks outside quotes and `<…>`.
/// The last part is the text after the last separator.
/// The editor has input rules for `*x*` and `**x**`, but not for `_x_` and
/// `__x__`. This gives the underscore forms the same behavior. Each step is
/// a separate edit, so three undo steps give back the typed text.
fn apply_underscore_rule(body: &mut BlockEditorState, cx: &mut Context<BlockEditorState>) {
    let Some(caret) = body.model().caret() else {
        return;
    };
    if body.block_kind_at_caret() == Some(BlockKind::CodeBlock) {
        return;
    }
    let document = body.model().document();
    let Some(text) = document.block(caret.block).and_then(|block| block.text()) else {
        return;
    };
    let Some((open, close, kind)) = underscore_span(text, caret.offset) else {
        return;
    };
    let at = |offset| BlockPosition::new(caret.block, offset);
    let select = |range: Range<usize>| BlockSelection::Text {
        anchor: at(range.start),
        head: at(range.end),
    };
    // Nothing happens in inline code.
    let _ = body.set_selection(select(open.start..close.end), cx);
    if body.model().mark_state(MarkKind::Code) != MarkState::Off {
        let _ = body.set_selection(BlockSelection::caret(caret), cx);
        return;
    }
    // The closing run goes first, so the offsets of the opening run stay
    // correct.
    for range in [close.clone(), open.clone()] {
        let _ = body.set_selection(select(range.clone()), cx);
        let Ok(mut delimiter) = body.capture_leaf_range(range) else {
            return;
        };
        if body.replace_captured(&mut delimiter, "", cx).is_err() {
            return;
        }
    }
    let end = close.start - open.len();
    let _ = body.set_selection(select(open.start..end), cx);
    let _ = body.run(EditorCommand::ApplyMark(MarkChange::new().set(kind)), cx);
    // Text typed next is outside the span.
    let _ = body.set_selection(BlockSelection::caret(at(end)), cx);
    let _ = body.run(EditorCommand::ApplyMark(MarkChange::new().clear(kind)), cx);
}

/// The underscore span that the run of `_` just before `caret` closes, by
/// the CommonMark rules: an underscore in a word does not open or close a
/// span, an opening run comes before a non-space, and a closing run comes
/// after a non-space. After an unclosed backtick, the user writes inline
/// code, so nothing happens. Return the opening run, the closing run and
/// the mark.
fn underscore_span(text: &str, caret: usize) -> Option<(Range<usize>, Range<usize>, MarkKind)> {
    let before = text.get(..caret)?;
    let run = before.len() - before.trim_end_matches('_').len();
    let (delimiter, kind) = match run {
        1 => ("_", MarkKind::Italic),
        2 => ("__", MarkKind::Bold),
        _ => return None,
    };
    let next = text[caret..].chars().next();
    if next.is_some_and(|c| c == '_' || c.is_alphanumeric()) {
        return None;
    }
    let close = caret - run..caret;
    let content = &before[..close.start];
    if content.chars().next_back().is_none_or(char::is_whitespace) {
        return None;
    }
    let mut search = content;
    while let Some(start) = search.rfind(delimiter) {
        let open = start..start + run;
        let previous = before[..start].chars().next_back();
        let first = content[open.end..].chars().next();
        if previous.is_none_or(|c| c != '_' && !c.is_alphanumeric())
            && first.is_some_and(|c| c != '_' && !c.is_whitespace())
        {
            let in_code = before[..start].matches('`').count() % 2 == 1;
            return (!in_code).then_some((open, close, kind));
        }
        search = &before[..start];
    }
    None
}

fn split_addresses(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let (mut quoted, mut angled) = (false, false);
    for c in text.chars() {
        match c {
            '"' if !angled => quoted = !quoted,
            '<' if !quoted => angled = true,
            '>' if !quoted => angled = false,
            ',' | ';' | '\n' if !quoted && !angled => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("parts is never empty").push(c);
    }
    parts
}

/// Read `email`, `Name <email>` or `"Name" <email>`.
fn parse_address(text: &str) -> Option<Recipient> {
    let text = text.trim();
    let (name, email) = match text.strip_suffix('>').and_then(|t| t.rsplit_once('<')) {
        Some((name, email)) => (name.trim(), email.trim()),
        None => ("", text),
    };
    let name = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .map_or(name.to_string(), |name| name.replace("\\\"", "\""));
    valid_email(email).then(|| Recipient {
        name,
        email: email.to_string(),
    })
}

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let plain = |part: &str| {
        !part.is_empty()
            && !part
                .chars()
                .any(|c| c.is_whitespace() || "<>()[]\\,;:\"@".contains(c))
    };
    plain(local)
        && plain(domain)
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// The address as a header item. Names with special characters get quotes.
fn address(recipient: &Recipient) -> String {
    let Recipient { name, email } = recipient;
    if name.is_empty() {
        email.clone()
    } else if name.contains(|c| ",;<>\"@()".contains(c)) {
        let name = name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{name}\" <{email}>")
    } else {
        format!("{name} <{email}>")
    }
}

// ---- rendering ----

fn text_button(id: &'static str, label: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(CHIP_HEIGHT)
        .px(BUTTON_PADDING)
        .rounded(theme::RADIUS_6)
        .text_color(p.text_tertiary)
        .cursor_pointer()
        .hover(|style| style.bg(p.hover).text_color(p.text_secondary))
        .child(label)
}

fn chip(recipient: &Recipient, p: Palette) -> Div {
    let label = if recipient.name.is_empty() {
        &recipient.email
    } else {
        &recipient.name
    };
    div()
        .flex()
        .flex_none()
        .max_w_full()
        .items_center()
        .h(CHIP_HEIGHT)
        .px_2()
        .overflow_hidden()
        .rounded(theme::RADIUS_6)
        .bg(p.selected)
        .text_color(p.text_secondary)
        .child(div().min_w_0().truncate().child(label.clone()))
}

/// The primary button of the footer, such as Send.
fn footer_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.))
        .px_3()
        .rounded(theme::RADIUS_6)
        .border_1()
        .font_weight(theme::WEIGHT_MEDIUM)
        .child(label)
}

impl Composer {
    fn render_field(&self, field: Field, p: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.fields[field as usize];
        let input = state.input.clone();
        let popup = self
            .popup
            .as_ref()
            .filter(|popup| popup.field == field)
            .map(|popup| self.render_popup(popup, p, cx));
        // The toggles for the hidden rows sit at the end of the last row.
        let last = FIELDS
            .into_iter()
            .rfind(|field| self.fields[*field as usize].shown);
        let toggles =
            (last == Some(field)).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .mr(-BUTTON_PADDING)
                    .when(!self.fields[1].shown, |row| {
                        row.child(
                            text_button("compose-show-cc", "Cc", p)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show(Field::Cc, window, cx)
                                }))
                                .test_support(),
                        )
                    })
                    .when(!self.fields[2].shown, |row| {
                        row.child(
                            text_button("compose-show-bcc", "Bcc", p)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show(Field::Bcc, window, cx)
                                }))
                                .test_support(),
                        )
                    })
            });
        div()
            .relative()
            .flex()
            .items_start()
            .px(PADDING_X)
            .py(px(8.))
            .capture_action(
                cx.listener(move |this, _: &MoveUp, _, cx| this.move_selection(field, -1, cx)),
            )
            .capture_action(
                cx.listener(move |this, _: &MoveDown, _, cx| this.move_selection(field, 1, cx)),
            )
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                if this.accept(field, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(
                cx.listener(move |this, _: &Backspace, _, cx| this.remove_last_chip(field, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(LABEL_WIDTH)
                    .h(CHIP_HEIGHT)
                    .text_color(p.text_tertiary)
                    .child(field.label()),
            )
            // A second line of chips starts below the first chip, not
            // below the label.
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .min_w_0()
                    .children(state.chips.iter().map(|recipient| chip(recipient, p)))
                    .child(
                        div().flex_1().min_w(px(160.)).child(
                            Input::new(&state.input)
                                .appearance(false)
                                .px_0()
                                .py_0()
                                .h(CHIP_HEIGHT)
                                .line_height(CHIP_HEIGHT)
                                .text_size(theme::TEXT_SMALL)
                                .when(state.invalid, |input| input.text_color(p.red))
                                // A single-line input drops line breaks, so a
                                // pasted list of lines becomes a list with commas.
                                .on_paste(move |item, window, cx| {
                                    let Some(text) = item.text().filter(|text| text.contains('\n'))
                                    else {
                                        return false;
                                    };
                                    let text = text.replace("\r\n", "\n").replace('\n', ", ");
                                    input.update(cx, |input, cx| input.insert(text, window, cx));
                                    true
                                }),
                        ),
                    ),
            )
            .children(toggles)
            .children(popup)
    }

    fn render_popup(&self, popup: &Popup, p: Palette, cx: &mut Context<Self>) -> Deferred {
        let field = popup.field;
        deferred(
            div()
                .id("compose-suggestion-list")
                .absolute()
                .top_full()
                // The left edge of the chips and of the typed text.
                .left(PADDING_X + LABEL_WIDTH)
                .min_w(px(240.))
                .max_w(px(440.))
                .p(px(4.))
                .occlude()
                .rounded(theme::RADIUS_8)
                .border_1()
                .border_color(p.border_strong)
                .bg(p.menu)
                .shadow_lg()
                .children(popup.items.iter().enumerate().map(|(index, recipient)| {
                    div()
                        .id(("compose-suggestion", index))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(32.))
                        .px_2()
                        .rounded(theme::RADIUS_6)
                        .cursor_pointer()
                        .when(index == popup.selected, |item| item.bg(p.selected))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                if let Some(popup) = &mut this.popup {
                                    popup.selected = index;
                                }
                                this.accept(field, window, cx);
                                cx.notify();
                            }),
                        )
                        .when(!recipient.name.is_empty(), |item| {
                            item.child(
                                div()
                                    .flex_none()
                                    .text_color(p.text)
                                    .child(recipient.name.clone()),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text_tertiary)
                                .child(recipient.email.clone()),
                        )
                }))
                .test_support(),
        )
        .with_priority(1)
    }

    fn render_footer(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(PADDING_X)
            .py(px(12.))
            .border_t_1()
            .border_color(p.border);
        if let Some(confirm) = &self.confirm {
            return footer
                .track_focus(&confirm.focus)
                .child(
                    div()
                        .flex_1()
                        .text_color(p.text_secondary)
                        .child("Discard this message?"),
                )
                .child(
                    text_button("compose-keep", "Keep editing", p)
                        .on_click(cx.listener(|this, _, window, cx| this.escape(window, cx)))
                        .test_support(),
                )
                .child(
                    footer_button("compose-discard", "Discard")
                        .bg(p.red)
                        .border_color(p.red)
                        .text_color(gpui_kit::white())
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Close)))
                        .test_support(),
                );
        }
        let ready = self.has_recipient(cx);
        footer
            .child(
                text_button("compose-close", "Close", p)
                    .ml(-BUTTON_PADDING)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .test_support(),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child("⌘↵"),
            )
            .child(
                footer_button("compose-send", "Send")
                    .map(|button| {
                        if ready {
                            button
                                .bg(p.brand)
                                .border_color(p.brand)
                                .text_color(gpui_kit::white())
                                .cursor_pointer()
                                .hover(|style| style.bg(p.accent).border_color(p.accent))
                        } else {
                            button
                                .bg(p.hover)
                                .border_color(p.border)
                                .text_color(p.text_tertiary)
                        }
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                    .test_support(),
            )
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let empty = self.body.read(cx).source().trim().is_empty();
        let header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(8.))
            .border_b_1()
            .border_color(p.border)
            .children(
                FIELDS
                    .into_iter()
                    .filter(|field| self.fields[*field as usize].shown)
                    .map(|field| self.render_field(field, p, cx)),
            )
            .child(
                div().px(PADDING_X).pt(px(8.)).pb(px(12.)).child(
                    Input::new(&self.subject)
                        .appearance(false)
                        .px_0()
                        .py_0()
                        .h(px(28.))
                        .line_height(px(28.))
                        .text_size(theme::TEXT_TITLE)
                        .font_weight(theme::WEIGHT_SEMIBOLD),
                ),
            );
        // The signature follows the text, as in the sent mail, and scrolls
        // with it. Without a snapshot, it shows as text.
        let signature = self.signature.as_ref().map(|signature| {
            let content = match &signature.snapshot {
                Some(snapshot) => div()
                    .flex_none()
                    .rounded(theme::RADIUS_8)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        img(snapshot.image.clone())
                            .w(snapshot.size.width)
                            .h(snapshot.size.height)
                            .rounded(theme::RADIUS_8),
                    ),
                None => div()
                    .text_color(p.text_tertiary)
                    .child(signature.text.clone()),
            };
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap_2()
                .px(PADDING_X)
                .pt(px(16.))
                .child(div().flex().flex_1().min_w_0().child(content))
                .child(
                    div()
                        .id("compose-remove-signature")
                        .flex_none()
                        .p_0p5()
                        .rounded(theme::RADIUS_6)
                        .cursor_pointer()
                        .hover(|style| style.bg(p.hover))
                        .child(
                            Icon::empty()
                                .path("icons/x.svg")
                                .size_3p5()
                                .text_color(p.text_tertiary),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.signature = None;
                            cx.notify();
                        }))
                        .test_support(),
                )
        });
        let body = div()
            .id("compose-body")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.body_scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_full()
                    .pb(px(24.))
                    .child(
                        BlockEditor::new(&self.body)
                            .px(PADDING_X)
                            .pt(px(16.))
                            .text_size(theme::TEXT_REGULAR)
                            .line_height(theme::LINE_REGULAR),
                    )
                    .children(signature)
                    // The editor is only as tall as its text. A click in the
                    // free space below goes to the editor too.
                    .child(div().flex_1().cursor_text().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.body.update(cx, |body, cx| body.focus(window, cx));
                        }),
                    )),
            )
            .when(empty, |body| {
                body.child(
                    div()
                        .absolute()
                        .top(px(16.))
                        .left(PADDING_X)
                        .text_size(theme::TEXT_REGULAR)
                        .line_height(theme::LINE_REGULAR)
                        .text_color(p.text_tertiary)
                        .child("Write your message. Markdown works."),
                )
            });
        let link = self.link.as_ref().map(|link| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .px(PADDING_X)
                .py(px(8.))
                .border_t_1()
                .border_color(p.border)
                .child(
                    div()
                        .w(LABEL_WIDTH)
                        .flex_none()
                        .text_color(p.text_tertiary)
                        .child("Link"),
                )
                .child(
                    div().flex_1().child(
                        Input::new(&link.input)
                            .h(px(28.))
                            .text_size(theme::TEXT_SMALL),
                    ),
                )
        });

        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .pt(px(96.))
            .pb(px(48.))
            .bg(p.overlay)
            .font_family(theme::FONT)
            .text_size(theme::TEXT_SMALL)
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &IndentInline, window, cx| this.tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &OutdentInline, window, cx| this.tab(-1, window, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(720.))
                    .h(px(640.))
                    .max_h_full()
                    .rounded(theme::RADIUS_12)
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(p.elevated)
                    .shadow_lg()
                    .overflow_hidden()
                    .child(header)
                    .child(body)
                    .children(link)
                    .child(self.render_footer(p, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro, which
    // shadows the `#[test]` that `#[gpui_kit::test]` expands to.
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, ClipboardItem, Entity, Focusable as _, SharedString,
        TestAppContext, WindowAppearance, WindowOptions,
    };

    use super::{
        Composer, ComposerEvent, Field, Outgoing, Recipient, Suggest, address, init, parse_address,
        split_addresses,
    };
    use crate::theme;

    fn recipient(name: &str, email: &str) -> Recipient {
        Recipient {
            name: name.into(),
            email: email.into(),
        }
    }

    type Events = Rc<RefCell<Vec<ComposerEvent>>>;

    fn open(
        cx: &mut TestAppContext,
        signature: Option<&str>,
    ) -> (AnyWindowHandle, Entity<Composer>, Events) {
        let signature = signature.map(|html| super::Signature::new(html.into()));
        let (window, composer) = cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
            let suggest: Suggest = Rc::new(|query: &str| {
                [
                    recipient("Ann Lee", "ann@example.com"),
                    recipient("Anna Berg", "anna@example.com"),
                    recipient("Bob Stone", "bob@example.com"),
                ]
                .into_iter()
                .filter(|contact| {
                    contact.name.to_lowercase().contains(query) || contact.email.contains(query)
                })
                .collect()
            });
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Composer::new(suggest, signature, window, cx))
            })
            .unwrap()
        });
        let events = Events::default();
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                events.borrow_mut().push(event.clone())
            })
            .detach();
        });
        (window, composer, events)
    }

    fn chips(composer: &Entity<Composer>, field: Field, cx: &gpui_kit::App) -> Vec<Recipient> {
        composer.read(cx).fields[field as usize].chips.clone()
    }

    #[test]
    fn reads_and_writes_addresses() {
        assert_eq!(
            split_addresses("a@x.io, \"Lee, Ann\" <ann@x.io>; <b,c@x.io>\nrest"),
            ["a@x.io", " \"Lee, Ann\" <ann@x.io>", " <b,c@x.io>", "rest"]
        );
        assert_eq!(parse_address(" a@x.io "), Some(recipient("", "a@x.io")));
        assert_eq!(
            parse_address("Ann Lee <ann@x.io>"),
            Some(recipient("Ann Lee", "ann@x.io"))
        );
        assert_eq!(
            parse_address("\"Lee, Ann\" <ann@x.io>"),
            Some(recipient("Lee, Ann", "ann@x.io"))
        );
        for bad in [
            "ann",
            "ann@x",
            "a b@x.io",
            "a@x.io.",
            "Ann <ann>",
            "a@@x.io",
        ] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
        assert_eq!(address(&recipient("", "a@x.io")), "a@x.io");
        assert_eq!(address(&recipient("Ann Lee", "a@x.io")), "Ann Lee <a@x.io>");
        assert_eq!(
            address(&recipient("Lee, \"Ann\"", "a@x.io")),
            "\"Lee, \\\"Ann\\\"\" <a@x.io>"
        );
    }

    /// One UI step in its own update, so events reach the subscribers
    /// before the test looks at them.
    fn step<R>(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
    ) -> R {
        cx.update_window(window, |_, window, cx| f(window, cx))
            .unwrap()
    }

    fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
        step(cx, window, |window, cx| window.press(key, cx));
    }

    fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
        step(cx, window, |window, cx| window.input(text, cx));
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        step(cx, window, |window, cx| {
            window.click(SharedString::from(id), cx)
        });
    }

    fn shown(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
        step(cx, window, |window, cx| {
            window.render_frame(cx);
            window.try_find(SharedString::from(id)).is_some()
        })
    }

    #[gpui_kit::test]
    fn turns_addresses_into_chips(cx: &mut TestAppContext) {
        let (window, composer, events) = open(cx, None);
        let to = cx.read(|cx| composer.read(cx).fields[0].input.clone());
        let value = |cx: &mut TestAppContext| cx.read(|cx| to.read(cx).value().to_string());
        let to_chips = |cx: &mut TestAppContext| cx.read(|cx| chips(&composer, Field::To, cx));

        // A comma ends a typed address.
        input(cx, window, "ann@example.com,");
        assert_eq!(to_chips(cx), [recipient("", "ann@example.com")]);
        assert_eq!(value(cx), "");

        // Enter keeps an invalid address as text and marks it.
        input(cx, window, "zz-not-an-address");
        press(cx, window, "enter");
        assert!(cx.read(|cx| composer.read(cx).fields[0].invalid));
        assert_eq!(value(cx), "zz-not-an-address");
        assert_eq!(to_chips(cx).len(), 1);

        // Backspace in the empty input removes the last chip.
        press(cx, window, "cmd-a");
        press(cx, window, "backspace");
        assert_eq!(value(cx), "");
        assert_eq!(to_chips(cx).len(), 1);
        press(cx, window, "backspace");
        assert!(to_chips(cx).is_empty());

        // A list of addresses becomes several chips.
        input(cx, window, "a@x.io; \"Lee, Bo\" <bo@y.io>, ");
        assert_eq!(
            to_chips(cx),
            [recipient("", "a@x.io"), recipient("Lee, Bo", "bo@y.io")]
        );

        // Arrow keys move through the suggestions and Enter accepts one.
        input(cx, window, "an");
        let names = cx.read(|cx| {
            let popup = composer.read(cx).popup.as_ref().expect("suggestions show");
            popup
                .items
                .iter()
                .map(|r| r.name.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(names, ["Ann Lee", "Anna Berg"]);
        assert!(shown(cx, window, "compose-suggestion-list"));
        press(cx, window, "down");
        press(cx, window, "enter");
        assert_eq!(
            to_chips(cx).last(),
            Some(&recipient("Anna Berg", "anna@example.com"))
        );
        assert!(cx.read(|cx| composer.read(cx).popup.is_none()));
        assert_eq!(value(cx), "");

        // Tab accepts the selected suggestion and keeps the focus.
        input(cx, window, "bob");
        press(cx, window, "tab");
        assert_eq!(
            to_chips(cx).last(),
            Some(&recipient("Bob Stone", "bob@example.com"))
        );
        assert!(step(cx, window, |window, cx| to
            .focus_handle(cx)
            .is_focused(window)));

        // Escape closes the popup and not the dialog.
        input(cx, window, "ann");
        assert!(cx.read(|cx| composer.read(cx).popup.is_some()));
        press(cx, window, "escape");
        assert!(cx.read(|cx| composer.read(cx).popup.is_none()));
        assert!(events.borrow().is_empty());
    }

    #[gpui_kit::test]
    fn sends_the_message_with_the_signature(cx: &mut TestAppContext) {
        let (window, composer, events) = open(cx, Some("<p>Ann Lee</p>"));
        assert!(shown(cx, window, "compose-remove-signature"));

        // Without a recipient, Send does nothing.
        press(cx, window, "cmd-enter");
        click(cx, window, "compose-send");
        assert!(events.borrow().is_empty());

        // Tab takes the suggestion for the typed address. The next Tab goes
        // to the subject, and the one after it to the body.
        input(cx, window, "ann@example.com");
        press(cx, window, "tab");
        press(cx, window, "tab");
        let (subject, body) = cx.read(|cx| {
            let composer = composer.read(cx);
            (composer.subject.clone(), composer.body.clone())
        });
        assert!(step(cx, window, |window, cx| subject
            .focus_handle(cx)
            .is_focused(window)));
        input(cx, window, "Hello");
        press(cx, window, "tab");
        assert!(step(cx, window, |window, cx| {
            body.focus_handle(cx).contains_focused(window, cx)
        }));
        input(cx, window, "Hi there");

        // Cc and Bcc show on request.
        assert!(shown(cx, window, "compose-show-bcc"));
        click(cx, window, "compose-show-cc");
        assert!(cx.read(|cx| composer.read(cx).fields[1].shown));
        input(cx, window, "Cc Person <cc@x.io>,");
        press(cx, window, "cmd-shift-b");
        assert!(cx.read(|cx| composer.read(cx).fields[2].shown));
        assert!(!shown(cx, window, "compose-show-bcc"));
        input(cx, window, "bcc@x.io");

        press(cx, window, "cmd-enter");
        assert_eq!(
            *events.borrow(),
            [ComposerEvent::Send(Outgoing {
                to: vec!["Ann Lee <ann@example.com>".into()],
                cc: vec!["Cc Person <cc@x.io>".into()],
                bcc: vec!["bcc@x.io".into()],
                subject: "Hello".into(),
                text: "Hi there\n\n-- \nAnn Lee".into(),
                html: "<p style=\"margin:0 0 12px\">Hi there</p><br><div><p>Ann Lee</p></div>"
                    .into(),
            })]
        );
    }

    #[gpui_kit::test]
    fn formats_the_body_with_shortcuts(cx: &mut TestAppContext) {
        let (window, composer, _) = open(cx, None);
        press(cx, window, "tab");
        press(cx, window, "tab");
        input(cx, window, "docs");
        press(cx, window, "cmd-a");
        press(cx, window, "cmd-b");
        let body = cx.read(|cx| composer.read(cx).body.clone());
        assert_eq!(cx.read(|cx| body.read(cx).source()).trim(), "**docs**");

        // cmd-k asks for the URL, and Enter sets the link.
        press(cx, window, "cmd-k");
        assert!(cx.read(|cx| composer.read(cx).link.is_some()));
        input(cx, window, "https://x.io");
        press(cx, window, "enter");
        assert!(cx.read(|cx| composer.read(cx).link.is_none()));
        assert_eq!(
            cx.read(|cx| body.read(cx).source()).trim(),
            "[**docs**](https://x.io)"
        );
        assert!(step(cx, window, |window, cx| {
            body.focus_handle(cx).contains_focused(window, cx)
        }));
    }

    #[derive(Clone, Copy)]
    enum Key {
        Type(&'static str),
        Press(&'static str),
        Paste(&'static str),
    }

    /// Write the body one key at a time, as a person does. Return the
    /// Markdown source of the editor and the HTML that Send gives.
    fn write_body(cx: &mut TestAppContext, keys: &[Key]) -> (String, String) {
        let (window, composer, events) = open(cx, None);
        input(cx, window, "ann@example.com,");
        press(cx, window, "tab");
        press(cx, window, "tab");
        for key in keys {
            match key {
                // Each key in its own update, as in the app, so that the
                // dialog sees each change.
                Key::Type(text) => {
                    for key in text.chars() {
                        input(cx, window, &key.to_string());
                    }
                }
                Key::Press(key) => press(cx, window, key),
                Key::Paste(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                    press(cx, window, "cmd-v");
                }
            }
        }
        let source = cx.read(|cx| composer.read(cx).body.read(cx).source().trim().to_string());
        press(cx, window, "cmd-enter");
        let html = match events.borrow().as_slice() {
            [ComposerEvent::Send(outgoing)] => outgoing.html.clone(),
            other => panic!("no send: {other:?}"),
        };
        (source, html)
    }

    #[gpui_kit::test]
    fn writes_markdown_in_the_body(cx: &mut TestAppContext) {
        use Key::*;
        // From the end of "a word b", select "word".
        const SELECT_WORD: [Key; 3] = [Press("left"), Press("left"), Press("alt-shift-left")];
        let cases: Vec<(&str, Vec<Key>, &str, &str)> = vec![
            (
                "typed italic",
                vec![Type("a *word* b")],
                "a *word* b",
                "a <em>word</em> b",
            ),
            (
                "cmd-i on a selection",
                [
                    vec![Type("a word b")],
                    SELECT_WORD.to_vec(),
                    vec![Press("cmd-i")],
                ]
                .concat(),
                "a *word* b",
                "a <em>word</em> b",
            ),
            (
                "cmd-i, then typed",
                vec![Type("a "), Press("cmd-i"), Type("word")],
                "a *word*",
                "a <em>word</em>",
            ),
            (
                "typed bold",
                vec![Type("a **word** b")],
                "a **word** b",
                "a <strong>word</strong> b",
            ),
            (
                "cmd-b, then typed",
                vec![Type("a "), Press("cmd-b"), Type("word")],
                "a **word**",
                "a <strong>word</strong>",
            ),
            (
                "bold in italic",
                vec![Type("*a **b** c*")],
                "*a **b** c*",
                "<em>a <strong>b</strong> c</em>",
            ),
            (
                "bold italic",
                vec![Type("***word***")],
                "***word***",
                "<em><strong>word</strong></em>",
            ),
            (
                "italic in a word",
                vec![Type("un*believ*able")],
                "un*believ*able",
                "un<em>believ</em>able",
            ),
            (
                "typed italic with underscores",
                vec![Type("a _word_ b")],
                "a *word* b",
                "a <em>word</em> b",
            ),
            (
                "typed bold with underscores",
                vec![Type("a __word__ b")],
                "a **word** b",
                "a <strong>word</strong> b",
            ),
            (
                "underscores around two words",
                vec![Type("a _two words_ b")],
                "a *two words* b",
                "a <em>two words</em> b",
            ),
            (
                "underscores around bold",
                vec![Type("a _x **y** z_ b")],
                "a *x **y** z* b",
                "a <em>x <strong>y</strong> z</em> b",
            ),
            (
                // Each step of the conversion is its own edit.
                "three undo steps after underscores",
                vec![
                    Type("a _word_"),
                    Press("cmd-z"),
                    Press("cmd-z"),
                    Press("cmd-z"),
                ],
                "a \\_word\\_",
                ">a _word_</p>",
            ),
            (
                "underscores in a word",
                vec![Type("use snake_case_name and file_name.txt")],
                "use snake_case_name and file_name.txt",
                ">use snake_case_name and file_name.txt</p>",
            ),
            (
                "underscores in a URL",
                vec![Type("see https://example.com/a_b_c now")],
                "see https://example.com/a_b_c now",
                "see <a href=\"https://example.com/a_b_c\">https://example.com/a_b_c</a> now",
            ),
            (
                "underscores in an address",
                vec![Type("mail first_last_name@example.com now")],
                "mail first_last_name@example.com now",
                "mail <a href=\"mailto:first_last_name@example.com\">first_last_name@example.com</a> now",
            ),
            (
                "underscores in inline code",
                vec![Type("run `a _b_ c` now")],
                "run `a _b_ c` now",
                ">a _b_ c</code> now",
            ),
            (
                "underscores in a code block",
                vec![Type("```"), Press("enter"), Type("a _b_ c")],
                "```\na _b_ c\n```",
                ">a _b_ c</code></pre>",
            ),
            (
                "underscores next to spaces",
                vec![Type("a _ b_ and _c _ d")],
                "a \\_ b\\_ and \\_c \\_ d",
                ">a _ b_ and _c _ d</p>",
            ),
            (
                "typed link",
                vec![Type("see [docs](https://example.com) now")],
                "see [docs](https://example.com) now",
                "see <a href=\"https://example.com\">docs</a> now",
            ),
            (
                "cmd-k on a selection",
                [
                    vec![Type("a word b")],
                    SELECT_WORD.to_vec(),
                    vec![Press("cmd-k"), Type("https://example.com"), Press("enter")],
                ]
                .concat(),
                "a [word](https://example.com) b",
                "a <a href=\"https://example.com\">word</a> b",
            ),
            (
                "cmd-k with no selection",
                vec![
                    Type("see "),
                    Press("cmd-k"),
                    Type("https://example.com"),
                    Press("enter"),
                    Type(" now"),
                ],
                "see <https://example.com> now",
                "see <a href=\"https://example.com\">https://example.com</a> now",
            ),
            (
                "cmd-k with a URL without a scheme",
                vec![
                    Type("see "),
                    Press("cmd-k"),
                    Type("example.com"),
                    Press("enter"),
                ],
                "see [example.com](example.com)",
                "see <a href=\"https://example.com\">example.com</a>",
            ),
            (
                "typed URL",
                vec![Type("see https://example.com now")],
                "see https://example.com now",
                "see <a href=\"https://example.com\">https://example.com</a> now",
            ),
            (
                "pasted URL",
                vec![Type("see "), Paste("https://example.com")],
                "see https://example.com",
                "see <a href=\"https://example.com\">https://example.com</a>",
            ),
            (
                "inline code",
                vec![Type("run `ls` now")],
                "run `ls` now",
                ">ls</code> now",
            ),
            ("heading", vec![Type("# Title")], "# Title", ">Title</h1>"),
            (
                "bullets",
                vec![Type("- one"), Press("enter"), Type("two")],
                "- one\n- two",
                "<li>one</li><li>two</li></ul>",
            ),
            (
                "numbered list",
                vec![Type("1. one"), Press("enter"), Type("two")],
                "1. one\n2. two",
                "<li>one</li><li>two</li></ol>",
            ),
            (
                "quote",
                vec![Type("> said")],
                "> said",
                "#555555\"><p style=\"margin:0 0 12px\">said</p></blockquote>",
            ),
            (
                "code block",
                vec![Type("```"), Press("enter"), Type("let a = 1;")],
                "```\nlet a = 1;\n```",
                ">let a = 1;",
            ),
            (
                "pasted Markdown",
                vec![Paste(
                    "# Plan\n\nA *b* **c** [d](https://example.com)\n\n- e\n- f",
                )],
                "# Plan\n\nA *b* **c** [d](https://example.com)\n\n- e\n- f",
                "A <em>b</em> <strong>c</strong> <a href=\"https://example.com\">d</a>",
            ),
        ];
        for (name, keys, source, html) in cases {
            let (got_source, got_html) = write_body(cx, &keys);
            assert_eq!(got_source, source, "{name}: source");
            assert!(got_html.contains(html), "{name}: {got_html}");
        }
    }

    #[gpui_kit::test]
    fn escape_closes_and_asks_before_it_discards(cx: &mut TestAppContext) {
        let (window, composer, events) = open(cx, None);
        input(cx, window, "zz");
        press(cx, window, "escape");
        assert!(cx.read(|cx| composer.read(cx).confirm.is_some()));
        assert!(events.borrow().is_empty());
        press(cx, window, "escape");
        assert!(cx.read(|cx| composer.read(cx).confirm.is_none()));
        let to = cx.read(|cx| composer.read(cx).fields[0].input.clone());
        assert!(step(cx, window, |window, cx| to
            .focus_handle(cx)
            .is_focused(window)));
        press(cx, window, "escape");
        press(cx, window, "enter");
        assert_eq!(*events.borrow(), [ComposerEvent::Close]);
    }

    #[gpui_kit::test]
    fn escape_closes_an_empty_message(cx: &mut TestAppContext) {
        let (window, _, events) = open(cx, None);
        press(cx, window, "escape");
        assert_eq!(*events.borrow(), [ComposerEvent::Close]);
    }
}
