//! The editor of the composer body and of the reply box: an editable web
//! view (`contenteditable`). The text and the Gmail signature are one HTML
//! document, and the user can edit both. `editor.js` has the Markdown input
//! rules, the clean step and the serializer of the sent parts.
//!
//! Isolation:
//! - The Content-Security-Policy of the page has no `script-src`, so
//!   `default-src 'none'` blocks all page script: `<script>`, event
//!   attributes and `javascript:` URLs. The editor script is a user script
//!   that the app injects. WebKit does not apply the CSP of the page to it.
//! - The page source holds no content. The signature and pasted HTML go in
//!   as JavaScript strings. The script parses them with `DOMParser`, which
//!   runs no script, and removes script elements, event attributes and
//!   unsafe URLs before it adds them to the page.
//! - The page cannot navigate after its first load, and cannot open windows.
//! - The page talks to the app only with the JSON messages in `Message`.
//!   The app ignores all other messages, and it takes the parts of the
//!   message only after it asked for them.
//!
//! Where no web view exists, such as in headless tests, a plain text area
//! takes the place of the page. Its text is Markdown.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui_kit::component::input::{InputEvent, Redo, Textarea, TextareaState, Undo};
use gpui_kit::*;
use gpui_webview::WebView;
use serde::Deserialize;
use wry::WebViewBuilder;

use crate::markdown;
use crate::menu::PasteAndMatchStyle;
use crate::reply::{Quote, Respond};
use crate::signature::{self, Signature};
use crate::theme::{self, Palette, palette};

const SCRIPT: &str = include_str!("editor.js");
const STYLE: &str = include_str!("editor.css");
pub const CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: https:";

/// Set by a capture before the first editor opens. See `keep_painting`.
static CAPTURE: AtomicBool = AtomicBool::new(false);

pub fn set_capture() {
    CAPTURE.store(true, Ordering::Relaxed);
}

/// Where the editor is. It sets the padding and the placeholder.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Compose,
    Reply,
    /// The body of a Fax signature in the settings.
    Signature,
}

/// The parts of the message: the body, the signature and the quote.
#[derive(Clone, Debug, PartialEq)]
pub struct Parts {
    /// The body.
    pub text: String,
    pub html: String,
    /// The body has no text. The signature does not count.
    pub empty: bool,
    /// The quote, as text and HTML.
    pub quote: Option<(String, String)>,
    /// The quote is open in the editor. A draft keeps it.
    pub open: bool,
    /// The signature, as text and HTML. `signature::append` sets it.
    pub signature: Option<(String, String)>,
    /// The signature goes below the quote.
    pub below: bool,
}

impl Parts {
    /// The text and the HTML part of the mail: the body, then the signature and the
    /// quote, or the quote and the signature.
    pub fn mail(self) -> (String, String) {
        // Gmail web marks the signature with this class, and a draft finds it with it.
        let signature = self.signature.map(|(text, html)| {
            (format!("\n\n-- \n{text}"), format!("{}{html}</div>", crate::drafts::SIGNATURE_START))
        });
        let order = if self.below { [self.quote, signature] } else { [signature, self.quote] };
        let (mut text, mut html) = (self.text, self.html);
        for (part_text, part_html) in order.into_iter().flatten() {
            text.push_str(&part_text);
            html.push_str(&part_html);
        }
        (text, html)
    }
}

/// The content of the quote at send.
#[derive(Debug, Deserialize, PartialEq)]
pub struct QuoteState {
    html: String,
    text: String,
    #[serde(default)]
    open: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EditorEvent {
    /// `⌘↵`.
    Send,
    /// `⌘⇧↵`: send later.
    Later,
    Escape,
    /// Tab or Shift-Tab outside of a list.
    Tab(isize),
    /// `⌘K`, with the URL of the link at the caret.
    Link(Option<String>),
    /// The parts after `send`.
    Output(Parts),
    /// The parts after `snapshot`, for a save of the draft.
    Snapshot(Parts),
    /// The user changed the content.
    Edited,
    /// `⌘⇧A`: attach files.
    Attach,
    /// Files that the user dropped on the page. The page never gets them.
    Drop(Vec<std::path::PathBuf>),
    /// `⌘⇧T`: open the templates.
    Templates,
    /// `⌘⇧L`: open the signature menu.
    Signatures,
    /// The body as Markdown after `body`, without the signature and the quote.
    Body(String),
}

/// The signature in the document at send.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SignatureState {
    /// As the app gave it.
    Original,
    Edited(String),
}

/// A message from the editor script.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Message {
    Ready,
    /// The user changed the content.
    Edit,
    Changed {
        empty: bool,
    },
    /// The height of the content in points.
    Height {
        px: f32,
    },
    Focus {
        on: bool,
    },
    /// `escape` or `paste`.
    Key {
        key: String,
    },
    Tab {
        delta: isize,
    },
    Link {
        url: Option<String>,
    },
    /// The key of the signature in the document, or `None` without a signature.
    Signature {
        key: Option<String>,
    },
    Output {
        html: String,
        text: String,
        empty: bool,
        signature: Option<SignatureState>,
        /// `None` when the document has no quote.
        #[serde(default)]
        quote: Option<QuoteState>,
        /// The body as Markdown.
        #[serde(default)]
        markdown: String,
    },
}

pub fn parse(body: &str) -> Option<Message> {
    serde_json::from_str(body).ok()
}

/// A JavaScript string literal. No `<` in it, so that it can never end a
/// script element.
pub fn js_string(s: &str) -> String {
    serde_json::Value::String(s.to_string())
        .to_string()
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// The page. It is the same for each editor: the content goes in with
/// script. The fonts are data URLs, so the page loads no files.
fn page() -> &'static str {
    static PAGE: OnceLock<String> = OnceLock::new();
    PAGE.get_or_init(|| {
        let fonts: [(&str, &[u8], u16, &str); 5] = [
            ("Inter", include_bytes!("../assets/fonts/Inter-Regular.ttf"), 400, "normal"),
            ("Inter", include_bytes!("../assets/fonts/Inter-Italic.ttf"), 400, "italic"),
            ("Inter", include_bytes!("../assets/fonts/Inter-SemiBold.ttf"), 600, "normal"),
            ("Inter", include_bytes!("../assets/fonts/Inter-SemiBoldItalic.ttf"), 600, "italic"),
            ("Geist Mono", include_bytes!("../assets/fonts/GeistMono-Regular.ttf"), 400, "normal"),
        ];
        let faces: String = fonts
            .iter()
            .map(|(family, bytes, weight, style)| {
                format!(
                    "@font-face {{ font-family: '{family}'; font-weight: {weight}; font-style: {style}; \
                     src: url(data:font/ttf;base64,{}) format('truetype'); }}\n",
                    base64::engine::general_purpose::STANDARD.encode(bytes)
                )
            })
            .collect();
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">\
             <meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\
             <style>{faces}{STYLE}</style></head>\
             <body><div id=\"doc\" contenteditable=\"true\" spellcheck=\"true\"></div></body></html>"
        )
    })
}

/// The custom properties of the page, from the Vendure tokens in `theme.rs`.
fn properties(kind: Kind, p: Palette, dark: bool) -> String {
    let (padding, placeholder) = match kind {
        Kind::Compose => ("16px 24px 24px", "Write your message. Markdown works."),
        Kind::Signature => ("12px 16px 16px", "Write the signature. Markdown works."),
        // The reply box has the edges of the mail column, as the card of an
        // HTML mail has.
        Kind::Reply => ("6px 6px 8px", "Write a reply…"),
    };
    let colors = [
        ("bg", p.elevated),
        ("text", p.text),
        ("secondary", p.text_secondary),
        ("tertiary", p.text_tertiary),
        ("faint", p.text_quaternary),
        ("border", p.border_strong),
        ("code-border", p.border),
        ("link", p.brand_text),
        ("scrollbar", p.scrollbar),
        ("selection", p.brand.opacity(0.36)),
        ("code", p.code),
        ("accent", p.accent),
        // The signature has `DARK_FILTER` on a dark page. The filter makes
        // these colors the background, the text and the link color of the
        // editor.
        ("signature-bg", theme::dark_source(p.elevated)),
        ("signature-text", theme::dark_source(p.text_secondary)),
        ("signature-link", theme::dark_source(p.brand_text)),
    ];
    let mut css = format!(
        ":root {{ color-scheme: {}; --padding: {padding}; --placeholder: {}; \
         --size: {}px; --line: {}px;",
        if dark { "dark" } else { "light" },
        js_string(placeholder),
        f32::from(theme::TEXT_REGULAR),
        f32::from(theme::LINE_REGULAR),
    );
    for (name, color) in colors {
        css.push_str(&format!(" --{name}: {};", theme::css(color)));
    }
    css.push_str(" }");
    css
}

enum Body {
    Web(Entity<WebView>),
    /// See the module comment.
    Text(Entity<TextareaState>),
}

pub struct Editor {
    kind: Kind,
    body: Body,
    focus: FocusHandle,
    /// The signature that the app gave to the document.
    signature: Option<Signature>,
    /// The default signature of the message. A second `⌘⇧S` puts it back.
    default: Option<Signature>,
    /// The key of the signature in the page, or `None` without a signature.
    key: Option<String>,
    /// The signature is below the quote. As `below` in `editor.js`.
    below: bool,
    /// The document got a signature, or the user removed it. As `settled`
    /// in `editor.js`.
    settled: bool,
    /// The user removed the signature. As `removed` in `editor.js`.
    removed: bool,
    /// The user chose the signature in the menu. As `chosen` in `editor.js`.
    chosen: bool,
    /// The quote that the app gave to the document.
    quote: Option<Quote>,
    /// The document got a quote, or the user removed it.
    quoted: bool,
    ready: bool,
    /// Scripts that wait until the page is ready.
    queue: Vec<String>,
    empty: bool,
    /// The page has the keys.
    focused: bool,
    height: Pixels,
    /// The app asked for the parts, in this order. The page answers in the order
    /// of the requests.
    asked: std::collections::VecDeque<Ask>,
    opened: Instant,
    load_time: Option<Duration>,
    _subscriptions: Vec<Subscription>,
}

/// Why the app asked for the parts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Send,
    Save,
    /// The body for a template.
    Body,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(
        kind: Kind,
        signature: Option<Signature>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let mut subscriptions = vec![
            // GPUI's focus decides which view has the keys.
            cx.on_focus(&focus, window, |this, _, cx| this.take_keys(cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.give_back_keys(cx)),
            cx.observe_global_in::<Palette>(window, |this, window, cx| this.style(window, cx)),
        ];
        let body = match Self::web_view(window, cx) {
            Some(view) => Body::Web(view),
            None => {
                let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 12));
                subscriptions.push(cx.subscribe(&text, |_, _, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => cx.emit(EditorEvent::Send),
                    InputEvent::Change => cx.emit(EditorEvent::Edited),
                    _ => {}
                }));
                Body::Text(text)
            }
        };
        let mut this = Self {
            kind,
            body,
            focus,
            signature: None,
            default: None,
            key: None,
            below: false,
            settled: false,
            removed: false,
            chosen: false,
            quote: None,
            quoted: false,
            ready: false,
            queue: Vec::new(),
            empty: true,
            focused: false,
            height: px(0.),
            asked: Default::default(),
            opened: Instant::now(),
            load_time: None,
            _subscriptions: subscriptions,
        };
        this.style(window, cx);
        this.set_below(below_quote(cx), cx);
        this.set_signature(signature, cx);
        this
    }

    /// The web view, or `None` where none can exist.
    fn web_view(window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<WebView>> {
        if cfg!(test) {
            return None;
        }
        let weak = cx.weak_entity();
        let async_cx = window.to_async(cx);
        // The IPC handler runs on the main thread, outside of GPUI updates.
        // Each message goes to the editor in a task of its own.
        let ipc = move |body: String| {
            let Some(message) = parse(&body) else {
                return;
            };
            let weak = weak.clone();
            async_cx
                .spawn(async move |cx| {
                    weak.update_in(cx, |this, window, cx| this.message(message, window, cx))
                        .ok();
                })
                .detach();
        };
        let loaded = std::cell::Cell::new(false);
        // A drag with files goes to the app, never to the page: WebKit
        // would show the file or put its path into the text. Other drags,
        // such as text, go to the page and through its clean step.
        let weak = cx.weak_entity();
        let async_cx = window.to_async(cx);
        let files = std::cell::Cell::new(false);
        let drop = move |event: wry::DragDropEvent| match event {
            wry::DragDropEvent::Enter { paths, .. } => {
                files.set(!paths.is_empty());
                files.get()
            }
            wry::DragDropEvent::Drop { paths, .. } if !paths.is_empty() => {
                files.set(false);
                let weak = weak.clone();
                async_cx
                    .spawn(async move |cx| {
                        weak.update(cx, |_, cx| cx.emit(EditorEvent::Drop(paths)))
                            .ok();
                    })
                    .detach();
                true
            }
            wry::DragDropEvent::Leave => files.replace(false),
            _ => files.get(),
        };
        let builder = WebViewBuilder::new()
            .with_html(page())
            .with_initialization_script(SCRIPT)
            .with_ipc_handler(move |request| ipc(request.into_body()))
            .with_drag_drop_handler(drop)
            // The first load is the page. Nothing in the page may navigate
            // it after that, also not a link or a dropped file.
            // Without a handler for new windows, wry opens no window. With a
            // handler, wry panics when the window is outside all displays.
            .with_navigation_handler(move |_| !loaded.replace(true));
        let view = match WebView::build(builder, window, cx) {
            Ok(view) => view,
            Err(error) => {
                eprintln!("editor: no web view: {error}");
                return None;
            }
        };
        if CAPTURE.load(Ordering::Relaxed) {
            keep_painting(view.raw());
        }
        Some(cx.new(|_| view))
    }

    fn eval(&mut self, script: String, cx: &App) {
        let Body::Web(view) = &self.body else {
            return;
        };
        if !self.ready {
            return self.queue.push(script);
        }
        if let Err(error) = view.read(cx).raw().evaluate_script(&script) {
            eprintln!("editor: script failed: {error}");
        }
    }

    fn style(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let css = properties(self.kind, palette(cx), dark);
        self.eval(format!("fax.style({}, {dark})", js_string(&css)), cx);
    }

    fn message(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            Message::Ready if !self.ready => {
                self.ready = true;
                self.load_time = Some(self.opened.elapsed());
                for script in std::mem::take(&mut self.queue) {
                    self.eval(script, cx);
                }
            }
            Message::Ready => {}
            Message::Edit => cx.emit(EditorEvent::Edited),
            Message::Changed { empty } => self.empty = empty,
            Message::Height { px: height } => self.height = px(height),
            // A click in the page. The GPUI inputs lose the focus. A blur
            // of the page changes nothing: GPUI's blur gives back the keys,
            // and WebKit also blurs the page of an inactive window.
            Message::Focus { on } => {
                if on && !self.focus.is_focused(window) {
                    self.focus.focus(window, cx);
                    self.take_keys(cx);
                }
            }
            Message::Key { key } => match key.as_str() {
                "escape" => cx.emit(EditorEvent::Escape),
                "paste" => {
                    let (html, text) = pasteboard();
                    let arg = |s: Option<String>| js_string(&s.unwrap_or_default());
                    self.eval(format!("fax.paste({}, {})", arg(html), arg(text)), cx);
                }
                _ => {}
            },
            Message::Tab { delta } => cx.emit(EditorEvent::Tab(delta.signum())),
            Message::Link { url } => cx.emit(EditorEvent::Link(url)),
            Message::Signature { key } => self.key = key,
            Message::Output {
                html,
                text,
                empty,
                signature,
                quote,
                markdown,
            } => {
                let Some(ask) = self.asked.pop_front() else {
                    return;
                };
                if ask == Ask::Body {
                    return cx.emit(EditorEvent::Body(markdown));
                }
                let open = quote.as_ref().is_some_and(|state| state.open);
                let quote = quote
                    .zip(self.quote.as_ref())
                    .map(|(state, original)| original.wrap(&state.html, &state.text));
                let mut parts = Parts {
                    text,
                    html,
                    empty,
                    quote,
                    open,
                    signature: None,
                    below: self.below,
                };
                match (signature, &self.signature) {
                    (Some(SignatureState::Original), Some(original)) => {
                        signature::append(&mut parts, &original.text, &original.html)
                    }
                    (Some(SignatureState::Edited(html)), _) => {
                        signature::append(&mut parts, &signature::to_text(&html), &html)
                    }
                    _ => {}
                }
                cx.emit(match ask {
                    Ask::Save => EditorEvent::Snapshot(parts),
                    _ => EditorEvent::Output(parts),
                });
            }
        }
        cx.notify();
    }

    fn take_keys(&mut self, cx: &mut Context<Self>) {
        match &self.body {
            Body::Web(view) => {
                let _ = view.read(cx).raw().focus();
                self.focused = true;
                self.eval("fax.focus()".into(), cx);
            }
            // The text area has its own focus. See `focus`.
            Body::Text(_) => {}
        }
    }

    /// Before a GPUI element gets the keys.
    fn give_back_keys(&mut self, cx: &mut Context<Self>) {
        if let Body::Web(view) = &self.body
            && self.focused
        {
            let _ = view.read(cx).raw().focus_parent();
            self.focused = false;
        }
    }

    /// Put the caret into the document.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Web(_) => {
                self.focus.focus(window, cx);
                // GPUI gives focus events only to an active window, and a
                // capture window is never active.
                self.take_keys(cx);
            }
            Body::Text(text) => text.update(cx, |text, cx| text.focus(window, cx)),
        }
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        match &self.body {
            Body::Web(_) => self.empty,
            Body::Text(text) => text.read(cx).value().trim().is_empty(),
        }
    }

    /// The height of the content.
    pub fn height(&self) -> Pixels {
        self.height
    }

    /// Ask for the parts. They come as `EditorEvent::Output`.
    pub fn send(&mut self, cx: &mut Context<Self>) {
        self.ask(Ask::Send, cx);
    }

    /// Ask for the parts for a save. They come as `EditorEvent::Snapshot`, also
    /// after a `reset` that follows this call.
    pub fn snapshot(&mut self, cx: &mut Context<Self>) {
        self.ask(Ask::Save, cx);
    }

    /// Ask for the body as Markdown. It comes as `EditorEvent::Body`.
    pub fn body(&mut self, cx: &mut Context<Self>) {
        self.ask(Ask::Body, cx);
    }

    /// Insert `markdown` at the caret, as a paste of its HTML. The page puts it
    /// into the body, also when the caret is in the signature or the quote.
    pub fn insert(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Web(_) => {
                let html = js_string(&markdown::to_html(markdown));
                self.eval(format!("fax.insert({html})"), cx);
            }
            Body::Text(text) => text.update(cx, |text, cx| text.insert(markdown.to_string(), window, cx)),
        }
    }

    fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        self.asked.push_back(ask);
        match &self.body {
            Body::Web(_) => self.eval("fax.send()".into(), cx),
            Body::Text(text) if ask == Ask::Body => {
                let markdown = text.read(cx).value().to_string();
                self.asked.pop_back();
                cx.emit(EditorEvent::Body(markdown));
            }
            Body::Text(text) => {
                // A line break in the text is a line break in the HTML.
                let source = text.read(cx).value().replace('\n', "  \n");
                // The text area cannot show the quote. It sends the original.
                let mut parts = Parts {
                    text: markdown::to_text(&source),
                    html: markdown::to_html(&source),
                    empty: source.trim().is_empty(),
                    quote: self.quote.as_ref().map(|q| q.wrap(&q.html, &q.text)),
                    open: false,
                    signature: None,
                    below: self.below,
                };
                if let Some(signature) = &self.signature {
                    signature::append(&mut parts, &signature.text, &signature.html);
                }
                self.asked.pop_back();
                cx.emit(match ask {
                    Ask::Save => EditorEvent::Snapshot(parts),
                    _ => EditorEvent::Output(parts),
                });
            }
        }
    }

    /// Give the document the signature, if it had none yet. The page adds
    /// it at the end, but not after the user removed the signature.
    pub fn set_signature(&mut self, signature: Option<Signature>, cx: &mut Context<Self>) {
        let (Some(signature), false) = (signature, self.settled) else {
            return;
        };
        self.settled = true;
        self.eval(
            format!("fax.setSignature({})", signature_args(Some(&signature))),
            cx,
        );
        self.shown(Some(&signature));
        self.default = Some(signature.clone());
        self.signature = Some(signature);
    }

    /// The text area has no page that tells the key of its signature.
    fn shown(&mut self, signature: Option<&Signature>) {
        if matches!(self.body, Body::Text(_)) {
            self.key = signature.map(|signature| signature.key.clone());
        }
    }

    /// The key of the signature in the document (`signatures::Choice::key`), or
    /// `None` without a signature.
    pub fn signature_key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The default signature of the message, for a second `⌘⇧S`.
    pub fn set_default(&mut self, signature: Option<Signature>) {
        self.default = signature;
    }

    /// Put the signature below the quote, or above it.
    fn set_below(&mut self, below: bool, cx: &mut Context<Self>) {
        self.below = below;
        self.eval(format!("fax.setBelow({below})"), cx);
    }

    /// Give the document the quote, if it had none yet. The page adds it
    /// at the end, but not after the user removed the quote.
    pub fn set_quote(&mut self, quote: Option<Quote>, cx: &mut Context<Self>) {
        let (Some(quote), false) = (quote, self.quoted) else {
            return;
        };
        self.quoted = true;
        self.eval(
            format!(
                "fax.setQuote({}, {}, {})",
                js_string(&quote.head_text),
                js_string(&quote.html),
                quote.kind == Respond::Forward
            ),
            cx,
        );
        self.quote = Some(quote);
        cx.notify();
    }

    /// The quote that the document got.
    pub fn quote(&self) -> Option<&Quote> {
        self.quote.as_ref()
    }

    /// The document got its quote, or the user removed it.
    pub fn quoted(&self) -> bool {
        self.quoted
    }

    /// Open or close the quote.
    pub fn toggle_quote(&mut self, cx: &mut Context<Self>) {
        self.eval("fax.toggleQuote()".into(), cx);
    }

    /// Start again with an empty document and `signature`.
    pub fn reset(
        &mut self,
        signature: Option<Signature>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A send of the old content must not go out with the new one. A save of it
        // still comes.
        self.asked.retain(|ask| *ask == Ask::Save);
        self.set_below(below_quote(cx), cx);
        match &self.body {
            Body::Web(_) => {
                self.eval(format!("fax.reset({})", signature_args(signature.as_ref())), cx);
            }
            Body::Text(text) => text.update(cx, |text, cx| text.set_value("", window, cx)),
        }
        self.settled = signature.is_some();
        self.removed = false;
        self.chosen = false;
        self.shown(signature.as_ref());
        self.default = signature.clone();
        self.signature = signature;
        self.quote = None;
        self.quoted = false;
        cx.notify();
    }

    /// Show a saved draft: the body HTML, which goes through the clean step of a
    /// paste, the signature as the draft has it, above or `below` the quote, and the
    /// quote with its state. The signature of the account does not come after this.
    pub fn open_draft(
        &mut self,
        body: &str,
        signature: Option<Signature>,
        quote: Option<(Quote, bool)>,
        below: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settled = true;
        self.removed = false;
        self.chosen = false;
        self.quoted = true;
        self.set_below(below, cx);
        match &self.body {
            Body::Web(_) => {
                let (head, html, forward, open) = match &quote {
                    Some((quote, open)) => (
                        js_string(&quote.head_text),
                        js_string(&quote.html),
                        quote.kind == Respond::Forward,
                        *open,
                    ),
                    None => ("null".into(), "null".into(), false, false),
                };
                self.eval(
                    format!(
                        "fax.openDraft({}, {}, {head}, {html}, {forward}, {open})",
                        js_string(body),
                        signature_args(signature.as_ref()),
                    ),
                    cx,
                );
            }
            Body::Text(text) => {
                let plain = html2text::config::plain_no_decorate()
                    .string_from_read(body.as_bytes(), 10_000)
                    .unwrap_or_default();
                text.update(cx, |text, cx| text.set_value(plain.trim().to_string(), window, cx));
            }
        }
        self.shown(signature.as_ref());
        self.default = signature.clone();
        self.signature = signature;
        self.quote = quote.map(|(quote, _)| quote);
        cx.notify();
    }

    /// The message has another default signature, as after a change of the From
    /// address. It replaces the signature in the document when the user did not
    /// edit it or choose it in the menu. A signature that the user edited, chose or
    /// removed stays as it is.
    pub fn swap_signature(&mut self, signature: Option<Signature>, cx: &mut Context<Self>) {
        match &self.body {
            Body::Web(_) => {
                self.eval(format!("fax.swapSignature({})", signature_args(signature.as_ref())), cx);
                // The page tells at send whether it has this signature.
                self.signature = signature.clone();
            }
            // The text area cannot edit the signature. After a removal, it has none.
            Body::Text(_) => {
                if !self.removed && !self.chosen {
                    self.shown(signature.as_ref());
                    self.signature = signature.clone();
                }
            }
        }
        self.default = signature;
        self.settled = true;
        cx.notify();
    }

    /// A choice in the signature menu: `signature` replaces the signature block,
    /// and `None` removes it. The text of the user stays. `⌘Z` undoes it.
    pub fn choose_signature(&mut self, signature: Option<Signature>, cx: &mut Context<Self>) {
        self.settled = true;
        self.removed = signature.is_none();
        self.chosen = true;
        self.eval(format!("fax.chooseSignature({})", signature_args(signature.as_ref())), cx);
        self.shown(signature.as_ref());
        self.signature = signature;
        cx.notify();
    }

    /// `⌘⇧S`: remove the signature. Without a signature, put back the default.
    pub fn toggle_signature(&mut self, cx: &mut Context<Self>) {
        self.settled = true;
        self.chosen = false;
        match &self.body {
            Body::Web(_) => {
                self.eval(format!("fax.toggleSignature({})", signature_args(self.default.as_ref())), cx);
                // The page tells at send whether it has a signature. When it has
                // one after the toggle, it is the default.
                self.signature = self.default.clone();
            }
            Body::Text(_) => {
                self.removed = self.signature.is_some();
                self.signature = if self.removed { None } else { self.default.clone() };
                let signature = self.signature.clone();
                self.shown(signature.as_ref());
            }
        }
        cx.notify();
    }

    /// The text area has the signature. The page decides this itself.
    #[cfg(test)]
    pub fn has_signature(&self) -> bool {
        matches!(self.body, Body::Text(_)) && self.signature.is_some()
    }

    /// Link the selection of the `⌘K` press. An empty URL removes the link.
    pub fn set_link(&mut self, url: &str, cx: &mut Context<Self>) {
        self.eval(format!("fax.setLink({})", js_string(url)), cx);
    }

    /// Show or hide the native view. It draws above all GPUI content.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if let Body::Web(view) = &self.body {
            view.update(
                cx,
                |view, _| if visible { view.show() } else { view.hide() },
            );
        }
    }

    /// Initialize the body with plain text. This emits no edit event.
    pub(crate) fn set_plain_body(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let body = body.replace("\r\n", "\n").replace('\r', "\n");
        match &self.body {
            Body::Web(_) => self.eval(format!("fax.setPlainBody({})", js_string(&body)), cx),
            Body::Text(text) => text.update(cx, |text, cx| text.set_value(body, window, cx)),
        }
    }

    // The scenes use the functions below.

    /// Replace the body. `markdown` goes in as HTML.
    pub fn set_body(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Web(_) => {
                let html = js_string(&markdown::to_html(markdown));
                self.eval(format!("fax.setBody({html})"), cx);
            }
            Body::Text(text) => text.update(cx, |text, cx| text.set_value(markdown, window, cx)),
        }
    }

    pub fn script(&mut self, script: &str, cx: &mut Context<Self>) {
        self.eval(script.into(), cx);
    }

    /// Run `script` and give its result as JSON. `None` without a page.
    pub fn check(
        &self,
        script: &str,
        done: impl Fn(String) + Send + 'static,
        cx: &App,
    ) -> Option<()> {
        let Body::Web(view) = &self.body else {
            return None;
        };
        view.read(cx)
            .raw()
            .evaluate_script_with_callback(script, done)
            .ok()
    }

    /// The page is not ready yet.
    pub fn loading(&self) -> bool {
        matches!(self.body, Body::Web(_)) && !self.ready
    }

    /// The time from the start of the editor to the ready page.
    pub fn load_time(&self) -> Option<Duration> {
        self.load_time
    }

    /// The page has the keys.
    pub fn page_focused(&self, window: &Window) -> bool {
        self.focused && self.focus.is_focused(window)
    }

    /// Redo in the page. The Edit menu sends Undo and Redo when no GPUI text
    /// field has the focus. Undo goes to `fax.undo()`. The text area does them
    /// itself.
    fn command(&mut self, command: &str, cx: &mut Context<Self>) {
        self.eval(format!("document.execCommand('{command}')"), cx);
    }

    /// Paste and Match Style of the Edit menu: paste the plain text of the
    /// pasteboard.
    fn paste_text(&mut self, cx: &mut Context<Self>) {
        if matches!(self.body, Body::Web(_)) {
            let text = pasteboard().1.unwrap_or_default();
            self.eval(format!("fax.paste('', {})", js_string(&text)), cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if !modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "enter" if modifiers.shift => cx.emit(EditorEvent::Later),
            // The text area sends `PressEnter` for it.
            "enter" if matches!(self.body, Body::Web(_)) => cx.emit(EditorEvent::Send),
            "s" if modifiers.shift => self.toggle_signature(cx),
            "l" if modifiers.shift => cx.emit(EditorEvent::Signatures),
            "o" if modifiers.shift => self.toggle_quote(cx),
            "a" if modifiers.shift => cx.emit(EditorEvent::Attach),
            "t" if modifiers.shift => cx.emit(EditorEvent::Templates),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = div()
            .id("editor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            // The page undoes a change of the signature first.
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.eval("fax.undo()".into(), cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.command("redo", cx)))
            .on_action(cx.listener(|this, _: &PasteAndMatchStyle, _, cx| this.paste_text(cx)))
            .size_full();
        match &self.body {
            Body::Web(view) => editor.child(view.clone()),
            Body::Text(text) => editor.child(
                Textarea::new(text)
                    .appearance(false)
                    .text_size(theme::TEXT_REGULAR),
            ),
        }
    }
}

/// The HTML and the key of a signature as arguments for the page: `null, null`
/// without a signature.
fn signature_args(signature: Option<&Signature>) -> String {
    match signature {
        Some(signature) => format!("{}, {}", js_string(&signature.html), js_string(&signature.key)),
        None => "null, null".into(),
    }
}

/// The setting "Put the signature below the quote in replies".
fn below_quote(cx: &App) -> bool {
    cx.try_global::<crate::signatures::Signatures>()
        .is_some_and(|store| store.below_quote())
}

/// Captures only: a capture window is outside all displays, so macOS
/// reports it as occluded after a moment, and WebKit then stops to paint
/// the page. This private WebKit switch keeps the page painting. A web
/// view that starts in an occluded window paints only after WebKit sees
/// it change from hidden to shown.
fn keep_painting(webview: &wry::WebView) {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use wry::WebViewExtMacOS as _;

    let view = webview.webview();
    let view: *const AnyObject = Retained::as_ptr(&view).cast();
    // SAFETY: a private method of the live `WKWebView`, on the main
    // thread. The check skips it where WebKit does not have it.
    unsafe {
        let selector = objc2::sel!(_setWindowOcclusionDetectionEnabled:);
        let known: bool = msg_send![view, respondsToSelector: selector];
        if known {
            let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: false];
            let _: () = msg_send![view, setHidden: true];
            let _: () = msg_send![view, setHidden: false];
        }
    }
}

/// The HTML and the plain text on the pasteboard. GPUI gives only the text.
fn pasteboard() -> (Option<String>, Option<String>) {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    fn string(board: *mut AnyObject, kind: &std::ffi::CStr) -> Option<String> {
        // SAFETY: AppKit calls on the main thread. Null results are checked.
        unsafe {
            let kind: *mut AnyObject =
                msg_send![class!(NSString), stringWithUTF8String: kind.as_ptr()];
            let kind = Retained::retain(kind)?;
            let value: *mut AnyObject = msg_send![board, stringForType: &*kind];
            if value.is_null() {
                return None;
            }
            let utf8: *const std::ffi::c_char = msg_send![value, UTF8String];
            Some(
                std::ffi::CStr::from_ptr(utf8)
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }
    // SAFETY: the general pasteboard, on the main thread.
    let board: *mut AnyObject = unsafe { msg_send![class!(NSPasteboard), generalPasteboard] };
    (
        string(board, c"public.html"),
        string(board, c"public.utf8-plain-text"),
    )
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, TestAppContext, WindowOptions};

    use super::{CSP, Editor, EditorEvent, Kind, Message, SignatureState, js_string, page, parse};

    #[test]
    fn the_page_has_no_script_source_and_no_content() {
        let page = page();
        assert!(page.contains(&format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">"
        )));
        assert!(CSP.starts_with("default-src 'none';") && !CSP.contains("script-src"));
        assert!(!page.contains("<script"));
        assert!(page.ends_with(
            "<body><div id=\"doc\" contenteditable=\"true\" spellcheck=\"true\"></div></body></html>"
        ));
    }

    #[test]
    fn the_signature_has_the_dark_filter_only_on_a_dark_page() {
        use crate::theme::{DARK_FILTER, Palette, css, dark_source};
        assert_eq!(super::STYLE.matches(&format!("backdrop-filter: {DARK_FILTER};")).count(), 2);
        assert!(super::STYLE.contains(".dark [data-fax-signature]::after {"));
        let p = Palette::dark();
        let properties = super::properties(Kind::Compose, p, true);
        for (name, color) in [("bg", p.elevated), ("text", p.text_secondary), ("link", p.brand_text)] {
            let value = format!(" --signature-{name}: {};", css(dark_source(color)));
            assert!(properties.contains(&value), "{properties} has no `{value}`");
        }
    }

    #[test]
    fn a_string_for_the_page_cannot_end_a_script_element() {
        let s = js_string("</script><script>alert(1)</script>\u{2028}");
        assert_eq!(
            s,
            r#""\u003c/script>\u003cscript>alert(1)\u003c/script>\u2028""#
        );
        assert_eq!(
            serde_json::from_str::<String>(&s).unwrap(),
            "</script><script>alert(1)</script>\u{2028}"
        );
    }

    #[test]
    fn reads_messages_and_ignores_others() {
        assert_eq!(
            parse(r#"{"t":"tab","delta":-1}"#),
            Some(Message::Tab { delta: -1 })
        );
        assert_eq!(
            parse(
                r#"{"t":"output","html":"<p>a</p>","text":"a","empty":false,"signature":{"edited":"<b>A</b>"}}"#
            ),
            Some(Message::Output {
                html: "<p>a</p>".into(),
                text: "a".into(),
                empty: false,
                signature: Some(SignatureState::Edited("<b>A</b>".into())),
                quote: None,
                markdown: String::new(),
            })
        );
        assert_eq!(
            parse(r#"{"t":"output","html":"","text":"","empty":true,"signature":"original"}"#),
            Some(Message::Output {
                html: String::new(),
                text: String::new(),
                empty: true,
                signature: Some(SignatureState::Original),
                quote: None,
                markdown: String::new(),
            })
        );
        for other in [
            r#"{"t":"navigate","url":"https://example.com"}"#,
            r#"{"t":"send"}"#,
            r#"{"t":"tab"}"#,
            r#"{"t":"output","html":"x"}"#,
            "not json",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[gpui_kit::test]
    fn takes_the_parts_only_after_it_asked_for_them(cx: &mut TestAppContext) {
        let (window, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(gpui_kit::WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Editor::new(Kind::Compose, None, window, cx))
            })
            .unwrap()
        });
        let events: Rc<RefCell<Vec<EditorEvent>>> = Rc::default();
        let _events = cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
                events.borrow_mut().push(event.clone())
            })
        });
        let output = || Message::Output {
            html: "<p>x</p>".into(),
            text: "x".into(),
            empty: false,
            signature: None,
            quote: None,
            markdown: "x".into(),
        };
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| editor.message(output(), window, cx))
        })
        .unwrap();
        assert!(events.borrow().is_empty());
    }

    #[test]
    fn reads_the_body_as_markdown() {
        assert_eq!(
            parse(r#"{"t":"output","html":"<p>a</p>","text":"a","empty":false,"signature":null,"markdown":"**a**"}"#),
            Some(Message::Output {
                html: "<p>a</p>".into(),
                text: "a".into(),
                empty: false,
                signature: None,
                quote: None,
                markdown: "**a**".into(),
            })
        );
    }

    #[gpui_kit::test]
    fn inserts_markdown_at_the_caret_and_gives_the_body_without_the_signature(cx: &mut TestAppContext) {
        let (window, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(gpui_kit::WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let signature = Some(crate::signature::Signature::new("<p>Ann Lee</p>".into()));
                cx.new(|cx| Editor::new(Kind::Compose, signature, window, cx))
            })
            .unwrap()
        });
        let events: Rc<RefCell<Vec<EditorEvent>>> = Rc::default();
        let _events = cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
                events.borrow_mut().push(event.clone())
            })
        });
        cx.update_window(window, |_, window, cx| editor.update(cx, |editor, cx| editor.focus(window, cx)))
            .unwrap();
        cx.update_window(window, |_, window, cx| {
            use gpui_kit::test::TestWindowExt as _;
            window.input("Hello ", cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.insert("**Ann**", window, cx);
                editor.body(cx);
            })
        })
        .unwrap();
        let body = events.borrow().iter().find_map(|event| match event {
            EditorEvent::Body(body) => Some(body.clone()),
            _ => None,
        });
        assert_eq!(body.as_deref(), Some("Hello **Ann**"));
        assert!(!events.borrow().iter().any(|event| matches!(event, EditorEvent::Output(_))));
    }
}
