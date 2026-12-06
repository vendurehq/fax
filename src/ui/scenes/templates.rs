//! The template picker (`⌘⇧T`) of the composer and the reply box, and the checks of
//! a template in the editor.

use super::*;
use crate::templates::{Template, Templates};

/// The subject of the template "Invoice reminder" in the scenes.
const SUBJECT: &str = "Invoice 2318 is due on Friday";

/// Give demo mode the templates of `demo.rs`, and the subject `SUBJECT` to
/// "Invoice reminder". Demo mode starts without templates.
struct Fixture;

impl Act for Fixture {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let mut items = demo::templates();
        for item in &mut items {
            if item.name == "Invoice reminder" {
                item.subject = SUBJECT.into();
            }
        }
        cx.set_global(Templates::with(items));
    }
}

/// Add the template "Hostile" with `demo::HOSTILE_TEMPLATE`.
struct Hostile;

impl Act for Hostile {
    fn play(&self, _: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        cx.set_global(Templates::with(vec![Template {
            name: "Hostile".into(),
            subject: String::new(),
            body: demo::HOSTILE_TEMPLATE.into(),
        }]));
    }
}

/// The body of the template is in the body, between the two typed lines.
const BETWEEN: &str = "(() => { const m = fax.output().markdown; \
    return m.startsWith('Hi Lena,\\n\\nThis is a reminder that **invoice 2318**') \
      && m.endsWith('Thanks, and have a good week.\\n\\nBest, Alex') \
      && fax.output().html.includes('<ul style=') || m; })()";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "templates",
        about: "The template picker (`⌘⇧T`) of a new message, with \"re\" typed in its filter. \"Invoice reminder\" shows its subject",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318"),
            Press("tab"),
            Type("Hi Lena,"),
            Press("cmd-shift-t"),
            Type("re"),
        ],
    },
    Scene {
        name: "templates-empty",
        about: "The template picker of a new message without templates",
        steps: &[
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318"),
            Press("tab"),
            Type("Hi Lena,"),
            Press("cmd-shift-t"),
        ],
    },
    Scene {
        name: "templates-save",
        about: "The prompt that saves the subject and the body of a new message as a template, with a name typed",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318"),
            Press("tab"),
            Body(BODY),
            Press("cmd-shift-t"),
            Press("up"),
            Press("enter"),
            Type("Agenda"),
        ],
    },
    Scene {
        name: "templates-subject",
        about: "A new message after the insert of \"Invoice reminder\" with an empty subject: the subject of the template is in the subject",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Press("tab"),
            Type("Hi Lena,"),
            Press("enter"),
            Press("cmd-shift-t"),
            Type("rem"),
            Press("enter"),
        ],
    },
    Scene {
        name: "templates-delete",
        about: "The question before the delete of a template (`⌘D` in the picker)",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Press("tab"),
            Press("cmd-shift-t"),
            Press("down"),
            Press("cmd-d"),
        ],
    },
    Scene {
        name: "reply-templates",
        about: "The template picker of the reply box, in a dialog",
        steps: &[
            Do(&Fixture),
            Open("invoice"),
            Press("r"),
            Type("Hi Lena,"),
            Press("cmd-shift-t"),
        ],
    },
    Scene {
        name: "check-templates",
        about: "A template goes in at the caret as formatted content, and at the end of the body when the caret is in the signature. Undo takes it out. The mail has its parts",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Invoice 2318"),
            Press("tab"),
            Type("Hi Lena,"),
            Press("enter"),
            Type("Best, Alex"),
            Press("up"),
            Press("cmd-right"),
            Press("enter"),
            Press("cmd-shift-t"),
            Type("rem"),
            Press("enter"),
            Expect(BETWEEN),
            Press("cmd-z"),
            Expect("!fax.output().markdown.includes('invoice') || fax.output().markdown"),
            Press("cmd-shift-z"),
            Expect(BETWEEN),
            // A caret in the signature: the template goes at the end of the body.
            Script(CARET_IN_SIGNATURE),
            Press("cmd-shift-t"),
            Type("received"),
            Press("enter"),
            Expect("(fax.output().markdown.endsWith('Best, Alex\\n\\nThanks, I got it. I will answer in detail by Friday.') \
                    && fax.output().signature === 'original') || JSON.stringify(fax.output())"),
            Body(""),
            Press("cmd-shift-t"),
            Type("rem"),
            Press("enter"),
            Sends(demo::REMINDER, Sig::Default),
            // The typed subject stays.
            Mail(&["Subject: Invoice 2318\r\n"]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-template-subject",
        about: "A template with a subject fills the empty subject of a new message, and the mail has it",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Press("tab"),
            Press("cmd-shift-t"),
            Type("rem"),
            Press("enter"),
            Sends(demo::REMINDER, Sig::Default),
            Mail(&["Subject: Invoice 2318 is due on Friday\r\n"]),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-template-save",
        about: "The body of a message, without the signature and the quote, saves as a template and comes back with the same parts",
        steps: &[
            Do(&Fixture),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Agenda"),
            Press("tab"),
            Body(BODY),
            Press("cmd-shift-t"),
            Press("up"),
            Press("enter"),
            Type("Agenda"),
            Press("enter"),
            Press("escape"),
            Body(""),
            Press("cmd-shift-t"),
            Type("agenda"),
            Press("enter"),
            Sends(BODY, Sig::Default),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "check-template-hostile",
        about: "A template with script, event attributes and unsafe links in its body runs no script. Its HTML stays text",
        steps: &[
            Do(&Hostile),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Press("tab"),
            Press("cmd-shift-t"),
            Press("enter"),
            Expect(CLEAN),
            Expect(NO_STYLES),
            Expect("fax.output().text.includes('Hostile <script>window.faxHostile = 1</script> text') \
                    || fax.output().text"),
            Expect("!/(href|src)=\"javascript|<img|<iframe|<style|<script/i.test(fax.output().html) \
                    || fax.output().html"),
        ],
    },
];
