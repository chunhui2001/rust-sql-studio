//! System tray icon (menu-bar status item on macOS). The app lives in
//! the tray: closing a windowed window hides it, closing a fullscreen
//! window destroys it (the process stays — see `QuitMode::Explicit`
//! in `main`), and the tray brings a window back on demand or quits
//! for real (as does Cmd+Q). The tray is created once at startup and
//! kept alive in an App global so it survives the main window being
//! closed.
//!
//! `tray-icon` delivers events on a crossbeam channel from AppKit's
//! thread; a GPUI task polls the channels and performs the actions on
//! the main thread, where GPUI window calls belong.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use tray_icon::menu::{
    Icon as MenuIcon, IconMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem,
    Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const SHOW_ID: &str = "tray-show-window";
const QUIT_ID: &str = "tray-quit-app";
/// Connection submenus carry their index into the name snapshot.
const CONN_ID_PREFIX: &str = "tray-conn-";
const EMPTY_CONN_ID: &str = "tray-conn-empty";
/// Database items: `tray-db-{connection index}-{database index}`.
const DB_ID_PREFIX: &str = "tray-db-";
/// Menu layout: [show, separator, connections..., separator, quit].
const SECTION_START: usize = 2;
/// How often the tray/menu event channels are drained.
const POLL_INTERVAL: Duration = Duration::from_millis(150);

enum TrayAction {
    Show,
    Quit,
    ActivateIndex(usize),
    ActivateDatabase(usize, usize),
}

/// Keeps the tray icon alive and its event pump running.
pub struct Tray {
    _icon: TrayIcon,
    _pump: Task<()>,
}

/// App-global keep-alive so the tray outlives any window.
#[allow(dead_code)] // field kept solely to keep the tray alive
struct TrayGlobal(Option<Tray>);

impl Global for TrayGlobal {}

/// The dynamic part of the tray menu: the muda menu handle, how many
/// items the connection section currently holds, the connection
/// names those items map to (by index), the databases under each
/// (`None` until that connection has loaded a schema), which
/// connection and database are active (shown with a check), and a
/// pick made before its workspace finished loading.
struct TrayMenuState {
    menu: Menu,
    section_items: usize,
    names: Vec<String>,
    databases: Vec<Option<Vec<String>>>,
    active: Option<String>,
    active_database: Option<String>,
    pending_activation: Option<(String, Option<String>)>,
}

struct TrayMenuGlobal(Option<TrayMenuState>);

impl Global for TrayMenuGlobal {}

/// The current workspace's weak handle, registered at creation so
/// the tray pump can deliver connection picks without unwrapping
/// the window's root view (gpui-kit's `Root` layer). Replaced on
/// every window (re)creation; a dead workspace fails to upgrade and
/// the pick falls back to pending activation.
struct WorkspaceGlobal(Option<WeakEntity<crate::ui::workspace::Workspace>>);

impl Global for WorkspaceGlobal {}

/// Registers the freshly created workspace for tray deliveries.
pub fn register_workspace(
    cx: &mut App,
    workspace: WeakEntity<crate::ui::workspace::Workspace>,
) {
    cx.set_global(WorkspaceGlobal(Some(workspace)));
}

impl Tray {
    /// Builds the tray icon once at startup and starts polling its
    /// events. Silent no-op (app unaffected) when the platform
    /// refuses a tray icon.
    pub fn start(cx: &mut App) {
        let Some(tray) = Self::build(cx) else {
            return;
        };
        cx.set_global(TrayGlobal(Some(tray)));
    }

    fn build(cx: &mut App) -> Option<Self> {
        let icon = Icon::from_rgba(icon_rgba(), ICON_SIZE, ICON_SIZE).ok()?;
        let menu = Menu::new();
        // Menu-item icons go through muda's cross-platform Icon
        // (Win32 bitmap / GTK image / NSImage); a failed conversion
        // just leaves that item text-only.
        let show_icon = MenuIcon::from_rgba(table_icon_rgba(), MENU_ICON_W, MENU_ICON_H).ok();
        let quit_icon = MenuIcon::from_rgba(power_icon_rgba(), MENU_ICON_W, MENU_ICON_H).ok();
        menu.append(&IconMenuItem::with_id(
            SHOW_ID,
            "显示主窗口",
            true,
            show_icon,
            None,
        ))
        .ok()?;
        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&MenuItem::with_id(EMPTY_CONN_ID, "（暂无数据源）", false, None))
            .ok()?;
        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&IconMenuItem::with_id(
            QUIT_ID,
            "退出 Rust SQL Studio",
            true,
            quit_icon,
            None,
        ))
        .ok()?;
        let menu_ref = menu.clone();
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Template image: macOS tints it for light/dark menu bars.
            .with_icon_templated(icon)
            .with_tooltip("Rust SQL Studio")
            // Left and right click both pop the menu (macOS convention);
            // the window comes back via its "显示主窗口" item.
            .with_menu_on_left_click(true)
            .build()
            .ok()?;
        // macOS 27 hides menu-item images by default and muda's
        // bitmap icons don't tint on highlight; fix both up below.
        #[cfg(target_os = "macos")]
        fix_up_menu_item_images(&menu_ref);
        cx.set_global(TrayMenuGlobal(Some(TrayMenuState {
            menu: menu_ref,
            section_items: 1, // the empty placeholder
            names: Vec::new(),
            databases: Vec::new(),
            active: None,
            active_database: None,
            pending_activation: None,
        })));
        let pump = cx.spawn(async move |cx| loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let actions = drain_actions();
            if actions.is_empty() {
                continue;
            }
            cx.update(|cx| {
                for action in actions {
                    match action {
                        TrayAction::Show => show_main_window(cx),
                        TrayAction::Quit => cx.quit(),
                        TrayAction::ActivateIndex(index) => {
                            let name = cx
                                .try_global::<TrayMenuGlobal>()
                                .and_then(|global| global.0.as_ref())
                                .and_then(|state| state.names.get(index).cloned());
                            if let Some(name) = name {
                                activate_connection_from_tray(cx, name);
                            }
                        }
                        TrayAction::ActivateDatabase(conn_index, db_index) => {
                            let picked = cx
                                .try_global::<TrayMenuGlobal>()
                                .and_then(|global| global.0.as_ref())
                                .and_then(|state| {
                                    let name = state.names.get(conn_index)?.clone();
                                    let database = state
                                        .databases
                                        .get(conn_index)?
                                        .as_ref()?
                                        .get(db_index)?
                                        .clone();
                                    Some((name, database))
                                });
                            if let Some((name, database)) = picked {
                                activate_database_from_tray(cx, name, database);
                            }
                        }
                    }
                }
            });
        });
        Some(Self {
            _icon: icon,
            _pump: pump,
        })
    }
}

/// Replaces the tray menu's connection section with `catalog` (in
/// order). Each entry is the connection name and, once that
/// connection has loaded a schema, its databases (`None` while it
/// is still disconnected). Called by the workspace whenever its
/// saved-connection list changes.
pub fn set_connections(cx: &mut App, catalog: Vec<(String, Option<Vec<String>>)>) {
    update_menu_state(cx, |state| {
        state.names = catalog.iter().map(|(name, _)| name.clone()).collect();
        state.databases = catalog.into_iter().map(|(_, databases)| databases).collect();
        rebuild_connection_section(state);
    });
}

/// Stores the databases of one connection and rebuilds its submenu.
/// `None` means the connection is not connected.
pub fn set_connection_databases(cx: &mut App, name: String, databases: Option<Vec<String>>) {
    update_menu_state(cx, |state| {
        let Some(index) = state.names.iter().position(|existing| existing == &name) else {
            return;
        };
        if state.databases.get(index) == Some(&databases) {
            return;
        }
        if index >= state.databases.len() {
            state.databases.resize(index + 1, None);
        }
        state.databases[index] = databases;
        rebuild_connection_section(state);
    });
}

/// Marks `active` as the current connection in the tray menu (check
/// icon; `None` clears it). Called by the workspace whenever its
/// active connection changes, from any path (tray pick, header
/// dropdown, object tree, startup restore). Unchanged values are a
/// no-op so frequent callers don't rebuild the menu.
pub fn set_active(cx: &mut App, active: Option<String>) {
    update_menu_state(cx, |state| {
        if state.active == active {
            return;
        }
        state.active = active;
        rebuild_connection_section(state);
    });
}

/// Marks `database` as the open database under the active connection.
pub fn set_active_database(cx: &mut App, database: Option<String>) {
    update_menu_state(cx, |state| {
        if state.active_database == database {
            return;
        }
        state.active_database = database;
        rebuild_connection_section(state);
    });
}

/// Runs `update` against the tray menu state (if the tray exists)
/// and reapplies the macOS image fix-ups afterwards: newly inserted
/// native items need them too.
fn update_menu_state(cx: &mut App, update: impl FnOnce(&mut TrayMenuState)) {
    if !cx.has_global::<TrayMenuGlobal>() {
        return;
    }
    let mut menu_to_fix = None;
    cx.update_global::<TrayMenuGlobal, _>(|global, _cx| {
        let Some(state) = global.0.as_mut() else {
            return;
        };
        update(state);
        menu_to_fix = Some(state.menu.clone());
    });
    #[cfg(target_os = "macos")]
    if let Some(menu) = menu_to_fix {
        fix_up_menu_item_images(&menu);
    }
}

/// Rebuilds the items between the two separators. A connection with
/// databases is a submenu (hover opens them on the right). With
/// nothing to list, it is a plain item: no secondary menu.
fn rebuild_connection_section(state: &mut TrayMenuState) {
    for _ in 0..state.section_items {
        let _ = state.menu.remove_at(SECTION_START);
    }
    let mut inserted = 0;
    if state.names.is_empty() {
        let placeholder = MenuItem::with_id(EMPTY_CONN_ID, "（暂无数据源）", false, None);
        if state.menu.insert(&placeholder, SECTION_START).is_ok() {
            inserted = 1;
        }
    } else {
        for (index, name) in state.names.iter().enumerate() {
            let databases = state
                .databases
                .get(index)
                .and_then(|databases| databases.as_ref())
                .filter(|databases| !databases.is_empty());
            let pixels = if state.active.as_deref() == Some(name.as_str()) {
                dot_icon_rgba()
            } else {
                blank_icon_rgba()
            };
            let icon = MenuIcon::from_rgba(pixels, MENU_ICON_W, MENU_ICON_H).ok();
            let inserted_ok = if let Some(databases) = databases {
                let children = database_items(index, name, databases, state);
                let refs: Vec<&dyn IsMenuItem> = children
                    .iter()
                    .map(|item| item as &dyn IsMenuItem)
                    .collect();
                match Submenu::with_id_and_items(
                    format!("{CONN_ID_PREFIX}{index}"),
                    name,
                    true,
                    &refs,
                ) {
                    Ok(submenu) => {
                        submenu.set_icon(icon);
                        state.menu.insert(&submenu, SECTION_START + index).is_ok()
                    }
                    Err(_) => false,
                }
            } else {
                let item = IconMenuItem::with_id(
                    format!("{CONN_ID_PREFIX}{index}"),
                    name,
                    true,
                    icon,
                    None,
                );
                state.menu.insert(&item, SECTION_START + index).is_ok()
            };
            if inserted_ok {
                inserted += 1;
            } else {
                break;
            }
        }
    }
    state.section_items = inserted;
}

fn database_items(
    conn_index: usize,
    connection: &str,
    databases: &[String],
    state: &TrayMenuState,
) -> Vec<IconMenuItem> {
    databases
        .iter()
        .enumerate()
        .map(|(db_index, database)| {
            let checked = state.active.as_deref() == Some(connection)
                && state.active_database.as_deref() == Some(database.as_str());
            let pixels = if checked {
                check_icon_rgba()
            } else {
                blank_icon_rgba()
            };
            let icon = MenuIcon::from_rgba(pixels, MENU_ICON_W, MENU_ICON_H).ok();
            IconMenuItem::with_id(
                format!("{DB_ID_PREFIX}{conn_index}-{db_index}"),
                database,
                true,
                icon,
                None,
            )
        })
        .collect()
}

/// Takes the connection (and optional database) picked from the tray
/// before any workspace had loaded its connections.
pub fn take_pending_activation(cx: &mut App) -> Option<(String, Option<String>)> {
    if !cx.has_global::<TrayMenuGlobal>() {
        return None;
    }
    let mut taken = None;
    cx.update_global::<TrayMenuGlobal, _>(|global, _cx| {
        if let Some(state) = global.0.as_mut() {
            taken = state.pending_activation.take();
        }
    });
    taken
}

/// `NSSize` for the `setSize:` call above (objc has no binding for
/// it in this crate).
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NsSize {
    width: f64,
    height: f64,
}

#[cfg(target_os = "macos")]
unsafe impl objc::Encode for NsSize {
    fn encode() -> objc::Encoding {
        // "{CGSize=dd}" is the type encoding of two CGFloats.
        unsafe { objc::Encoding::from_str("{CGSize=dd}") }
    }
}

/// Brings the main window forward and activates `name` in it. When
/// the window had to be created first, its workspace is still
/// loading connections, so the pick is parked as pending instead
/// (see `take_pending_activation`).
fn activate_connection_from_tray(cx: &mut App, name: String) {
    let had_window = !cx.windows().is_empty();
    show_main_window(cx);
    if had_window {
        // Deliver via the workspace's registered weak handle; the
        // window's root entity is gpui-kit's `Root` wrapper, which
        // made root downcasts unreliable here.
        let workspace = cx
            .try_global::<WorkspaceGlobal>()
            .and_then(|global| global.0.clone())
            .and_then(|weak| weak.upgrade());
        if let Some(workspace) = workspace {
            // Already inside this window's update: hand the entity
            // the `Window` we hold (the same primitive GPUI's
            // `update_in` wraps, without its indirect window lookup
            // through an AsyncWindowContext, which fails nested).
            let delivered = cx
                .windows()
                .into_iter()
                .next()
                .map(|handle| {
                    let picked = name.clone();
                    handle.update(cx, |_root, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            workspace.activate_connection(picked, window, cx);
                        });
                    })
                })
                .is_some_and(|result| result.is_ok());
            if delivered {
                return;
            }
        }
    }
    if cx.has_global::<TrayMenuGlobal>() {
        cx.update_global::<TrayMenuGlobal, _>(|global, _cx| {
            if let Some(state) = global.0.as_mut() {
                state.pending_activation = Some((name, None));
            }
        });
    }
}

/// Like [`activate_connection_from_tray`], and selects `database`
/// once that connection's schema is available.
fn activate_database_from_tray(cx: &mut App, name: String, database: String) {
    let had_window = !cx.windows().is_empty();
    show_main_window(cx);
    if had_window {
        let workspace = cx
            .try_global::<WorkspaceGlobal>()
            .and_then(|global| global.0.clone())
            .and_then(|weak| weak.upgrade());
        if let Some(workspace) = workspace {
            let delivered = cx
                .windows()
                .into_iter()
                .next()
                .map(|handle| {
                    let picked = name.clone();
                    let database = database.clone();
                    handle.update(cx, |_root, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_tray_database(picked, database, window, cx);
                        });
                    })
                })
                .is_some_and(|result| result.is_ok());
            if delivered {
                return;
            }
        }
    }
    if cx.has_global::<TrayMenuGlobal>() {
        cx.update_global::<TrayMenuGlobal, _>(|global, _cx| {
            if let Some(state) = global.0.as_mut() {
                state.pending_activation = Some((name, Some(database)));
            }
        });
    }
}

/// Index of a connection menu item within the name snapshot, parsed
/// from its `tray-conn-{i}` id. The empty placeholder and foreign
/// ids yield `None`.
fn conn_index(id: &str) -> Option<usize> {
    id.strip_prefix(CONN_ID_PREFIX)?.parse().ok()
}

/// `(connection index, database index)` of a database menu item.
fn db_pick(id: &str) -> Option<(usize, usize)> {
    let rest = id.strip_prefix(DB_ID_PREFIX)?;
    let (conn, database) = rest.split_once('-')?;
    if conn.is_empty() || !conn.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((conn.parse().ok()?, database.parse().ok()?))
}

/// Two macOS fix-ups for the (cross-platform, muda-set) menu-item
/// icons:
///
/// 1. Since macOS 27, NSMenu hides item images by default for apps
///    linked against the macOS 27 SDK (symbol and non-symbol
///    alike), leaving not even a placeholder.
///    `preferredImageVisibility = Visible` (1) opts back in; the
///    selector only exists on macOS 27+, hence the
///    `respondsToSelector:` guard.
/// 2. muda's RGBA icons land as plain bitmap NSImages, which keep
///    their black ink on the blue highlight. Marking them template
///    lets AppKit tint them per state (black normally, white when
///    highlighted or in dark menus) from the alpha mask.
/// 3. The icon is 14×18pt: full menu-icon height, but only as wide
///    as the glyph. The bitmap is packed so the ink sits on the
///    title side of that slot.
///
/// Full background: docs/tray-menu-icons-macos27.md.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // objc's sel_impl! checks cfg(cargo-clippy) in our crate
fn fix_up_menu_item_images(menu: &Menu) {
    use objc::runtime::Object;
    use tray_icon::menu::ContextMenu as _;

    let ns_menu = menu.ns_menu() as *mut Object;
    if !ns_menu.is_null() {
        fix_up_ns_menu(ns_menu);
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn fix_up_ns_menu(ns_menu: *mut objc::runtime::Object) {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let items: *mut Object = msg_send![ns_menu, itemArray];
        if items.is_null() {
            return;
        }
        let count: usize = msg_send![items, count];
        for index in 0..count {
            let item: *mut Object = msg_send![items, objectAtIndex: index];
            let image: *mut Object = msg_send![item, image];
            if !image.is_null() {
                let _: () = msg_send![image, setTemplate: YES];
                let _: () = msg_send![
                    image,
                    setSize: NsSize {
                        width: MENU_ICON_W as f64 / 2.,
                        height: MENU_ICON_H as f64 / 2.,
                    }
                ];
            }
            let responds: BOOL =
                msg_send![item, respondsToSelector: sel!(setPreferredImageVisibility:)];
            if responds == YES {
                let _: () = msg_send![item, setPreferredImageVisibility: 1isize];
            }
            let submenu: *mut Object = msg_send![item, submenu];
            if !submenu.is_null() {
                fix_up_ns_menu(submenu);
            }
        }
    }
}

/// Activates the main window if one is open (possibly minimized or
/// hidden). A fullscreen red-close destroys the window, so this
/// opens a fresh windowed one. Used by the tray and by a Dock click.
pub(crate) fn show_main_window(cx: &mut App) {
    cx.activate(true);
    if let Some(handle) = cx.windows().into_iter().next() {
        let _ = handle.update(cx, |_, window, _cx| {
            window.activate_window();
        });
    } else {
        crate::app::open_main_window(cx);
    }
}

/// Empties the menu event channel into the actions items ask for.
/// (The tray icon's own click events are ignored on purpose: with the
/// menu on left click, tray-icon still emits them alongside popping
/// the menu, and acting on them would also raise the window.)
fn drain_actions() -> Vec<TrayAction> {
    let mut actions = Vec::new();
    while let Ok(event) = MenuEvent::receiver().try_recv() {
        let id = event.id().0.as_str();
        match id {
            SHOW_ID => actions.push(TrayAction::Show),
            QUIT_ID => actions.push(TrayAction::Quit),
            _ => {
                if let Some((conn_index, db_index)) = db_pick(id) {
                    actions.push(TrayAction::ActivateDatabase(conn_index, db_index));
                } else if let Some(index) = conn_index(id) {
                    actions.push(TrayAction::ActivateIndex(index));
                }
            }
        }
    }
    actions
}

const ICON_SIZE: u32 = 88;

/// The tray glyph: a solid database cylinder silhouette with a single
/// lid arc cut out near the top. Geometry is defined in an 88x88
/// design space; as a tray icon it is rendered at 4x the ~22pt
/// menu-bar size so the downscaled result stays crisp, and macOS
/// treats it as a template image tinted for light/dark menu bars.
fn icon_rgba() -> Vec<u8> {
    render_icon(ICON_SIZE, (0, 0, 0))
}

/// In-memory GPUI image of the glyph (shown enlarged in the About
/// dialog), inked in the given color instead of template black.
pub(crate) fn icon_image(size: u32, rgb: (u8, u8, u8)) -> Option<Arc<Image>> {
    let png = png_bytes(render_icon(size, rgb), size)?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

/// PNG-encodes raw RGBA pixels (shared by the About-dialog image and
/// the macOS menu-item images).
fn png_bytes(rgba: Vec<u8>, size: u32) -> Option<Vec<u8>> {
    use std::io::Cursor;
    let buffer = image::RgbaImage::from_raw(size, size, rgba)?;
    let mut png = Cursor::new(Vec::new());
    buffer.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

/// Renders the glyph at any square size in the given ink color:
/// design-space shape test (4x4 supersampling) with the computed
/// coverage as alpha.
fn render_icon(size: u32, rgb: (u8, u8, u8)) -> Vec<u8> {
    let (cx, rx) = (44., 26.);
    let (top, bottom, ry) = (24., 62., 11.);
    let inside = |x: f32, y: f32| {
        let dx = (x - cx) / rx;
        if (top..=bottom).contains(&y) {
            dx.abs() <= 1.
        } else {
            let cy = if y < top { top } else { bottom };
            let dy = (y - cy) / ry;
            dx * dx + dy * dy <= 1.
        }
    };
    // The lid: the lower arc of the top ellipse as one curved cut,
    // dipping in the middle like the front rim of a cylinder.
    let lid_cy = top + 2.;
    let glyph = |x: f32, y: f32| {
        if !inside(x, y) {
            return false;
        }
        let dx = (x - cx) / rx;
        let dy = (y - lid_cy) / ry;
        let e = dx * dx + dy * dy;
        !((0.60..=1.0).contains(&e) && y >= lid_cy)
    };
    let scale = size as f32 / ICON_SIZE as f32;
    rasterize(size, rgb, |x, y| glyph(x / scale, y / scale))
}

/// Square @2x raster the glyphs are drawn into, before they are
/// shifted to sit against the menu title.
const MENU_GLYPH_PX: u32 = 36;
/// Packed menu bitmap (@2x): 14×18pt. Narrower than the old 18pt
/// square so the glyph is next to the title; height stays on the
/// menu-icon cap.
const MENU_ICON_W: u32 = 28;
const MENU_ICON_H: u32 = 36;

/// Table-grid glyph for the Show menu item (the "B" candidate from
/// the tray-glyph comparison; the tray icon itself keeps the "A"
/// database cylinder): a rounded-square silhouette in the 88pt
/// design space with a header band and a two-column split cut out.
fn table_icon_rgba() -> Vec<u8> {
    let scale = MENU_GLYPH_PX as f32 / ICON_SIZE as f32;
    pack_against_title(&rasterize(MENU_GLYPH_PX, (0, 0, 0), |px, py| {
        let (x, y) = (px / scale, py / scale);
        // Rounded rect x 18..70, y 20..68, radius 8: distance to the
        // core rect (shrunk by the radius) must stay within it.
        let (qx, qy) = (x.clamp(26., 62.), y.clamp(28., 60.));
        let inside = (x - qx) * (x - qx) + (y - qy) * (y - qy) <= 64.;
        // Cut the header band full-width and the column divider
        // below it.
        let cut = (33.0..37.0).contains(&y) || ((42.0..46.0).contains(&x) && y >= 37.0);
        inside && !cut
    }))
}

/// Filled dot shown next to the tray menu's active connection.
fn dot_icon_rgba() -> Vec<u8> {
    let (cx, cy, r) = (18., 18., 5.);
    pack_against_title(&rasterize(MENU_GLYPH_PX, (0, 0, 0), |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        dx * dx + dy * dy <= r * r
    }))
}

/// Check mark shown next to the active database in a connection submenu.
fn check_icon_rgba() -> Vec<u8> {
    // Distance from a point to a segment, for stroking the two legs.
    let segment = |x: f32, y: f32, a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        let (px, py) = (a.0 + t * dx - x, a.1 + t * dy - y);
        (px * px + py * py).sqrt()
    };
    pack_against_title(&rasterize(MENU_GLYPH_PX, (0, 0, 0), |x, y| {
        segment(x, y, (8., 19.5), (16., 27.5)) <= 1.5
            || segment(x, y, (16., 27.5), (28., 11.)) <= 1.5
    }))
}

/// Fully transparent menu-item icon: reserves the same slot as the
/// selection mark so titles in that menu stay aligned.
fn blank_icon_rgba() -> Vec<u8> {
    vec![0; (MENU_ICON_W * MENU_ICON_H * 4) as usize]
}

/// Power symbol for the Quit menu item: a ring with a gap at the top
/// plus the stem through it, stroked via distance tests.
fn power_icon_rgba() -> Vec<u8> {
    let (cx, cy, r, half) = (18., 19., 9.5, 1.2);
    pack_against_title(&rasterize(MENU_GLYPH_PX, (0, 0, 0), |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let dist = (dx * dx + dy * dy).sqrt();
        // Ring, leaving a ±35° gap at the top for the stem.
        let angle_from_top = dx.atan2(-dy).abs();
        let ring = (dist - r).abs() <= half && angle_from_top > 0.61;
        let stem = (x - cx).abs() <= half && (6.0..=17.5).contains(&y);
        ring || stem
    }))
}

/// Moves a square glyph raster so its ink sits on the right edge of
/// the narrower menu-icon slot, next to the item title.
fn pack_against_title(src: &[u8]) -> Vec<u8> {
    let size = MENU_GLYPH_PX as usize;
    let width = MENU_ICON_W as usize;
    let height = MENU_ICON_H as usize;
    let mut dst = vec![0u8; width * height * 4];
    let mut max_x = 0usize;
    let mut any = false;
    for y in 0..size {
        for x in 0..size {
            if src[(y * size + x) * 4 + 3] > 0 {
                any = true;
                max_x = max_x.max(x);
            }
        }
    }
    if !any {
        return dst;
    }
    // One pixel of clear space so the ink is not clipped by the image edge.
    let target_right = width.saturating_sub(2);
    let dx = target_right as isize - max_x as isize;
    for y in 0..size.min(height) {
        for x in 0..size {
            let nx = x as isize + dx;
            if nx < 0 || nx >= width as isize {
                continue;
            }
            let si = (y * size + x) * 4;
            if src[si + 3] == 0 {
                continue;
            }
            let di = (y * width + nx as usize) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    dst
}

/// Shared 4x4-supersampling rasterizer: design-space shape test with
/// the computed coverage as alpha in the given ink color.
fn rasterize(size: u32, rgb: (u8, u8, u8), glyph: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    const OFFSETS: [f32; 4] = [0.125, 0.375, 0.625, 0.875];
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut hits = 0;
            for sy in OFFSETS {
                for sx in OFFSETS {
                    if glyph(x as f32 + sx, y as f32 + sy) {
                        hits += 1;
                    }
                }
            }
            rgba.extend_from_slice(&[rgb.0, rgb.1, rgb.2, (hits * 255 / 16) as u8]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::{
        blank_icon_rgba, check_icon_rgba, conn_index, db_pick, dot_icon_rgba, power_icon_rgba,
        table_icon_rgba, MENU_ICON_H, MENU_ICON_W,
    };

    #[test]
    fn parses_connection_indices() {
        assert_eq!(conn_index("tray-conn-0"), Some(0));
        assert_eq!(conn_index("tray-conn-12"), Some(12));
    }

    #[test]
    fn check_glyph_has_ink_and_blank_is_clear() {
        assert!(check_icon_rgba().chunks_exact(4).any(|pixel| pixel[3] > 0));
        assert!(dot_icon_rgba().chunks_exact(4).any(|pixel| pixel[3] > 0));
        assert!(blank_icon_rgba().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn glyphs_sit_against_the_title() {
        for icon in [
            dot_icon_rgba(),
            check_icon_rgba(),
            table_icon_rgba(),
            power_icon_rgba(),
        ] {
            let mut min_x = MENU_ICON_W;
            let mut max_x = 0;
            for y in 0..MENU_ICON_H {
                for x in 0..MENU_ICON_W {
                    let alpha = icon[((y * MENU_ICON_W + x) * 4 + 3) as usize];
                    if alpha > 0 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            assert!(max_x + 2 >= MENU_ICON_W, "glyph stops at x={max_x}");
            assert!(min_x > 0, "glyph is clipped at the left edge");
        }
    }

    #[test]
    fn rejects_placeholder_and_foreign_ids() {
        assert_eq!(conn_index("tray-conn-empty"), None);
        assert_eq!(conn_index("tray-show-window"), None);
        assert_eq!(conn_index("tray-conn-"), None);
        assert_eq!(conn_index("tray-conn--1"), None);
        assert_eq!(db_pick("tray-db-empty-0"), None);
        assert_eq!(db_pick("tray-db-none-1"), None);
        assert_eq!(db_pick("tray-conn-0"), None);
    }

    #[test]
    fn parses_database_indices() {
        assert_eq!(db_pick("tray-db-0-0"), Some((0, 0)));
        assert_eq!(db_pick("tray-db-12-3"), Some((12, 3)));
    }
}
