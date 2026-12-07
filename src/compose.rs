//! The dialog for a new message. It takes its contacts and the signature as
//! plain inputs and reports the finished message as a `ComposerEvent`.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::{
    Backspace, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, OutdentInline,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::attach::Attached;
use crate::demo;
use crate::editor::{self, Editor, EditorEvent, Parts};
use crate::gmail::Alias;
use crate::mime;
use crate::reply::Quote;
use crate::ui::attach::{self as attach_ui, FileList};
use crate::ui::{from, later, signatures as signatures_ui, templates};
use crate::signature::Signature;
use crate::signatures::{self, Use};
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

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Prefill {
    pub to: Vec<Recipient>,
    pub cc: Vec<Recipient>,
    pub bcc: Vec<Recipient>,
    pub subject: String,
    pub body: String,
}

/// The message to send. Each address is `email` or `Name <email>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    /// The `From` header item of the send-as address. `None` lets Gmail use the
    /// default one.
    pub from: Option<String>,
    /// The `Reply-To` address of the send-as address.
    pub reply_address: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// The images of the quote that the HTML shows with `cid:`.
    pub inline: Vec<mime::File>,
    /// The attached files. Local files are read at send.
    pub files: Vec<Attached>,
    /// `Some(open)` when the message has a quote. A draft keeps whether it is open.
    pub quote: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ComposerEvent {
    Send(Outgoing),
    /// `⌘⇧↵`: the app opens the picker of "Send later" with `open_later`.
    Later,
    /// Send the message at this time, in Unix seconds.
    Schedule(Outgoing, i64),
    /// The user closes the dialog. The app saves the draft first.
    Close,
    /// The user changed the message.
    Changed,
    /// Show file `index` in Quick Look.
    Preview(usize),
    /// The message as it is now, after `snapshot`, for a save of the draft.
    Snapshot(Outgoing),
    /// The user discards the message and its draft.
    Discard,
    /// The answer of the user to a prompt about the draft.
    Resolve(Resolution),
}

/// What to do with a draft that changed or went away in another app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolution {
    /// Open the version of the other app. The changes of Fax go away.
    Theirs,
    /// Save the version of Fax over the other one.
    Mine,
    /// Save the text as a new draft.
    New,
}

/// The question in the footer of the dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Discard the message. `saved` when Gmail has a draft of it.
    Discard { saved: bool },
    /// A close could not save the draft.
    NotSaved(String),
    /// The draft changed in another app.
    Changed,
    /// The draft was sent or discarded in another app.
    Gone,
}

/// Contacts that match the typed text, best match first.
pub type Suggest = Rc<dyn Fn(&str) -> Vec<Recipient>>;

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
    ask: Ask,
    focus: FocusHandle,
    /// The next render gives the question the focus.
    focus_next: bool,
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
    /// The body and the signature.
    editor: Entity<Editor>,
    popup: Option<Popup>,
    link: Option<LinkPrompt>,
    /// Set while the dialog asks whether to discard the message.
    confirm: Option<Confirm>,
    /// The dialog answers a message. Its recipients and subject are not
    /// content of the user, so a close without text asks nothing.
    answer: bool,
    /// The original of the answer has not loaded yet. Send waits for it.
    waiting: bool,
    /// The attached files, and those of a forwarded original.
    files: FileList,
    /// Why the last files could not be attached.
    note: Option<String>,
    /// Demo mode attaches fixture files, and no files of the user.
    demo: bool,
    /// The save state of the draft, such as "Saved".
    saved: Option<String>,
    /// Gmail has a draft of this message.
    has_draft: bool,
    /// What a save of an opened draft loses, such as its tables.
    warning: Option<String>,
    /// The send-as addresses of the account.
    aliases: Vec<Alias>,
    /// The From address in `aliases`.
    from: Option<usize>,
    /// The open list of the From addresses.
    from_picker: Option<from::Picker>,
    /// The open picker of "Send later".
    later: Option<later::Picker>,
    /// The open template picker.
    templates: Option<templates::Picker>,
    /// The Gmail signature of the account. It is the Gmail signature of each
    /// address while the dialog has no send-as addresses.
    account: Option<Signature>,
    /// The open signature menu.
    signature_menu: Option<from::Picker>,
    /// The time of the send that the editor gives the parts for. `None` sends now.
    later_at: Option<i64>,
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
        // The New default of the account, with its key for the signature menu. The
        // send-as addresses come later, in `set_aliases`.
        let default = signatures::default_for(cx.try_global(), &[], signature.as_ref(), None, Use::New);
        let editor = cx.new(|cx| Editor::new(editor::Kind::Compose, default, window, cx));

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
                    this.editor
                        .update(cx, |editor, cx| editor.focus(window, cx));
                }
                InputEvent::Change => cx.emit(ComposerEvent::Changed),
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &EditorEvent, window, cx| match event {
                EditorEvent::Send => this.send(window, cx),
                EditorEvent::Escape => this.escape(window, cx),
                EditorEvent::Tab(delta) => this.tab(*delta, window, cx),
                EditorEvent::Link(url) => this.open_link(url.clone().map(Into::into), window, cx),
                EditorEvent::Later => cx.emit(ComposerEvent::Later),
                EditorEvent::Output(parts) => {
                    let message = this.outgoing(parts.clone(), cx);
                    cx.emit(match this.later_at.take() {
                        Some(at) => ComposerEvent::Schedule(message, at),
                        None => ComposerEvent::Send(message),
                    });
                }
                EditorEvent::Snapshot(parts) => {
                    let message = this.outgoing(parts.clone(), cx);
                    cx.emit(ComposerEvent::Snapshot(message));
                }
                EditorEvent::Edited => cx.emit(ComposerEvent::Changed),
                EditorEvent::Attach => this.attach(window, cx),
                EditorEvent::Drop(paths) => this.attach_paths(paths.clone(), window, cx),
                EditorEvent::Templates => this.toggle_templates(window, cx),
                EditorEvent::Signatures => this.toggle_signatures(window, cx),
                EditorEvent::Body(body) => {
                    if let Some(picker) = &mut this.templates {
                        picker.set_body(body.clone());
                    }
                }
            },
        ));
        subscriptions.push(cx.observe(&editor, |_, _, cx| cx.notify()));

        fields[0]
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        Self {
            suggest,
            fields,
            subject,
            editor,
            popup: None,
            link: None,
            confirm: None,
            answer: false,
            waiting: false,
            files: FileList::default(),
            note: None,
            demo: false,
            saved: None,
            has_draft: false,
            warning: None,
            aliases: Vec::new(),
            from: None,
            from_picker: None,
            later: None,
            templates: None,
            account: signature,
            signature_menu: None,
            later_at: None,
            _subscriptions: subscriptions,
        }
    }

    /// Initialize a new composer from a validated link. The fill emits no edit.
    pub(crate) fn prefill(&mut self, fields: Prefill, window: &mut Window, cx: &mut Context<Self>) {
        for (field, chips) in FIELDS.into_iter().zip([fields.to, fields.cc, fields.bcc]) {
            let state = self.field(field);
            state.shown = field == Field::To || !chips.is_empty();
            state.chips = chips;
        }
        self.subject.update(cx, |input, cx| input.set_value(fields.subject, window, cx));
        self.editor.update(cx, |editor, cx| editor.set_plain_body(&fields.body, window, cx));
        cx.notify();
    }

    /// Fill the dialog for an answer to a message: a reply all, a reply to
    /// one message or a forward. Without `quote`, the original has not
    /// loaded yet, and the dialog does not send before `set_quote`.
    pub fn respond(
        &mut self,
        to: Vec<Recipient>,
        cc: Vec<Recipient>,
        subject: String,
        quote: Option<(Quote, Vec<Attached>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer = true;
        let empty = to.is_empty();
        self.fields[1].shown = !cc.is_empty();
        self.fields[0].chips = to;
        self.fields[1].chips = cc;
        self.subject
            .update(cx, |input, cx| input.set_value(subject, window, cx));
        self.waiting = true;
        // An answer has the default signature of its address for answers.
        let signature = self.default_signature(cx);
        self.editor
            .update(cx, |editor, cx| editor.swap_signature(signature, cx));
        self.set_quote(quote, cx);
        // A forward starts in To, an answer in the body.
        if empty {
            self.fields[0]
                .input
                .update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    /// The original of the answer, and the attachments of a forward.
    pub fn set_quote(&mut self, quote: Option<(Quote, Vec<Attached>)>, cx: &mut Context<Self>) {
        let Some((quote, files)) = quote else {
            return;
        };
        self.waiting = false;
        self.files.add(files, cx);
        self.editor
            .update(cx, |editor, cx| editor.set_quote(Some(quote), cx));
        cx.notify();
    }

    /// Fill the dialog with a saved draft. `files` are the files of the draft,
    /// whose bytes can still load.
    pub fn open_draft(
        &mut self,
        content: &crate::drafts::Content,
        files: Vec<Attached>,
        answer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer = answer;
        self.waiting = false;
        for (field, list) in [(0, &content.to), (1, &content.cc), (2, &content.bcc)] {
            self.fields[field].chips = list.clone();
            self.fields[field].shown |= !list.is_empty();
        }
        self.subject
            .update(cx, |input, cx| input.set_value(content.subject.clone(), window, cx));
        // A draft keeps its From address when it is a send-as address.
        self.set_from(&content.from, false, cx);
        let signature = content.signature.clone().map(Signature::new);
        let default = self.default_signature(cx);
        self.editor.update(cx, |editor, cx| {
            editor.open_draft(&content.body, signature, content.quote.clone(), content.below, window, cx);
            editor.set_default(default);
        });
        self.files.add(files, cx);
        self.has_draft = true;
        let mut warnings = Vec::new();
        if !content.lossy.is_empty() {
            warnings.push(format!("A save loses the {} of this draft.", join(&content.lossy)));
        }
        if content.images_lost {
            warnings.push("A save loses the images in the text of this draft.".into());
        }
        self.warning = (!warnings.is_empty()).then(|| warnings.join(" "));
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    /// Ask the editor for the message as it is now. It comes as
    /// `ComposerEvent::Snapshot`.
    pub fn snapshot(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.snapshot(cx));
    }

    /// The save state that the footer shows, and whether Gmail has a draft.
    pub fn set_saved(&mut self, text: Option<String>, has_draft: bool, cx: &mut Context<Self>) {
        if self.saved != text || self.has_draft != has_draft {
            self.saved = text;
            self.has_draft = has_draft;
            cx.notify();
        }
    }

    /// Ask the user in the footer. The question gets the focus at the next render.
    pub fn ask_soon(&mut self, ask: Ask, cx: &mut Context<Self>) {
        self.confirm = Some(Confirm {
            ask,
            focus: cx.focus_handle(),
            focus_next: true,
            previous: None,
        });
        cx.notify();
    }

    /// The question in the footer, if one shows.
    pub fn asking(&self) -> Option<&Ask> {
        self.confirm.as_ref().map(|confirm| &confirm.ask)
    }

    /// The message has content that a draft keeps.
    pub fn has_content(&self, cx: &App) -> bool {
        self.content(cx)
    }

    /// Demo mode: the paperclip attaches fixture files.
    pub fn set_demo(&mut self) {
        self.demo = true;
    }

    /// `⌘⇧A` or the paperclip: the open panel. Demo mode attaches the
    /// fixture files of `demo.rs` in its place.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.demo {
            return self.add_files(demo::attachable(), cx);
        }
        attach_ui::choose(window, cx, Self::attach_paths);
    }

    /// Files from the open panel, or dropped on the dialog.
    fn attach_paths(&mut self, paths: Vec<PathBuf>, _: &mut Window, cx: &mut Context<Self>) {
        let (files, error) = attach_ui::from_paths(&paths, self.demo);
        self.add_files(files, cx);
        self.note = error;
        cx.notify();
    }

    pub fn add_files(&mut self, files: Vec<Attached>, cx: &mut Context<Self>) {
        self.note = None;
        self.files.add(files, cx);
        cx.emit(ComposerEvent::Changed);
        cx.notify();
    }

    /// The bytes of the forwarded attachment `part` of `message` loaded.
    pub fn loaded(
        &mut self,
        message: &str,
        part: &str,
        result: Result<Vec<u8>, String>,
        cx: &mut Context<Self>,
    ) {
        self.files.loaded(message, part, result);
        cx.notify();
    }

    pub fn files(&self) -> &[Attached] {
        self.files.files()
    }

    /// Say why something did not go as the user wished, in the footer.
    pub fn set_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    #[cfg(test)]
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    #[cfg(test)]
    pub fn files_focused(&self, window: &Window) -> Option<usize> {
        self.files.focused(window)
    }

    /// The files of the dialog, for the scenes.
    pub fn file_list(&mut self) -> &mut FileList {
        &mut self.files
    }

    fn preview_file(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ComposerEvent::Preview(index));
    }

    /// `⌘Y`: show the file of the chip with the focus, or else the first file.
    fn preview_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        let index = self.files.focused(window).unwrap_or(0);
        self.files.focus(index, window, cx);
        cx.emit(ComposerEvent::Preview(index));
    }

    fn remove_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.files.remove(index);
        self.note = None;
        cx.emit(ComposerEvent::Changed);
        if !self.files.focus(index.min(self.files.files().len().saturating_sub(1)), window, cx) {
            self.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    /// The dialog waits for the original of its answer.
    #[cfg(test)]
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The chips of To and Cc as header items, and the subject.
    #[cfg(test)]
    pub fn recipients(&self, cx: &App) -> (Vec<String>, Vec<String>, String) {
        let items = |field: &AddressField| field.chips.iter().map(address).collect();
        (
            items(&self.fields[0]),
            items(&self.fields[1]),
            self.subject.read(cx).value().to_string(),
        )
    }

    fn field(&mut self, field: Field) -> &mut AddressField {
        &mut self.fields[field as usize]
    }

    /// The body editor. The demo scenes use it.
    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    /// The send-as addresses. The From address stays when it is in the list, or
    /// else it is the default address.
    pub fn set_aliases(&mut self, aliases: Vec<Alias>, cx: &mut Context<Self>) {
        let current = self.from.and_then(|index| self.aliases.get(index)).map(|a| a.email.clone());
        self.aliases = aliases;
        let default = crate::gmail::default_alias(&self.aliases).map(|a| a.email.clone());
        let known = self.from.is_some();
        self.from = current
            .or(default)
            .and_then(|email| self.aliases.iter().position(|a| a.email.eq_ignore_ascii_case(&email)));
        // The From address is known now. Its default replaces the default of the
        // account, but not a signature that the user edited, chose or removed.
        if !known && self.from.is_some() && !self.has_draft {
            let signature = self.default_signature(cx);
            self.editor
                .update(cx, |editor, cx| editor.swap_signature(signature, cx));
        }
        cx.notify();
    }

    /// Make `email` the From address, if it is a send-as address. With `signature`,
    /// its signature replaces the one in the body, as after a choice of the user.
    pub fn set_from(&mut self, email: &str, signature: bool, cx: &mut Context<Self>) {
        let Some(index) = self.aliases.iter().position(|a| a.email.eq_ignore_ascii_case(email)) else {
            return;
        };
        if self.from == Some(index) {
            return;
        }
        self.from = Some(index);
        if signature {
            let signature = self.default_signature(cx);
            self.editor
                .update(cx, |editor, cx| editor.swap_signature(signature, cx));
        }
        cx.notify();
    }

    /// The default signature of the From address for this kind of message.
    fn default_signature(&self, cx: &App) -> Option<Signature> {
        let email = self.from.and_then(|index| self.aliases.get(index)).map(|alias| alias.email.as_str());
        let kind = if self.answer { Use::Reply } else { Use::New };
        signatures::default_for(cx.try_global(), &self.aliases, self.account.as_ref(), email, kind)
    }

    /// `⌘⇧L` or the button: open or close the signature menu.
    fn toggle_signatures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.signature_menu.take().is_some() {
            self.editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else if self.later.is_none() && self.confirm.is_none() {
            if let Some(picker) = self.from_picker.take() {
                picker.close(window, cx);
            }
            self.templates = None;
            let items = self.signature_items(cx);
            let key = self.editor.read(cx).signature_key().unwrap_or("none").to_string();
            let selected = items.iter().position(|item| item.key == key).unwrap_or(usize::MAX);
            let mut picker = from::Picker::open(selected, window, cx);
            picker.highlighted = selected.min(items.len() - 1);
            picker.previous = None;
            self.signature_menu = Some(picker);
        }
        cx.notify();
    }

    fn signature_items(&self, cx: &App) -> Vec<signatures::Item> {
        signatures::items(cx.try_global(), &self.aliases, self.account.as_ref())
    }

    fn pick_signature(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.signature_menu = None;
        if let Some(item) = self.signature_items(cx).into_iter().nth(index) {
            self.editor.update(cx, |editor, cx| {
                editor.choose_signature(item.signature, cx);
                editor.focus(window, cx);
            });
            cx.emit(ComposerEvent::Changed);
        }
        cx.notify();
    }

    fn key_in_signature_menu(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.signature_items(cx).len();
        match self.signature_menu.as_mut().and_then(|picker| picker.key(key, count)) {
            Some(from::Key::Pick(index)) => self.pick_signature(index, window, cx),
            Some(from::Key::Close) => {
                self.signature_menu = None;
                self.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            Some(from::Key::Moved) | None => {}
        }
        cx.notify();
    }

    /// The From address.
    #[cfg(test)]
    pub fn from(&self) -> Option<&str> {
        self.from.and_then(|index| self.aliases.get(index)).map(|a| a.email.as_str())
    }

    /// `⌘⇧F` or a click: open or close the list of the From addresses.
    fn toggle_from(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aliases.len() < 2 {
            return;
        }
        match self.from_picker.take() {
            Some(picker) => picker.close(window, cx),
            None => self.from_picker = Some(from::Picker::open(self.from.unwrap_or(0), window, cx)),
        }
        cx.notify();
    }

    fn pick_from(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.from_picker.take() {
            picker.close(window, cx);
        }
        if let Some(email) = self.aliases.get(index).map(|a| a.email.clone()) {
            self.set_from(&email, true, cx);
            cx.emit(ComposerEvent::Changed);
        }
        cx.notify();
    }

    fn key_in_from_list(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.aliases.len();
        match self.from_picker.as_mut().and_then(|picker| picker.key(key, count)) {
            Some(from::Key::Pick(index)) => self.pick_from(index, window, cx),
            Some(from::Key::Close) => {
                if let Some(picker) = self.from_picker.take() {
                    picker.close(window, cx);
                }
            }
            Some(from::Key::Moved) | None => {}
        }
        cx.notify();
    }

    /// The Gmail signature of the account arrived after the dialog opened. The
    /// default signature of the message goes in, unless the user removed it.
    pub fn set_signature(&mut self, signature: Option<Signature>, cx: &mut Context<Self>) {
        self.account = signature;
        let signature = self.default_signature(cx);
        self.editor
            .update(cx, |editor, cx| editor.set_signature(signature, cx));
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
                cx.emit(ComposerEvent::Changed);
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
            cx.emit(ComposerEvent::Changed);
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
        // The body, then the chips of the files.
        let body = inputs.len();
        let current = inputs
            .iter()
            .position(|input| input.focus_handle(cx).contains_focused(window, cx))
            .or_else(|| self.files.focused(window).map(|chip| body + 1 + chip))
            .unwrap_or(body);
        let count = body + 1 + self.files.files().len();
        let next = (current as isize + delta).rem_euclid(count as isize) as usize;
        match inputs.get(next) {
            Some(input) => input.update(cx, |input, cx| input.focus(window, cx)),
            None if next > body => {
                self.files.focus(next - body - 1, window, cx);
            }
            None => self
                .editor
                .update(cx, |editor, cx| editor.focus(window, cx)),
        }
        cx.notify();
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
                this.editor.update(cx, |editor, cx| {
                    editor.set_link(&url, cx);
                    editor.focus(window, cx);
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

    fn content(&self, cx: &App) -> bool {
        if self.answer {
            return !self.editor.read(cx).is_empty(cx);
        }
        self.fields
            .iter()
            .any(|field| !field.chips.is_empty() || !field.input.read(cx).value().trim().is_empty())
            || !self.subject.read(cx).value().trim().is_empty()
            || !self.editor.read(cx).is_empty(cx)
            || !self.files.is_empty()
    }

    fn has_recipient(&self, cx: &App) -> bool {
        self.fields.iter().any(|field| {
            !field.chips.is_empty()
                || split_addresses(&field.input.read(cx).value())
                    .iter()
                    .any(|part| parse_address(part).is_some())
        })
    }

    /// The question that the footer asks before a discard.
    fn discard(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.has_draft && !self.content(cx) {
            return cx.emit(ComposerEvent::Discard);
        }
        let saved = self.has_draft;
        self.ask_soon(Ask::Discard { saved }, cx);
    }

    /// The right button of a question, or Enter.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        cx.emit(match confirm.ask {
            Ask::Discard { .. } | Ask::NotSaved(_) => ComposerEvent::Discard,
            Ask::Changed => ComposerEvent::Resolve(Resolution::Mine),
            Ask::Gone => ComposerEvent::Resolve(Resolution::New),
        });
        cx.notify();
    }

    /// The left button of a question. For a conflict, it is the other choice.
    fn decline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        match confirm.ask {
            Ask::Changed => cx.emit(ComposerEvent::Resolve(Resolution::Theirs)),
            Ask::Gone => cx.emit(ComposerEvent::Discard),
            _ => {
                if let Some(previous) = confirm.previous {
                    previous.focus(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Open the picker of "Send later" at the time `now`, in Unix seconds.
    pub fn open_later(&mut self, now: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.later.is_some() || self.confirm.is_some() {
            return;
        }
        if let Some(picker) = self.from_picker.take() {
            picker.close(window, cx);
        }
        self.later = Some(later::Picker::open(now, window, cx, |this| this.later.as_mut(), Self::pick_later));
        cx.notify();
    }

    /// `⌘⇧T` or the button: open or close the template picker.
    fn toggle_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.templates.take().is_some() {
            self.editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else if self.later.is_none() && self.confirm.is_none() {
            if let Some(picker) = self.from_picker.take() {
                picker.close(window, cx);
            }
            self.templates = Some(templates::Picker::open(window, cx, |this| this.templates.as_mut(), Self::template_done));
        }
        cx.notify();
    }

    fn template_done(&mut self, done: templates::Done, window: &mut Window, cx: &mut Context<Self>) {
        match done {
            templates::Done::Insert(template) => {
                self.templates = None;
                // The subject of the template goes only into an empty subject. A subject
                // that the user typed, and the subject of an answer, stay.
                if !template.subject.is_empty() && self.subject.read(cx).value().trim().is_empty() {
                    self.subject
                        .update(cx, |input, cx| input.set_value(template.subject, window, cx));
                    cx.emit(ComposerEvent::Changed);
                }
                self.editor.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    editor.insert(&template.body, window, cx);
                });
            }
            templates::Done::Body => {
                // The subject of an answer comes from the thread, so a save does not keep it.
                let subject = if self.answer {
                    String::new()
                } else {
                    self.subject.read(cx).value().trim().to_string()
                };
                if let Some(picker) = &mut self.templates {
                    picker.set_subject(subject);
                }
                self.editor.update(cx, |editor, cx| editor.body(cx));
            }
        }
        cx.notify();
    }

    fn pick_later(&mut self, at: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.later.take() {
            picker.close(window, cx);
        }
        self.send_at(Some(at), window, cx);
    }

    /// Escape closes the innermost open thing, then the dialog.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.signature_menu.take().is_some() {
            self.editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else if let Some(picker) = &mut self.templates {
            if !picker.escape(window, cx) {
                self.templates = None;
                self.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
        } else if let Some(picker) = self.later.take() {
            picker.close(window, cx);
        } else if let Some(picker) = self.from_picker.take() {
            picker.close(window, cx);
        } else if self.popup.take().is_some() {
            // The popup is closed.
        } else if self.link.take().is_some() {
            self.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        } else if matches!(self.asking(), Some(Ask::Discard { .. } | Ask::NotSaved(_))) {
            self.decline(window, cx);
        } else if self.confirm.is_some() {
            // A conflict waits for a choice.
        } else {
            self.close(window, cx);
        }
        cx.notify();
    }

    /// The app saves the draft and then closes the dialog. When it cannot
    /// save, it asks before it discards.
    fn close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ComposerEvent::Close);
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_at(None, window, cx);
    }

    /// Send now, or at the time `at`.
    fn send_at(&mut self, at: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        self.later_at = at;
        for field in FIELDS {
            self.take_addresses(field, true, window, cx);
        }
        cx.notify();
        if self.waiting
            || !self.has_recipient(cx)
            || self.fields.iter().any(|field| field.invalid)
            || self.files.problem().is_some()
        {
            return;
        }
        // The editor gives the parts as `EditorEvent::Output`.
        self.editor.update(cx, |editor, cx| editor.send(cx));
    }

    /// The message of the dialog with the parts of the editor. Typed text that is
    /// a valid address counts as a recipient, so that a draft keeps it.
    fn outgoing(&self, parts: Parts, cx: &App) -> Outgoing {
        let addresses = |field: &AddressField| {
            let typed = split_addresses(&field.input.read(cx).value());
            field
                .chips
                .iter()
                .cloned()
                .chain(typed.iter().filter_map(|part| parse_address(part)))
                .map(|recipient| address(&recipient))
                .collect()
        };
        let quote = parts.quote.is_some().then_some(parts.open);
        let (text, html) = parts.mail();
        let (html, inline) = match self.editor.read(cx).quote() {
            Some(quote) => quote.embed(html),
            None => (html, Vec::new()),
        };
        let (from, reply_address) = from::headers(self.from.and_then(|index| self.aliases.get(index)));
        Outgoing {
            from,
            reply_address,
            to: addresses(&self.fields[0]),
            cc: addresses(&self.fields[1]),
            bcc: addresses(&self.fields[2]),
            subject: self.subject.read(cx).value().trim().to_string(),
            text,
            html,
            inline,
            files: self.files.files().to_vec(),
            quote,
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let shortcut = keystroke.modifiers.platform && keystroke.modifiers.shift;
        match keystroke.key.as_str() {
            "escape" => self.escape(window, cx),
            "c" if shortcut => self.show(Field::Cc, window, cx),
            "b" if shortcut => self.show(Field::Bcc, window, cx),
            "a" if shortcut => self.attach(window, cx),
            "y" if keystroke.modifiers.platform && !keystroke.modifiers.shift && !keystroke.modifiers.alt => {
                self.preview_files(window, cx)
            }
            "d" if shortcut => self.discard(window, cx),
            "f" if shortcut => self.toggle_from(window, cx),
            "t" if shortcut => self.toggle_templates(window, cx),
            "l" if shortcut => self.toggle_signatures(window, cx),
            "enter" if shortcut => cx.emit(ComposerEvent::Later),
            "enter"
                if self
                    .confirm
                    .as_ref()
                    .is_some_and(|c| c.focus.is_focused(window)) =>
            {
                self.confirm(cx)
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Split at commas, semicolons and line breaks outside quotes and `<…>`.
/// The last part is the text after the last separator.
pub(crate) fn split_addresses(text: &str) -> Vec<String> {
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
pub(crate) fn parse_address(text: &str) -> Option<Recipient> {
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

pub(crate) fn valid_email(email: &str) -> bool {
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
pub(crate) fn address(recipient: &Recipient) -> String {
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

/// `a`, `a and b`, `a, b and c`.
fn join(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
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
        let row = div()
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
                                .when(state.invalid, |input| input.text_color(p.destructive_text))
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
            .children(toggles);
        // The native web view of the body covers all GPUI content in its
        // bounds, also a deferred popup. So the list is in the flow of the
        // header and pushes the body down.
        match popup {
            Some(popup) => div().flex().flex_col().child(row).child(popup),
            None => row,
        }
    }

    /// The From row, when the account has more than one send-as address.
    fn render_from(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let alias = self.aliases.get(self.from?).filter(|_| self.aliases.len() > 1)?;
        let row = div()
            .flex()
            .items_center()
            .px(PADDING_X)
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(LABEL_WIDTH)
                    .h(CHIP_HEIGHT)
                    .text_color(p.text_tertiary)
                    .child("From"),
            )
            .child(
                div().flex().min_w_0().ml(-BUTTON_PADDING).child(
                    from::button("compose-from", alias, p)
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_from(window, cx)))
                        .test_support(),
                ),
            );
        let Some(picker) = &self.from_picker else {
            return Some(row);
        };
        let list = from::list(
            "compose-from-list",
            &self.aliases,
            picker,
            p,
            cx,
            Self::pick_from,
            Self::key_in_from_list,
        )
        .test_support();
        Some(
            div()
                .flex()
                .flex_col()
                .child(row)
                .child(div().flex().pl(PADDING_X + LABEL_WIDTH).pb(px(8.)).child(list)),
        )
    }

    fn render_popup(&self, popup: &Popup, p: Palette, cx: &mut Context<Self>) -> Div {
        let field = popup.field;
        // The left edge of the chips and of the typed text.
        div().flex().pl(PADDING_X + LABEL_WIDTH).pb(px(8.)).child(
            div()
                .id("compose-suggestion-list")
                .min_w(px(240.))
                .max_w(px(440.))
                .p(px(4.))
                .occlude()
                .rounded(theme::RADIUS_12)
                .bg(p.menu)
                .shadow(p.overlay_shadow())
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
            // The question, the left choice, the right choice, and whether the
            // right choice deletes.
            let (question, left, right, delete) = match &confirm.ask {
                Ask::Discard { saved: true } => (
                    "Discard this draft? Gmail deletes it permanently.".to_string(),
                    "Keep editing",
                    "Discard",
                    true,
                ),
                Ask::Discard { saved: false } => {
                    ("Discard this message?".to_string(), "Keep editing", "Discard", true)
                }
                Ask::NotSaved(error) => (
                    format!("Fax could not save the draft: {error}. Discard the message?"),
                    "Keep editing",
                    "Discard",
                    true,
                ),
                Ask::Changed => (
                    "This draft changed in Gmail.".to_string(),
                    "Open the Gmail version",
                    "Keep mine",
                    false,
                ),
                Ask::Gone => (
                    "This draft was sent or discarded in another app.".to_string(),
                    "Discard",
                    "Save as new draft",
                    false,
                ),
            };
            return footer
                .track_focus(&confirm.focus)
                .child(
                    div()
                        .id("compose-question")
                        .flex_1()
                        .min_w_0()
                        .text_color(p.text_secondary)
                        .child(question)
                        .test_support(),
                )
                .child(
                    text_button("compose-keep", left, p)
                        .on_click(cx.listener(|this, _, window, cx| this.decline(window, cx)))
                        .test_support(),
                )
                .child(
                    footer_button("compose-discard", right)
                        .map(|button| {
                            let (fill, text) = if delete {
                                (p.destructive, p.destructive_foreground)
                            } else {
                                (p.primary, p.primary_text)
                            };
                            button.bg(fill).border_color(fill).text_color(text)
                        })
                        .shadow(p.control_shadow())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                        .test_support(),
                );
        }
        let problem = self.files.problem();
        let ready = self.has_recipient(cx) && !self.waiting && problem.is_none();
        // The first thing that keeps the message from going out.
        let note = match (&self.note, problem, self.waiting) {
            (Some(note), _, _) => Some((note.clone(), p.destructive_text)),
            (None, Some(problem), _) => {
                // Grey while files load. A file that did not load is an error.
                let has = |loading: bool| {
                    self.files.files().iter().any(|f| match f.source {
                        crate::attach::Source::Loading { .. } => loading,
                        crate::attach::Source::Failed(_) => !loading,
                        _ => false,
                    })
                };
                let color = if has(true) && !has(false) { p.text_tertiary } else { p.destructive_text };
                Some((problem, color))
            }
            (None, None, true) => Some(("Loading the original…".to_string(), p.text_tertiary)),
            (None, None, false) => self
                .warning
                .clone()
                .map(|warning| (warning, p.text_secondary))
                .or_else(|| self.saved.clone().map(|saved| (saved, p.text_tertiary))),
        };
        footer
            .child(
                text_button("compose-close", "Close", p)
                    .ml(-BUTTON_PADDING)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .test_support(),
            )
            .child(
                attach_ui::attach_button("compose-attach", p)
                    .on_click(cx.listener(|this, _, window, cx| this.attach(window, cx)))
                    .test_support(),
            )
            .child(
                templates::button("compose-templates", p)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_templates(window, cx)))
                    .test_support(),
            )
            .child(
                signatures_ui::button("compose-signature", p)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_signatures(window, cx)))
                    .test_support(),
            )
            .child(
                crate::ui::discard_button("compose-discard-draft", p)
                    .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx)))
                    .test_support(),
            )
            .child(div().flex_1())
            .children(note.map(|(note, color)| {
                div()
                    .id("compose-note")
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(note)
                    .test_support()
            }))
            .child(
                text_button("compose-later", "Send later", p)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::Later)))
                    .test_support(),
            )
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
                                .bg(p.primary)
                                .border_color(p.primary)
                                .shadow(p.control_shadow())
                                .text_color(p.primary_text)
                                .cursor_pointer()
                                .hover(|style| {
                                    style.bg(p.primary_hover).border_color(p.primary_hover)
                                })
                        } else {
                            // A disabled button is the button at half opacity. GPUI
                            // fades the border and the fill one by one, so the
                            // border is clear.
                            button
                                .bg(p.primary.opacity(0.5))
                                .border_color(gpui_kit::transparent_black())
                                .text_color(p.primary_text.opacity(0.5))
                        }
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                    .test_support(),
            )
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(confirm) = self.confirm.as_mut().filter(|confirm| confirm.focus_next) {
            confirm.focus_next = false;
            confirm.previous = window.focused(cx).filter(|previous| *previous != confirm.focus);
            confirm.focus.focus(window, cx);
        }
        let p = palette(cx);
        let header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(8.))
            .border_b_1()
            .border_color(p.border)
            .children(self.render_from(p, cx))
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
        // The body scrolls in the page, between the fixed header and footer.
        let body = div()
            .id("compose-body")
            .flex_1()
            .min_h_0()
            .child(self.editor.clone());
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

        // In the layout, above the Send button. The web view of the body covers a popup.
        let later = self.later.as_ref().map(|picker| {
            div().flex().flex_none().justify_end().px(PADDING_X).pb(px(8.)).child(
                later::render("compose-later-picker", picker, p, cx, |this| this.later.as_mut(), Self::pick_later)
                    .test_support(),
            )
        });

        // In the layout, below the body. The web view of the body covers a popup.
        let picker = self.templates.as_ref().map(|picker| {
            div().flex().flex_none().px(PADDING_X).pb(px(8.)).child(
                templates::render("compose-templates-picker", picker, p, cx, |this| this.templates.as_mut(), Self::template_done)
                    .test_support(),
            )
        });

        // In the layout, below the body. The web view of the body covers a popup.
        let signature_menu = self.signature_menu.as_ref().map(|picker| {
            let items = self.signature_items(cx);
            div().flex().flex_none().px(PADDING_X).pb(px(8.)).child(
                signatures_ui::menu(
                    "compose-signature-menu",
                    &items,
                    picker,
                    p,
                    cx,
                    Self::pick_signature,
                    Self::key_in_signature_menu,
                )
                .test_support(),
            )
        });

        // The files, in the layout below the body.
        let files = (!self.files.is_empty()).then(|| {
            div()
                .id("compose-files")
                .flex_none()
                .px(PADDING_X)
                .py(px(8.))
                .border_t_1()
                .border_color(p.border)
                .child(attach_ui::render(
                    &self.files,
                    "compose-file",
                    p,
                    cx,
                    Self::remove_file,
                    Self::preview_file,
                ))
                .test_support()
        });

        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .pt(px(96.))
            .pb(px(48.))
            .bg(p.scrim)
            .font_family(theme::FONT)
            .text_size(theme::TEXT_SMALL)
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &IndentInline, window, cx| this.tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &OutdentInline, window, cx| this.tab(-1, window, cx)))
            .on_key_down(cx.listener(Self::key_down))
            // Files dropped outside the body. The body takes its own drops.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach_paths(paths.paths().to_vec(), window, cx)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(720.))
                    .h(px(640.))
                    .max_h_full()
                    .rounded(theme::RADIUS_12)
                    .bg(p.elevated)
                    .shadow(p.overlay_shadow())
                    .overflow_hidden()
                    .child(header)
                    .child(body)
                    .children(files)
                    .children(link)
                    .children(picker)
                    .children(signature_menu)
                    .children(later)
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
        AnyWindowHandle, AppContext as _, Entity, Focusable as _, SharedString, TestAppContext,
        WindowAppearance, WindowOptions,
    };

    use super::{
        Ask, Composer, ComposerEvent, Field, Outgoing, Recipient, Resolution, Suggest, address, parse_address,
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
            // A change only starts the autosave of the app.
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                if *event != ComposerEvent::Changed {
                    events.borrow_mut().push(event.clone())
                }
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
            split_addresses("a@example.com, \"Lee, Ann\" <ann@example.com>; <b,c@example.com>\nrest"),
            ["a@example.com", " \"Lee, Ann\" <ann@example.com>", " <b,c@example.com>", "rest"]
        );
        assert_eq!(parse_address(" a@example.com "), Some(recipient("", "a@example.com")));
        assert_eq!(
            parse_address("Ann Lee <ann@example.com>"),
            Some(recipient("Ann Lee", "ann@example.com"))
        );
        assert_eq!(
            parse_address("\"Lee, Ann\" <ann@example.com>"),
            Some(recipient("Lee, Ann", "ann@example.com"))
        );
        for bad in [
            "ann",
            "ann@x",
            "a b@example.com",
            "a@example.com.",
            "Ann <ann>",
            "a@@example.com",
        ] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
        assert_eq!(address(&recipient("", "a@example.com")), "a@example.com");
        assert_eq!(address(&recipient("Ann Lee", "a@example.com")), "Ann Lee <a@example.com>");
        assert_eq!(
            address(&recipient("Lee, \"Ann\"", "a@example.com")),
            "\"Lee, \\\"Ann\\\"\" <a@example.com>"
        );
    }

    #[gpui_kit::test]
    fn forward_delete_and_left_edit_the_subject(cx: &mut TestAppContext) {
        let (window, composer, _) = open(cx, None);
        let subject = cx.read(|cx| composer.read(cx).subject.clone());
        step(cx, window, |window, cx| subject.update(cx, |subject, cx| subject.focus(window, cx)));
        input(cx, window, "Hello");
        press(cx, window, "left");
        press(cx, window, "left");
        press(cx, window, "delete");
        input(cx, window, "X");
        cx.read(|cx| assert_eq!(subject.read(cx).value(), "HelXo"));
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
        input(cx, window, "a@example.com; \"Lee, Bo\" <bo@example.org>, ");
        assert_eq!(
            to_chips(cx),
            [recipient("", "a@example.com"), recipient("Lee, Bo", "bo@example.org")]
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
            (composer.subject.clone(), composer.editor.clone())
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
        input(cx, window, "Cc Person <cc@example.com>,");
        press(cx, window, "cmd-shift-b");
        assert!(cx.read(|cx| composer.read(cx).fields[2].shown));
        assert!(!shown(cx, window, "compose-show-bcc"));
        input(cx, window, "bcc@example.com");

        press(cx, window, "cmd-enter");
        assert_eq!(
            *events.borrow(),
            [ComposerEvent::Send(Outgoing {
                from: None,
                reply_address: None,
                to: vec!["Ann Lee <ann@example.com>".into()],
                cc: vec!["Cc Person <cc@example.com>".into()],
                bcc: vec!["bcc@example.com".into()],
                subject: "Hello".into(),
                text: "Hi there\n\n-- \nAnn Lee".into(),
                html: "<p style=\"margin:0 0 12px\">Hi there</p><br><div class=\"gmail_signature\"><p>Ann Lee</p></div>"
                    .into(),
                inline: Vec::new(),
                files: Vec::new(),
                quote: None,
            })]
        );
    }

    #[gpui_kit::test]
    fn escape_closes_and_a_discard_asks_first(cx: &mut TestAppContext) {
        let (window, composer, events) = open(cx, None);
        input(cx, window, "zz");
        // Escape closes the dialog. The app saves the draft first.
        press(cx, window, "escape");
        assert_eq!(*events.borrow(), [ComposerEvent::Close]);
        events.borrow_mut().clear();
        // The discard asks, and says that Gmail deletes a saved draft permanently.
        press(cx, window, "cmd-shift-d");
        assert_eq!(
            cx.read(|cx| composer.read(cx).asking().cloned()),
            Some(Ask::Discard { saved: false })
        );
        assert!(events.borrow().is_empty());
        press(cx, window, "escape");
        assert!(cx.read(|cx| composer.read(cx).confirm.is_none()));
        let to = cx.read(|cx| composer.read(cx).fields[0].input.clone());
        assert!(step(cx, window, |window, cx| to
            .focus_handle(cx)
            .is_focused(window)));
        cx.update(|cx| composer.update(cx, |composer, cx| composer.set_saved(Some("Saved".into()), true, cx)));
        press(cx, window, "cmd-shift-d");
        assert_eq!(
            cx.read(|cx| composer.read(cx).asking().cloned()),
            Some(Ask::Discard { saved: true })
        );
        press(cx, window, "enter");
        assert_eq!(*events.borrow(), [ComposerEvent::Discard]);
    }

    #[gpui_kit::test]
    fn a_conflict_asks_and_gives_the_choice(cx: &mut TestAppContext) {
        let (window, composer, events) = open(cx, None);
        cx.update(|cx| composer.update(cx, |composer, cx| composer.ask_soon(Ask::Changed, cx)));
        // Escape does not answer the question.
        press(cx, window, "escape");
        assert!(events.borrow().is_empty());
        press(cx, window, "enter");
        assert_eq!(*events.borrow(), [ComposerEvent::Resolve(Resolution::Mine)]);
        events.borrow_mut().clear();
        cx.update(|cx| composer.update(cx, |composer, cx| composer.ask_soon(Ask::Gone, cx)));
        press(cx, window, "enter");
        assert_eq!(*events.borrow(), [ComposerEvent::Resolve(Resolution::New)]);
    }

    #[gpui_kit::test]
    fn escape_closes_an_empty_message(cx: &mut TestAppContext) {
        let (window, _, events) = open(cx, None);
        press(cx, window, "escape");
        assert_eq!(*events.borrow(), [ComposerEvent::Close]);
    }

    #[gpui_kit::test]
    fn a_key_removes_the_signature(cx: &mut TestAppContext) {
        let (window, composer, _) = open(cx, Some("<p>Ann Lee</p>"));
        press(cx, window, "tab");
        press(cx, window, "tab");
        input(cx, window, "Hi");
        let editor = cx.read(|cx| composer.read(cx).editor.clone());
        assert!(cx.read(|cx| editor.read(cx).has_signature()));
        press(cx, window, "cmd-shift-s");
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
    }

    #[gpui_kit::test]
    fn a_late_signature_goes_in_until_the_user_removes_it(cx: &mut TestAppContext) {
        let (window, composer, _) = open(cx, None);
        let editor = cx.read(|cx| composer.read(cx).editor.clone());
        let signature = || Some(super::Signature::new("<p>Ann Lee</p>".into()));
        cx.update(|cx| composer.update(cx, |c, cx| c.set_signature(signature(), cx)));
        assert!(cx.read(|cx| editor.read(cx).has_signature()));
        press(cx, window, "tab");
        press(cx, window, "tab");
        press(cx, window, "cmd-shift-s");
        // A signature that arrives again does not come back.
        cx.update(|cx| composer.update(cx, |c, cx| c.set_signature(signature(), cx)));
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
    }

    #[gpui_kit::test]
    fn a_template_goes_into_the_body(cx: &mut TestAppContext) {
        let (window, _, events) = open(cx, Some("<p>Ann Lee</p>"));
        cx.update(|cx| {
            cx.set_global(crate::templates::Templates::with(vec![crate::templates::Template {
                name: "Thanks".into(),
                subject: String::new(),
                body: "Thanks, **Ann**.".into(),
            }]))
        });
        input(cx, window, "zed@example.com");
        press(cx, window, "tab");
        press(cx, window, "tab");
        input(cx, window, "Hi. ");
        press(cx, window, "cmd-shift-t");
        assert!(shown(cx, window, "compose-templates-picker"));
        // Escape closes the picker, not the message.
        press(cx, window, "escape");
        assert!(!shown(cx, window, "compose-templates-picker"));
        assert!(events.borrow().is_empty());
        // The button opens it too.
        click(cx, window, "compose-templates");
        input(cx, window, "th");
        press(cx, window, "enter");
        assert!(!shown(cx, window, "compose-templates-picker"));
        press(cx, window, "cmd-enter");
        let sent = match events.borrow().last() {
            Some(ComposerEvent::Send(message)) => message.clone(),
            other => panic!("no send: {other:?}"),
        };
        assert_eq!(sent.text, "Hi. Thanks, Ann.\n\n-- \nAnn Lee");
        assert!(sent.html.starts_with("<p style=\"margin:0 0 12px\">Hi. Thanks, <strong>Ann</strong>.</p>"), "{}", sent.html);
    }

    /// The composer of `open` with one template that has a subject.
    fn with_subject_template(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Composer>) {
        let (window, composer, _) = open(cx, None);
        cx.update(|cx| {
            cx.set_global(crate::templates::Templates::with(vec![crate::templates::Template {
                name: "Invoice".into(),
                subject: "Invoice 2318 is due".into(),
                body: "Due on Friday.".into(),
            }]))
        });
        (window, composer)
    }

    fn saved_subject(cx: &mut TestAppContext, name: &str) -> String {
        cx.read(|cx| {
            let store = cx.global::<crate::templates::Templates>();
            let index = store.matching(name)[0];
            store.get(index).unwrap().subject.clone()
        })
    }

    #[gpui_kit::test]
    fn a_template_fills_an_empty_subject_and_keeps_a_typed_one(cx: &mut TestAppContext) {
        let (window, composer) = with_subject_template(cx);
        let subject = cx.read(|cx| composer.read(cx).subject.clone());
        input(cx, window, "zed@example.com");
        press(cx, window, "tab");
        press(cx, window, "tab");
        press(cx, window, "cmd-shift-t");
        press(cx, window, "enter");
        cx.read(|cx| assert_eq!(subject.read(cx).value(), "Invoice 2318 is due"));

        // A subject that the user typed stays.
        step(cx, window, |window, cx| subject.update(cx, |subject, cx| subject.focus(window, cx)));
        press(cx, window, "cmd-a");
        input(cx, window, "My subject");
        press(cx, window, "tab");
        press(cx, window, "cmd-shift-t");
        press(cx, window, "enter");
        cx.read(|cx| assert_eq!(subject.read(cx).value(), "My subject"));

        // A save keeps the subject of the message.
        press(cx, window, "cmd-shift-t");
        press(cx, window, "up");
        press(cx, window, "enter");
        assert!(shown(cx, window, "templates-subject"));
        input(cx, window, "Copy");
        press(cx, window, "enter");
        assert_eq!(saved_subject(cx, "copy"), "My subject");
    }

    #[gpui_kit::test]
    fn an_answer_saves_no_subject(cx: &mut TestAppContext) {
        let (window, composer) = with_subject_template(cx);
        step(cx, window, |window, cx| {
            composer.update(cx, |c, cx| {
                c.respond(vec![recipient("Ann Lee", "ann@example.com")], Vec::new(), "Re: Hello".into(), None, window, cx)
            })
        });
        input(cx, window, "Thanks.");
        press(cx, window, "cmd-shift-t");
        press(cx, window, "up");
        press(cx, window, "enter");
        assert!(!shown(cx, window, "templates-subject"));
        input(cx, window, "Reply");
        press(cx, window, "enter");
        // The subject of the thread is not a subject of the user.
        assert_eq!(saved_subject(cx, "reply"), "");
        press(cx, window, "escape");
        // An insert keeps the subject of the thread.
        press(cx, window, "cmd-shift-t");
        input(cx, window, "invoice");
        press(cx, window, "enter");
        cx.read(|cx| assert_eq!(composer.read(cx).subject.read(cx).value(), "Re: Hello"));
    }

    #[gpui_kit::test]
    fn the_from_address_and_its_signature(cx: &mut TestAppContext) {
        let alias = |email: &str, name: &str, signature: Option<&str>| crate::gmail::Alias {
            email: email.into(),
            name: name.into(),
            reply_to: (email == "team@example.com").then(|| "help@example.com".into()),
            signature: signature.map(Into::into),
            default: email == "me@example.com",
            primary: email == "me@example.com",
        };
        let (window, composer, events) = open(cx, Some("<p>Me</p>"));
        // One address: no From row.
        cx.update(|cx| {
            composer.update(cx, |c, cx| c.set_aliases(vec![alias("me@example.com", "Ann Lee", Some("<p>Me</p>"))], cx))
        });
        assert!(!shown(cx, window, "compose-from"));
        let aliases = vec![
            alias("me@example.com", "Ann Lee", Some("<p>Me</p>")),
            alias("team@example.com", "Halden Team", Some("<p>Team</p>")),
            alias("billing@example.com", "", None),
        ];
        cx.update(|cx| composer.update(cx, |c, cx| c.set_aliases(aliases, cx)));
        let from = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).from().map(String::from));
        assert_eq!(from(cx).as_deref(), Some("me@example.com"));
        assert!(shown(cx, window, "compose-from"));

        // The key opens the list, the arrows move, Enter chooses.
        press(cx, window, "cmd-shift-f");
        assert!(shown(cx, window, "compose-from-list"));
        press(cx, window, "down");
        press(cx, window, "enter");
        assert!(!shown(cx, window, "compose-from-list"));
        assert_eq!(from(cx).as_deref(), Some("team@example.com"));
        // Escape closes the list and not the dialog.
        press(cx, window, "cmd-shift-f");
        press(cx, window, "escape");
        assert!(!shown(cx, window, "compose-from-list"));
        assert!(events.borrow().is_empty());

        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = match events.borrow().last() {
            Some(ComposerEvent::Send(message)) => message.clone(),
            other => panic!("no send: {other:?}"),
        };
        assert_eq!(sent.from.as_deref(), Some("Halden Team <team@example.com>"));
        assert_eq!(sent.reply_address.as_deref(), Some("help@example.com"));
        assert!(sent.html.contains("<p>Team</p>") && !sent.html.contains("<p>Me</p>"), "{}", sent.html);

        // An address without a signature, then a signature that the user removed.
        let editor = cx.read(|cx| composer.read(cx).editor.clone());
        cx.update(|cx| composer.update(cx, |c, cx| c.set_from("billing@example.com", true, cx)));
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
        cx.update(|cx| composer.update(cx, |c, cx| c.set_from("me@example.com", true, cx)));
        assert!(cx.read(|cx| editor.read(cx).has_signature()));
        press(cx, window, "tab");
        press(cx, window, "tab");
        press(cx, window, "cmd-shift-s");
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
        cx.update(|cx| composer.update(cx, |c, cx| c.set_from("team@example.com", true, cx)));
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
    }

    fn two_addresses() -> Vec<crate::gmail::Alias> {
        let alias = |email: &str, name: &str, signature: &str| crate::gmail::Alias {
            email: email.into(),
            name: name.into(),
            reply_to: None,
            signature: Some(signature.into()),
            default: email == "me@example.com",
            primary: email == "me@example.com",
        };
        vec![
            alias("me@example.com", "Ann Lee", "<p>Me</p>"),
            alias("team@example.com", "Halden Team", "<p>Team</p>"),
        ]
    }

    fn fax_signatures() -> crate::signatures::Signatures {
        crate::signatures::Signatures::with(vec![crate::signatures::FaxSignature {
            id: "short".into(),
            name: "Short".into(),
            html: "<p>Ann · Example Ltd.</p>".into(),
        }])
    }

    #[gpui_kit::test]
    fn the_menu_chooses_the_signature_and_a_new_from_address_keeps_it(cx: &mut TestAppContext) {
        let (window, composer, _) = open(cx, Some("<p>Me</p>"));
        cx.update(|cx| cx.set_global(fax_signatures()));
        cx.update(|cx| composer.update(cx, |c, cx| c.set_aliases(two_addresses(), cx)));
        let editor = cx.read(|cx| composer.read(cx).editor.clone());
        let key = |cx: &mut TestAppContext| cx.read(|cx| editor.read(cx).signature_key().map(String::from));
        assert_eq!(key(cx).as_deref(), Some("gmail:me@example.com"));
        press(cx, window, "tab");
        press(cx, window, "tab");
        input(cx, window, "Hi");

        // The rows: no signature, the two Gmail signatures, "Short". The check is
        // at the signature of the message.
        press(cx, window, "cmd-shift-l");
        assert!(shown(cx, window, "compose-signature-menu"));
        press(cx, window, "down");
        press(cx, window, "down");
        press(cx, window, "enter");
        assert!(!shown(cx, window, "compose-signature-menu"));
        assert_eq!(key(cx).as_deref(), Some("fax:short"));

        // A chosen signature stays after a change of the From address.
        cx.update(|cx| composer.update(cx, |c, cx| c.set_from("team@example.com", true, cx)));
        assert_eq!(key(cx).as_deref(), Some("fax:short"));

        // "No signature", then cmd-shift-s puts back the default of the address.
        press(cx, window, "cmd-shift-l");
        press(cx, window, "up");
        press(cx, window, "up");
        press(cx, window, "up");
        press(cx, window, "enter");
        assert!(!cx.read(|cx| editor.read(cx).has_signature()));
        press(cx, window, "cmd-shift-s");
        assert_eq!(key(cx).as_deref(), Some("gmail:team@example.com"));
    }

    #[gpui_kit::test]
    fn a_new_message_gets_the_new_default_of_its_address(cx: &mut TestAppContext) {
        let (_, composer, _) = open(cx, Some("<p>Me</p>"));
        cx.update(|cx| {
            let mut store = fax_signatures();
            let short = crate::signatures::Choice::Fax("short".into());
            store.set_default("me@example.com", crate::signatures::Use::New, short).unwrap();
            cx.set_global(store);
        });
        cx.update(|cx| composer.update(cx, |c, cx| c.set_aliases(two_addresses(), cx)));
        let editor = cx.read(|cx| composer.read(cx).editor.clone());
        assert_eq!(cx.read(|cx| editor.read(cx).signature_key().map(String::from)).as_deref(), Some("fax:short"));
        // The other address has no default, so it gets its Gmail signature.
        cx.update(|cx| composer.update(cx, |c, cx| c.set_from("team@example.com", true, cx)));
        assert_eq!(
            cx.read(|cx| editor.read(cx).signature_key().map(String::from)).as_deref(),
            Some("gmail:team@example.com")
        );
    }
}
