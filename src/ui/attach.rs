//! Files on an outgoing message, in the composer and in the reply box: the
//! chips, the open panel, dropped files, and the attachments of a forward,
//! whose bytes load in the background.
//!
//! The chips are in the layout below the editor, never above its web view.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Fax, icon, icon_button, with_tip};
use crate::attach::{self, Attached, Source};
use crate::attachments;
use crate::demo;
use crate::gmail::{Attachment, AttachmentBody};
use crate::theme::{self, Palette};

/// The files of one message, each with the focus of its chip.
#[derive(Default)]
pub(crate) struct FileList {
    files: Vec<Attached>,
    focus: Vec<FocusHandle>,
}

impl FileList {
    pub(crate) fn add(&mut self, files: Vec<Attached>, cx: &mut App) {
        for file in files {
            self.files.push(file);
            // A tab stop, so Tab and Shift-Tab of the window go from chip to chip.
            self.focus.push(cx.focus_handle().tab_stop(true));
        }
    }

    pub(crate) fn remove(&mut self, index: usize) {
        if index < self.files.len() {
            self.files.remove(index);
            self.focus.remove(index);
        }
    }

    pub(crate) fn files(&self) -> &[Attached] {
        &self.files
    }

    pub(crate) fn take(&mut self) -> Vec<Attached> {
        self.focus.clear();
        std::mem::take(&mut self.files)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(crate) fn problem(&self) -> Option<String> {
        attach::problem(&self.files)
    }

    /// The chip that has the focus.
    pub(crate) fn focused(&self, window: &Window) -> Option<usize> {
        self.focus.iter().position(|focus| focus.is_focused(window))
    }

    pub(crate) fn focus(&self, index: usize, window: &mut Window, cx: &mut App) -> bool {
        match self.focus.get(index) {
            Some(focus) => {
                focus.focus(window, cx);
                true
            }
            None => false,
        }
    }

    /// The bytes of the forwarded attachment `part` of `message` loaded.
    pub(crate) fn loaded(&mut self, message: &str, part: &str, result: Result<Vec<u8>, String>) {
        let found = self.files.iter_mut().find(|file| {
            matches!(&file.source, Source::Loading { message: m, part: p } if m == message && p == part)
        });
        if let Some(file) = found {
            file.source = match result {
                Ok(bytes) => {
                    file.size = bytes.len() as u64;
                    Source::Bytes(Arc::new(bytes))
                }
                Err(error) => Source::Failed(error),
            };
        }
    }

    /// The scenes: show the file `name` as bytes that load, or that did
    /// not load.
    pub(crate) fn show(&mut self, name: &str, source: Source) {
        if let Some(file) = self.files.iter_mut().find(|file| file.name == name) {
            file.source = source;
        }
    }
}

/// The attachments of a forwarded original as files of the new message.
/// Bytes that came with the message are there at once. Demo mode has no
/// network and gives fixture bytes.
pub(crate) fn forwarded(message: &str, attachments: Vec<Attachment>, demo: bool) -> Vec<Attached> {
    attachments
        .into_iter()
        .map(|attachment| {
            let source = match attachment.body {
                AttachmentBody::Data(bytes) => Source::Bytes(Arc::new(bytes)),
                AttachmentBody::Id(_) if demo => {
                    Source::Bytes(Arc::new(demo::file_bytes(attachment.size)))
                }
                AttachmentBody::Id(_) => Source::Loading {
                    message: message.into(),
                    part: attachment.part_id.clone(),
                },
            };
            Attached {
                name: attachments::safe_name(&attachment.name),
                mime_type: attachment.mime_type,
                size: attachment.size,
                source,
            }
        })
        .collect()
}

/// Local files as attachments, and the error of the first file that
/// cannot go. Demo mode attaches no files of the user.
pub(crate) fn from_paths(paths: &[PathBuf], demo: bool) -> (Vec<Attached>, Option<String>) {
    if demo {
        return (Vec::new(), Some("Demo mode attaches no files of this Mac".into()));
    }
    let mut files = Vec::new();
    let mut error = None;
    for path in paths {
        match attach::file(path) {
            Ok(file) => files.push(file),
            Err(failed) => {
                error.get_or_insert(failed.to_string());
            }
        }
    }
    (files, error)
}

/// Whether `choose` may open the open panel. A test build never does. A
/// capture never does, because the panel would take the focus.
fn may_open_panel(capture: bool) -> bool {
    !cfg!(test) && !capture
}

/// Open the native open panel, and give the chosen paths to `done`. A test
/// build and a capture never open it.
pub(crate) fn choose<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    done: fn(&mut T, Vec<PathBuf>, &mut Window, &mut Context<T>),
) {
    if !may_open_panel(crate::focus_guard::in_capture()) {
        return;
    }
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Attach".into()),
    });
    cx.spawn_in(window, async move |this, cx| {
        let Ok(Ok(Some(paths))) = chosen.await else {
            return;
        };
        this.update_in(cx, |this, window, cx| done(this, paths, window, cx))
            .ok();
    })
    .detach();
}

/// The paperclip button that attaches files.
pub(crate) fn attach_button(id: &'static str, p: Palette) -> Stateful<Div> {
    with_tip(icon_button(id, "paperclip", p), "Attach files", "⌘⇧A")
}

/// The chips of `list` and their total size. A click on the cross of a
/// chip, or Backspace on a chip with the focus, gives its index to `remove`.
/// A click on the chip, or Space or Enter on a chip with the focus, gives its
/// index to `preview`.
pub(crate) fn render<T: 'static>(
    list: &FileList,
    prefix: &'static str,
    p: Palette,
    cx: &mut Context<T>,
    remove: fn(&mut T, usize, &mut Window, &mut Context<T>),
    preview: fn(&mut T, usize, &mut Window, &mut Context<T>),
) -> Div {
    let total = attach::total(&list.files);
    let over = total > attach::MAX_FILES;
    let count = match list.files.len() {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .children(list.files.iter().zip(&list.focus).enumerate().map(|(index, (file, focus))| {
            let (detail, color) = match &file.source {
                Source::Loading { .. } => ("Loading…".to_string(), p.text_tertiary),
                Source::Failed(_) => ("Not loaded".to_string(), p.destructive_text),
                _ => (attachments::size(file.size), p.text_tertiary),
            };
            div()
                .id((prefix, index))
                .track_focus(focus)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .max_w(px(400.))
                .pl_2()
                .pr(px(2.))
                .rounded(theme::RADIUS_6)
                .border_1()
                .border_color(p.border)
                .focus(|style| style.border_color(p.brand))
                .bg(p.selected)
                .when(matches!(file.source, Source::Path { .. } | Source::Bytes(_)), |chip| {
                    chip.cursor_pointer().hover(|style| style.bg(p.hover))
                })
                // GPUI also sends a click for Space and Enter on a chip with the focus.
                .on_click(cx.listener(move |this, _, window, cx| preview(this, index, window, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "backspace" | "delete") {
                        remove(this, index, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .test_support()
                .child(icon(attachments::icon_for(&file.mime_type, &file.name), p.text_tertiary))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_secondary)
                        .child(attachments::short_name(&file.name, 32)),
                )
                .child(div().flex_none().text_color(color).child(detail))
                .child(
                    div()
                        .id((prefix, index + 10_000))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size_6()
                        .rounded(theme::RADIUS_6)
                        .cursor_pointer()
                        .hover(|style| style.bg(p.hover))
                        .child(icon("x", p.text_tertiary))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // The click is not a click on the chip.
                            cx.stop_propagation();
                            remove(this, index, window, cx)
                        }))
                        .test_support(),
                )
        }))
        .child(
            div()
                .flex_none()
                .text_size(theme::TEXT_MINI)
                .text_color(if over { p.destructive_text } else { p.text_tertiary })
                .child(format!("{count}, {}", attachments::size(total))),
        )
}

// ---- the composer ----

impl Fax {
    /// The forwarded attachments of the open composer whose bytes load:
    /// one `messages.attachments.get` each (20 units), which the user waits
    /// for. Each chip shows its result.
    pub(super) fn load_forwarded(&mut self, files: &[Attached], cx: &mut Context<Self>) {
        let Some(answer) = self.compose.as_ref().and_then(|compose| compose.answer.as_ref()) else {
            return;
        };
        let attachments = answer.message.attachments.clone();
        self.load_files(files, &attachments, cx);
    }

    /// Load the bytes of the files of the composer that wait for them. `attachments`
    /// are the parts of the message that has them.
    pub(super) fn load_files(&mut self, files: &[Attached], attachments: &[Attachment], cx: &mut Context<Self>) {
        let (Some(compose), Some(gmail)) = (&self.compose, self.gmail.clone()) else {
            return;
        };
        let view = compose.view.clone();
        for file in files {
            let Source::Loading { message, part } = &file.source else {
                continue;
            };
            let Some(attachment) = attachments
                .iter()
                .find(|a| &a.part_id == part)
                .cloned()
            else {
                continue;
            };
            let (gmail, view) = (gmail.clone(), view.clone());
            let (message, part) = (message.clone(), part.clone());
            cx.spawn(async move |this, cx| {
                let session = gmail.clone();
                let id = message.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { gmail.attachment(&id, &attachment) })
                    .await
                    .map_err(|error| error.to_string());
                this.update(cx, |this, cx| {
                    // A sign-out, or a new composer, came meanwhile.
                    let same = this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session))
                        && this.compose.as_ref().is_some_and(|c| c.view == view);
                    if same {
                        view.update(cx, |composer, cx| composer.loaded(&message, &part, result, cx));
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    // ---- the reply box ----

    /// `⌘⇧A` or the paperclip of the reply box.
    pub(super) fn attach_to_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The selection panel hides the reply box.
        if self.selected_thread().is_none() || !self.selection.is_empty() {
            return;
        }
        if self.fixture.is_some() {
            self.reply_files.add(demo::attachable(), cx);
            self.reply_changed(cx);
            return cx.notify();
        }
        choose(window, cx, |this: &mut Self, paths, _, cx| this.reply_paths(paths, cx));
    }

    /// Files from the open panel, or dropped on the reply box.
    pub(super) fn reply_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.selected_thread().is_none() {
            return;
        }
        let (files, error) = from_paths(&paths, self.fixture.is_some());
        if !files.is_empty() {
            self.reply_files.add(files, cx);
            self.reply_changed(cx);
        }
        if let Some(error) = error {
            self.set_status(error, cx);
        }
        cx.notify();
    }

    pub(super) fn remove_reply_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_files.remove(index);
        self.reply_changed(cx);
        if !self.reply_files.focus(index, window, cx) {
            self.reply.update(cx, |reply, cx| reply.focus(window, cx));
        }
        cx.notify();
    }

    fn preview_reply_file(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_chip(super::attach_preview::Owner::Reply, index, cx);
    }

    pub(super) fn render_reply_files(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        (!self.reply_files.is_empty()).then(|| {
            div().px(px(10.)).child(render(
                &self.reply_files,
                "reply-file",
                p,
                cx,
                Self::remove_reply_file,
                Self::preview_reply_file,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::path::PathBuf;
    use std::sync::Arc;
    use super::{forwarded, from_paths, may_open_panel};
    use crate::attach::Source;
    use crate::gmail::{Attachment, AttachmentBody};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, SharedString, TestAppContext};
    use crate::ui::Fax;
    use crate::ui::test_support::{answer_link, conversation, inbox, input, open, outbox, page_link, press};

    #[test]
    fn a_capture_and_a_test_build_open_no_panel() {
        assert!(!may_open_panel(true));
        assert!(!may_open_panel(false));
    }

    #[test]
    fn demo_mode_attaches_no_file_of_the_user() {
        let (files, error) = from_paths(&[PathBuf::from("/etc/hosts")], true);
        assert!(files.is_empty());
        assert_eq!(error.as_deref(), Some("Demo mode attaches no files of this Mac"));
    }

    #[test]
    fn a_forward_loads_the_bytes_that_did_not_come_with_the_message() {
        let part = |id: &str, body: AttachmentBody| Attachment {
            part_id: id.into(),
            name: "../plan.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 4,
            content_id: None,
            inline: false,
            body,
        };
        let files = forwarded(
            "m",
            vec![
                part("1", AttachmentBody::Data(b"%PDF".to_vec())),
                part("2", AttachmentBody::Id("a".into())),
            ],
            false,
        );
        assert_eq!(files[0].source, Source::Bytes(Arc::new(b"%PDF".to_vec())));
        assert_eq!(files[0].name, "plan.pdf");
        assert_eq!(
            files[1].source,
            Source::Loading {
                message: "m".into(),
                part: "2".into()
            }
        );
        let demo = forwarded("m", vec![part("2", AttachmentBody::Id("a".into()))], true);
        assert!(matches!(&demo[0].source, Source::Bytes(bytes) if bytes.len() == 4));
    }

    #[gpui_kit::test]
    fn a_forward_carries_the_attachments_of_the_original(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("compose-files")).is_some());
        })
        .unwrap();
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert!(
            sent[0].contains("\r\nAttachment: plan.pdf <> application/pdf 4 bytes"),
            "{}",
            sent[0]
        );
    }

    fn composer_files(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Vec<crate::attach::Attached> {
        cx.read(|cx| {
            fax.read(cx)
                .compose
                .as_ref()
                .map(|c| c.view.read(cx).files().to_vec())
                .unwrap_or_default()
        })
    }

    #[gpui_kit::test]
    fn a_forward_waits_for_the_bytes_of_its_attachments(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        // Not demo mode: the bytes load from Gmail, which the offline
        // client refuses.
        cx.update(|cx| fax.update(cx, |fax, _| fax.fixture = None));
        open(cx, window, "a");
        let link = page_link(cx, &fax, "forward/a-1");
        answer_link(cx, window, &fax, link);
        let files = composer_files(cx, &fax);
        assert!(matches!(files[0].source, crate::attach::Source::Loading { .. }));
        cx.run_until_parked();
        let files = composer_files(cx, &fax);
        assert!(matches!(files[0].source, crate::attach::Source::Failed(_)), "{files:?}");
        input(cx, window, "zed@example.com");
        press(cx, window, "cmd-enter");
        assert!(cx.read(|cx| fax.read(cx).compose.as_ref().is_some_and(|c| !c.sending)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(SharedString::from("compose-note")).is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_reply_does_not_carry_the_attachments_of_the_original(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let link = page_link(cx, &fax, "reply-all/a-1");
        answer_link(cx, window, &fax, link);
        assert!(composer_files(cx, &fax).is_empty());
    }

    #[gpui_kit::test]
    fn the_composer_attaches_removes_and_sends_files(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        press(cx, window, "c");
        input(cx, window, "zed@example.com");
        // Demo mode attaches the fixture files in place of the open panel.
        press(cx, window, "cmd-shift-a");
        assert_eq!(composer_files(cx, &fax).len(), 2);
        let view = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.clone());
        // A chip with the focus: Tab goes to the next one, Backspace removes it.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |composer, cx| composer.file_list().focus(0, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        let focused = cx
            .update_window(window, |_, window, cx| view.read(cx).files_focused(window))
            .unwrap();
        assert_eq!(focused, Some(0));
        press(cx, window, "tab");
        let focused = cx
            .update_window(window, |_, window, cx| view.read(cx).files_focused(window))
            .unwrap();
        assert_eq!(focused, Some(1));
        press(cx, window, "backspace");
        let names: Vec<String> = composer_files(cx, &fax).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Halden proposal.pdf"]);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-attach"), cx);
        })
        .unwrap();
        assert_eq!(composer_files(cx, &fax).len(), 3);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from("compose-send"), cx);
        })
        .unwrap();
        let sent = outbox(cx, &fax);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].matches("\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes").count(), 2);
    }

    #[gpui_kit::test]
    fn the_reply_box_sends_its_files_once(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        press(cx, window, "r");
        input(cx, window, "Here they are");
        press(cx, window, "cmd-shift-a");
        let count = |cx: &mut TestAppContext| cx.read(|cx| fax.read(cx).reply_files.files().len());
        assert_eq!(count(cx), 2);
        press(cx, window, "cmd-enter");
        let sent = outbox(cx, &fax);
        assert!(sent[0].contains("\r\nAttachment: Halden proposal.pdf"), "{}", sent[0]);
        assert!(!sent[0].contains("plan.pdf"), "{}", sent[0]);
        assert_eq!(count(cx), 0);
        // Another thread starts without the files of the last one.
        press(cx, window, "cmd-shift-a");
        assert_eq!(count(cx), 2);
        open(cx, window, "b");
        assert_eq!(count(cx), 0);
        // A selection hides the reply box, so the key attaches nothing.
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.focus.focus(window, cx))
        })
        .unwrap();
        press(cx, window, "x");
        assert_eq!(cx.read(|cx| fax.read(cx).selection.len()), 1);
        press(cx, window, "cmd-shift-a");
        assert_eq!(count(cx), 0);
    }
}
