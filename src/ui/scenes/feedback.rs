//! Feedback: the dialog of `⌘⇧I` that opens a new GitHub issue.

use super::super::feedback::Kind;
use super::*;

/// Choose the kind of the feedback, as a click on its chip does.
struct Choose(Kind);

impl Act for Choose {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.feedback.kind = self.0;
        cx.notify();
    }
}

/// Put this paragraph into the text area, this number of times.
struct Write(&'static str, usize);

impl Act for Write {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        let text = vec![self.0; self.1].join("\n\n");
        if let Some(input) = &fax.feedback.input {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
    }
}

/// The submit recorded a URL that starts with this text, and opened
/// nothing. A capture with another URL stops with a panic.
struct Opened(&'static str);

impl Act for Opened {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        let url = fax.feedback.opened.as_deref().unwrap_or_default();
        assert!(url.starts_with(self.0), "fax: feedback URL {url}");
    }
}

const TEXT: &str = "The list jumps to the top after each sync, and I lose my place.";

const PARAGRAPH: &str = "When I archive a thread from the search results, the list \
    jumps back to the first row and the search field loses the query. I then type \
    the query again and look for the next thread. With forty threads to clean up, \
    this takes a long time. I want the list to stay where it was.";

pub const SCENES: &[Scene] = &[
    Scene {
        name: "feedback",
        about: "The empty feedback dialog (`⌘⇧I`) over the open thread: kind chips, the text area, the system data, the public note",
        steps: &[Open("contract"), Press("cmd-shift-i")],
    },
    Scene {
        name: "feedback-text",
        about: "The feedback dialog with a bug report typed in and the kind Bug chosen",
        steps: &[Press("cmd-shift-i"), Do(&Choose(Kind::Bug)), Type(TEXT)],
    },
    Scene {
        name: "feedback-long",
        about: "A feedback too long for the URL: the notice that Fax copies the text to paste in GitHub",
        steps: &[Press("cmd-shift-i"), Do(&Choose(Kind::Idea)), Do(&Write(PARAGRAPH, 14))],
    },
    Scene {
        name: "feedback-sent",
        about: "After `⌘↵`: the dialog closes, the status says Opened in GitHub, and the recorded URL is checked. A capture opens no browser",
        steps: &[
            Press("cmd-shift-i"),
            Type("Sync & search #2"),
            Press("cmd-enter"),
            Do(&Opened(
                "https://github.com/vendurehq/fax/issues/new?template=feedback.yml\
                 &title=Other%3A%20Sync%20%26%20search%20%232&feedback=Sync%20%26%20search%20%232\
                 &system=Fax%20",
            )),
        ],
    },
];
