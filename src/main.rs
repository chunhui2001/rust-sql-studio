mod app;
mod db;
mod export;
mod models;
mod sql;
mod store;
mod ui;

use gpui_kit::*;

fn main() {
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    // Clicking the Dock icon after the window was closed (or destroyed
    // by a fullscreen close) asks the app to reopen.
    app.on_reopen(|cx| crate::ui::tray::show_main_window(cx));
    app.run(|cx| {
        gpui_kit::init(cx);
        app::init(cx);
        // Only cx.quit() may end the process (tray menu / Cmd+Q);
        // closing the window leaves the app resident in the tray.
        cx.set_quit_mode(QuitMode::Explicit);
        crate::ui::tray::Tray::start(cx);
        assert!(app::open_main_window(cx), "failed to open window");

        cx.activate(true);
    });
}
