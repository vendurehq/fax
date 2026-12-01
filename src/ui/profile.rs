//! The account at the top left of the sidebar: the avatar, the name and the
//! address.

use std::sync::Arc;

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

/// The avatar and the lines. The avatar is the photo in a circle, or else the
/// first letter of the first line. Each line truncates.
pub(super) fn profile(name: &str, me: &str, photo: Option<Arc<Image>>, p: Palette) -> Div {
    let (first, second) = lines(name, me);
    let size = px(28.);
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .map(|row| match photo {
            Some(photo) => row.child(img(photo).flex_none().size(size).rounded_full()),
            None => row.child(avatar(first, size, p).text_size(theme::TEXT_MINI)),
        })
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
