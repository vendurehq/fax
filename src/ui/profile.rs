//! The account at the top left of the sidebar: the avatar, the name and the
//! address.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::avatar;
use crate::theme::{self, Palette};

/// The first line and the second line of the profile. Without a name, the
/// address is the only line.
pub(super) fn lines<'a>(name: &'a str, me: &'a str) -> (&'a str, Option<&'a str>) {
    if name.is_empty() {
        (me, None)
    } else {
        (name, Some(me))
    }
}

/// The avatar and the lines. The letter in the avatar is the first letter of
/// the first line. Each line truncates.
pub(super) fn profile(name: &str, me: &str, p: Palette) -> Div {
    let (first, second) = lines(name, me);
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(avatar(first, px(28.), p).text_size(theme::TEXT_MINI))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .child(first.to_string()),
                )
                .when_some(second, |lines, second| {
                    lines.child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(second.to_string()),
                    )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::lines;

    #[test]
    fn shows_the_name_above_the_address() {
        assert_eq!(
            lines("Alex Morgan", "alex.morgan@example.com"),
            ("Alex Morgan", Some("alex.morgan@example.com"))
        );
    }

    #[test]
    fn shows_only_the_address_without_a_name() {
        assert_eq!(
            lines("", "alex.morgan@example.com"),
            ("alex.morgan@example.com", None)
        );
    }
}
