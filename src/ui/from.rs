//! The From address of a message, for the composer and the reply box: the
//! send-as address that an answer uses, the headers of an address, and the
//! button and the list that choose it. The button shows only when the account
//! has more than one send-as address.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::compose::{Recipient, address};
use crate::gmail::{self, Alias, Message};
use crate::reply;
use crate::theme::{self, Palette};

/// The send-as address for an answer to `original`: the first address of the
/// user in its From, To or Cc, or else the default address.
pub fn alias_for<'a>(aliases: &'a [Alias], original: &Message) -> Option<&'a Alias> {
    let from = Recipient {
        name: String::new(),
        email: original.from_email.clone(),
    };
    std::iter::once(from)
        .chain(reply::addresses(&original.to))
        .chain(reply::addresses(&original.cc))
        .find_map(|recipient| find(aliases, &recipient.email))
        .or_else(|| gmail::default_alias(aliases))
}

/// The send-as address with this email.
pub fn find<'a>(aliases: &'a [Alias], email: &str) -> Option<&'a Alias> {
    aliases.iter().find(|alias| alias.email.eq_ignore_ascii_case(email))
}

/// The `From` header item and the `Reply-To` address of `alias`.
pub fn headers(alias: Option<&Alias>) -> (Option<String>, Option<String>) {
    let Some(alias) = alias else {
        return (None, None);
    };
    let from = address(&Recipient {
        name: alias.name.clone(),
        email: alias.email.clone(),
    });
    (Some(from), alias.reply_to.clone())
}

/// `Name <email>`, or the email alone.
pub fn label(alias: &Alias) -> String {
    if alias.name.is_empty() {
        alias.email.clone()
    } else {
        format!("{} <{}>", alias.name, alias.email)
    }
}

/// The open list of the send-as addresses.
pub struct Picker {
    pub focus: FocusHandle,
    /// The From address when the list opened. It has the check.
    pub selected: usize,
    /// The row that Enter chooses.
    pub highlighted: usize,
    /// Gets the focus back when the list closes.
    pub previous: Option<FocusHandle>,
}

/// What a key in the open list does.
pub enum Key {
    /// The key moved the highlight.
    Moved,
    Pick(usize),
    Close,
}

impl Picker {
    /// Open the list with the address `selected` highlighted. The list takes the
    /// keys.
    pub fn open<T>(selected: usize, window: &mut Window, cx: &mut Context<T>) -> Self {
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        focus.focus(window, cx);
        Self {
            focus,
            selected,
            highlighted: selected,
            previous,
        }
    }

    pub fn key(&mut self, key: &str, count: usize) -> Option<Key> {
        let step = |delta: isize| (self.highlighted as isize + delta).rem_euclid(count.max(1) as isize) as usize;
        Some(match key {
            "up" => {
                self.highlighted = step(-1);
                Key::Moved
            }
            "down" => {
                self.highlighted = step(1);
                Key::Moved
            }
            "enter" => Key::Pick(self.highlighted),
            "escape" => Key::Close,
            _ => return None,
        })
    }

    /// Give the focus back to where it was before the list opened.
    pub fn close(self, window: &mut Window, cx: &mut App) {
        if let Some(previous) = self.previous {
            previous.focus(window, cx);
        }
    }
}

/// The button that shows the From address and opens the list.
pub fn button(id: &'static str, alias: &Alias, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .max_w_full()
        .items_center()
        .gap_1()
        .h(px(24.))
        .px(px(6.))
        .rounded(theme::RADIUS_6)
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(|style| style.bg(p.hover).text_color(p.text))
        .child(div().min_w_0().truncate().child(label(alias)))
        .child(super::icon("chevron-down", p.text_tertiary))
}

/// The list of the send-as addresses, with a check at the From address. It is in the
/// flow of the layout: the native web view of an editor covers each GPUI element
/// in its bounds, also a deferred one.
pub fn list<T: 'static>(
    id: &'static str,
    aliases: &[Alias],
    picker: &Picker,
    p: Palette,
    cx: &mut Context<T>,
    pick: fn(&mut T, usize, &mut Window, &mut Context<T>),
    key: fn(&mut T, &str, &mut Window, &mut Context<T>),
) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(&picker.focus)
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            key(this, event.keystroke.key.as_str(), window, cx);
            cx.stop_propagation();
        }))
        .min_w(px(240.))
        .max_w(px(440.))
        .p(px(4.))
        .occlude()
        .rounded(theme::RADIUS_12)
        .bg(p.menu)
        .shadow(p.overlay_shadow())
        .children(aliases.iter().enumerate().map(|(index, alias)| {
            div()
                .id((id, index))
                .flex()
                .items_center()
                .gap_2()
                .h(px(32.))
                .px_2()
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(index == picker.highlighted, |row| row.bg(p.selected))
                .hover(|row| row.bg(p.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| pick(this, index, window, cx)),
                )
                .child(div().w_4().flex_none().when(index == picker.selected, |cell| {
                    cell.child(super::icon("check", p.text_secondary))
                }))
                .when(!alias.name.is_empty(), |row| {
                    row.child(div().flex_none().text_color(p.text).child(alias.name.clone()))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_tertiary)
                        .child(alias.email.clone()),
                )
        }))
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use super::{alias_for, headers, label};
    use crate::gmail::{Alias, Message};

    fn alias(email: &str, default: bool, primary: bool) -> Alias {
        Alias {
            email: email.into(),
            name: String::new(),
            reply_to: None,
            signature: None,
            default,
            primary,
        }
    }

    #[test]
    fn an_answer_uses_the_address_that_got_the_message() {
        let aliases = [
            alias("me@example.com", false, true),
            alias("team@example.com", true, false),
            alias("billing@example.com", false, false),
        ];
        let message = |from: &str, to: &str, cc: &str| Message {
            from_email: from.into(),
            to: to.into(),
            cc: cc.into(),
            bcc: String::new(),
            id: "m".into(),
            from_name: String::new(),
            subject: String::new(),
            date: 0,
            snippet: String::new(),
            body: String::new(),
            html: None,
            unread: false,
            label_ids: Vec::new(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        };
        let pick = |m: &Message| alias_for(&aliases, m).map(|a| a.email.clone());
        let got = message("ann@example.com", "Ann <ann@example.com>, BILLING@example.com", "me@example.com");
        assert_eq!(pick(&got).as_deref(), Some("billing@example.com"));
        let got = message("ann@example.com", "list@example.com", "me@example.com");
        assert_eq!(pick(&got).as_deref(), Some("me@example.com"));
        // A message that the user sent from an address.
        let sent = message("billing@example.com", "ann@example.com", "");
        assert_eq!(pick(&sent).as_deref(), Some("billing@example.com"));
        // Not to an address of the user: the default address.
        let other = message("ann@example.com", "list@example.com", "");
        assert_eq!(pick(&other).as_deref(), Some("team@example.com"));
        assert_eq!(alias_for(&[], &other), None);
    }

    #[test]
    fn the_headers_of_an_address() {
        let mut team = alias("team@example.com", false, false);
        assert_eq!(headers(None), (None, None));
        assert_eq!(headers(Some(&team)), (Some("team@example.com".into()), None));
        team.name = "Halden, Team".into();
        team.reply_to = Some("help@example.com".into());
        assert_eq!(
            headers(Some(&team)),
            (Some("\"Halden, Team\" <team@example.com>".into()), Some("help@example.com".into()))
        );
        assert_eq!(label(&team), "Halden, Team <team@example.com>");
    }
}
