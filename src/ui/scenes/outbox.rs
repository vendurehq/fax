//! The outbox: messages whose send did not reach Gmail, the line in the sidebar, the
//! list (`⇧O`) and the send when the connection is back.

use super::*;

/// The sends of demo mode fail as without a network.
struct Lost;

impl Act for Lost {
    fn play(&self, fax: &mut Fax, _: &mut Window, _: &mut Context<Fax>) {
        fax.demo_send_lost(true);
    }
}

/// Put the messages of `demo::outbox` into the outbox.
struct Waiting;

impl Act for Waiting {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        for (thread, raw) in crate::demo::outbox() {
            fax.add_unsent(None, None, thread.map(str::to_string), raw, false);
        }
        cx.notify();
    }
}

/// The first message was open in the composer, and the composer closed before a draft
/// save worked, as after a quit.
struct EditedBefore;

impl Act for EditedBefore {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if let Some(first) = fax.unsent.list.first_mut() {
            first.edited = true;
        }
        cx.notify();
    }
}

/// The connection is back: Gmail refuses the first message, and the connection breaks
/// before the second one.
struct Refused;

impl Act for Refused {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        let Some(session) = fax.gmail.clone() else {
            return;
        };
        fax.unsent.sending = true;
        let refused = anyhow::anyhow!("HTTP 400 invalidArgument: Invalid To header");
        let lost = anyhow::Error::from(ureq::Error::HostNotFound).context(crate::net::Unsure("host not found".into()));
        for result in [Err(refused), Err(lost)] {
            if let Some(before) = fax.next_unsent(&session) {
                let attempt = super::super::outbox::Attempt { draft: Some(format!("r-out-{}", before.id)), result };
                fax.attempted(&session, before, attempt, cx);
            }
        }
        fax.outbox_end(&session, cx);
    }
}

/// Click the sign-out button of the sidebar once.
struct SignOut;

impl Act for SignOut {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        if fax.confirm_drop(cx) {
            fax.sign_out(cx);
        }
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "outbox",
        about: "A new message sent without a connection: the composer closed, the notice says that it waits in the Outbox, and the sidebar says \"Outbox: 3 messages wait\"",
        steps: &[
            Do(&Waiting),
            Do(&Lost),
            Press("c"),
            Type("lena.fischer@example.com,"),
            Press("tab"),
            Type("Offsite agenda"),
            Press("tab"),
            Type("See you on Monday."),
            Press("cmd-enter"),
        ],
    },
    Scene {
        name: "outbox-list",
        about: "The list of the outbox (`⇧O`): two waiting messages with their recipients, times and Edit",
        steps: &[Do(&Waiting), Press("shift-o")],
    },
    Scene {
        name: "outbox-refused",
        about: "Gmail refused the first message: the list shows its error, the second message still waits, and the status line has the count",
        steps: &[Do(&Waiting), Do(&Refused), Press("shift-o")],
    },
    Scene {
        name: "outbox-edit",
        about: "Enter in the list: the highlighted message opens in the composer, with its file, and leaves the outbox after its draft save",
        steps: &[Do(&Waiting), Press("shift-o"), Press("enter")],
    },
    Scene {
        name: "outbox-edited",
        about: "A message that was opened to edit and not saved: it stays in the list, not sent, with Edit, and the other one still waits",
        steps: &[Do(&Waiting), Do(&EditedBefore), Press("shift-o")],
    },
    Scene {
        name: "outbox-sign-out",
        about: "Sign-out with messages in the outbox: the first click only says that the messages are not sent",
        steps: &[Do(&Waiting), Do(&SignOut)],
    },
];
