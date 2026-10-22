use gpui_kit::component::input::{IndentInline, OutdentInline, ShowCompletions};
use gpui_kit::component::Theme;
use gpui_kit::*;

use crate::ui::object_tree::{
    CopySelectedColumns, ExtendColumnSelectionDown, ExtendColumnSelectionUp, SelectAllColumns,
    TREE_KEY_CONTEXT,
};
use crate::ui::result_grid::{SaveCellEdit, CELL_EDIT_CONTEXT, FILTER_CONTEXT};
use crate::ui::result_panel::{
    OpenResultFilters, ReloadResults, SelectAllRows, ToggleTableFullscreen, RESULT_TABLE_CONTEXT,
};
use crate::ui::sql_editor::{
    RunStatement, SaveSql, ToggleComment, KEY_CONTEXT as SQL_EDITOR_CONTEXT,
};
use crate::ui::table_structure::{
    CloseDdlPanel, FocusCellDown, FocusCellUp, STRUCTURE_INPUT_CONTEXT,
};
use crate::ui::terminal_panel::{ToggleTerminalFullscreen, KEY_CONTEXT as TERMINAL_CONTEXT};
use crate::ui::workspace::{
    CancelActiveDrag, ToggleDetailPanel, ToggleMainFullscreen, ToggleSidebar, ToggleTerminal,
    Workspace, MAIN_AREA_CONTEXT,
};

actions!(rust_sql_studio, [About, Quit, ToggleFullScreen, Minimize]);

pub(crate) const APP_NAME: &str = "Rust SQL Studio";
pub(crate) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Installs the native menu bar and global shortcuts.
///
/// On macOS the title bar (and its traffic-light buttons) is only revealed in
/// fullscreen together with the menu bar, so the app must provide a main menu.
pub fn init(cx: &mut App) {
    // Dialogs and dropdowns appear at once. Dropdown motion has no per-component
    // switch, so this also stills other non-essential animations such as spinners.
    cx.set_reduce_motion(true);
    // Focused inputs only tint their border, with no ring drawn outside it.
    Theme::update(cx, |theme| {
        theme.focus_ring = false;
        // Soft body text (one step darker than stock muted ~0.45); hints stay lighter.
        let soft = hsla(0., 0., 0.30, 1.);
        theme.foreground = soft;
        theme.secondary_foreground = soft;
        theme.accent_foreground = soft;
        theme.popover_foreground = soft;
        theme.muted_foreground = hsla(0., 0., 0.58, 1.);
        // Underline tabs keep their own near-black tokens unless we override them.
        theme.tab_active_foreground = soft;
        theme.primary = soft;
        // Softer charcoal for filled primary buttons (stock is near-black neutral-900).
        theme.button_primary = hsla(0., 0., 0.22, 1.);
        theme.button_primary_hover = hsla(0., 0., 0.28, 1.);
        theme.button_primary_active = hsla(0., 0., 0.16, 1.);
        // Line-number gutter fill of code editors (same gray as the SQL
        // editor's own gutter); only the pending-SQL overlay shows kit line
        // numbers, so this is effectively scoped to it.
        std::sync::Arc::make_mut(&mut theme.highlight_theme)
            .style
            .editor_gutter_background = Some(crate::ui::theme::gutter_background());
    });

    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("secondary-/", ToggleComment, Some(SQL_EDITOR_CONTEXT)),
        // Manual completion trigger (typing word characters and `.` also opens it).
        KeyBinding::new("ctrl-space", ShowCompletions, Some(SQL_EDITOR_CONTEXT)),
        KeyBinding::new("secondary-s", SaveSql, Some(SQL_EDITOR_CONTEXT)),
        KeyBinding::new("secondary-i", RunStatement, Some(SQL_EDITOR_CONTEXT)),
        KeyBinding::new(
            "shift-escape",
            ToggleMainFullscreen,
            Some(MAIN_AREA_CONTEXT),
        ),
        KeyBinding::new("secondary-s", SaveCellEdit, Some(CELL_EDIT_CONTEXT)),
        KeyBinding::new("secondary-s", SaveCellEdit, Some(RESULT_TABLE_CONTEXT)),
        KeyBinding::new("secondary-f", OpenResultFilters, Some(RESULT_TABLE_CONTEXT)),
        KeyBinding::new("secondary-i", ReloadResults, Some(RESULT_TABLE_CONTEXT)),
        KeyBinding::new("secondary-a", SelectAllRows, Some(RESULT_TABLE_CONTEXT)),
        // Deeper than bare ResultTable; beats TextView cell SelectAll after clicking a cell.
        KeyBinding::new("secondary-a", SelectAllRows, Some("ResultTable > TextView")),
        // Deeper than DataTable's `Table` context (tab = SelectNextColumn), so Tab
        // cycles header filter inputs even when the operator dropdown has focus.
        KeyBinding::new("tab", IndentInline, Some(FILTER_CONTEXT)),
        KeyBinding::new("shift-tab", OutdentInline, Some(FILTER_CONTEXT)),
        // In a table-structure cell input, Up/Down move focus between rows
        // instead of the single-line input's caret movement.
        KeyBinding::new("up", FocusCellUp, Some(STRUCTURE_INPUT_CONTEXT)),
        KeyBinding::new("down", FocusCellDown, Some(STRUCTURE_INPUT_CONTEXT)),
        KeyBinding::new(
            "shift-escape",
            ToggleTableFullscreen,
            Some(RESULT_TABLE_CONTEXT),
        ),
        KeyBinding::new(
            "shift-escape",
            ToggleTerminalFullscreen,
            Some(TERMINAL_CONTEXT),
        ),
        KeyBinding::new("secondary-c", CopySelectedColumns, Some(TREE_KEY_CONTEXT)),
        KeyBinding::new("secondary-a", SelectAllColumns, Some(TREE_KEY_CONTEXT)),
        KeyBinding::new("shift-up", ExtendColumnSelectionUp, Some(TREE_KEY_CONTEXT)),
        KeyBinding::new(
            "shift-down",
            ExtendColumnSelectionDown,
            Some(TREE_KEY_CONTEXT),
        ),
        KeyBinding::new("secondary-r", ToggleDetailPanel, None),
        KeyBinding::new("secondary-b", ToggleSidebar, None),
        KeyBinding::new("secondary-j", ToggleTerminal, None),
        // Only acts while a drag is active; otherwise other Escape handlers still run.
        KeyBinding::new("escape", CancelActiveDrag, None),
        // Only acts while the table-structure pending-SQL overlay is open;
        // its handler propagates otherwise.
        KeyBinding::new("escape", CloseDdlPanel, None),
    ]);

    // About is handled by Workspace (root-level on_action + in-app
    // dialog); a global handler + native window.prompt never fired.
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &ToggleFullScreen, cx| {
        with_active_window(cx, |window, _| window.toggle_fullscreen());
    });
    cx.on_action(|_: &Minimize, cx| {
        with_active_window(cx, |window, _| window.minimize_window());
    });

    cx.set_menus([
        Menu::new(APP_NAME).items([
            MenuItem::action(format!("关于 {APP_NAME}"), About),
            MenuItem::separator(),
            MenuItem::action(format!("退出 {APP_NAME}"), Quit),
        ]),
        Menu::new("视图").items([MenuItem::action("切换全屏", ToggleFullScreen)]),
        Menu::new("窗口").items([MenuItem::action("最小化", Minimize)]),
    ]);
}

fn with_active_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App)) {
    if let Some(handle) = cx.active_window() {
        handle.update(cx, |_, window, cx| f(window, cx)).ok();
    }
}

/// Opens the (single) main window with a fresh workspace. Used at
/// startup and when the tray revives the app after its window was
/// closed. Returns false when the platform refused the window.
pub fn open_main_window(cx: &mut App) -> bool {
    let bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        window.on_window_should_close(cx, intercept_close);
        cx.new(|cx| Workspace::new(window, cx))
    })
    .is_ok()
}

/// On macOS, hide the window and veto its close. GPUI 0.3.9's window
/// teardown can abort in AppKit, so keep the native window alive for
/// restoration from the tray. Leave a fullscreen Space before hiding it.
#[cfg(target_os = "macos")]
fn intercept_close(window: &mut Window, _: &mut App) -> bool {
    if window.is_fullscreen() {
        window.toggle_fullscreen();
        wait_for_fullscreen_exit(window, std::time::Instant::now());
    } else {
        hide_window(window);
    }
    false
}

#[cfg(target_os = "macos")]
fn wait_for_fullscreen_exit(window: &mut Window, started: std::time::Instant) {
    const EXIT_TRANSITION_GRACE: std::time::Duration = std::time::Duration::from_millis(750);

    window.on_next_frame(move |window, _| {
        if window.is_fullscreen() || started.elapsed() < EXIT_TRANSITION_GRACE {
            wait_for_fullscreen_exit(window, started);
        } else {
            hide_window(window);
        }
    });
}

/// Elsewhere the close is real: `QuitMode::Explicit` keeps the process
/// resident in the tray, which reopens a fresh window on demand.
#[cfg(not(target_os = "macos"))]
fn intercept_close(_window: &mut Window, _cx: &mut App) -> bool {
    true
}

/// Hides the NSWindow (`orderOut:`) without closing it.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // objc's sel_impl! checks cfg(cargo-clippy) in our crate
fn hide_window(window: &Window) {
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};
    use raw_window_handle::RawWindowHandle;

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    unsafe {
        let view = handle.ns_view.as_ptr() as *mut Object;
        let ns_window: *mut Object = msg_send![view, window];
        if !ns_window.is_null() {
            let _: () = msg_send![ns_window, orderOut: std::ptr::null_mut::<Object>()];
        }
    }
}
