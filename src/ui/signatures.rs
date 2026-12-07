//! Signatures: the signature menu of the composer and the reply box (`⌘⇧L`),
//! and the section "Signatures" of the settings page with the editor of a Fax
//! signature. `signatures.rs` keeps the Fax signatures and the defaults.
//!
//! The menu is in the flow of the layout, as the list of the From addresses: the
//! web view of an editor covers each GPUI element in its bounds. A choice replaces
//! the signature block of the message and keeps the text of the user. `⌘Z` undoes
//! it.
//!
//! The editor of a Fax signature is the editor of the composer, so a signature has
//! the same formats, and pasted HTML goes through the same clean step.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::key_hint;
use super::{Fax, from, icon, icon_button, primary_button, with_tip};
use crate::editor::{self, Editor, EditorEvent};
use crate::signature::Signature;
use crate::signatures::{self, Choice, Item, Signatures, Use};
use crate::theme::{self, Palette};

/// Gmail has no link to the signature of one address. This page has the
/// signatures of all addresses.
const GMAIL_SETTINGS: &str = "https://mail.google.com/mail/u/0/#settings/general";

/// The state of the signatures in the app.
#[derive(Default)]
pub(super) struct State {
    /// The signature menu of the reply box.
    reply_menu: Option<from::Picker>,
    /// The open editor of a Fax signature.
    editor: Option<SignatureEditor>,
    /// The Fax signature with this id waits for a second click on Delete.
    delete: Option<String>,
    /// The open list of the default of an address for a kind of message. The
    /// address is empty while Fax has no send-as addresses.
    list: Option<(String, Use)>,
}

struct SignatureEditor {
    /// `None` for a new signature.
    id: Option<String>,
    name: Entity<InputState>,
    body: Entity<Editor>,
    /// Why the last save failed.
    note: Option<String>,
    _events: Vec<Subscription>,
}

/// The button that opens the menu.
pub(crate) fn button(id: &'static str, p: Palette) -> Stateful<Div> {
    with_tip(icon_button(id, "signature", p), "Signature", "⌘⇧L")
}

/// The menu: "No signature", the Gmail signatures and the Fax signatures, with a
/// check at the signature of the message.
pub(crate) fn menu<T: 'static>(
    id: &'static str,
    items: &[Item],
    picker: &from::Picker,
    p: Palette,
    cx: &mut Context<T>,
    pick: fn(&mut T, usize, &mut Window, &mut Context<T>),
    key: fn(&mut T, &str, &mut Window, &mut Context<T>),
) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(&picker.focus)
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            key(this, event.keystroke.key.as_str(), window, cx);
            cx.stop_propagation();
        }))
        .min_w(px(280.))
        .max_w(px(440.))
        .p(px(4.))
        .occlude()
        .rounded(theme::RADIUS_12)
        .bg(p.menu)
        .shadow(p.overlay_shadow())
        .children(items.iter().enumerate().map(|(index, item)| {
            div()
                .id((id, index))
                .flex()
                .items_center()
                .gap_2()
                .h(px(32.))
                .px_2()
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(index == picker.highlighted, |row| row.bg(p.selected))
                .hover(|row| row.bg(p.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| pick(this, index, window, cx)),
                )
                .child(div().w_4().flex_none().when(index == picker.selected, |cell| {
                    cell.child(icon("check", p.text_secondary))
                }))
                .child(div().flex_none().text_color(p.text).child(item.name.clone()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_tertiary)
                        .child(item.detail.clone()),
                )
        }))
}

/// The open menu at the check of `key`, or at "No signature".
fn open_menu<T>(items: &[Item], key: Option<&str>, window: &mut Window, cx: &mut Context<T>) -> from::Picker {
    let key = key.unwrap_or("none");
    let selected = items.iter().position(|item| item.key == key).unwrap_or(usize::MAX);
    let mut picker = from::Picker::open(selected, window, cx);
    picker.highlighted = selected.min(items.len().saturating_sub(1));
    // The editor gets the focus back.
    picker.previous = None;
    picker
}

impl Fax {
    /// The default signature of a message from `email` (`None` for the default
    /// address).
    pub(super) fn default_signature(&self, email: Option<&str>, kind: Use, cx: &App) -> Option<Signature> {
        let email = email.or_else(|| crate::gmail::default_alias(&self.aliases).map(|alias| alias.email.as_str()));
        signatures::default_for(cx.try_global(), &self.aliases, self.signature.as_ref(), email, kind)
    }

    fn signature_items(&self, cx: &App) -> Vec<Item> {
        signatures::items(cx.try_global(), &self.aliases, self.signature.as_ref())
    }

    // ---- the menu of the reply box ----

    /// `⌘⇧L` or the button: open or close the signature menu of the reply box.
    pub(super) fn toggle_reply_signatures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.signatures.reply_menu.take().is_some() {
            self.reply.update(cx, |reply, cx| reply.focus(window, cx));
        } else if self.reply_open {
            self.reply_picker = None;
            let items = self.signature_items(cx);
            let key = self.reply.read(cx).signature_key().map(str::to_string);
            self.signatures.reply_menu = Some(open_menu(&items, key.as_deref(), window, cx));
        }
        cx.notify();
    }

    /// The reply box closed or starts again.
    pub(super) fn close_reply_signatures(&mut self) {
        self.signatures.reply_menu = None;
    }

    fn pick_reply_signature(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.signatures.reply_menu = None;
        if let Some(item) = self.signature_items(cx).into_iter().nth(index) {
            self.reply.update(cx, |reply, cx| {
                reply.choose_signature(item.signature, cx);
                reply.focus(window, cx);
            });
            self.reply_changed(cx);
        }
        cx.notify();
    }

    fn reply_signature_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.signature_items(cx).len();
        match self.signatures.reply_menu.as_mut().and_then(|picker| picker.key(key, count)) {
            Some(from::Key::Pick(index)) => self.pick_reply_signature(index, window, cx),
            Some(from::Key::Close) => {
                self.signatures.reply_menu = None;
                self.reply.update(cx, |reply, cx| reply.focus(window, cx));
            }
            Some(from::Key::Moved) | None => {}
        }
        cx.notify();
    }

    /// The menu of the reply box, below its footer.
    pub(super) fn render_reply_signatures(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let picker = self.signatures.reply_menu.as_ref()?;
        let items = self.signature_items(cx);
        Some(
            div().flex().px(px(10.)).pb(px(4.)).child(
                menu(
                    "reply-signature-menu",
                    &items,
                    picker,
                    p,
                    cx,
                    Self::pick_reply_signature,
                    Self::reply_signature_key,
                )
                .test_support(),
            ),
        )
    }

    // ---- the settings ----

    /// The addresses that have defaults, with their names. Without send-as
    /// addresses, the account has the defaults.
    fn signature_addresses(&self) -> Vec<(String, String)> {
        if self.aliases.is_empty() {
            return vec![(String::new(), self.me.clone())];
        }
        self.aliases.iter().map(|alias| (alias.email.clone(), from::label(alias))).collect()
    }

    /// The rows of the section "Signatures" of the settings page.
    pub(super) fn render_signature_settings(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = cx.default_global::<Signatures>();
        let fax: Vec<_> = store.list().to_vec();
        let below = store.below_quote();
        let mut rows = Vec::new();
        // The Gmail signatures, read only.
        let gmail: Vec<(String, String, Signature)> = if self.aliases.is_empty() {
            self.signature.clone().map(|s| ("Gmail signature".into(), self.me.clone(), s)).into_iter().collect()
        } else {
            self.aliases
                .iter()
                .filter_map(|alias| {
                    let signature = Signature::new(alias.signature.clone()?);
                    let name = if alias.name.is_empty() { alias.email.clone() } else { alias.name.clone() };
                    Some((name, alias.email.clone(), signature))
                })
                .collect()
        };
        for (index, (name, email, signature)) in gmail.into_iter().enumerate() {
            let link = div()
                .id(("signature-gmail-link", index))
                .flex()
                .items_center()
                .gap_1()
                .h_7()
                .px_2()
                .rounded(theme::RADIUS_6)
                .text_color(p.brand_text)
                .cursor_pointer()
                .hover(|style| style.bg(p.hover))
                .on_click(|_, _, cx| {
                    if !cfg!(test) && !crate::focus_guard::in_capture() {
                        cx.open_url(GMAIL_SETTINGS);
                    }
                })
                .child("Gmail settings")
                .child(icon("external-link", p.brand_text));
            rows.push(
                super::settings::row("mail", name)
                    .help(format!("Gmail signature of {email}. Edit this signature in Gmail settings."))
                    .control(link)
                    .below(preview(&signature, p))
                    .render(p)
                    .id(("signature-gmail", index))
                    .into_any_element(),
            );
        }
        for item in &fax {
            rows.push(self.render_fax_signature(item, p, cx).into_any_element());
        }
        rows.push(
            super::settings::row("signature", "Fax signatures")
                .help("A Fax signature stays on this Mac. It is not in Gmail.")
                .control(
                    super::setup_file::button("signature-new", "New signature", None, p.text, p)
                        .on_click(cx.listener(|this, _, window, cx| this.open_signature_editor(None, window, cx))),
                )
                .render(p)
                .into_any_element(),
        );
        let items = self.signature_items(cx);
        for (email, label) in self.signature_addresses() {
            let choices = [Use::New, Use::Reply].map(|kind| self.render_default(&email, kind, &items, p, cx));
            rows.push(
                super::settings::row("at-sign", label)
                    .help("The signature that a message from this address gets.")
                    .below(div().flex().flex_col().gap_1().children(choices))
                    .render(p)
                    .into_any_element(),
            );
        }
        rows.push(
            super::settings::row("arrow-down-to-line", "Put the signature below the quote in replies")
                .help("Also in forwards. Gmail puts it above the quote.")
                .control(super::setup_file::checkbox(below, p))
                .render(p)
                .id("signature-below")
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let result = cx.default_global::<Signatures>().set_below_quote(!below);
                    this.signatures_saved(result, cx);
                }))
                .into_any_element(),
        );
        rows
    }

    fn render_fax_signature(&self, item: &signatures::FaxSignature, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = item.id.clone();
        let asked = self.signatures.delete.as_deref() == Some(id.as_str());
        let signature = Signature::new(item.html.clone());
        let row = super::settings::row("signature", item.name.clone());
        let row = if asked {
            let cancel = text_button(("signature-cancel", hash(&id)), "Cancel", p.text_secondary, p)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.signatures.delete = None;
                    cx.notify();
                }));
            let delete = text_button(("signature-delete-confirm", hash(&id)), "Delete", p.destructive_foreground, p)
                .bg(p.destructive)
                .hover(|style| style.bg(p.destructive))
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        this.signatures.delete = None;
                        let result = cx.default_global::<Signatures>().remove(&id);
                        this.signatures_saved(result, cx);
                    }
                }));
            row.help("Delete this signature? Fax deletes it from this Mac. A default that uses it is the Gmail signature again.")
                .control(div().flex().gap_2().child(cancel).child(delete))
        } else {
            let edit = text_button(("signature-edit", hash(&id)), "Edit", p.text, p).on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.open_signature_editor(Some(id.clone()), window, cx)
            }));
            let delete = text_button(("signature-delete", hash(&id)), "Delete", p.destructive_text, p).on_click(
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        this.signatures.delete = Some(id.clone());
                        cx.notify();
                    }
                }),
            );
            row.help("Fax signature").control(div().flex().gap_1().child(edit).child(delete))
        };
        row.below(preview(&signature, p)).render(p).id(("signature-fax", hash(&id)))
    }

    /// The choice of the default of `email` for `kind`, and its open list.
    fn render_default(&self, email: &str, kind: Use, items: &[Item], p: Palette, cx: &mut Context<Self>) -> Div {
        let store = cx.default_global::<Signatures>();
        let choice = store.default_choice(email, kind);
        let name = match items.iter().find(|item| item.key == choice.key()) {
            Some(item) => item.name.clone(),
            None if matches!(choice, Choice::Gmail(_)) => "Gmail signature (none)".into(),
            None => "No signature".into(),
        };
        let open = self.signatures.list.as_ref().is_some_and(|(e, k)| e == email && *k == kind);
        let label = match kind {
            Use::New => "New messages",
            Use::Reply => "Replies and forwards",
        };
        let id = (if kind == Use::New { "signature-default-new" } else { "signature-default-reply" }, hash(email));
        let target = (email.to_string(), kind);
        let button = div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(24.))
            .px(px(6.))
            .rounded(theme::RADIUS_6)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|style| style.bg(p.hover).text_color(p.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                let list = &mut this.signatures.list;
                *list = if list.as_ref() == Some(&target) { None } else { Some(target.clone()) };
                cx.notify();
            }))
            .child(name)
            .child(icon("chevron-down", p.text_tertiary));
        let line = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w(px(160.)).flex_none().text_color(p.text_tertiary).child(label))
            .child(button);
        if !open {
            return div().child(line);
        }
        let current = choice.key();
        let options = div()
            .id((if kind == Use::New { "signature-list-new" } else { "signature-list-reply" }, hash(email)))
            .ml(px(160. + 8.))
            .mt_1()
            .min_w(px(240.))
            .max_w(px(400.))
            .p(px(4.))
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .children(items.iter().enumerate().map(|(index, item)| {
                let chosen = Choice::parse(&item.key).unwrap_or(Choice::None);
                let email = email.to_string();
                div()
                    .id(("signature-option", index))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(32.))
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .cursor_pointer()
                    .hover(|row| row.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.signatures.list = None;
                        let result = cx.default_global::<Signatures>().set_default(&email, kind, chosen.clone());
                        this.signatures_saved(result, cx);
                    }))
                    .child(div().w_4().flex_none().when(item.key == current, |cell| {
                        cell.child(icon("check", p.text_secondary))
                    }))
                    .child(div().flex_none().text_color(p.text).child(item.name.clone()))
                    .child(div().min_w_0().truncate().text_color(p.text_tertiary).child(item.detail.clone()))
            }));
        div().flex().flex_col().child(line).child(options)
    }

    /// After a change of the store: an error goes to the status line.
    fn signatures_saved(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            self.set_status(error, cx);
        }
        cx.notify();
    }

    // ---- the editor of a Fax signature ----

    /// Open the editor with the Fax signature `id`, or empty for a new one.
    pub(super) fn open_signature_editor(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let item = id.as_deref().and_then(|id| cx.default_global::<Signatures>().get(id).cloned());
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let body = cx.new(|cx| Editor::new(editor::Kind::Signature, None, window, cx));
        if let Some(item) = &item {
            name.update(cx, |input, cx| input.set_value(item.name.clone(), window, cx));
            // The body is HTML of the user. It goes through the clean step of a paste.
            body.update(cx, |body, cx| body.open_draft(&item.html, None, None, false, window, cx));
        }
        let events = vec![
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { secondary: true, .. } => this.save_signature_editor(cx),
                InputEvent::PressEnter { .. } => {
                    if let Some(editor) = &this.signatures.editor {
                        editor.body.update(cx, |body, cx| body.focus(window, cx));
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(&body, window, |this, _, event: &EditorEvent, window, cx| match event {
                EditorEvent::Send => this.save_signature_editor(cx),
                EditorEvent::Escape => {
                    this.close_signature_editor(window, cx);
                }
                EditorEvent::Output(parts) => this.signature_editor_output(parts.html.clone(), window, cx),
                _ => {}
            }),
            cx.observe(&body, |_, _, cx| cx.notify()),
        ];
        match &item {
            Some(_) => body.update(cx, |body, cx| body.focus(window, cx)),
            None => name.update(cx, |input, cx| input.focus(window, cx)),
        }
        self.signatures.editor = Some(SignatureEditor {
            id: item.map(|item| item.id),
            name,
            body,
            note: None,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn signature_editor_open(&self) -> bool {
        self.signatures.editor.is_some()
    }

    /// Close the editor without a save. It gives `false` when no editor is open.
    pub(super) fn close_signature_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.signatures.editor.take().is_none() {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Ask the editor for the body. It comes as `EditorEvent::Output`.
    fn save_signature_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.signatures.editor {
            editor.body.update(cx, |body, cx| body.send(cx));
        }
    }

    fn signature_editor_output(&mut self, html: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.signatures.editor else {
            return;
        };
        let name = editor.name.read(cx).value().to_string();
        let id = editor.id.clone();
        let store = cx.default_global::<Signatures>();
        let result = match &id {
            Some(id) => store.update(id, &name, &html),
            None => store.add(&name, &html).map(|_| ()),
        };
        match result {
            Ok(()) => {
                self.close_signature_editor(window, cx);
            }
            Err(error) => {
                if let Some(editor) = &mut self.signatures.editor {
                    editor.note = Some(error);
                }
                cx.notify();
            }
        }
    }

    /// The dialog of the editor. The other web views are hidden while it shows.
    pub(super) fn render_signature_editor(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let editor = self.signatures.editor.as_ref()?;
        let title = if editor.id.is_some() { "Edit signature" } else { "New signature" };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(16.))
            .child(
                Input::new(&editor.name)
                    .h(px(32.))
                    .text_size(theme::TEXT_REGULAR),
            )
            .child(
                div()
                    .id("signature-editor-body")
                    .h(px(220.))
                    .rounded(theme::RADIUS_8)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.elevated)
                    .overflow_hidden()
                    // The native view is a rectangle. The inset keeps it inside the
                    // round corners.
                    .child(div().size_full().p(px(2.)).child(editor.body.clone())),
            )
            .child(
                div()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child("Markdown and pasted text keep their format. An image comes from pasted HTML with an https: link. Fax does not upload images."),
            )
            .children(editor.note.clone().map(|note| {
                div()
                    .id("signature-editor-note")
                    .text_color(p.destructive_text)
                    .child(note)
                    .test_support()
            }));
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
                    .id("signature-editor-cancel")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h_7()
                    .px_2()
                    .rounded(theme::RADIUS_6)
                    .text_color(p.text_tertiary)
                    .cursor_pointer()
                    .hover(|style| style.bg(p.hover).text_color(p.text_secondary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_signature_editor(window, cx);
                    }))
                    .child("Cancel")
                    .child(key_hint("Esc", p.text_tertiary)),
            )
            .child(
                primary_button("signature-editor-save", "Save", p)
                    .child(key_hint("⌘↵", p.primary_text.opacity(0.7)).ml(px(6.)))
                    .on_click(cx.listener(|this, _, _, cx| this.save_signature_editor(cx))),
            );
        Some(
            div()
                .id("signature-editor-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim)
                .child(
                    div()
                        .id("signature-editor")
                        .flex()
                        .flex_col()
                        .w(px(560.))
                        .rounded(theme::RADIUS_12)
                        .bg(p.menu)
                        .shadow(p.overlay_shadow())
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .h(px(44.))
                                .px(px(16.))
                                .border_b_1()
                                .border_color(p.border)
                                .child(icon("signature", p.text_tertiary))
                                .child(div().font_weight(theme::WEIGHT_MEDIUM).child(title)),
                        )
                        .child(body)
                        .child(footer)
                        .test_support(),
                ),
        )
    }
}

/// The first lines of a signature as text.
fn preview(signature: &Signature, p: Palette) -> Div {
    let lines: Vec<&str> = signature.text.lines().filter(|line| !line.trim().is_empty()).take(3).collect();
    div()
        .flex()
        .flex_col()
        .pl_2()
        .border_l_2()
        .border_color(p.border)
        .text_size(theme::TEXT_MINI)
        .text_color(p.text_secondary)
        .children(lines.into_iter().map(|line| div().truncate().child(line.to_string())))
}

fn text_button(id: impl Into<ElementId>, label: &'static str, color: Hsla, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h_7()
        .px_2()
        .rounded(theme::RADIUS_6)
        .text_color(color)
        .font_weight(theme::WEIGHT_MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(p.hover))
        .child(label)
}

/// A number for the element id of an address or a signature.
fn hash(text: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish() as usize
}
