mod compose;
mod config;
mod contacts;
mod gmail;
mod jev;
mod mail_html;
mod markdown;
mod net;
mod oauth;
mod store;
mod theme;
mod ui;

use gpui_kit::*;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            compose::init(cx);
            theme::load_fonts(cx);
            theme::apply(cx.window_appearance(), cx);

            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Fax".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(14.))),
                }),
                ..Default::default()
            };
            let config = config::load();
            let refresh_token = config
                .as_ref()
                .ok()
                .and_then(|_| oauth::stored_refresh_token());
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui::Fax::new(config, refresh_token, window, cx))
            })
            .expect("the window opens");
            cx.activate(true);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
}
