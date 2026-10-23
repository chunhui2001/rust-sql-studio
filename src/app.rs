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
    // Fullscreen close destroys the NSWindow. Install the Touch Bar guard
    // before any window exists, so that teardown cannot abort the process.
    #[cfg(target_os = "macos")]
    touch_bar_guard::install();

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
///
/// A window opened this way is always windowed, including after a
/// fullscreen red-close destroyed the previous one.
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
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        window.on_window_should_close(cx, intercept_close);
        cx.new(|cx| Workspace::new(window, cx))
    })
    .is_ok();
    // The Touch Bar finder class is sometimes registered only once a
    // window exists. Retry before the next display cycle.
    #[cfg(target_os = "macos")]
    touch_bar_guard::install();
    opened
}

/// On macOS the red button does not quit (`QuitMode::Explicit`).
///
/// A windowed window is hidden with `orderOut:` and kept alive, so
/// the tray can show the same workspace again. A native-fullscreen
/// window is closed for real: AppKit tears the fullscreen Space down
/// with the window (Docker Desktop). Hiding it in place leaves a
/// black Space; exiting fullscreen first shows the window shrink
/// back to the desktop and only then disappear. The tray's replacement
/// window opens windowed.
#[cfg(target_os = "macos")]
fn intercept_close(window: &mut Window, _cx: &mut App) -> bool {
    if window.is_fullscreen() {
        // The private class may not have been registered at startup.
        touch_bar_guard::install();
        true
    } else {
        let _ = hide_window(window);
        false
    }
}

/// Elsewhere the close is real: `QuitMode::Explicit` keeps the process
/// resident in the tray, which reopens a fresh window on demand.
#[cfg(not(target_os = "macos"))]
fn intercept_close(_window: &mut Window, _cx: &mut App) -> bool {
    true
}

/// Hides the NSWindow (`orderOut:`) without closing it. Returns
/// whether the native call was reached successfully.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // objc's sel_impl! checks cfg(cargo-clippy) in our crate
fn hide_window(window: &Window) -> bool {
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};
    use raw_window_handle::RawWindowHandle;

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        eprintln!("[window] hide: no raw window handle");
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        eprintln!("[window] hide: not an AppKit window");
        return false;
    };
    unsafe {
        let view = handle.ns_view.as_ptr() as *mut Object;
        let ns_window: *mut Object = msg_send![view, window];
        if ns_window.is_null() {
            eprintln!("[window] hide: NSView has no NSWindow");
            return false;
        }
        let _: () = msg_send![ns_window, orderOut: std::ptr::null_mut::<Object>()];
        true
    }
}

/// Catches the AppKit exception that aborts the process when a window
/// is destroyed on a Mac with a Touch Bar (or TouchBarServer) running.
///
/// GPUI drops AccessKit's `SubclassingAdapter` in `MacWindow::drop`,
/// which swaps the content view's class back to `NSView` and clears
/// the KVO registration. On the next display cycle
/// `-[_NSTouchBarFinderObservation invalidate]` calls `removeObserver:`
/// for `nextResponder` anyway, and AppKit throws `NSRangeException`.
/// Nothing in the app is on that stack, and the exception crosses
/// QuartzCore's C++ frames, so it terminates the process.
///
/// The real `invalidate` still runs. Only the throw is swallowed, which
/// is the case where the observer is already gone.
#[cfg(target_os = "macos")]
mod touch_bar_guard {
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

    use objc2::runtime::{AnyClass, AnyObject, Imp, Method, Sel};

    /// Signature of the AppKit method we wrap. `C-unwind` so the
    /// `NSException` thrown by the real `invalidate` can reach
    /// `objc2::exception::catch`.
    type InvalidateImp = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static ORIGINAL: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

    pub(super) fn install() {
        if INSTALLED.load(Ordering::Acquire) {
            return;
        }
        // Claim the install so two close events cannot swizzle twice
        // (the second swap would store this wrapper as the "original").
        if INSTALLED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if !install_inner() {
            INSTALLED.store(false, Ordering::Release);
        }
    }

    // Each swap is already inside `unsafe`. Zed still reports
    // `unsafe_op_in_unsafe_fn` on this function.
    #[allow(unsafe_op_in_unsafe_fn)]
    fn install_inner() -> bool {
        // Only a method declared on this class. `instance_method` also
        // returns a superclass method, and replacing that IMP would wrap
        // every `invalidate` in the hierarchy. The class and its parent
        // return the same Method pointer when this class does not
        // override the selector.
        let Some(method) = own_invalidate_method() else {
            return false;
        };

        let current = method.implementation();
        // Publish the original before swapping, so a re-entrant call
        // cannot observe the wrapper with a null original.
        ORIGINAL.store(imp_as_ptr(current), Ordering::Release);
        let wrapper: extern "C" fn(*mut AnyObject, Sel) = guarded_invalidate;
        #[allow(unsafe_op_in_unsafe_fn)]
        let imp: Imp = unsafe { std::mem::transmute(wrapper) };
        unsafe { method.set_implementation(imp) };
        true
    }

    /// `Some` when `_NSTouchBarFinderObservation` declares `invalidate`
    /// itself. `None` when the class is not registered yet, or the
    /// selector is only inherited.
    fn own_invalidate_method() -> Option<&'static Method> {
        // Private AppKit class. Absent until AppKit (and, on some
        // systems, TouchBarServer) has registered it.
        let cls = AnyClass::get(c"_NSTouchBarFinderObservation")?;
        let invalidate = Sel::register(c"invalidate");
        let method = cls.instance_method(invalidate)?;
        if let Some(parent) = cls.superclass() {
            if let Some(inherited) = parent.instance_method(invalidate) {
                if std::ptr::eq(method, inherited) {
                    return None;
                }
            }
        }
        Some(method)
    }

    extern "C" fn guarded_invalidate(this: *mut AnyObject, cmd: Sel) {
        let original = ORIGINAL.load(Ordering::Acquire);
        if original.is_null() {
            return;
        }
        let original: InvalidateImp = unsafe { std::mem::transmute(original) };
        let caught = objc2::exception::catch(std::panic::AssertUnwindSafe(|| unsafe {
            original(this, cmd);
        }));
        if let Err(exception) = caught {
            // One fullscreen close hits this twice per view: the observer
            // was already cleared when AccessKit restored the NSView class.
            // That case is expected, so it stays quiet. Anything else from
            // invalidate is not, and still gets one line.
            let reason = exception
                .as_ref()
                .map(|exception| exception.to_string())
                .unwrap_or_default();
            if !reason.contains("not registered as an observer") {
                eprintln!("[window] Touch Bar invalidate failed: {reason}");
            }
        }
    }

    fn imp_as_ptr(imp: Imp) -> *mut () {
        unsafe { std::mem::transmute(imp) }
    }
}
