//! Attachments: the rows below the mail, the file list (`v`), an inline
//! `cid:` image, a save that loads, a preview that loads, and the notice
//! after a save. Files on an outgoing message: the chips in the composer and
//! in the reply box, a forward whose files load, the limit of Gmail, and the
//! inline image of a quote. In demo mode, `⌘⇧A` attaches two fixture files from `demo.rs` and
//! opens no panel, and a save writes into `fax-demo/Downloads` in the
//! temporary folder, not into `~/Downloads`.

use super::*;

/// Show the attachment with this name in the open thread as a save that
/// still loads. In the open composer, show its file with this name as a
/// forwarded file whose bytes load. No request goes out.
struct Busy(&'static str);

impl Act for Busy {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let name = self.0;
        match &fax.compose {
            Some(compose) => compose.view.update(cx, |composer, cx| {
                let source = crate::attach::Source::Loading {
                    message: "demo".into(),
                    part: name.into(),
                };
                composer.file_list().show(name, source);
                cx.notify();
            }),
            None => fax.show_busy(name, cx),
        }
    }
}

/// In the open file list, show the attachment with this name as a Quick
/// Look preview whose bytes load. No request goes out, and no panel opens.
struct Previewing(&'static str);

impl Act for Previewing {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.show_previewing(self.0, cx);
    }
}

/// Attach a demo file with this name and size to the open composer, or
/// else to the reply box. Its bytes are invented text.
struct Attach(&'static str, u64);

impl Act for Attach {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let Attach(name, size) = *self;
        let file = crate::attach::Attached::bytes(name, crate::mime::type_of(name), demo::file_bytes(size));
        match &fax.compose {
            Some(compose) => compose
                .view
                .update(cx, |composer, cx| composer.add_files(vec![file], cx)),
            None => {
                fax.reply_files.add(vec![file], cx);
                cx.notify();
            }
        }
    }
}

/// Show the file with this name in the open composer as a forwarded file
/// whose bytes did not load.
struct Fails(&'static str);

impl Act for Fails {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if let Some(compose) = &fax.compose {
            compose.view.update(cx, |composer, cx| {
                let source = crate::attach::Source::Failed("demo".into());
                composer.file_list().show(self.0, source);
                cx.notify();
            });
        }
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "forward-attachments",
        about: "A forward of a mail with attachments: the files of the original as chips",
        steps: &[Open("invoice"), Press("f")],
    },
    Scene {
        name: "compose-attachments",
        about: "A new message with three files as chips below the body, one with a long name, and the total size",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden plan"),
            Press("cmd-shift-a"),
            Do(&Attach("Halden budget.xlsx", 48_000)),
        ],
    },
    Scene {
        name: "compose-attachments-large",
        about: "A new message with files above the limit of Gmail: the total and the note in red",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Do(&Attach("Studio tour.mov", 18_400_000)),
            Do(&Attach("Studio tour, second take.mov", 8_200_000)),
        ],
    },
    Scene {
        name: "forward-attachments-loading",
        about: "A forward whose first file loads and whose other file did not load",
        steps: &[
            Open("invoice"),
            Press("f"),
            Do(&Busy("invoice-2318.pdf")),
            Do(&Fails("workshop-hours.xlsx")),
        ],
    },
    Scene {
        name: "forward-inline",
        about: "A forward of the HTML mail with an inline image, scrolled to the end: the image in the quote, the other file as a chip",
        steps: &[Open("receipt"), Press("f"), Scroll(1.)],
    },
    Scene {
        name: "reply-attachments",
        about: "Text in the reply box and two files as chips below it",
        steps: &[Open("contract"), Press("r"), Type("The files are attached."), Press("cmd-shift-a")],
    },
    Scene {
        name: "attachments",
        about: "A mail with five attachments of different types, one with a long name, below its body. Paperclips in the rows",
        steps: &[Open("roadmap")],
    },
    Scene {
        name: "attachments-list",
        about: "The file list (`v`) of that mail",
        steps: &[Open("roadmap"), Press("v")],
    },
    Scene {
        name: "inline-image",
        about: "An HTML mail with an inline `cid:` image and one attachment",
        steps: &[Open("receipt")],
    },
    Scene {
        name: "attachment-busy",
        about: "The file list while a save loads its bytes",
        steps: &[Open("roadmap"), Press("v"), Do(&Busy("brand-assets.zip"))],
    },
    Scene {
        name: "attachment-preview-busy",
        about: "The file list while the Quick Look preview of a file loads its bytes: the row of the ZIP file is highlighted and shows the load",
        steps: &[Open("roadmap"), Press("v"), Do(&Previewing("brand-assets.zip"))],
    },
    Scene {
        name: "attachment-saved",
        about: "The notice after a save to Downloads, with \"Show in Finder\"",
        steps: &[
            Open("roadmap"),
            Press("v"),
            Type("checklist"),
            Press("cmd-enter"),
            Press("escape"),
        ],
    },
    // The panel of Quick Look never opens in a capture. The chip with the
    // focus and the note or the status line show what a key does.
    Scene {
        name: "compose-attachments-preview",
        about: "`⌘Y` in a new message with three files: the first chip has the focus, and the footer says that a capture shows no previews",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden plan"),
            Press("cmd-shift-a"),
            Do(&Attach("Halden budget.xlsx", 48_000)),
            Press("cmd-y"),
        ],
    },
    Scene {
        name: "forward-attachments-preview",
        about: "`⌘Y` in a forward whose first file loads and whose other file did not load: the first chip has the focus, and no panel and no error show",
        steps: &[
            Open("invoice"),
            Press("f"),
            Do(&Busy("invoice-2318.pdf")),
            Do(&Fails("workshop-hours.xlsx")),
            Press("cmd-y"),
        ],
    },
    Scene {
        name: "reply-attachments-preview",
        about: "`⌘Y` in the reply box with two files: the first chip has the focus, and the status line says that a capture shows no previews",
        steps: &[
            Open("contract"),
            Press("r"),
            Type("The files are attached."),
            Press("cmd-shift-a"),
            Press("cmd-y"),
        ],
    },
    // The files of a new message go with it, the names as they are.
    Scene {
        name: "check-attachments",
        about: "The files of a new message go with it: the names as they are, the types and the sizes, and no inline part",
        steps: &[
            Press("c"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Type("Halden plan"),
            Press("cmd-shift-a"),
            Press("tab"),
            Type("See the files."),
            Mail(&[
                "To: maya.okafor@example.com\r\n",
                "\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes",
                "\r\nAttachment: Übersicht März 2026, Zeitplan, Budget und Personal für das Halden-Projekt.png <> image/png",
                "!Inline:",
            ]),
            Press("cmd-enter"),
        ],
    },
    // A reply sends the files of the reply box. A reply does not carry the
    // files of the original.
    Scene {
        name: "check-reply-attachments",
        about: "A reply sends the files of the reply box, and not the files of the original",
        steps: &[
            Open("roadmap"),
            Press("r"),
            Type("Signed."),
            Press("cmd-shift-a"),
            Mail(&[
                "threadId: roadmap\r\n",
                "\r\nAttachment: Halden proposal.pdf <> application/pdf 184000 bytes",
                "!Q4 roadmap.pdf",
                "!brand-assets.zip",
            ]),
            Press("cmd-enter"),
        ],
    },
    // The inline image of the original stays in the quote of a forward,
    // as a part with its Content-ID. The editor shows it from a `data:` URL.
    Scene {
        name: "check-quote-image",
        about: "The inline image of a forwarded quote shows from a `data:` URL and goes as a part with its `Content-ID`",
        steps: &[
            Open("receipt"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("For the expenses."),
            Expect("document.querySelector('[data-fax-quote] img[src^=\"data:image/png;base64,\"]') !== null"),
            Mail(&[
                "\r\nInline: logo.png <logo@cobalt.example.com> image/png",
                "src=\"cid:logo@cobalt.example.com\"",
                "\r\nAttachment: receipt-4471.pdf <> application/pdf 48000 bytes",
                "!data:image/png",
            ]),
            Press("cmd-enter"),
        ],
    },
    // Without the quote, the image of the original is not sent.
    Scene {
        name: "check-quote-image-removed",
        about: "A forward without its quote sends no part for the image",
        steps: &[
            Open("receipt"),
            Press("f"),
            Type("maya.okafor@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("Only the receipt."),
            Script("fax.removeQuote()"),
            Mail(&["!Inline:", "!cid:logo", "\r\nAttachment: receipt-4471.pdf"]),
            Press("cmd-enter"),
        ],
    },
];
