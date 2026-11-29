//! The Gmail signature: its plain-text form for the sent mail, and an image
//! of its HTML for the compose dialog and the reply box.
//!
//! A native web view draws above all GPUI content, so the dialog cannot
//! show one between its fixed header and footer. A web view outside the
//! window renders the signature once, and the dialog shows a snapshot of it.
//! The page has JavaScript off, and its Content-Security-Policy blocks all
//! loads except images. Remote images load without a prompt, because the
//! signature is the user's own content.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use html2text::render::RichAnnotation;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{Rect, WebViewBuilder};

use crate::markdown;
use crate::theme::{self, Palette};

/// The widest layout of the signature, in points: the body column of the
/// dialog without the remove control.
pub const MAX_WIDTH: f32 = 600.;
/// The time for the page and its remote images. After it, the snapshot
/// shows what has loaded.
const LOAD_TIMEOUT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone)]
pub struct Signature {
    pub html: String,
    /// The plain-text part of the sent mail. The dialog shows it when it has
    /// no snapshot.
    pub text: String,
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone)]
pub struct Snapshot {
    pub image: Arc<Image>,
    /// The size in points. The image has the pixels of the display scale.
    pub size: Size<Pixels>,
}

impl Signature {
    pub fn new(html: String) -> Self {
        Self {
            text: to_text(&html),
            html,
            snapshot: None,
        }
    }
}

/// The text part and the HTML part of a mail: the Markdown body, and the
/// signature after it.
pub fn parts(body: &str, signature: Option<&Signature>) -> (String, String) {
    let mut text = markdown::to_text(body);
    let mut html = markdown::to_html(body);
    if let Some(signature) = signature {
        text.push_str("\n\n-- \n");
        text.push_str(&signature.text);
        html.push_str("<br><div>");
        html.push_str(&signature.html);
        html.push_str("</div>");
    }
    (text, html)
}

/// The signature below the text: the snapshot on a card, or the text while
/// there is no snapshot. `max_height` clips it at the bottom. The control
/// `id` on the right removes it.
pub fn view(
    signature: &Signature,
    id: &'static str,
    max_height: Option<Pixels>,
    p: Palette,
    remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let content = match &signature.snapshot {
        Some(snapshot) => {
            // A clip is a rectangle. The white card below the clip keeps
            // the round corners.
            let clip = max_height.filter(|max| snapshot.size.height > *max);
            div()
                .flex_none()
                .rounded(theme::RADIUS_8)
                .border_1()
                .border_color(p.border)
                .child(
                    div()
                        .when_some(clip, |image, max| image.max_h(max).overflow_hidden())
                        .child(
                            img(snapshot.image.clone())
                                .w(snapshot.size.width)
                                .h(snapshot.size.height)
                                .rounded(theme::RADIUS_8),
                        ),
                )
                .when(clip.is_some(), |card| card.bg(white()).pb(px(8.)))
        }
        None => div()
            .text_color(p.text_tertiary)
            .when_some(max_height, |text, max| text.max_h(max).overflow_hidden())
            .child(signature.text.clone()),
    };
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap_2()
        .child(div().flex().flex_1().min_w_0().child(content))
        .child(
            div()
                .id(id)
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
                .on_click(remove)
                .test_support(),
        )
}

/// The signature as lines of text. Table cells become lines, images go
/// away, and a link becomes `text (url)`, or only the text when it shows
/// the URL.
pub fn to_text(html: &str) -> String {
    let Ok(lines) = html2text::config::rich()
        .raw_mode(true)
        .lines_from_read(html.as_bytes(), 10_000)
    else {
        return String::new();
    };
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        let mut text = String::new();
        let mut link: Option<(String, usize)> = None;
        let mut image = false;
        for part in line.tagged_strings() {
            if part
                .tag
                .iter()
                .any(|tag| matches!(tag, RichAnnotation::Image(_)))
            {
                image = true;
                continue;
            }
            let url = part.tag.iter().find_map(|tag| match tag {
                RichAnnotation::Link(url) => Some(url.clone()),
                _ => None,
            });
            if link.as_ref().map(|(url, _)| url) != url.as_ref() {
                end_link(&mut text, link.take());
                link = url.map(|url| (url, text.len()));
            }
            text.push_str(&part.s);
        }
        end_link(&mut text, link);
        let text = text.trim_end().to_string();
        // A line with only an image goes away. Where the HTML has a gap,
        // one empty line stays.
        if !text.is_empty() || !image && out.last().is_some_and(|last| !last.is_empty()) {
            out.push(text);
        }
    }
    out.join("\n").trim().to_string()
}

/// Add the URL after the text of a link that started at `start`.
fn end_link(text: &mut String, link: Option<(String, usize)>) {
    let Some((url, start)) = link else {
        return;
    };
    let bare = |s: &str| {
        let s = ["mailto:", "tel:", "https://", "http://"]
            .iter()
            .find_map(|scheme| s.strip_prefix(scheme))
            .unwrap_or(s);
        let s = s.strip_prefix("www.").unwrap_or(s);
        s.trim_end_matches('/').to_lowercase()
    };
    let label = text[start..].trim();
    if !label.is_empty() && bare(label) != bare(&url) {
        text.push_str(&format!(" ({url})"));
    }
}

/// The page for the snapshot. Signatures expect a white page, so the
/// card is white in dark mode too. `#s` shrinks to the width of the content.
fn document(html: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         style-src 'unsafe-inline'; img-src data: https:\">\
         <style>:root {{ color-scheme: light; }} html, body {{ margin: 0; background: #fff; }}\
         #s {{ display: inline-block; max-width: {MAX_WIDTH}px; box-sizing: border-box; \
         padding: 16px; color: #000; font: 13px/1.4 -apple-system, Helvetica, sans-serif; \
         overflow-wrap: anywhere; }}</style></head>\
         <body><div id=\"s\">{html}</div></body></html>"
    )
}

/// Render `html` in a web view outside the window and take a snapshot of
/// it. Fails where no native web view exists, such as in headless tests.
pub fn render(html: &str, window: &mut Window, cx: &mut App) -> Task<Result<Snapshot>> {
    // A test must not depend on WebKit and the window server.
    if cfg!(test) {
        return Task::ready(Err(anyhow!("no web view in tests")));
    }
    let loaded = Rc::new(Cell::new(false));
    let built = WebViewBuilder::new()
        .with_javascript_disabled()
        .with_html(document(html))
        // Nothing in the page may navigate it.
        .with_navigation_handler(|url| url == "about:blank")
        .with_on_page_load_handler({
            let loaded = loaded.clone();
            move |event, _| loaded.set(matches!(event, wry::PageLoadEvent::Finished))
        })
        .build_as_child(&*window);
    let webview = match built {
        Ok(webview) => webview,
        Err(error) => return Task::ready(Err(error.into())),
    };
    cx.spawn(async move |cx| {
        let timer = |cx: &AsyncApp| cx.background_executor().timer(POLL);
        // Outside the window, so that the user never sees it.
        let place = |size: Size<f32>| {
            webview.set_bounds(Rect {
                position: LogicalPosition::new(-2. * f64::from(MAX_WIDTH) - 100., 0.).into(),
                size: LogicalSize::new(f64::from(size.width), f64::from(size.height)).into(),
            })
        };
        place(size(MAX_WIDTH, 1.))?;
        let start = Instant::now();
        while !loaded.get() && start.elapsed() < LOAD_TIMEOUT {
            timer(cx).await;
        }

        // The app may run script in a page that has JavaScript off.
        let measured = Arc::new(Mutex::new(None));
        webview.evaluate_script_with_callback(
            "(r => [Math.ceil(r.width), Math.ceil(r.height)].join(' '))\
             (document.getElementById('s').getBoundingClientRect())",
            {
                let measured = measured.clone();
                move |result| *measured.lock().unwrap() = Some(result)
            },
        )?;
        let start = Instant::now();
        let result = loop {
            if let Some(result) = measured.lock().unwrap().take() {
                break result;
            }
            anyhow::ensure!(start.elapsed() < LOAD_TIMEOUT, "the signature has no size");
            timer(cx).await;
        };
        let numbers: Vec<f32> = result
            .trim_matches('"')
            .split(' ')
            .filter_map(|n| n.parse().ok())
            .collect();
        let [width, height] = numbers[..] else {
            return Err(anyhow!("the signature has no size: {result}"));
        };
        anyhow::ensure!(width > 0. && height > 0., "the signature is empty");
        place(size(width, height))?;
        // Give WebKit a frame to lay out the new size.
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;

        let png = Rc::new(RefCell::new(None));
        macos::snapshot(&webview, png.clone());
        let start = Instant::now();
        let png = loop {
            if let Some(png) = png.borrow_mut().take() {
                break png?;
            }
            anyhow::ensure!(start.elapsed() < LOAD_TIMEOUT, "WebKit gave no snapshot");
            timer(cx).await;
        };
        Ok(Snapshot {
            image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
            size: size(px(width), px(height)),
        })
    })
}

mod macos {
    use std::cell::RefCell;
    use std::rc::Rc;

    use anyhow::{Result, anyhow};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use wry::WebViewExtMacOS as _;

    /// Put the PNG of the visible page into `out`. WebKit takes the
    /// snapshot at the scale of the window's display.
    pub fn snapshot(webview: &wry::WebView, out: Rc<RefCell<Option<Result<Vec<u8>>>>>) {
        let view = webview.webview();
        let view: *const AnyObject = Retained::as_ptr(&view).cast();
        let done = RcBlock::new(move |image: *mut AnyObject, _error: *mut AnyObject| {
            let png = if image.is_null() {
                Err(anyhow!("WebKit gave no snapshot"))
            } else {
                // SAFETY: an `NSImage` from WebKit, on the main thread.
                unsafe { png(image) }
            };
            *out.borrow_mut() = Some(png);
        });
        // SAFETY: the live `WKWebView`, on the main thread. A nil
        // configuration takes the bounds of the view.
        unsafe {
            let _: () = msg_send![
                view,
                takeSnapshotWithConfiguration: std::ptr::null_mut::<AnyObject>(),
                completionHandler: &*done
            ];
        }
    }

    /// # Safety
    ///
    /// `image` is a live `NSImage`, on the main thread.
    unsafe fn png(image: *mut AnyObject) -> Result<Vec<u8>> {
        /// `NSBitmapImageFileTypePNG`.
        const PNG: usize = 4;
        unsafe {
            let tiff: *mut AnyObject = msg_send![image, TIFFRepresentation];
            let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
            anyhow::ensure!(!rep.is_null(), "the snapshot has no bitmap");
            let properties: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
            let data: *mut AnyObject =
                msg_send![rep, representationUsingType: PNG, properties: properties];
            anyhow::ensure!(!data.is_null(), "the snapshot has no PNG form");
            let length: usize = msg_send![data, length];
            let bytes: *const u8 = msg_send![data, bytes];
            Ok(std::slice::from_raw_parts(bytes, length).to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use super::{document, to_text};
    use crate::demo::SIGNATURE;

    #[test]
    fn a_table_signature_becomes_clean_lines() {
        assert_eq!(
            to_text(SIGNATURE),
            "Best regards,\n\
             Alex Morgan\n\
             Product Lead · Fernhill Studio\n\
             Book a call → (https://example.com/book)\n\
             Design that ships.\n\
             Fernhill Studio Ltd.\n\
             12 Harbour Lane\n\
             Example City 10115\n\
             +1 555 0100\n\
             www.example.com"
        );
    }

    #[test]
    fn links_show_their_url_once() {
        let html = r#"<table border="1"><tr><td>
            <a href="mailto:ann@example.com">ann@example.com</a> |
            <a href="https://example.com/">Example.com</a> |
            <a href="https://example.com/jobs">We are hiring</a>
            </td></tr><tr><td><img src="https://example.com/logo.png" alt="Logo"></td></tr>
            <tr><td><br><br>Ann</td></tr></table>"#;
        assert_eq!(
            to_text(html),
            "ann@example.com | Example.com | We are hiring (https://example.com/jobs)\n\nAnn"
        );
    }

    #[test]
    fn the_page_allows_images_and_nothing_else() {
        let page = document("<p>Ann</p>");
        assert!(page.contains(
            "content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data: https:\""
        ));
        assert!(page.contains("<div id=\"s\"><p>Ann</p></div>"));
    }
}
