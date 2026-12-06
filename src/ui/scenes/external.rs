//! Open links through the same URL handler as macOS.

use super::*;

struct OpenUrl(&'static str);

impl Act for OpenUrl {
    fn play(&self, fax: &mut Fax, window: &mut Window, cx: &mut Context<Fax>) {
        fax.open_urls(vec![self.0.into()], window, cx);
    }
}

struct Unedited;

impl Act for Unedited {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        assert!(
            fax.compose
                .as_ref()
                .is_some_and(|compose| compose.unmodified_link),
            "the link must fill the composer without an edit event"
        );
    }
}

const COMPOSE: &OpenUrl = &OpenUrl(concat!(
    "vendure-fax://compose?to=anna%40example.com&cc=bob%40example.com",
    "&bcc=cy%40example.com&subject=Test%20%2B%201&body=One%0ATwo"
));
const SEARCH: &OpenUrl = &OpenUrl("vendure-fax://search?q=has%3Aattachment");

pub const SCENES: &[Scene] = &[
    Scene {
        name: "url-compose",
        about: "A new message filled by a Fax link",
        steps: &[Do(COMPOSE)],
    },
    Scene {
        name: "url-search",
        about: "A search field filled by a Fax link, before Return",
        steps: &[Do(SEARCH)],
    },
    Scene {
        name: "url-rejected",
        about: "A Fax link with an unsupported parameter was rejected",
        steps: &[Do(&OpenUrl("vendure-fax://compose?attachment=example.txt"))],
    },
    Scene {
        name: "url-compose-busy",
        about: "A Fax link leaves the open message in place",
        steps: &[Do(COMPOSE), Do(SEARCH)],
    },
    Scene {
        name: "check-url-body",
        about: "A Fax link fills plain text without an edit event",
        steps: &[
            Do(&OpenUrl(concat!(
                "vendure-fax://compose?body=One%0A%0ATwo%20%2A%2Abold%2A%2A",
                "%20%3Cb%3Ex%3C%2Fb%3E%20%3Cimg%20src%3D%22https%3A%2F%2Fexample.com%2Fimage.png%22%3E"
            ))),
            Expect(concat!(
                "fax.output().text === 'One\\n\\nTwo **bold** <b>x</b> <img src=\"https://example.com/image.png\">'",
                " && !document.querySelector('#doc > p img, #doc > p b, #doc > p strong')"
            )),
            Do(&Unedited),
        ],
    },
];
