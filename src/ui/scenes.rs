//! Scenes: named UI states for screenshots. `fax-mail --demo <scene>` starts
//! the app with the fixture data of `demo.rs` and plays the steps of the
//! scene through the real key handling. With `--screenshot <file>`, it then
//! captures its own window and exits.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use gpui_kit::*;

use super::actions::in_view;
use super::{Fax, INBOX};
use crate::compose::Composer;
use crate::demo;
use crate::gmail::Gmail;

pub enum Step {
    /// Open the thread with this id, as a click on the row does.
    Open(&'static str),
    /// Press a key, such as `c` or `cmd-shift-c`.
    Press(&'static str),
    /// Type the text into the focused field, one key per character.
    Type(&'static str),
    /// Put Markdown into the body of the open composer.
    Body(&'static str),
    /// Scroll the body of the open composer to this fraction of its range.
    Scroll(f32),
    /// Show the hover actions of the row of this thread.
    Hover(&'static str),
    /// Open the view of this Gmail label id, as a click in the sidebar does.
    View(&'static str),
    /// Show the open view as a sync shows it while the threads load: the first
    /// rows of its list have data, and the other rows load.
    Loading(usize),
}

pub struct Scene {
    pub name: &'static str,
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

pub const SCENES: &[Scene] = &[
    Scene {
        name: "inbox",
        steps: &[],
    },
    Scene {
        name: "thread",
        steps: &[Open("weekly")],
    },
    Scene {
        name: "thread-text",
        steps: &[Open("contract")],
    },
    Scene {
        name: "compose-empty",
        steps: &[Press("c")],
    },
    Scene {
        name: "compose-filled",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com, Theo Brandt <theo.brandt@example.com>,"),
            Press("cmd-shift-c"),
            Type("priya.nair@example.com,"),
            Press("tab"),
            Type("Halden kickoff: agenda and open points"),
            Press("tab"),
            Body(BODY),
        ],
    },
    Scene {
        name: "compose-chips",
        steps: &[
            Press("c"),
            Type(
                "maya.okafor@example.com, Theo Brandt <theo.brandt@example.com>, \
                 priya.nair@example.com, lena.fischer@example.com, \
                 procurement.and.vendor.relations.department.team.lead@subsidiary.northwind-outfitters.example.com, \
                 sam.ortiz@example.com,",
            ),
            // The comma ends the address, so the field marks it as invalid.
            Type("not-an-address,"),
        ],
    },
    Scene {
        name: "compose-long",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Press("cmd-down"),
            // The caret is at the end of the text. The signature is below it.
            Scroll(1.),
        ],
    },
    Scene {
        name: "compose-long-top",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Press("cmd-up"),
        ],
    },
    Scene {
        name: "compose-long-middle",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Notes from the Halden workshop"),
            Press("tab"),
            Body(LONG_BODY),
            Scroll(0.5),
        ],
    },
    Scene {
        name: "compose-link",
        steps: &[
            Press("c"),
            Press("tab"),
            Press("tab"),
            Body("Budget for the Halden project"),
            Press("cmd-k"),
            Type("https://example.com/halden"),
        ],
    },
    // Markdown typed key by key, as a person types it, with the shortcuts.
    Scene {
        name: "compose-markdown",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden notes"),
            Press("tab"),
            Type("# Plan"),
            Press("enter"),
            Type("We keep *one* date and **two** rooms, see [the plan](https://example.com/plan)."),
            Press("enter"),
            Type("Run `cargo test` first, then "),
            Press("cmd-i"),
            Type("ask Theo"),
            Press("cmd-i"),
            Type(" for the "),
            Press("cmd-k"),
            Type("https://example.com/budget"),
            Press("enter"),
            Type("."),
            Press("enter"),
            // A step types all its keys in one update. The dialog converts
            // an underscore span after the update, so the closing `_` ends
            // its step.
            Type("Use _italic_"),
            Type(" or __bold__"),
            Type(" with underscores, but snake_case_name stays."),
            Press("enter"),
            Type("- Rooms"),
            Press("enter"),
            Type("Catering"),
            Press("enter"),
            Press("enter"),
            Type("> Maya asked for a ***final*** list."),
        ],
    },
    Scene {
        name: "compose-suggestions",
        steps: &[Press("c"), Type("an")],
    },
    Scene {
        name: "compose-discard",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Quick question"),
            Press("escape"),
        ],
    },
    Scene {
        name: "reply",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
        ],
    },
    Scene {
        name: "reply-no-signature",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("Yes, 12 January works for us. I will send the team plan by Wednesday."),
            Press("cmd-shift-s"),
        ],
    },
    Scene {
        name: "thread-actions",
        steps: &[Open("contract")],
    },
    Scene {
        name: "row-hover",
        steps: &[Open("roadmap"), Hover("standup")],
    },
    Scene {
        name: "star",
        steps: &[Open("contract"), Press("s")],
    },
    Scene {
        name: "notice",
        steps: &[Open("roadmap"), Press("e")],
    },
    Scene {
        name: "labels",
        steps: &[Open("contract"), Press("l"), Type("i")],
    },
    Scene {
        name: "trash",
        steps: &[Open("invoice"), Press("#"), View("TRASH"), Open("invoice")],
    },
    Scene {
        name: "spam",
        steps: &[View("SPAM"), Open("prize")],
    },
    // The list while a sync loads its threads.
    Scene {
        name: "loading",
        steps: &[Loading(0)],
    },
    Scene {
        name: "loading-rows",
        steps: &[Loading(4)],
    },
];

pub fn find(name: &str) -> Option<&'static Scene> {
    SCENES.iter().find(|scene| scene.name == name)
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
        let mut fax = Fax::new(Err("Demo mode".into()), None, window, cx);
        let fixture = demo::fixture();
        fax.gmail = Some(Arc::new(Gmail::offline()));
        fax.me = demo::ME.into();
        fax.set_labels(fixture.labels);
        fax.threads = fixture
            .threads
            .iter()
            .filter(|thread| in_view(thread, INBOX))
            .cloned()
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
        fax.set_signature(Some(demo::SIGNATURE.into()), window, cx);
        fax.status = "Demo data".into();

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
            let draw = || view.map(draw).unwrap_or_default();
            draw();
            // A composer that opens before the snapshot shows the text.
            while this.read_with(cx, |fax, _| fax.signature_rendering)? {
                cx.background_executor().timer(FRAME).await;
            }
            for step in scene.steps {
                cx.background_executor().timer(STEP_PAUSE).await;
                progress.fetch_add(1, Ordering::Relaxed);
                // Outside of a `Fax` update: a key event can update `Fax`.
                cx.update(|window, cx| play(&this, step, window, cx))??;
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
            match this.update_in(cx, |_, window, _| capture(window, &path))? {
                Ok(()) => std::process::exit(0),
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

impl Fax {
    /// A sync of the open view that has the data of its first `shown` threads. It
    /// sends no requests, so the other rows stay as loading rows.
    fn show_loading(&mut self, shown: usize, cx: &mut Context<Self>) {
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.sync(cx);
        let shown = shown.min(self.threads.len());
        self.threads.truncate(shown);
        self.next_run += 1;
        self.run = Some(super::Run {
            id: self.next_run,
            source: self.loaded.clone(),
            started: std::time::Instant::now(),
            tally: Arc::default(),
            wanted: Some(Vec::new()),
            listed: self.listed.len(),
            fetched: shown,
            limits: 0,
            _hold: gmail.hold(),
        });
        self.set_status("Syncing…", cx);
    }
}

fn play(this: &WeakEntity<Fax>, step: &Step, window: &mut Window, cx: &mut App) -> Result<()> {
    match step {
        Open(id) => this.update(cx, |fax, cx| fax.select(id, window, cx))?,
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
        Body(markdown) => {
            composer(this, cx)?.update(cx, |composer, cx| composer.set_body(markdown, cx))
        }
        Scroll(fraction) => {
            composer(this, cx)?.update(cx, |composer, cx| composer.scroll_body(*fraction, cx))
        }
        Hover(id) => this.update(cx, |fax, cx| {
            fax.hovered = Some(id.to_string());
            cx.notify();
        })?,
        View(id) => this.update(cx, |fax, cx| {
            fax.set_view(super::View::Label(id.to_string()), cx)
        })?,
        Loading(shown) => this.update(cx, |fax, cx| fax.show_loading(*shown, cx))?,
    }
    Ok(())
}

fn composer(this: &WeakEntity<Fax>, cx: &App) -> Result<Entity<Composer>> {
    let composer = this.read_with(cx, |fax, _| {
        fax.compose.as_ref().map(|compose| compose.view.clone())
    })?;
    Ok(composer.expect("the composer is open"))
}

fn ns_view(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("not an AppKit window");
    };
    Ok(handle.ns_view.as_ptr().cast())
}

fn ns_window(window: &Window) -> Result<*mut objc2::runtime::AnyObject> {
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

    use super::SCENES;
    use crate::ui::Fax;
    use crate::{compose, theme};

    const IDS: [&str; 6] = [
        "compose-send",
        "compose-show-cc",
        "compose-suggestion-list",
        "compose-discard",
        "compose-remove-signature",
        "reply-remove-signature",
    ];

    #[gpui_kit::test]
    fn plays_each_scene(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(WindowAppearance::Dark, cx);
        });
        for scene in SCENES {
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
                (fax.selected.clone(), fax.reply.read(cx).value().len())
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
