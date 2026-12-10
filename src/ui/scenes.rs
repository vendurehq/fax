//! Scenes: named UI states for screenshots. `fax-mail --demo <scene>` starts
//! the app with the fixture data of `demo.rs` and plays the steps of the
//! scene through the real key handling. With `--screenshot <file>`, it then
//! captures its own window and exits.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui_kit::*;

use super::actions::in_view;
use super::{Fax, INBOX};
use crate::editor::{self, Editor, EditorEvent, Parts};
use crate::gmail::Gmail;
use crate::{demo, markdown, signature};

mod attachments;
mod compose;
mod context_menu;
mod drafts;
mod edit_keys;
mod editor_checks;
mod external;
mod feedback;
mod from;
mod inbox;
mod instant;
mod invite;
mod labels;
mod local_mail;
mod notify;
mod offline;
mod outbox;
mod palette;
mod profile;
mod reply;
mod reply_box;
mod schedule;
mod search;
mod select;
mod settings;
mod setup;
mod signatures;
mod smart;
mod templates;
mod thread;
mod undo_send;
mod update;

/// The scenes of each feature file, in the order of `--scenes`.
const FEATURES: &[&[Scene]] = &[
    attachments::SCENES,
    compose::SCENES,
    context_menu::SCENES,
    drafts::SCENES,
    edit_keys::SCENES,
    editor_checks::SCENES,
    external::SCENES,
    feedback::SCENES,
    from::SCENES,
    inbox::SCENES,
    instant::SCENES,
    invite::SCENES,
    labels::SCENES,
    local_mail::SCENES,
    notify::SCENES,
    offline::SCENES,
    outbox::SCENES,
    palette::SCENES,
    profile::SCENES,
    reply::SCENES,
    reply_box::SCENES,
    schedule::SCENES,
    search::SCENES,
    select::SCENES,
    settings::SCENES,
    setup::SCENES,
    signatures::SCENES,
    smart::SCENES,
    templates::SCENES,
    thread::SCENES,
    undo_send::SCENES,
    update::SCENES,
];

/// The steps that many features use. A step of one feature is an `Act` in
/// the file of that feature.
pub enum Step {
    /// Open the thread with this id, as a click on the row does.
    Open(&'static str),
    /// Press a key, such as `c` or `cmd-shift-c`.
    Press(&'static str),
    /// Type the text into the focused field, one key per character.
    Type(&'static str),
    /// Put Markdown into the body of the open composer.
    Body(&'static str),
    /// Scroll the body of the open composer to this fraction of its range,
    /// from `0.` to `1.`.
    Scroll(f32),
    /// Open the view of this Gmail label id, as a click in the sidebar does.
    /// `SCHEDULED` opens the Scheduled view. In a scene, a view shows the
    /// fixture threads that have its label.
    View(&'static str),
    /// Run script in the open editor: the composer body, or else the reply
    /// box.
    Script(&'static str),
    /// A JavaScript expression in the open editor that must give `true`.
    /// A capture with another result fails. Write `check || value` to see
    /// the value in the failure.
    Expect(&'static str),
    /// A JavaScript expression in the mail view that must give `true` within
    /// five seconds and then stay `true` for one second. `R` is the shadow
    /// root of the first mail. The mail view has JavaScript off for the mail,
    /// but a script of the app runs. Captures only: the tests have no web
    /// view.
    Page(&'static str),
    /// The next parts that the open editor sends must be those of this
    /// Markdown (`markdown.rs`) and of the signature (`signature.rs`). A
    /// capture with other parts fails.
    Sends(&'static str, Sig),
    /// A real key event, as AppKit sends it to the window: a key such as
    /// `cmd-b`, `backspace`, `delete` (forward delete), `alt-left`, `home`,
    /// or `text:` and the characters. `insert:` and a hexadecimal code point
    /// sends `insertText:` with that character to the first responder,
    /// without a key event, as AppKit does with a key that it cannot
    /// interpret. It tests the key path from
    /// AppKit through GPUI to the page. A key of the Edit menu that GPUI
    /// does not use goes to the action of the menu (`edit_action`), as in
    /// the app. Captures only.
    Native(&'static str),
    /// The next message that the app sends must contain each of these
    /// texts: its headers, the thread id and the two parts, as
    /// `Draft::readable` gives them. A text that starts with `!` must not
    /// be in it. A capture with another message fails. Demo mode sends
    /// nothing.
    Mail(&'static [&'static str]),
    /// Open the draft with this id in the composer. The scene waits until
    /// the open composer closed and the draft opened.
    OpenDraft(&'static str),
    /// A step of one feature.
    Do(&'static dyn Act),
}

/// A step that only one feature uses. Its type is in the file of that
/// feature, so a new step needs no change in `play`.
pub trait Act: Sync {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>);
}

/// The signature that `Sends` expects.
#[derive(Clone, Copy)]
pub enum Sig {
    /// `demo::SIGNATURE`, as the app gave it.
    Default,
    /// No signature.
    Removed,
    /// An edited signature. Its text and HTML contain this text.
    Edited(&'static str),
}

pub struct Scene {
    pub name: &'static str,
    /// The UI state that the scene shows, or what it checks.
    pub about: &'static str,
    pub steps: &'static [Step],
}

use Step::*;

const BODY: &str = "## Agenda\n\n\
Thanks for the call. Here is the plan for **Monday**, with one *open* point.\n\n\
- Scope and `milestones`\n\
- Budget for the [Halden project](https://example.com/halden)\n\n\
1. Kickoff at 10:00\n\
2. Workshop after lunch\n\n\
> Legal wants a fixed start date.\n\n\
```\nstart: 2027-01-12\n```\n";

const LONG_BODY: &str = "## Workshop notes\n\n\
We met for three hours and went through each part of the plan.\n\n\
1. Scope: the team keeps the current scope for the first phase.\n\
2. Budget: finance checks the numbers by Friday.\n\
3. Timeline: the kickoff stays on 12 January.\n\n\
Open points for the next call:\n\n\
- Who owns the vendor contract?\n\
- Do we need a second designer in March?\n\
- When does legal send the final draft?\n\n\
The room was booked until noon, so we moved the last topic to the next \
call. Priya sends the slides today. Theo collects the questions from the \
other teams and puts them in the shared folder.\n\n\
## Next steps\n\n\
Please read the notes and add what is missing. I will send the final \
version on Monday morning.\n\n\
Thanks to everyone for the good work.\n";

/// Put the caret after the name in the signature.
const CARET_IN_SIGNATURE: &str = "(() => { const sig = document.querySelector('[data-fax-signature]'); \
    const walker = document.createTreeWalker(sig, NodeFilter.SHOW_TEXT); let n; \
    while ((n = walker.nextNode()) && !n.data.includes('Alex Morgan')) {} \
    const r = document.createRange(); r.setStart(n, n.data.length); r.collapse(true); \
    getSelection().removeAllRanges(); getSelection().addRange(r); })()";

/// No hostile element or attribute is in the document, no script ran, and
/// the page did not navigate.
const CLEAN: &str = "(() => { const doc = document.getElementById('doc'); \
    const all = [...doc.querySelectorAll('*')]; \
    return !doc.querySelector('script, iframe, meta, form, input, button, style') \
      && !all.some((e) => [...e.attributes].some((a) => a.name.startsWith('on'))) \
      && !all.some((e) => /^\\s*javascript:/i.test(e.getAttribute('href') || '')) \
      && window.faxHostile === undefined && location.href === 'about:blank' \
      || doc.innerHTML; })()";

/// The body of the document, without the signature, has no styles.
const NO_STYLES: &str = "[...document.getElementById('doc').children] \
    .filter((n) => !n.hasAttribute('data-fax-signature')) \
    .every((n) => !n.hasAttribute('style') && !n.querySelector('[style], font, span, script'))";

/// The editor loaded no remote resource.
const NO_REMOTE: &str = "performance.getEntriesByType('resource').every((e) => !/^https?:/.test(e.name)) \
    && !document.querySelector('#doc img[src^=\"http\"]')";

/// Each scene, in the order of `--scenes`.
pub fn all() -> impl Iterator<Item = &'static Scene> {
    FEATURES.iter().copied().flatten()
}

pub fn find(name: &str) -> Option<&'static Scene> {
    all().find(|scene| scene.name == name)
}

/// Time for a frame between two steps. Focus changes need a frame before
/// the next keys reach the new field.
const STEP_PAUSE: Duration = Duration::from_millis(150);
/// Time for the web view to load the mail and for the last frame to draw.
const SETTLE: Duration = Duration::from_millis(1500);
/// Time between two frames of a capture while it settles.
const FRAME: Duration = Duration::from_millis(100);

impl Fax {
    /// The app with the fixture data. It makes no network calls and reads
    /// no credentials. A Gmail call fails with a status message.
    pub fn demo(
        scene: &'static Scene,
        screenshot: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before the first editor opens. See `editor::keep_painting`.
        if screenshot.is_some() {
            editor::set_capture();
        }
        let mut fax = Fax::new(Err("Demo mode".into()), None, window, cx);
        let fixture = demo::fixture();
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.me = demo::ME.into();
        fax.me_name = demo::NAME.into();
        fax.set_labels(fixture.labels);
        fax.threads = fixture
            .threads
            .iter()
            .filter(|thread| in_view(thread, &INBOX.into()))
            .cloned()
            .collect();
        fax.listed = fax
            .threads
            .iter()
            .map(|t| crate::gmail::ThreadRef {
                id: t.id.clone(),
                history_id: String::new(),
            })
            .collect();
        // A view change filters the fixture, and the triage comes from the cache.
        for thread in &fax.threads {
            if let Some(triage) = fixture.triage.get(&thread.id) {
                fax.cache.insert(&thread.id, &thread.last().id, *triage);
            }
        }
        fax.fixture = Some(fixture.threads);
        fax.triage = fixture.triage;
        fax.contacts = Rc::new(fixture.contacts.into());
        fax.set_signature(Some(demo::SIGNATURE.into()), cx);
        // Drafts stay in memory. The step `Drafts` adds those of the fixture.
        fax.demo_drafts(false, cx);
        fax.status = "Demo data".into();
        fax.setup.demo_key = Some(crate::config::KeySource::Keychain);

        let progress = Arc::new(AtomicUsize::new(0));
        if screenshot.is_some() {
            watchdog(scene, progress.clone());
        }
        cx.spawn_in(window, async move |this, cx| {
            // A capture draws its frames itself: see `draw`.
            let view = match screenshot {
                Some(_) => Some(cx.update(|window, _| hide(window).and(ns_view(window)))??),
                None => None,
            };
            // After each frame: stop at once when the capture has the focus.
            let draw = || {
                if let Some(view) = view {
                    draw(view);
                    crate::focus_guard::check(view, progress.load(Ordering::Relaxed));
                }
            };
            draw();
            let checks = Checks::default();
            let mut reported = false;
            for (index, step) in scene.steps.iter().enumerate() {
                cx.background_executor().timer(STEP_PAUSE).await;
                // The page of an editor takes keys only when it is ready.
                while this.read_with(cx, |fax, cx| active(fax, cx).read(cx).loading())? {
                    cx.background_executor().timer(FRAME).await;
                    draw();
                }
                let load_time = this.read_with(cx, |fax, cx| {
                    let compose = fax.compose.as_ref()?;
                    compose.view.read(cx).editor().read(cx).load_time()
                })?;
                if let (Some(time), false, true) = (load_time, reported, view.is_some()) {
                    eprintln!("{}: body ready {} ms after the composer opened", scene.name, time.as_millis());
                    reported = true;
                }
                progress.fetch_add(1, Ordering::Relaxed);
                match step {
                    // Outside of all GPUI updates, as AppKit sends it.
                    Native(spec) => {
                        if let Some(view) = view {
                            native(view, spec)?;
                        }
                    }
                    Expect(script) => {
                        if let Some(result) = expect(&this, script, &draw, cx).await?
                            && result != "true"
                        {
                            checks.fail(format!("step {}: `{script}` gave {result}", index + 1));
                        }
                    }
                    Page(script) => {
                        if let Some(result) = page(&this, script, &draw, cx).await?
                            && result != "true"
                        {
                            checks.fail(format!("step {}: `{script}` gave {result}", index + 1));
                        }
                    }
                    // A composer that closes saves first. The draft opens after a request.
                    OpenDraft(_) => {
                        while this.read_with(cx, |fax, _| fax.compose.is_some())? {
                            cx.background_executor().timer(FRAME).await;
                            draw();
                        }
                        cx.update(|window, cx| play(&this, step, &checks, window, cx))??;
                        while this.read_with(cx, |fax, _| fax.compose.is_none())? {
                            cx.background_executor().timer(FRAME).await;
                            draw();
                        }
                    }
                    // Outside of a `Fax` update: a key event can update `Fax`.
                    step => {
                        let closed = this.read_with(cx, |fax, _| !fax.reply_open)?;
                        let start = Instant::now();
                        cx.update(|window, cx| play(&this, step, &checks, window, cx))??;
                        // The reply box opened: the time from the key to a
                        // painted box with the keys in a ready page.
                        if closed && view.is_some() && this.read_with(cx, |fax, _| fax.reply_open)? {
                            while !this.update_in(cx, |fax, window, cx| {
                                let reply = fax.reply.read(cx);
                                !reply.loading() && reply.page_focused(window)
                            })? {
                                cx.background_executor().timer(FRAME).await;
                                draw();
                            }
                            draw();
                            let page = this.read_with(cx, |fax, cx| fax.reply.read(cx).load_time())?;
                            eprintln!(
                                "{}: reply box ready {} ms after the key, its page ready {} ms after the editor started",
                                scene.name,
                                start.elapsed().as_millis(),
                                page.map_or(0, |time| time.as_millis()),
                            );
                        }
                    }
                }
                draw();
            }
            let Some(path) = screenshot else {
                return anyhow::Ok(());
            };
            // Draw while the web view and the async work settle.
            for _ in 0..SETTLE.as_millis() / FRAME.as_millis() {
                cx.background_executor().timer(FRAME).await;
                draw();
            }
            progress.fetch_add(1, Ordering::Relaxed);
            let captured = this.update_in(cx, |_, window, _| capture(window, &path))?;
            let outbox = this.read_with(cx, |fax, _| fax.outbox.clone())?;
            let failures = checks.finish(&outbox);
            for failure in &failures {
                eprintln!("{}: check failed: {failure}", scene.name);
            }
            match captured {
                Ok(()) => std::process::exit(if failures.is_empty() { 0 } else { 1 }),
                Err(error) => {
                    eprintln!("screenshot {}: {error}", path.display());
                    std::process::exit(1)
                }
            }
        })
        .detach();
        fax
    }
}

/// Exit with an error when the scene does not finish in time. It runs on
/// its own thread, so it also works when the main thread hangs.
fn watchdog(scene: &'static Scene, progress: Arc<AtomicUsize>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        let done = progress.load(Ordering::Relaxed);
        let phase = match done.checked_sub(1) {
            None => "the start".to_string(),
            Some(step) if step < scene.steps.len() => format!("step {}", step + 1),
            Some(_) => "the capture".to_string(),
        };
        eprintln!("scene {} hung at {phase}", scene.name);
        std::process::exit(1);
    });
}

fn play(
    this: &WeakEntity<Fax>,
    step: &Step,
    checks: &Checks,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let editor = this.read_with(cx, active)?;
    // A capture window never has the keyboard, so keys for the page go in
    // through the key handler of the editor script.
    let page = editor.read(cx).page_focused(window);
    match step {
        Open(id) => this.update(cx, |fax, cx| fax.select(id, window, cx))?,
        Press(key) if page => {
            // AppKit gives a key with Command to GPUI first, and the keys
            // that GPUI does not use to the page.
            let keystroke = Keystroke::parse(key).expect("a scene key is valid");
            if !(keystroke.modifiers.platform && window.dispatch_keystroke(keystroke, cx)) {
                let (mods, key) = key.rsplit_once('-').unwrap_or(("", key));
                let script = format!("fax.key({}, {})", js(mods), js(key));
                editor.update(cx, |editor, cx| editor.script(&script, cx));
            }
        }
        Type(text) if page => {
            let script = format!("fax.typeText({})", js(text));
            editor.update(cx, |editor, cx| editor.script(&script, cx));
        }
        Press(key) => {
            let keystroke = Keystroke::parse(key).expect("a scene key is valid");
            window.dispatch_keystroke(keystroke, cx);
        }
        Type(text) => {
            for character in text.chars() {
                let text = character.to_string();
                let mut keystroke = Keystroke::parse_with_os(&text, cx.platform_info().os)
                    .expect("a character is a valid keystroke");
                keystroke.key_char = Some(text);
                window.dispatch_keystroke(keystroke, cx);
            }
        }
        Body(markdown) => editor.update(cx, |editor, cx| editor.set_body(markdown, window, cx)),
        Scroll(fraction) => editor.update(cx, |editor, cx| {
            editor.script(&format!("fax.scroll({fraction})"), cx)
        }),
        View(id) => this.update(cx, |fax, cx| {
            let view = match *id {
                "SCHEDULED" => super::View::Scheduled,
                id => super::View::Label(id.to_string()),
            };
            fax.set_view(view, cx)
        })?,
        Script(script) => editor.update(cx, |editor, cx| editor.script(script, cx)),
        Sends(body, sig) => checks.expect(&editor, body, *sig, cx),
        Mail(texts) => {
            let next = this.read_with(cx, |fax, _| fax.outbox.len())?;
            checks.mails.borrow_mut().push((next, texts));
        }
        OpenDraft(id) => this.update(cx, |fax, cx| fax.open_draft(Some((*id).into()), None, window, cx))?,
        Do(step) => this.update(cx, |fax, cx| step.play(fax, window, cx))?,
        Native(_) | Expect(_) | Page(_) => unreachable!("the scene loop plays it"),
    }
    Ok(())
}

/// The editor of the composer, or else the reply box.
fn active(fax: &Fax, cx: &App) -> Entity<Editor> {
    match &fax.compose {
        Some(compose) => compose.view.read(cx).editor().clone(),
        None => fax.reply.clone(),
    }
}

fn js(s: &str) -> String {
    editor::js_string(s)
}

/// Send a key down and a key up as `NSApplication` does for the key
/// window: first `performKeyEquivalent:` for a key with Command, Control or
/// Function, then `sendEvent:`. The first responder gets it, also when it is a web view.
fn native(view: *mut objc2::runtime::AnyObject, spec: &str) -> Result<()> {
    // SAFETY: the live view of the window, on the main thread.
    let ns_window: *mut objc2::runtime::AnyObject = unsafe { objc2::msg_send![view, window] };
    if let Some(hex) = spec.strip_prefix("insert:") {
        return native_insert(ns_window, hex);
    }
    match spec.strip_prefix("text:") {
        Some(text) => {
            for c in text.chars() {
                native_key(ns_window, "", &c.to_string())?;
            }
        }
        None => {
            let (mods, key) = spec.rsplit_once('-').unwrap_or(("", spec));
            native_key(ns_window, mods, key)?;
        }
    }
    Ok(())
}

/// Send `insertText:replacementRange:` with the code point `hex` to the
/// first responder, without a key event. AppKit does this when it cannot
/// interpret a key: then the text gets the character of the key, such as
/// U+F702 for the left arrow key.
fn native_insert(ns_window: *mut objc2::runtime::AnyObject, hex: &str) -> Result<()> {
    use objc2::runtime::AnyObject;
    use objc2::{Encode, Encoding, class, msg_send};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRange(usize, usize);
    // SAFETY: the layout of `NSRange`.
    unsafe impl Encode for NSRange {
        const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
    }
    let code = u32::from_str_radix(hex, 16)?;
    let c = char::from_u32(code).ok_or_else(|| anyhow::anyhow!("no character U+{hex}"))?;
    let mut utf16 = [0u16; 2];
    let utf16 = c.encode_utf16(&mut utf16);
    // SAFETY: AppKit calls on the live window, on the main thread.
    unsafe {
        let text: *mut AnyObject =
            msg_send![class!(NSString), stringWithCharacters: utf16.as_ptr(), length: utf16.len()];
        let responder: *mut AnyObject = msg_send![ns_window, firstResponder];
        anyhow::ensure!(!responder.is_null(), "the window has no first responder");
        // `NSNotFound`: replace the selection.
        let none = NSRange(isize::MAX as usize, 0);
        let _: () = msg_send![responder, insertText: text, replacementRange: none];
    }
    Ok(())
}

fn native_key(ns_window: *mut objc2::runtime::AnyObject, mods: &str, key: &str) -> Result<()> {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{Encode, Encoding, class, msg_send};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint(f64, f64);
    // SAFETY: the layout of `CGPoint`.
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    /// `NSEventModifierFlag…`: Shift, Control, Option, Command, NumericPad
    /// and Function.
    const SHIFT: usize = 1 << 17;
    const CONTROL: usize = 1 << 18;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;
    const NUMERIC_PAD: usize = 1 << 21;
    const FUNCTION: usize = 1 << 23;
    /// `NSEventTypeKeyDown` and `NSEventTypeKeyUp`.
    const KEY_DOWN: usize = 10;
    const KEY_UP: usize = 11;
    // The characters, the key code and the flags that AppKit gives each key.
    // An arrow key also has the flags NumericPad and Function.
    let arrow = NUMERIC_PAD | FUNCTION;
    let (characters, code, mut flags): (&str, u16, usize) = match key {
        "enter" => ("\r", 36, 0),
        "escape" => ("\u{1b}", 53, 0),
        "tab" => ("\t", 48, 0),
        // The key that macOS names Delete.
        "backspace" => ("\u{7f}", 51, 0),
        // NSDeleteFunctionKey: the forward delete key.
        "delete" => ("\u{f728}", 117, FUNCTION),
        "home" => ("\u{f729}", 115, FUNCTION),
        "end" => ("\u{f72b}", 119, FUNCTION),
        "up" => ("\u{f700}", 126, arrow),
        "down" => ("\u{f701}", 125, arrow),
        "left" => ("\u{f702}", 123, arrow),
        "right" => ("\u{f703}", 124, arrow),
        "a" => ("a", 0, 0),
        "b" => ("b", 11, 0),
        "c" => ("c", 8, 0),
        "i" => ("i", 34, 0),
        "k" => ("k", 40, 0),
        "v" => ("v", 9, 0),
        "x" => ("x", 7, 0),
        "," => (",", 43, 0),
        key => (key, 0, 0),
    };
    for (name, flag) in [("cmd", COMMAND), ("shift", SHIFT), ("alt", OPTION), ("ctrl", CONTROL)] {
        if mods.split('-').any(|m| m == name) {
            flags |= flag;
        }
    }
    let string = |s: &str| -> *mut AnyObject {
        let s = std::ffi::CString::new(s).expect("no NUL in a key");
        // SAFETY: a new autoreleased `NSString`, on the main thread.
        unsafe { msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()] }
    };
    // SAFETY: AppKit calls on the live window, on the main thread.
    unsafe {
        let number: isize = msg_send![ns_window, windowNumber];
        for kind in [KEY_DOWN, KEY_UP] {
            let event: *mut AnyObject = msg_send![class!(NSEvent),
                keyEventWithType: kind,
                location: CGPoint(0., 0.),
                modifierFlags: flags,
                timestamp: 0f64,
                windowNumber: number,
                context: std::ptr::null_mut::<AnyObject>(),
                characters: string(characters),
                charactersIgnoringModifiers: string(characters),
                isARepeat: false,
                keyCode: code];
            anyhow::ensure!(!event.is_null(), "AppKit gave no key event");
            // First offer a key with Command, Control or Function to the
            // window as a key equivalent. GPUI expects this path for a key
            // with Function, such as an arrow key.
            let mut handled: Bool = if kind == KEY_DOWN && flags & (COMMAND | CONTROL | FUNCTION) != 0 {
                msg_send![ns_window, performKeyEquivalent: event]
            } else {
                Bool::NO
            };
            // A capture has no menu bar. A key of the Edit menu (`menu.rs`)
            // that the window does not use goes to the menu, and the menu
            // sends its action along the responder chain of the key window.
            // A capture window is never key, so the chain starts here at
            // the first responder of the window.
            if let (false, KEY_DOWN, Some(action)) = (handled.as_bool(), kind, edit_action(mods, key)) {
                let responder: *mut AnyObject = msg_send![ns_window, firstResponder];
                anyhow::ensure!(!responder.is_null(), "the window has no first responder");
                let done: Bool = msg_send![responder, tryToPerform: action, with: std::ptr::null_mut::<AnyObject>()];
                anyhow::ensure!(done.as_bool(), "no responder did {key} of the Edit menu");
                handled = Bool::YES;
            }
            if !handled.as_bool() {
                let _: () = msg_send![ns_window, sendEvent: event];
            }
        }
    }
    Ok(())
}

/// The AppKit action of a key of the Edit menu that sends an action to the
/// first responder: Cut, Copy, Paste and Select All.
fn edit_action(mods: &str, key: &str) -> Option<objc2::runtime::Sel> {
    use objc2::sel;
    if mods != "cmd" {
        return None;
    }
    Some(match key {
        "a" => sel!(selectAll:),
        "c" => sel!(copy:),
        "x" => sel!(cut:),
        "v" => sel!(paste:),
        _ => return None,
    })
}

/// Run `script` in the open editor and wait for its result. `None` without
/// a page, such as in headless tests.
async fn expect(
    this: &WeakEntity<Fax>,
    script: &str,
    draw: &impl Fn(),
    cx: &mut AsyncWindowContext,
) -> Result<Option<String>> {
    let result = Arc::new(Mutex::new(None));
    let started = this.read_with(cx, |fax, cx| {
        let result = result.clone();
        active(fax, cx)
            .read(cx)
            .check(script, move |value| *result.lock().unwrap() = Some(value), cx)
    })?;
    if started.is_none() {
        return Ok(None);
    }
    let start = Instant::now();
    loop {
        if let Some(value) = result.lock().unwrap().take() {
            return Ok(Some(value));
        }
        if start.elapsed() > Duration::from_secs(5) {
            return Ok(Some("no result".into()));
        }
        cx.background_executor().timer(FRAME).await;
        draw();
    }
}

/// Evaluate `script` in the mail view until it gives `true`, and then for one
/// second more. The result is `true`, the first other result after a `true`,
/// or the last result after five seconds. `None` without a mail view.
async fn page(
    this: &WeakEntity<Fax>,
    script: &str,
    draw: &impl Fn(),
    cx: &mut AsyncWindowContext,
) -> Result<Option<String>> {
    let script = format!(
        "(() => {{ const R = document.querySelector('.html > div')?.shadowRoot; return ({script}); }})()"
    );
    let start = Instant::now();
    let mut held: Option<Instant> = None;
    let mut last;
    loop {
        let result = Arc::new(Mutex::new(None));
        let started = this.read_with(cx, |fax, cx| {
            let result = result.clone();
            let web = fax.web.as_ref()?;
            web.read(cx)
                .raw()
                .evaluate_script_with_callback(&script, move |value| {
                    *result.lock().unwrap() = Some(value)
                })
                .ok()
        })?;
        if started.is_none() {
            return Ok(None);
        }
        // A page that loads can drop a script. Then the next one goes.
        let asked = Instant::now();
        last = "no result".into();
        while asked.elapsed() < Duration::from_secs(1) {
            if let Some(value) = result.lock().unwrap().take() {
                last = value;
                break;
            }
            cx.background_executor().timer(FRAME).await;
            draw();
        }
        match (last == "true", held) {
            (true, None) => held = Some(Instant::now()),
            (true, Some(since)) if since.elapsed() > Duration::from_secs(1) => {
                return Ok(Some(last));
            }
            (false, Some(_)) => return Ok(Some(last)),
            (false, None) if start.elapsed() > Duration::from_secs(5) => return Ok(Some(last)),
            _ => {}
        }
        cx.background_executor().timer(FRAME).await;
        draw();
    }
}

/// The failed checks of a scene, and the sends that it waits for.
#[derive(Default)]
struct Checks {
    failures: RefCell<Vec<String>>,
    sends: RefCell<Vec<Send>>,
    /// The index in the outbox of each message that a `Mail` step waits
    /// for, and its texts.
    mails: RefCell<Vec<(usize, &'static [&'static str])>>,
}

struct Send {
    body: &'static str,
    sig: Sig,
    got: Rc<RefCell<Option<Parts>>>,
    _output: Subscription,
}

impl Checks {
    fn fail(&self, failure: String) {
        self.failures.borrow_mut().push(failure);
    }

    fn expect(&self, editor: &Entity<Editor>, body: &'static str, sig: Sig, cx: &mut App) {
        let got: Rc<RefCell<Option<Parts>>> = Rc::default();
        let output = cx.subscribe(editor, {
            let got = got.clone();
            move |_, event: &EditorEvent, _| {
                if let EditorEvent::Output(parts) = event {
                    got.borrow_mut().get_or_insert_with(|| parts.clone());
                }
            }
        });
        self.sends.borrow_mut().push(Send {
            body,
            sig,
            got,
            _output: output,
        });
    }

    /// Compare each send with the parts of `markdown.rs` and `signature.rs`,
    /// and each message of the outbox with its `Mail` step.
    fn finish(&self, outbox: &[String]) -> Vec<String> {
        for (index, texts) in self.mails.take() {
            let Some(mail) = outbox.get(index) else {
                self.fail(format!("no message {} was sent", index + 1));
                continue;
            };
            for text in texts {
                let found = match text.strip_prefix('!') {
                    Some(absent) => !mail.contains(absent),
                    None => mail.contains(text),
                };
                if !found {
                    self.fail(format!("message {}: {text:?} fails in {mail:?}", index + 1));
                }
            }
        }
        for send in self.sends.take() {
            let Some(got) = send.got.take() else {
                self.fail(format!("no send for {:?}", send.body));
                continue;
            };
            let mut want = Parts {
                text: markdown::to_text(send.body),
                html: markdown::to_html(send.body),
                empty: send.body.trim().is_empty(),
                quote: None,
                open: false,
                signature: None,
                below: false,
            };
            // The body and the signature, as the mail has them.
            let (got_text, got_html) = Parts {
                quote: None,
                ..got.clone()
            }
            .mail();
            let (mut text, mut html) = (got_text.as_str(), got_html.as_str());
            match send.sig {
                Sig::Default => signature::append(
                    &mut want,
                    &signature::to_text(demo::SIGNATURE),
                    demo::SIGNATURE,
                ),
                Sig::Removed => {}
                Sig::Edited(edit) => {
                    let (Some((t, sig_text)), Some((h, sig_html))) =
                        (text.split_once("\n\n-- \n"), html.split_once(crate::drafts::SIGNATURE_START))
                    else {
                        self.fail(format!("no signature in {got:?}"));
                        continue;
                    };
                    if !sig_text.contains(edit) || !sig_html.contains(edit) {
                        self.fail(format!("no {edit:?} in the signature: {sig_text:?} {sig_html:?}"));
                    }
                    (text, html) = (t, h);
                }
            }
            let empty = want.empty;
            let (want_text, want_html) = want.mail();
            if text != want_text || html != want_html || got.empty != empty {
                self.fail(format!(
                    "the parts differ.\n  text: {text:?}\n  want: {want_text:?}\n  html: {html:?}\n  want: {want_html:?}"
                ));
            }
        }
        self.failures.take()
    }
}

fn ns_view(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("not an AppKit window");
    };
    Ok(handle.ns_view.as_ptr().cast())
}

pub(crate) fn ns_window(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
    let view = ns_view(window)?;
    // SAFETY: the live view of this window, on the main thread.
    Ok(unsafe { objc2::msg_send![view, window] })
}

/// Put the window outside all displays, before it is shown. The capture
/// shows nothing on the screen, and the window server still keeps the
/// pixels of the window. `main.rs` opens the window hidden and without focus.
fn hide(window: &Window) -> Result<()> {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{Encode, Encoding, ffi, msg_send, sel};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect([f64; 4]);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint(f64, f64);
    // SAFETY: the layout of `CGPoint`.
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    /// AppKit moves a titled window back onto a display. This keeps the
    /// frame as the app sets it.
    extern "C-unwind" fn keep_frame(_: &AnyObject, _: Sel, frame: Rect, _: *mut AnyObject) -> Rect {
        frame
    }

    let ns_window = ns_window(window)?;
    // SAFETY: AppKit and runtime calls on the live window, on the main
    // thread. The method has the signature of `constrainFrameRect:toScreen:`.
    // Only a capture process changes the class, and it exits after the capture.
    unsafe {
        let class = ffi::object_getClass(ns_window).cast_mut();
        let keep_frame: Imp = std::mem::transmute(
            keep_frame as extern "C-unwind" fn(&AnyObject, Sel, Rect, *mut AnyObject) -> Rect,
        );
        ffi::class_replaceMethod(
            class,
            sel!(constrainFrameRect:toScreen:),
            keep_frame,
            c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@".as_ptr(),
        );
        let _: () = msg_send![ns_window, setFrameOrigin: CGPoint(-30000., -30000.)];
        let _: () = msg_send![ns_window, orderFrontRegardless];
    }
    Ok(())
}

/// Draw a frame now. GPUI draws on the display link only while macOS counts
/// the window as visible, and a window outside all displays is not visible.
/// GPUI's `displayLayer:` draws at any time. The frame also registers the
/// input handler that typed keys need. Call it outside of an app update:
/// GPUI updates the app to draw.
fn draw(view: *mut objc2::runtime::AnyObject) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    // SAFETY: GPUI's own handler on its live view, on the main thread. It
    // does not read the layer argument.
    unsafe {
        let _: () = msg_send![view, displayLayer: std::ptr::null_mut::<AnyObject>()];
    }
}

/// Write the window, as the window server shows it, to a PNG file. macOS
/// lets a process capture its own windows without the Screen Recording
/// permission. The image includes the web view and the traffic lights.
fn capture(window: &Window, path: &Path) -> Result<()> {
    use std::ffi::c_void;

    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    #[repr(C)]
    struct CGRect([f64; 4]);
    /// `kCGWindowListOptionIncludingWindow`.
    const ONE_WINDOW: u32 = 1 << 3;
    /// `kCGWindowImageBoundsIgnoreFraming`: no shadow.
    const NO_SHADOW: u32 = 1 << 0;
    /// `NSBitmapImageFileTypePNG`.
    const PNG: usize = 4;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        // Deprecated since macOS 14, but it still works for the own window.
        fn CGWindowListCreateImage(
            bounds: CGRect,
            list: u32,
            window: u32,
            image: u32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
    }

    let ns_window = ns_window(window)?;
    // SAFETY: AppKit and Core Graphics calls on the live window, on the
    // main thread. Null results are checked.
    unsafe {
        let number: isize = msg_send![ns_window, windowNumber];
        // `CGRectNull`: the bounds of the window.
        let null = CGRect([f64::INFINITY, f64::INFINITY, 0., 0.]);
        let image = CGWindowListCreateImage(null, ONE_WINDOW, number as u32, NO_SHADOW);
        anyhow::ensure!(!image.is_null(), "macOS gave no image of window {number}");
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: *mut AnyObject = msg_send![rep, initWithCGImage: image];
        CGImageRelease(image);
        let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
        let data: *mut AnyObject =
            msg_send![rep, representationUsingType: PNG, properties: properties];
        anyhow::ensure!(!data.is_null(), "the image has no PNG form");
        let length: usize = msg_send![data, length];
        let bytes: *const u8 = msg_send![data, bytes];
        std::fs::write(path, std::slice::from_raw_parts(bytes, length))?;
        let _: () = msg_send![rep, release];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // No `use super::*`: see the tests of `ui.rs`.
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext as _, SharedString, TestAppContext, WindowAppearance, WindowOptions,
    };

    use super::all;
    use crate::ui::Fax;
    use crate::theme;

    const IDS: [&str; 5] = [
        "compose-send",
        "compose-show-cc",
        "compose-suggestion-list",
        "compose-discard",
        "reply-editor",
    ];

    #[gpui_kit::test]
    fn plays_each_scene(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
        });
        for scene in all() {
            let (window, fax) = cx.update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Fax::demo(scene, None, window, cx))
                })
                .unwrap()
            });
            // Time for each step to play, so that the scene ends before
            // the next one starts.
            for _ in 0..scene.steps.len() * 2 + 10 {
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
                cx.update_window(window, |_, window, _| window.refresh())
                    .ok();
            }
            let shown: Vec<&str> = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    IDS.into_iter()
                        .filter(|id| window.try_find(SharedString::from(*id)).is_some())
                        .collect()
                })
                .unwrap();
            let (selected, reply) = cx.read(|cx| {
                let fax = fax.read(cx);
                (fax.selected.clone(), !fax.reply.read(cx).is_empty(cx))
            });
            eprintln!(
                "{}: selected {selected:?}, reply {reply}, shown {shown:?}",
                scene.name
            );
            // A window that stays open keeps its timers, and each later
            // scene runs them too.
            cx.update_window(window, |_, window, _| window.remove_window())
                .unwrap();
        }
    }
}
