//! The attachments of the open thread: the rows in the mail page, the file
//! picker (`v`), "Open" and "Save", and the inline `cid:` images.
//!
//! A row in the page is a link with the token of the page. A click on it is a
//! navigation, which `mail_web_view` gives to `file_link`. The bytes load on a
//! background thread and go to a file at once.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Fax;
use super::actions::kbd;
use crate::attachments::{self, MAX_IMAGE, MAX_IMAGES};
use crate::gmail::{Attachment, Gmail, Thread};
use crate::mail_html::{self, FileAction};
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
    /// The attachments whose bytes load, by message id and part id.
    pub(super) busy: HashMap<(String, String), FileAction>,
    pub(super) picker: Option<Picker>,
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
    /// A click on a row of the mail page. Links of the mail itself and links of
    /// an older page have another token and do nothing.
    pub(super) fn file_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((action, message, part)) = mail_html::parse_link(url, &self.files.token) else {
            return;
        };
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

    // ---- inline images ----

    /// Load the inline images of the open thread once, when its bodies are
    /// there. Images with their bytes in the message go in at once. The others
    /// load in one background job, one `messages.attachments.get` each, and the
    /// page loads again when all are there.
    pub(super) fn load_images(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.selected_thread() else {
            return;
        };
        if self.partial(&thread.id) || self.files.thread.as_ref() == Some(&thread.id) {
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
        self.files.thread = Some(id.clone());
        self.files.inline.clear();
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
                    if let Some((message, attachment)) = this.picker_files(cx).get(highlight) {
                        let action = if *secondary {
                            FileAction::Save
                        } else {
                            FileAction::Open
                        };
                        let (message, part) = (message.clone(), attachment.part_id.clone());
                        this.file_action(&message, &part, action, window, cx);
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
            cx.notify();
        }
    }

    /// A dialog as the label picker. The web view is hidden while it shows.
    pub(super) fn render_files(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let picker = self.files.picker.as_ref()?;
        let files = self.picker_files(cx);
        let rows = files.iter().enumerate().map(|(index, (message, attachment))| {
            let key = (message.clone(), attachment.part_id.clone());
            let busy = self.files.busy.get(&key).copied();
            let (open_key, save_key) = (key.clone(), key);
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.file_action(&open_key.0, &open_key.1, FileAction::Open, window, cx)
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
                            None => attachments::size(attachment.size),
                        }),
                )
                .child(
                    super::icon_button(
                        SharedString::from(format!("save-{}-{}", message, attachment.part_id)),
                        if busy.is_some() { "loader-circle" } else { "download" },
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
            .child(div().flex().items_center().gap(px(6.)).child("Open").child(kbd("↵", p)))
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

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use gpui_kit::{AppContext as _, TestAppContext};
    use crate::ui::Fax;
    use crate::ui::test_support::{inbox, open, press};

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

    #[gpui_kit::test]
    fn only_the_rows_of_the_page_open_or_save_a_file(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        cx.update(|cx| fax.update(cx, |fax, _| with_attachments(fax, "b")));
        open(cx, window, "b");
        let link = |cx: &mut TestAppContext, url: String| {
            cx.update_window(window, |_, window, cx| {
                fax.update(cx, |fax, cx| fax.file_link(&url, window, cx))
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
}
