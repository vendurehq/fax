//! The attachments of the open thread: the rows in the mail page, the file
//! picker (`v`), "Open", "Save", the Quick Look preview and the inline
//! `cid:` images.
//!
//! A row in the page is a link with the token of the page. A click on it is a
//! navigation, which `mail_web_view` gives to `file_link`. The bytes load on a
//! background thread and go to a file at once.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::base::async_util::{Sender, unbounded};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Fax;
use super::actions::kbd;
use crate::attachments::{self, MAX_IMAGE, MAX_IMAGES};
use crate::gmail::{Attachment, Gmail, Thread};
use crate::mail_html::{self, FileAction};
use crate::quick_look::{self, Event};
use crate::theme::{self, Palette};

const ROWS: f32 = 8.;
const ROW_HEIGHT: Pixels = px(36.);

#[derive(Default)]
pub(super) struct Files {
    /// The token of the page in the mail web view. Each page has a new one.
    pub(super) token: String,
    /// The `data:` URLs of the inline images of `thread`, by message id and
    /// Content-ID.
    pub(super) inline: HashMap<(String, String), String>,
    /// The thread whose inline images `inline` has or loads.
    thread: Option<String>,
    /// The inline images of `thread` that loaded or load now, by message id and
    /// Content-ID. An image whose load failed is not in it, so it loads again.
    asked: HashSet<(String, String)>,
    /// The attachments whose bytes load, by message id and part id.
    pub(super) busy: HashMap<(String, String), FileAction>,
    pub(super) picker: Option<Picker>,
    /// The file of the list that the Quick Look panel shows or loads.
    pub(super) preview: Option<Preview>,
    /// The file of a chip of an outgoing message that the panel shows. See
    /// `attach_preview`. The panel shows one file, so this and `preview`
    /// are never both set.
    pub(super) chip: Option<super::attach_preview::ChipPreview>,
    /// Where the panel sends its keys. See `quick_look_events`.
    events: Option<Sender<Event>>,
}

pub(super) struct Preview {
    /// The message id and the part id.
    key: (String, String),
    /// The file that the panel shows. `None` while the bytes load.
    path: Option<PathBuf>,
}

pub(super) struct Picker {
    input: Entity<InputState>,
    highlight: usize,
    _events: Subscription,
}

/// A new token for a page: 128 random bits.
pub(super) fn token() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Fax {
    /// A click on a row of the mail page. A click on the row shows the file in
    /// Quick Look, and a Command-click opens it with the default app. Links of
    /// the mail itself and links of an older page have another token and do
    /// nothing.
    pub(super) fn file_link(&mut self, url: &str, command: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((action, message, part)) = mail_html::parse_link(url, &self.files.token) else {
            return;
        };
        if action == FileAction::Open && !command {
            return self.preview(&message, &part, cx);
        }
        self.file_action(&message, &part, action, window, cx);
    }

    /// The attachment `part` of the message `message` of the open thread.
    fn attachment(&self, message: &str, part: &str) -> Option<Attachment> {
        let thread = self.selected_thread()?;
        let message = thread.messages.iter().find(|m| m.id == message)?;
        message
            .attachments
            .iter()
            .find(|a| a.part_id == part)
            .cloned()
    }

    /// Open the attachment with the default app of macOS, or save it in
    /// Downloads. Only document types open. The bytes load in the background,
    /// and the status line shows it meanwhile.
    pub(super) fn file_action(
        &mut self,
        message: &str,
        part: &str,
        action: FileAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(attachment), Some(gmail)) = (self.attachment(message, part), self.gmail.clone())
        else {
            return;
        };
        let name = attachments::safe_name(&attachment.name);
        if action == FileAction::Open && !attachments::safe_to_open(&name) {
            let kind = match attachments::extension(&name) {
                extension if extension.is_empty() => "files without a type".to_string(),
                extension => format!(".{extension} files"),
            };
            return self.set_status(
                format!("Fax does not open {kind}. Save it with ⌘↵ in the file list (V)"),
                cx,
            );
        }
        let key = (message.to_string(), part.to_string());
        if self.files.busy.contains_key(&key) {
            return;
        }
        self.files.busy.insert(key.clone(), action);
        let verb = match action {
            FileAction::Open => "Opening",
            FileAction::Save => "Saving",
        };
        self.set_status(format!("{verb} {name}…"), cx);
        let demo = self.fixture.is_some();
        let message = message.to_string();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { write(&gmail, &message, &attachment, action, demo) })
                .await;
            this.update(cx, |this, cx| {
                this.files.busy.remove(&key);
                // A sign-out ended the session meanwhile.
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                match (result, action) {
                    (Ok(_), FileAction::Open) => this.set_status(format!("Opened {name}"), cx),
                    (Ok(path), FileAction::Save) => this.show_saved(path, cx),
                    (Err(error), FileAction::Open) => {
                        this.set_status(format!("Not opened: {error}"), cx)
                    }
                    (Err(error), FileAction::Save) => {
                        this.set_status(format!("Not saved: {error}"), cx)
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The notice after a save: the name and "Show in Finder". The status line
    /// has the path, because the notice has the width of the list only.
    fn show_saved(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let file = path
            .file_name()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_default();
        let shown = match (dirs::home_dir(), path.parent()) {
            (Some(home), Some(dir)) if dir.starts_with(&home) => format!(
                "~/{}",
                path.strip_prefix(&home).unwrap_or(&path).display()
            ),
            _ => path.display().to_string(),
        };
        self.set_status(format!("Saved to {shown}"), cx);
        self.show_reveal(format!("Saved {}", attachments::short_name(&file, 24)), path, cx);
    }

    /// Show the file of the notice in Finder (`⌥⌘R`).
    pub(super) fn reveal_saved(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.notice.as_ref().and_then(|n| n.reveal.clone()) else {
            return;
        };
        if let Err(error) = attachments::launch(&path, true) {
            self.set_status(format!("Not shown: {error}"), cx);
        }
    }

    /// A scene shows a save that loads: see `Step::Busy`.
    pub(super) fn show_busy(&mut self, name: &str, cx: &mut Context<Self>) {
        let found = self
            .thread_files()
            .into_iter()
            .find(|(_, attachment)| attachment.name == name);
        if let Some((message, attachment)) = found {
            self.files
                .busy
                .insert((message, attachment.part_id), FileAction::Save);
            self.set_status(format!("Saving {name}…"), cx);
        }
    }

    /// A scene shows a preview that loads. No request goes out.
    pub(super) fn show_previewing(&mut self, name: &str, cx: &mut Context<Self>) {
        let found = self.picker_files(cx).into_iter().position(|(_, a)| a.name == name);
        let (Some(index), Some(picker)) = (found, &mut self.files.picker) else {
            return;
        };
        picker.highlight = index;
        let (message, attachment) = self.picker_files(cx).swap_remove(index);
        self.files.preview = Some(Preview {
            key: (message, attachment.part_id),
            path: None,
        });
        cx.notify();
    }

    // ---- inline images ----

    /// Load the inline images of the open thread that did not load yet, when its
    /// bodies are there. Images with their bytes in the message go in at once.
    /// The others load in one background job, one `messages.attachments.get`
    /// each, and the page loads again when all are there.
    pub(super) fn load_images(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.selected_thread() else {
            return;
        };
        if self.partial(&thread.id) {
            return;
        }
        let id = thread.id.clone();
        let mut total = 0;
        let mut wanted = Vec::new();
        for message in &thread.messages {
            for image in attachments::images(message) {
                total += image.size;
                if total > MAX_IMAGES {
                    break;
                }
                if let Some(content_id) = &image.content_id {
                    wanted.push((message.id.clone(), content_id.clone(), image.clone()));
                }
            }
        }
        if self.files.thread.as_ref() != Some(&id) {
            self.files.thread = Some(id.clone());
            self.files.inline.clear();
            self.files.asked.clear();
        }
        let asked = &mut self.files.asked;
        wanted.retain(|(message, content_id, _)| asked.insert((message.clone(), content_id.clone())));
        let mut remote = Vec::new();
        for (message, content_id, image) in wanted {
            match &image.body {
                crate::gmail::AttachmentBody::Data(bytes) => {
                    if let Some(url) = attachments::data_url(bytes) {
                        self.files.inline.insert((message, content_id), url);
                    }
                }
                crate::gmail::AttachmentBody::Id(_) => remote.push((message, content_id, image)),
            }
        }
        let Some(gmail) = self.gmail.clone().filter(|_| !remote.is_empty()) else {
            return;
        };
        let keys: HashSet<(String, String)> =
            remote.iter().map(|(message, content_id, _)| (message.clone(), content_id.clone())).collect();
        cx.spawn(async move |this, cx| {
            let (urls, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut urls = Vec::new();
                    for (message, content_id, image) in remote {
                        match gmail.attachment(&message, &image) {
                            Ok(bytes) if bytes.len() as u64 <= MAX_IMAGE => {
                                urls.extend(
                                    attachments::data_url(&bytes)
                                        .map(|url| ((message, content_id), url)),
                                );
                            }
                            Ok(_) => {}
                            Err(error) => return (urls, Some(error)),
                        }
                    }
                    (urls, None)
                })
                .await;
            this.update(cx, |this, cx| {
                // The user opened another thread meanwhile.
                if this.files.thread.as_ref() != Some(&id) || this.selected.as_ref() != Some(&id)
                {
                    return;
                }
                if let Some(error) = error {
                    this.set_status(format!("Images not loaded: {error}"), cx);
                    // The next load of the thread tries the others again.
                    let loaded: HashSet<&(String, String)> = urls.iter().map(|(key, _)| key).collect();
                    this.files.asked.retain(|key| loaded.contains(key) || !keys.contains(key));
                }
                if !urls.is_empty() {
                    this.files.inline.extend(urls);
                    this.load_mail(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- file picker ----

    /// The attachments of the open thread that the rows show, with their message.
    fn thread_files(&self) -> Vec<(String, Attachment)> {
        self.selected_thread().map(listed_in).unwrap_or_default()
    }

    fn picker_files(&self, cx: &App) -> Vec<(String, Attachment)> {
        let Some(picker) = &self.files.picker else {
            return Vec::new();
        };
        let filter = picker.input.read(cx).value().to_lowercase();
        self.thread_files()
            .into_iter()
            .filter(|(_, attachment)| attachment.name.to_lowercase().contains(filter.trim()))
            .collect()
    }

    /// The file list (`v`). Enter opens the highlighted file, ⌘Enter saves it.
    pub(super) fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread_files().is_empty() {
            return self.set_status("No attachments", cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter attachments…"));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(picker) = &mut this.files.picker {
                        picker.highlight = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, .. } => {
                    let highlight = this.files.picker.as_ref().map_or(0, |p| p.highlight);
                    if !*secondary {
                        return this.toggle_preview(highlight, cx);
                    }
                    if let Some((message, part)) = this.list_key(highlight, cx) {
                        this.file_action(&message, &part, FileAction::Save, window, cx);
                    }
                }
                _ => {}
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.files.picker = Some(Picker {
            input,
            highlight: 0,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn close_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_preview(cx);
        self.files.picker = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn move_file_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.picker_files(cx).len();
        if let Some(picker) = &mut self.files.picker
            && count > 0
        {
            picker.highlight = picker.highlight.saturating_add_signed(delta).min(count - 1);
            let highlight = picker.highlight;
            if self.files.preview.is_some()
                && let Some((message, part)) = self.list_key(highlight, cx)
            {
                self.preview(&message, &part, cx);
            }
            cx.notify();
        }
    }

    // ---- Quick Look ----

    /// Space, or the preview button of a row: show file `index` of the list in
    /// the Quick Look panel, or close the panel when it shows this file.
    fn toggle_preview(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(key) = self.list_key(index, cx) else {
            return;
        };
        if let Some(picker) = &mut self.files.picker {
            picker.highlight = index;
        }
        match &self.files.preview {
            Some(preview) if preview.key == key => self.end_preview(cx),
            _ => self.preview(&key.0, &key.1, cx),
        }
    }

    /// The message id and the part id of file `index` of the list.
    fn list_key(&self, index: usize, cx: &App) -> Option<(String, String)> {
        let files = self.picker_files(cx);
        let (message, attachment) = files.get(index)?;
        Some((message.clone(), attachment.part_id.clone()))
    }

    /// Open file `index` of the list with the default app of macOS
    /// (Command-click, `⌘O`).
    fn open_in_app(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((message, part)) = self.list_key(index, cx) else {
            return;
        };
        if let Some(picker) = &mut self.files.picker {
            picker.highlight = index;
        }
        self.end_preview(cx);
        self.file_action(&message, &part, FileAction::Open, window, cx);
    }

    /// Show the attachment `part` of `message` in the Quick Look panel. The
    /// bytes load as for "Open" (one `messages.attachments.get`, 20 units,
    /// unless they came with the message) and go to a private file. The panel
    /// opens when the file is there. The file of the last preview goes away.
    fn preview(&mut self, message: &str, part: &str, cx: &mut Context<Self>) {
        let (Some(attachment), Some(gmail)) = (self.attachment(message, part), self.gmail.clone()) else {
            return;
        };
        let message = message.to_string();
        let key = (message.clone(), attachment.part_id.clone());
        if self.files.preview.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        self.end_chip_preview(cx);
        if let Some(path) = self.files.preview.take().and_then(|p| p.path) {
            let _ = fs::remove_file(path);
        }
        self.files.preview = Some(Preview {
            key: key.clone(),
            path: None,
        });
        let events = self.quick_look_events(cx);
        let demo = self.fixture.is_some();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { write_preview(&gmail, &message, &attachment, demo) })
                .await;
            this.update(cx, |this, cx| {
                // A sign-out, another file or the end of the preview came meanwhile.
                let same = this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session));
                let preview = this
                    .files
                    .preview
                    .as_mut()
                    .filter(|p| same && p.key == key && p.path.is_none());
                match (preview, result) {
                    (Some(preview), Ok(path)) => {
                        quick_look::show(&path, events);
                        preview.path = Some(path);
                    }
                    (None, Ok(path)) => {
                        let _ = fs::remove_file(path);
                    }
                    (Some(_), Err(error)) => {
                        this.files.preview = None;
                        this.set_status(format!("Not shown: {error}"), cx);
                    }
                    (None, Err(_)) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Close the panel and remove its file.
    pub(super) fn end_preview(&mut self, cx: &mut Context<Self>) {
        self.end_chip_preview(cx);
        let Some(preview) = self.files.preview.take() else {
            return;
        };
        quick_look::close();
        if let Some(path) = preview.path {
            let _ = fs::remove_file(path);
        }
        cx.notify();
    }

    /// Escape ends the preview first, then closes the file list.
    pub(super) fn escape_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.preview.is_some() {
            return self.end_preview(cx);
        }
        self.close_files(window, cx);
    }

    /// A key of the panel, when the panel is the key window, or its end.
    pub(super) fn quick_look_event(&mut self, event: Event, cx: &mut Context<Self>) {
        // The panel shows one file of a chip: the arrows do nothing.
        if self.files.chip.is_some() {
            if matches!(event, Event::Close | Event::Closed) {
                self.end_chip_preview(cx);
            }
            return;
        }
        if self.files.preview.is_none() {
            return;
        }
        match event {
            Event::Up => self.move_file_highlight(-1, cx),
            Event::Down => self.move_file_highlight(1, cx),
            Event::Close | Event::Closed => self.end_preview(cx),
        }
    }

    /// The channel of the panel. The panel calls back outside GPUI, so its
    /// events come to `quick_look_event` through a task.
    pub(super) fn quick_look_events(&mut self, cx: &mut Context<Self>) -> Sender<Event> {
        if let Some(events) = &self.files.events {
            return events.clone();
        }
        let (events, received) = unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = received.recv().await {
                if this.update(cx, |this, cx| this.quick_look_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.files.events = Some(events.clone());
        events
    }

    /// A dialog as the label picker. The web view is hidden while it shows.
    pub(super) fn render_files(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let picker = self.files.picker.as_ref()?;
        let files = self.picker_files(cx);
        let rows = files.iter().enumerate().map(|(index, (message, attachment))| {
            let key = (message.clone(), attachment.part_id.clone());
            let busy = self.files.busy.get(&key).copied();
            let loading = self.files.preview.as_ref().is_some_and(|p| p.key == key && p.path.is_none());
            let save_key = key.clone();
            div()
                .id(SharedString::from(format!("file-{}-{}", message, attachment.part_id)))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(ROW_HEIGHT)
                .pl(px(12.))
                .pr(px(4.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(index == picker.highlight, |row| row.bg(p.selected))
                .hover(|style| style.bg(p.hover))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.modifiers().platform {
                        this.open_in_app(index, window, cx);
                    } else {
                        this.toggle_preview(index, cx);
                    }
                }))
                .child(super::icon(attachments::icon_name(attachment), p.text_tertiary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(attachments::short_name(&attachment.name, 48)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(match busy {
                            Some(FileAction::Open) => "Opening…".to_string(),
                            Some(FileAction::Save) => "Saving…".to_string(),
                            None if loading => "Loading…".to_string(),
                            None => attachments::size(attachment.size),
                        }),
                )
                .child(
                    super::with_tip(
                        super::icon_button(
                            SharedString::from(format!("open-{}-{}", message, attachment.part_id)),
                            if busy == Some(FileAction::Open) { "loader-circle" } else { "external-link" },
                            p,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_in_app(index, window, cx)
                        })),
                        "Open in app",
                        "⌘O",
                    )
                    .test_support(),
                )
                .child(
                    super::icon_button(
                        SharedString::from(format!("save-{}-{}", message, attachment.part_id)),
                        if busy == Some(FileAction::Save) { "loader-circle" } else { "download" },
                        p,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.file_action(&save_key.0, &save_key.1, FileAction::Save, window, cx)
                    })),
                )
                .test_support()
        });
        let list = div()
            .id("file-list")
            .flex()
            .flex_col()
            .py(px(4.))
            .max_h(ROW_HEIGHT * ROWS + px(8.))
            .overflow_y_scroll()
            .children(rows)
            .when(files.is_empty(), |list| {
                list.child(
                    div()
                        .h(ROW_HEIGHT)
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .text_color(p.text_tertiary)
                        .child("No attachments"),
                )
            });
        let hints = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(12.))
            .h(px(36.))
            .px(px(12.))
            .border_t_1()
            .border_color(p.border)
            .text_size(theme::TEXT_MINI)
            .text_color(p.text_tertiary)
            .child(div().flex().items_center().gap(px(6.)).child("Preview").child(kbd("↵", p)))
            .child(div().flex().items_center().gap(px(6.)).child("Open in app").child(kbd("⌘O", p)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child("Save to Downloads")
                    .child(kbd("⌘↵", p)),
            );
        let dialog = div()
            .id("files")
            .flex()
            .flex_col()
            .w(px(480.))
            .h_auto()
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_file_highlight(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_file_highlight(1, cx)))
            // Before the filter field. An empty filter takes no space: Space
            // shows the preview.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(picker) = &this.files.picker else {
                    return;
                };
                let (highlight, empty) = (picker.highlight, picker.input.read(cx).value().is_empty());
                let modifiers = event.keystroke.modifiers;
                match event.keystroke.key.as_str() {
                    "space" if empty && !modifiers.modified() => this.toggle_preview(highlight, cx),
                    "o" if modifiers.platform && !modifiers.shift && !modifiers.alt => {
                        this.open_in_app(highlight, window, cx)
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(super::icon("paperclip", p.text_tertiary))
                    .child(
                        div().flex_1().child(
                            Input::new(&picker.input)
                                .appearance(false)
                                .px_0()
                                .text_size(theme::TEXT_REGULAR),
                        ),
                    ),
            )
            .child(list)
            .child(hints);
        Some(
            div()
                .id("files-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_files(window, cx)))
                .child(dialog),
        )
    }
}

/// The attachments that the rows of a thread show, with their message id.
pub(super) fn listed_in(thread: &Thread) -> Vec<(String, Attachment)> {
    thread
        .messages
        .iter()
        .flat_map(|message| {
            attachments::listed(message)
                .into_iter()
                .map(|attachment| (message.id.clone(), attachment.clone()))
        })
        .collect()
}

/// Load the bytes and write the file. The bytes leave memory when it returns.
fn write(
    gmail: &Gmail,
    message: &str,
    attachment: &Attachment,
    action: FileAction,
    demo: bool,
) -> anyhow::Result<PathBuf> {
    // The directory first, so that a test build loads nothing.
    let dir = match action {
        FileAction::Open => attachments::open_dir()?,
        FileAction::Save => attachments::save_dir(demo)?,
    };
    let bytes = gmail.attachment(message, attachment)?;
    let path = attachments::write_new(&dir, &attachment.name, &bytes)?;
    drop(bytes);
    if action == FileAction::Open {
        attachments::launch(&path, false)?;
    }
    Ok(path)
}

/// Load the bytes of a preview and write its file. Demo mode writes into
/// `fax-demo`. A test build and a capture write nothing.
fn write_preview(gmail: &Gmail, message: &str, attachment: &Attachment, demo: bool) -> anyhow::Result<PathBuf> {
    // The directory first, so that a test build loads nothing.
    let dir = attachments::preview_dir(demo)?;
    let bytes = gmail.attachment(message, attachment)?;
    attachments::write_new(&dir, &attachment.name, &bytes)
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::path::PathBuf;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use super::Preview;
    use crate::ui::Fax;
    use crate::ui::test_support::{inbox, input, open, press};

    fn with_attachments(fax: &mut Fax, id: &str) {
        use crate::gmail::{Attachment, AttachmentBody};
        let thread = fax.threads.iter_mut().find(|t| t.id == id).unwrap();
        let file = |part: &str, name: &str, mime: &str| Attachment {
            part_id: part.into(),
            name: name.into(),
            mime_type: mime.into(),
            size: 4,
            content_id: None,
            inline: false,
            body: AttachmentBody::Data(b"data".to_vec()),
        };
        let message = &mut thread.messages[0];
        message.attachments = vec![
            file("1", "report.pdf", "application/pdf"),
            file("2", "tool.command", "application/octet-stream"),
        ];
        message.has_attachment = true;
    }

    /// A message with the inline image `cid`, with its bytes in the message.
    fn with_image(message: &mut crate::gmail::Message, cid: &str) {
        use crate::gmail::{Attachment, AttachmentBody};
        message.html = Some(format!("<img src=\"cid:{cid}\">"));
        message.attachments = vec![Attachment {
            part_id: "1".into(),
            name: format!("{cid}.png"),
            mime_type: "image/png".into(),
            size: 8,
            content_id: Some(cid.into()),
            inline: true,
            body: AttachmentBody::Data(b"\x89PNG\r\n\x1a\n".to_vec()),
        }];
    }

    /// A message with an inline image arrives while its thread is open. Its image
    /// shows too.
    #[gpui_kit::test]
    fn the_image_of_a_new_message_of_the_open_thread_loads(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| with_image(&mut fax.threads[1].messages[0], "first")));
        open(cx, window, "b");
        let loaded = |cx: &mut TestAppContext| {
            let mut keys: Vec<String> = cx.read(|cx| fax.read(cx).files.inline.keys().map(|(_, cid)| cid.clone()).collect());
            keys.sort();
            keys
        };
        assert_eq!(loaded(cx), ["first"]);
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                let thread = &mut fax.threads[1];
                let mut new = thread.messages[0].clone();
                new.id = "b-2".into();
                with_image(&mut new, "second");
                thread.messages.push(new);
                fax.load_images(cx);
            })
        });
        assert_eq!(loaded(cx), ["first", "second"]);
    }

    #[gpui_kit::test]
    fn only_the_rows_of_the_page_open_or_save_a_file(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        let link = |cx: &mut TestAppContext, url: String| {
            // As a Command-click: open with the default app.
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| fax.file_link(&url, true, window, cx))
            })
            .unwrap();
            cx.run_until_parked();
        };
        let (token, message) = cx.read(|cx| {
            let fax = fax.read(cx);
            (fax.files.token.clone(), fax.selected_thread().unwrap().messages[0].id.clone())
        });
        let status = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).status.to_string());
        assert_eq!(token.len(), 32);
        let before = status(cx);
        // A link in the mail does not know the token.
        link(cx, format!("fax-attachment:{}/save/{message}/1", "0".repeat(32)));
        link(cx, format!("fax-attachment:/open/{message}/1"));
        assert_eq!(status(cx), before);
        // A program file does not open.
        link(cx, format!("fax-attachment:{token}/open/{message}/2"));
        assert!(status(cx).starts_with("Fax does not open .command files"), "{}", status(cx));
        // A test build writes no file.
        link(cx, format!("fax-attachment:{token}/save/{message}/1"));
        assert_eq!(status(cx), "Not saved: A test build saves no files");
        link(cx, format!("fax-attachment:{token}/open/{message}/1"));
        assert_eq!(status(cx), "Not opened: A test build opens no files");
        cx.read(|cx| assert!(fax.read(cx).files.busy.is_empty()));
        // A click without Command shows each type in Quick Look.
        let url = format!("fax-attachment:{token}/open/{message}/2");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.file_link(&url, false, window, cx))
        })
        .unwrap();
        cx.read(|cx| {
            let preview = fax.read(cx).files.preview.as_ref().map(|p| p.key.clone());
            assert_eq!(preview, Some((message.clone(), "2".into())));
        });
        cx.run_until_parked();
        assert_eq!(status(cx), "Not shown: A test build shows no previews");
        // A new page has a new token, and the old one does nothing.
        cx.update(|cx| fax.update(cx, |fax, cx| fax.load_mail(cx)));
        cx.read(|cx| assert_ne!(fax.read(cx).files.token, token));
    }

    #[gpui_kit::test]
    fn the_file_list_opens_with_v_and_hides_the_mail(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        open(cx, window, "a");
        press(cx, window, "v");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.files.picker.is_none());
            assert_eq!(fax.status, "No attachments");
        });
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        cx.read(|cx| assert!(fax.read(cx).selected_thread().unwrap().has_attachment()));
        press(cx, window, "v");
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_some()));
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_none()));
    }

    /// The file list of thread "b" with two files, and the id of their message.
    fn file_list(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>, String) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        press(cx, window, "v");
        let message = cx.read(|cx| fax.read(cx).selected_thread().unwrap().messages[0].id.clone());
        (window, fax, message)
    }

    /// A file in a new temporary directory, as the panel of part `part` shows it.
    fn shown(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, message: &str, part: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-test-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("report.pdf");
        std::fs::write(&path, b"data").unwrap();
        let preview = Preview {
            key: (message.into(), part.into()),
            path: Some(path.clone()),
        };
        cx.update(|cx| fax.update(cx, |fax, _| fax.files.preview = Some(preview)));
        path
    }

    fn previewed(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<String> {
        cx.read(|cx| fax.read(cx).files.preview.as_ref().map(|p| p.key.1.clone()))
    }

    fn highlight(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> usize {
        cx.read(|cx| fax.read(cx).files.picker.as_ref().unwrap().highlight)
    }

    #[gpui_kit::test]
    fn space_previews_the_highlighted_file_and_types_no_space(cx: &mut TestAppContext) {
        let (window, fax, _) = file_list(cx);
        press(cx, window, "space");
        assert_eq!(previewed(cx, &fax).as_deref(), Some("1"));
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.files.picker.as_ref().unwrap().input.read(cx).value(), "");
            // The row shows the load until the file is there.
            assert!(fax.files.preview.as_ref().unwrap().path.is_none());
        });
        // A test build writes no file and shows no panel.
        cx.run_until_parked();
        assert_eq!(previewed(cx, &fax), None);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.status, "Not shown: A test build shows no previews");
            assert!(fax.files.picker.is_some());
        });
    }

    #[gpui_kit::test]
    fn enter_and_a_click_preview_and_command_opens_with_the_app(cx: &mut TestAppContext) {
        let (window, fax, message) = file_list(cx);
        let status = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).status.to_string());
        press(cx, window, "enter");
        assert_eq!(previewed(cx, &fax).as_deref(), Some("1"));
        cx.run_until_parked();
        assert_eq!(status(cx), "Not shown: A test build shows no previews");
        // A click on a row previews it, a Command-click opens it with the app.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from(format!("file-{message}-1")), cx);
        })
        .unwrap();
        assert_eq!(previewed(cx, &fax).as_deref(), Some("1"));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(SharedString::from(format!("file-{message}-2")), gpui_kit::Modifiers::command(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(previewed(cx, &fax), None);
        assert!(status(cx).starts_with("Fax does not open .command files"), "{}", status(cx));
        assert_eq!(highlight(cx, &fax), 1);
        // ⌘O opens the highlighted file with the app, ⌘↵ saves it.
        press(cx, window, "up");
        press(cx, window, "cmd-o");
        cx.run_until_parked();
        assert_eq!(status(cx), "Not opened: A test build opens no files");
        press(cx, window, "cmd-enter");
        cx.run_until_parked();
        assert_eq!(status(cx), "Not saved: A test build saves no files");
        assert_eq!(previewed(cx, &fax), None);
    }

    #[gpui_kit::test]
    fn space_types_into_a_filter_with_text(cx: &mut TestAppContext) {
        let (window, fax, _) = file_list(cx);
        input(cx, window, "report");
        press(cx, window, "space");
        assert_eq!(previewed(cx, &fax), None);
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert_eq!(fax.files.picker.as_ref().unwrap().input.read(cx).value(), "report ");
        });
    }

    #[gpui_kit::test]
    fn escape_ends_a_preview_of_the_page(cx: &mut TestAppContext) {
        let (window, fax, message) = file_list(cx);
        press(cx, window, "escape");
        let file = shown(cx, &fax, &message, "1");
        press(cx, window, "escape");
        assert_eq!(previewed(cx, &fax), None);
        assert!(!file.exists());
    }

    #[gpui_kit::test]
    fn space_and_escape_end_the_preview_and_remove_its_file(cx: &mut TestAppContext) {
        let (window, fax, message) = file_list(cx);
        let file = shown(cx, &fax, &message, "1");
        press(cx, window, "space");
        assert_eq!(previewed(cx, &fax), None);
        assert!(!file.exists());
        // Escape ends the preview first, then closes the list.
        let file = shown(cx, &fax, &message, "1");
        press(cx, window, "escape");
        assert_eq!(previewed(cx, &fax), None);
        assert!(!file.exists());
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_some()));
        press(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).files.picker.is_none()));
    }

    #[gpui_kit::test]
    fn the_keys_of_the_panel_move_and_end_the_preview(cx: &mut TestAppContext) {
        use crate::quick_look::Event;
        let (window, fax, message) = file_list(cx);
        let event = |cx: &mut TestAppContext, event: Event| {
            cx.update(|cx| fax.update(cx, |fax, cx| fax.quick_look_event(event, cx)));
        };
        // Without a preview, the keys of the panel do nothing.
        event(cx, Event::Down);
        assert_eq!(highlight(cx, &fax), 0);
        let first = shown(cx, &fax, &message, "1");
        press(cx, window, "down");
        assert_eq!(highlight(cx, &fax), 1);
        assert_eq!(previewed(cx, &fax).as_deref(), Some("2"));
        assert!(!first.exists());
        event(cx, Event::Up);
        assert_eq!(highlight(cx, &fax), 0);
        assert_eq!(previewed(cx, &fax).as_deref(), Some("1"));
        let file = shown(cx, &fax, &message, "1");
        event(cx, Event::Closed);
        assert_eq!(previewed(cx, &fax), None);
        assert!(!file.exists());
        let file = shown(cx, &fax, &message, "1");
        event(cx, Event::Close);
        assert!(!file.exists());
    }

    #[gpui_kit::test]
    fn the_open_button_of_a_row_opens_with_the_app(cx: &mut TestAppContext) {
        let (window, fax, message) = file_list(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from(format!("open-{message}-2")), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(highlight(cx, &fax), 1);
        assert_eq!(previewed(cx, &fax), None);
        let status = cx.read(|cx| fax.read(cx).status.to_string());
        assert!(status.starts_with("Fax does not open .command files"), "{status}");
    }

    #[gpui_kit::test]
    fn another_thread_and_a_closed_list_end_the_preview(cx: &mut TestAppContext) {
        let (window, fax, message) = file_list(cx);
        let file = shown(cx, &fax, &message, "1");
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.close_files(window, cx))
        })
        .unwrap();
        assert!(!file.exists());
        press(cx, window, "v");
        let file = shown(cx, &fax, &message, "1");
        cx.update_window(window, |_, window, cx| fax.update(cx, |fax, cx| fax.select("a", window, cx)))
            .unwrap();
        assert_eq!(previewed(cx, &fax), None);
        assert!(!file.exists());
    }
}
