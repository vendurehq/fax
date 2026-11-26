//! Linear design tokens. The values come from the custom properties in
//! Linear's stylesheets (`--color-*`, `--font-*`, `--radius-*`).

use std::borrow::Cow;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

pub const FONT: &str = "Inter";

// --font-size-*
pub const TEXT_MICRO: Pixels = px(11.);
pub const TEXT_MINI: Pixels = px(12.);
pub const TEXT_SMALL: Pixels = px(13.);
pub const TEXT_REGULAR: Pixels = px(15.);
pub const TEXT_TITLE: Pixels = px(20.);

/// Line height of `TEXT_REGULAR` body text, such as a message being written.
pub const LINE_REGULAR: Pixels = px(24.);

// --radius-*
pub const RADIUS_6: Pixels = px(6.);
pub const RADIUS_8: Pixels = px(8.);
pub const RADIUS_12: Pixels = px(12.);

// Linear uses Inter Variable at 400, 510 and 590. The bundled static
// fonts are the nearest cuts: Regular, Medium and SemiBold, each also in
// italic.
pub const WEIGHT_NORMAL: FontWeight = FontWeight::NORMAL;
pub const WEIGHT_MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const WEIGHT_SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;

#[derive(Clone, Copy)]
pub struct Palette {
    /// Window and sidebar: `--color-bg-level-0`.
    pub bg: Hsla,
    /// Content panel: `--color-bg-panel`.
    pub panel: Hsla,
    /// Dialogs and inset boxes: `--color-bg-level-3`.
    pub elevated: Hsla,
    /// Menus and popups, one step above `elevated`, so that a menu on a
    /// dialog looks raised.
    pub menu: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    pub text_quaternary: Hsla,
    pub brand: Hsla,
    pub accent: Hsla,
    pub overlay: Hsla,
    pub scrollbar: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub orange: Hsla,
    pub yellow: Hsla,
    pub blue: Hsla,
    pub teal: Hsla,
}

impl Global for Palette {}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn hex_alpha(value: u32) -> Hsla {
    rgba(value).into()
}

impl Palette {
    fn dark() -> Self {
        Self {
            bg: hex(0x08090a),
            panel: hex(0x0f1011),
            elevated: hex(0x191a1b),
            menu: hex(0x232326),
            hover: hex_alpha(0xffffff0d),
            selected: hex_alpha(0xffffff14),
            border: hex(0x23252a),
            border_strong: hex(0x34343a),
            text: hex(0xf7f8f8),
            text_secondary: hex(0xd0d6e0),
            text_tertiary: hex(0x8a8f98),
            text_quaternary: hex(0x62666d),
            brand: hex(0x5e6ad2),
            accent: hex(0x7170ff),
            overlay: hex_alpha(0x000000d9),
            scrollbar: hex_alpha(0xffffff1a),
            red: hex(0xeb5757),
            green: hex(0x27a644),
            orange: hex(0xfc7840),
            yellow: hex(0xf0bf00),
            blue: hex(0x4ea7fc),
            teal: hex(0x00b8cc),
        }
    }

    fn light() -> Self {
        Self {
            bg: hex(0xf8f8f8),
            panel: hex(0xffffff),
            elevated: hex(0xffffff),
            menu: hex(0xffffff),
            hover: hex_alpha(0x0000000d),
            selected: hex_alpha(0x00000014),
            border: hex(0xe9e8ea),
            border_strong: hex(0xe4e2e4),
            text: hex(0x282a30),
            text_secondary: hex(0x3c4149),
            text_tertiary: hex(0x6f6e77),
            text_quaternary: hex(0x86848d),
            brand: hex(0x5e6ad2),
            accent: hex(0x7070ff),
            overlay: hex_alpha(0xffffffa6),
            scrollbar: hex_alpha(0x0000001a),
            ..Self::dark()
        }
    }
}

pub fn palette(cx: &App) -> Palette {
    *cx.global::<Palette>()
}

pub fn load_fonts(cx: &App) {
    let fonts: [&'static [u8]; 6] = [
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/Inter-Medium.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Inter-Italic.ttf"),
        include_bytes!("../assets/fonts/Inter-MediumItalic.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBoldItalic.ttf"),
    ];
    cx.text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
        .expect("bundled fonts load");
}

/// Set the palette for the appearance and give the same tokens to the
/// gpui-kit controls (inputs, scrollbars).
pub fn apply(appearance: WindowAppearance, cx: &mut App) {
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let p = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.set_global(p);

    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        theme.font_size = TEXT_SMALL;
        theme.radius = RADIUS_6;
        theme.radius_lg = RADIUS_8;

        let colors = &mut theme.colors;
        colors.background = p.panel;
        colors.foreground = p.text;
        colors.muted = p.hover;
        colors.muted_foreground = p.text_tertiary;
        colors.border = p.border;
        colors.input = p.border;
        colors.ring = p.brand;
        colors.caret = p.text;
        colors.selection = p.brand.opacity(0.36);
        colors.primary = p.brand;
        colors.primary_foreground = hex(0xffffff);
        // The Markdown editor fills code with `accent` and draws its border
        // with `border`. In dark, `hover` gives the same color as the
        // border, so code needs the stronger fill there.
        colors.accent = if dark { p.selected } else { p.hover };
        colors.accent_foreground = p.text;
        colors.popover = p.elevated;
        colors.popover_foreground = p.text;
        colors.link = p.accent;
        colors.scrollbar = gpui_kit::transparent_black();
        colors.scrollbar_thumb = p.scrollbar;
        colors.scrollbar_thumb_hover = p.scrollbar.opacity(0.2);
    });
}
