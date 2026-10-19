mod app;
mod db;
mod export;
mod models;
mod sql;
mod store;
mod ui;

use gpui_kit::*;

use crate::ui::workspace::Workspace;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            app::init(cx);

            let bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Rust SQL Studio".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                // Close must quit via NSApp terminate (like ⌘Q). Tearing the window down
                // while the run loop continues crashes in _NSTouchBarFinderObservation.
                window.on_window_should_close(cx, |_, cx| {
                    cx.quit();
                    false
                });
                cx.new(|cx| Workspace::new(window, cx))
            })
            .expect("failed to open window");

            cx.activate(true);
        });
}
