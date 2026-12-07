//! Quick Look for the files on an outgoing message: the chips of the composer
//! and of the reply box. A click on a chip, `Space` or `↵` on a chip with the
//! focus, and `⌘Y` show the file in the panel of `quick_look`, as a click on
//! an attachment of a received mail does (`files.rs`).
//!
//! A file that the user attached from disk shows from its own path. Fax never
//! changes it or removes it. The bytes of a forwarded file, which came from
//! Gmail, go to a private file in the folder of the previews of the mail view
//! (`attachments::preview_dir`, mode 0600), and the file goes away with the
//! panel. A file that still loads or did not load shows no panel: its chip
//! says why. A test build and a capture show no panel and write no file.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;

use super::Fax;
use crate::attach::{Attached, Source};
use crate::attachments;
use crate::quick_look;

/// The message whose chip the panel shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Owner {
    Compose,
    Reply,
}

/// The file of a chip that the panel shows or that is written for it.
pub(super) struct ChipPreview {
    owner: Owner,
    index: usize,
    name: String,
    /// The file that the panel shows. `None` while a copy is written.
    path: Option<PathBuf>,
    /// Fax wrote the file, so Fax removes it. The file of the user stays.
    temp: bool,
}

/// What the panel gets for a file.
#[derive(Debug, PartialEq)]
enum Plan {
    /// The file of the user, from its own path.
    Path(PathBuf),
    /// Bytes from Gmail. The panel gets a private copy.
    Bytes(Arc<Vec<u8>>),
    /// The bytes load or did not load: no panel. The chip says why.
    Wait,
}

fn plan(file: &Attached) -> Result<Plan, String> {
    let name = &file.name;
    match &file.source {
        Source::Path { path, .. } => match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => Ok(Plan::Path(path.clone())),
            Ok(_) => Err(format!("{name} is not a file now")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(format!("{name} is gone. Remove it or attach it again"))
            }
            Err(_) => Err(format!("{name} cannot be read")),
        },
        Source::Bytes(bytes) => Ok(Plan::Bytes(bytes.clone())),
        Source::Loading { .. } | Source::Failed(_) => Ok(Plan::Wait),
    }
}

/// Write the bytes of a forwarded file for the panel. The folder and the file
/// are private, as for the previews of the mail view. A test build and a
/// capture write nothing.
fn write_copy(name: &str, bytes: &[u8], demo: bool) -> anyhow::Result<PathBuf> {
    let dir = attachments::preview_dir(demo)?;
    attachments::write_new(&dir, name, bytes)
}

impl Fax {
    fn chip_file(&self, owner: Owner, index: usize, cx: &App) -> Option<Attached> {
        match owner {
            Owner::Compose => self.compose.as_ref()?.view.read(cx).files().get(index).cloned(),
            Owner::Reply => self.reply_files.files().get(index).cloned(),
        }
    }

    /// Show file `index` of the chips of `owner` in the panel, or close the
    /// panel when it shows this file.
    pub(super) fn preview_chip(&mut self, owner: Owner, index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.chip_file(owner, index, cx) else {
            return;
        };
        let same = |chip: &ChipPreview| chip.owner == owner && chip.index == index && chip.name == file.name;
        if self.files.chip.as_ref().is_some_and(same) {
            return self.end_chip_preview(cx);
        }
        let plan = match plan(&file) {
            Ok(Plan::Wait) => return,
            Ok(plan) => plan,
            Err(error) => return self.chip_not_shown(owner, error, cx),
        };
        // The panel stays open, and shows the new file in place of the old one.
        if let Some(old) = self.files.chip.take() {
            remove_copy(old);
        }
        if self.files.preview.is_some() {
            self.end_preview(cx);
        }
        let mut chip = ChipPreview { owner, index, name: file.name.clone(), path: None, temp: false };
        let events = self.quick_look_events(cx);
        match plan {
            Plan::Path(path) => {
                quick_look::show(&path, events);
                chip.path = Some(path);
                self.files.chip = Some(chip);
            }
            Plan::Bytes(bytes) => {
                self.files.chip = Some(chip);
                let (name, demo) = (file.name, self.fixture.is_some());
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { write_copy(&name, &bytes, demo) })
                        .await;
                    this.update(cx, |this, cx| this.copy_written(owner, index, result, events, cx))
                        .ok();
                })
                .detach();
            }
            Plan::Wait => {}
        }
        cx.notify();
    }

    /// The copy of a forwarded file is there, or its write failed.
    fn copy_written(
        &mut self,
        owner: Owner,
        index: usize,
        result: anyhow::Result<PathBuf>,
        events: gpui_kit::base::async_util::Sender<quick_look::Event>,
        cx: &mut Context<Self>,
    ) {
        // The user ended the preview or chose another file meanwhile.
        let chip = self
            .files
            .chip
            .as_mut()
            .filter(|chip| chip.owner == owner && chip.index == index && chip.path.is_none());
        match (chip, result) {
            (Some(chip), Ok(path)) => {
                quick_look::show(&path, events);
                chip.path = Some(path);
                chip.temp = true;
            }
            (None, Ok(path)) => {
                let _ = fs::remove_file(path);
            }
            (Some(_), Err(error)) => {
                self.files.chip = None;
                quick_look::close();
                self.chip_not_shown(owner, error.to_string(), cx);
            }
            (None, Err(_)) => {}
        }
        cx.notify();
    }

    /// Say why the panel does not open. The composer has no status line in
    /// view, so its note in the footer says it.
    fn chip_not_shown(&mut self, owner: Owner, error: String, cx: &mut Context<Self>) {
        let text = format!("Not shown: {error}");
        match (owner, &self.compose) {
            (Owner::Compose, Some(compose)) => compose.view.update(cx, |composer, cx| composer.set_note(text, cx)),
            _ => self.set_status(text, cx),
        }
    }

    /// Close the panel of a chip and remove its copy.
    pub(super) fn end_chip_preview(&mut self, cx: &mut Context<Self>) {
        let Some(chip) = self.files.chip.take() else {
            return;
        };
        quick_look::close();
        remove_copy(chip);
        cx.notify();
    }

    /// Close the panel when it shows a chip of `owner`.
    pub(super) fn end_chip_preview_of(&mut self, owner: Owner, cx: &mut Context<Self>) {
        if self.files.chip.as_ref().is_some_and(|chip| chip.owner == owner) {
            self.end_chip_preview(cx);
        }
    }

    /// A closed composer takes the panel of its files with it. Each way to
    /// close the composer sets `compose` to `None`, so the frame checks it.
    pub(super) fn guard_chip_preview(&self, cx: &mut Context<Self>) {
        if self.compose.is_none() && self.files.chip.as_ref().is_some_and(|chip| chip.owner == Owner::Compose) {
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.end_chip_preview_of(Owner::Compose, cx)).ok();
            })
            .detach();
        }
    }

    /// `⌘Y` in the reply box: show the file of the chip with the focus, or
    /// else the first file.
    pub(super) fn preview_reply_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_thread().is_none() || !self.selection.is_empty() || self.reply_files.is_empty() {
            return;
        }
        let index = self.reply_files.focused(window).unwrap_or(0);
        self.reply_files.focus(index, window, cx);
        self.preview_chip(Owner::Reply, index, cx);
    }
}

/// Remove the file that Fax wrote for the panel. A file of the user stays.
fn remove_copy(chip: ChipPreview) {
    if let (true, Some(path)) = (chip.temp, chip.path) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{Owner, Plan, plan};
    use crate::attach::{self, Attached, Source};
    use crate::quick_look::Event;
    use crate::ui::Fax;
    use crate::ui::test_support::{conversation, inbox, open, press};

    const TEST_BUILD: &str = "Not shown: A test build shows no previews";

    /// A file in a new temporary directory.
    fn disk_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-test-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, b"data").unwrap();
        path
    }

    fn on_disk(name: &str) -> (PathBuf, Attached) {
        let path = disk_file(name);
        let file = attach::file(&path).unwrap();
        (path, file)
    }

    fn forwarded(name: &str, source: Source) -> Attached {
        Attached {
            name: name.into(),
            mime_type: "application/pdf".into(),
            size: 4,
            source,
        }
    }

    #[test]
    fn a_chip_shows_a_disk_file_from_its_own_path_and_a_loaded_file_from_a_copy() {
        let (path, file) = on_disk("plan.pdf");
        assert_eq!(plan(&file), Ok(Plan::Path(path.clone())));
        let bytes = Arc::new(b"%PDF".to_vec());
        let loaded = forwarded("plan.pdf", Source::Bytes(bytes.clone()));
        assert_eq!(plan(&loaded), Ok(Plan::Bytes(bytes)));
        // A file that the user removed or replaced after the attach gives no panel.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(plan(&file), Err("plan.pdf is gone. Remove it or attach it again".into()));
        std::fs::create_dir_all(&path).unwrap();
        assert_eq!(plan(&file), Err("plan.pdf is not a file now".into()));
    }

    #[test]
    fn a_file_that_loads_or_did_not_load_gives_no_panel() {
        let loading = forwarded("plan.pdf", Source::Loading { message: "m".into(), part: "1".into() });
        assert_eq!(plan(&loading), Ok(Plan::Wait));
        let failed = forwarded("plan.pdf", Source::Failed("no".into()));
        assert_eq!(plan(&failed), Ok(Plan::Wait));
    }

    /// A new message with the files `files`.
    fn composer(
        cx: &mut TestAppContext,
        files: Vec<Attached>,
    ) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<Fax>, gpui_kit::Entity<crate::compose::Composer>) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        press(cx, window, "c");
        let view = cx.read(|cx| fax.read(cx).compose.as_ref().unwrap().view.clone());
        cx.update(|cx| view.update(cx, |composer, cx| composer.add_files(files, cx)));
        (window, fax, view)
    }

    fn click(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: (&'static str, usize)) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn chip(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>) -> Option<(Owner, usize, Option<PathBuf>, bool)> {
        cx.read(|cx| {
            let chip = fax.read(cx).files.chip.as_ref()?;
            Some((chip.owner, chip.index, chip.path.clone(), chip.temp))
        })
    }

    fn note(cx: &mut TestAppContext, view: &gpui_kit::Entity<crate::compose::Composer>) -> Option<String> {
        cx.read(|cx| view.read(cx).note().map(str::to_string))
    }

    #[gpui_kit::test]
    fn a_click_on_a_chip_of_the_composer_shows_a_disk_file_from_its_own_path(cx: &mut TestAppContext) {
        let (path, file) = on_disk("plan.pdf");
        let (window, fax, view) = composer(cx, vec![file]);
        click(cx, window, ("compose-file", 0));
        assert_eq!(chip(cx, &fax), Some((Owner::Compose, 0, Some(path.clone()), false)));
        assert_eq!(note(cx, &view), None);
        // A second click closes the panel. The file of the user stays.
        click(cx, window, ("compose-file", 0));
        assert_eq!(chip(cx, &fax), None);
        assert!(path.exists());
    }

    #[gpui_kit::test]
    fn a_click_on_a_chip_of_a_loaded_file_writes_a_copy_and_a_test_build_writes_none(cx: &mut TestAppContext) {
        let loaded = forwarded("plan.pdf", Source::Bytes(Arc::new(b"%PDF".to_vec())));
        let (window, fax, view) = composer(cx, vec![loaded]);
        click(cx, window, ("compose-file", 0));
        // The write is refused before it starts: no panel, no file.
        assert_eq!(note(cx, &view).as_deref(), Some(TEST_BUILD));
        assert_eq!(chip(cx, &fax), None);
    }

    #[gpui_kit::test]
    fn a_chip_of_a_file_that_loads_or_did_not_load_shows_no_panel(cx: &mut TestAppContext) {
        let loading = forwarded("a.pdf", Source::Loading { message: "m".into(), part: "1".into() });
        let failed = forwarded("b.pdf", Source::Failed("no".into()));
        let (window, fax, view) = composer(cx, vec![loading, failed]);
        click(cx, window, ("compose-file", 0));
        click(cx, window, ("compose-file", 1));
        assert_eq!(chip(cx, &fax), None);
        // The chip and the footer say why. The test guard did not run.
        assert_eq!(note(cx, &view), None);
        press(cx, window, "cmd-y");
        assert_eq!(chip(cx, &fax), None);
        assert_eq!(note(cx, &view), None);
    }

    #[gpui_kit::test]
    fn the_remove_control_of_a_chip_does_not_show_the_file(cx: &mut TestAppContext) {
        // The next file takes the index of the removed one.
        let (path, file) = on_disk("plan.pdf");
        let (_, next) = on_disk("next.pdf");
        let (window, fax, view) = composer(cx, vec![file, next]);
        click(cx, window, ("compose-file", 10_000));
        assert_eq!(chip(cx, &fax), None);
        assert_eq!(note(cx, &view), None);
        cx.read(|cx| assert_eq!(view.read(cx).files().len(), 1));
        assert!(path.exists());
    }

    #[gpui_kit::test]
    fn space_and_enter_on_a_chip_show_and_close_the_file(cx: &mut TestAppContext) {
        let (path, file) = on_disk("plan.pdf");
        let (window, fax, view) = composer(cx, vec![file]);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |composer, cx| composer.file_list().focus(0, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        press(cx, window, "space");
        assert_eq!(chip(cx, &fax), Some((Owner::Compose, 0, Some(path.clone()), false)));
        press(cx, window, "enter");
        assert_eq!(chip(cx, &fax), None);
        // A key with a modifier is not a preview: ⌘↵ stays the send key.
        press(cx, window, "cmd-enter");
        assert_eq!(chip(cx, &fax), None);
        press(cx, window, "enter");
        assert_eq!(chip(cx, &fax).map(|chip| chip.1), Some(0));
    }

    #[gpui_kit::test]
    fn cmd_y_shows_the_focused_file_or_else_the_first_file(cx: &mut TestAppContext) {
        let (_, first) = on_disk("one.pdf");
        let (second_path, second) = on_disk("two.pdf");
        let (window, fax, view) = composer(cx, vec![first, second]);
        press(cx, window, "cmd-y");
        assert_eq!(chip(cx, &fax).map(|chip| chip.1), Some(0));
        let focused = cx
            .update_window(window, |_, window, cx| view.read(cx).files_focused(window))
            .unwrap();
        assert_eq!(focused, Some(0));
        press(cx, window, "tab");
        // The panel of the first file is still open. The key shows the focused file.
        press(cx, window, "cmd-y");
        assert_eq!(chip(cx, &fax), Some((Owner::Compose, 1, Some(second_path), false)));
    }

    #[gpui_kit::test]
    fn the_reply_box_shows_its_files_with_a_click_and_with_cmd_y(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        press(cx, window, "r");
        let (path, file) = on_disk("plan.pdf");
        let loaded = forwarded("b.pdf", Source::Bytes(Arc::new(b"%PDF".to_vec())));
        cx.update(|cx| {
            fax.update(cx, |fax, cx| {
                fax.reply_files.add(vec![file, loaded], cx);
                cx.notify();
            })
        });
        click(cx, window, ("reply-file", 0));
        assert_eq!(chip(cx, &fax), Some((Owner::Reply, 0, Some(path.clone()), false)));
        click(cx, window, ("reply-file", 0));
        assert_eq!(chip(cx, &fax), None);
        // A loaded file: the test build refuses the copy, and the status line says so.
        click(cx, window, ("reply-file", 1));
        assert_eq!(cx.read(|cx| fax.read(cx).status.to_string()), TEST_BUILD);
        assert_eq!(chip(cx, &fax), None);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| fax.reply_files.focus(0, window, cx))
        })
        .unwrap();
        press(cx, window, "cmd-y");
        assert_eq!(chip(cx, &fax).map(|chip| chip.1), Some(0));
        // The remove control shows nothing and keeps the file of the user.
        click(cx, window, ("reply-file", 10_000));
        assert_eq!(cx.read(|cx| fax.read(cx).reply_files.files().len()), 1);
        assert!(path.exists());
    }

    /// Show a file that Fax wrote, as the panel of `owner` does.
    fn written(cx: &mut TestAppContext, fax: &gpui_kit::Entity<Fax>, owner: Owner) -> PathBuf {
        let path = disk_file("copy.pdf");
        let chip = super::ChipPreview { owner, index: 0, name: "plan.pdf".into(), path: Some(path.clone()), temp: true };
        cx.update(|cx| fax.update(cx, |fax, _| fax.files.chip = Some(chip)));
        path
    }

    #[gpui_kit::test]
    fn the_end_of_a_preview_removes_a_copy_and_never_a_file_of_the_user(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, true);
        conversation(cx, &fax);
        open(cx, window, "a");
        let event = |cx: &mut TestAppContext, event: Event| {
            cx.update(|cx| fax.update(cx, |fax, cx| fax.quick_look_event(event, cx)));
        };
        // The keys of the panel: Space or Escape, and the close button.
        for end in [Event::Close, Event::Closed] {
            let copy = written(cx, &fax, Owner::Reply);
            event(cx, Event::Down);
            assert!(copy.exists());
            event(cx, end);
            assert!(!copy.exists());
            assert_eq!(chip(cx, &fax), None);
        }
        let (own, _) = on_disk("plan.pdf");
        let chip_of_user = super::ChipPreview { owner: Owner::Reply, index: 0, name: "plan.pdf".into(), path: Some(own.clone()), temp: false };
        cx.update(|cx| fax.update(cx, |fax, _| fax.files.chip = Some(chip_of_user)));
        event(cx, Event::Close);
        assert!(own.exists());
        // Another thread ends the preview of the reply box.
        let copy = written(cx, &fax, Owner::Reply);
        open(cx, window, "b");
        assert!(!copy.exists());
        // So does the send of the reply.
        let copy = written(cx, &fax, Owner::Reply);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.end_chip_preview_of(Owner::Reply, cx)));
        assert!(!copy.exists());
    }

    #[gpui_kit::test]
    fn closing_the_composer_ends_its_preview(cx: &mut TestAppContext) {
        let (window, fax, _) = composer(cx, Vec::new());
        let copy = written(cx, &fax, Owner::Compose);
        cx.update(|cx| fax.update(cx, |fax, _| fax.compose = None));
        cx.update_window(window, |_, window, cx| window.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert!(!copy.exists());
        assert_eq!(chip(cx, &fax), None);
    }
}
