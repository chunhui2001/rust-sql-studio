use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Escape, Input, InputEvent, InputState},
    list::ListItem,
    menu::{PopupMenu, PopupMenuItem},
    tree::{TreeEntry, TreeEvent, TreeItem, TreeState, tree},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};

use crate::db::{self, DatabaseSchema, TableColumn};
use crate::models::{ConnectionConfig, ConnectionTarget};
use crate::store::{self, LAST_CONNECTION_ID_SETTING, LAST_DATABASE_SETTING, Store};
use crate::ui::connection_dialog::ConnectionForm;
use crate::ui::dialog_center::DialogCentering;
use crate::ui::table_drag::{DraggedColumns, DraggedTable};
use crate::ui::table_list::match_ranges;
use crate::ui::{
    brand, card, card_title, copy_icon, dialog_title, key_icon, selectable_highlighted_text,
    selectable_text, unique_icon,
};

const CONNECTION_PREFIX: &str = "connection-";
/// Last id segment of a database's search row; the control character keeps it apart from table names.
const SEARCH_ROW: &str = "\u{1}search";
/// Last id segment of the row shown when the search matches no table.
const NO_MATCH_ROW: &str = "\u{1}no-match";
/// Placeholder under a table before columns are loaded (keeps the row expandable).
const COLS_PLACEHOLDER: &str = "\u{1}cols";
const COLS_LOADING: &str = "\u{1}loading";
const COLS_EMPTY: &str = "\u{1}empty";
const COLS_ERROR: &str = "\u{1}error";

/// Matches gpui-base Tree's key context so ⌘C applies while the object tree is focused.
pub const TREE_KEY_CONTEXT: &str = "Tree";

actions!(
    object_tree,
    [
        CopySelectedColumns,
        SelectAllColumns,
        ExtendColumnSelectionUp,
        ExtendColumnSelectionDown
    ]
);

enum ColumnState {
    Loading,
    Ready(Vec<TableColumn>),
    Failed(SharedString),
}

pub enum ObjectTreeEvent {
    Status(SharedString),
    OpenDatabase {
        config: ConnectionConfig,
        source: SharedString,
        database: SharedString,
        tables: Vec<SharedString>,
    },
    OpenTable {
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
    },
    /// 「表详情」 was chosen on a table.
    ShowTableDetail {
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
    },
    ShowTableStructure {
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
    },
    /// 「新建表」 was chosen on a database.
    CreateTable {
        config: ConnectionConfig,
        database: SharedString,
    },
    /// A table was dropped from the tree; the workspace closes any panel
    /// showing it.
    TableDropped {
        source: SharedString,
        database: SharedString,
        table: SharedString,
    },
    /// A database's table list was reloaded.
    TablesRefreshed {
        source: SharedString,
        database: SharedString,
        tables: Vec<SharedString>,
    },
    /// The clicked database, or `None` once it disappears from the tree.
    DatabaseSelected(Option<SelectedDatabase>),
    /// A connection finished loading, including its available databases.
    ConnectionReady {
        name: SharedString,
        databases: Vec<String>,
    },
    ConnectionsChanged(Vec<String>),
    ConnectionDatabasesChanged {
        name: SharedString,
        databases: Vec<String>,
    },
}

#[derive(Clone)]
pub struct SelectedDatabase {
    pub database: SharedString,
    pub config: ConnectionConfig,
}

enum ConnectionState {
    Disconnected,
    Connecting,
    Connected(Vec<DatabaseSchema>),
    Failed(SharedString),
}

struct SavedConnection {
    id: u64,
    /// Row id in the local store, once saved.
    store_id: Option<i64>,
    /// The password wasn't saved (or couldn't be read), so connecting must ask for it.
    needs_password: bool,
    config: ConnectionConfig,
    state: ConnectionState,
    task: Option<Task<()>>,
}

/// Data source panel: connection → databases → tables.
pub struct ObjectTree {
    tree: Entity<TreeState>,
    connections: Vec<SavedConnection>,
    next_id: u64,
    /// `None` when there is no usable data directory; connections then live in memory only.
    store: Option<Store>,
    _load_task: Option<Task<()>>,
    _restore_task: Option<Task<()>>,
    /// After connect finishes, select this database (`store_id`, name) if present.
    pending_restore: Option<(i64, String)>,
    /// Expansion by item id, kept across rebuilds. Roots default to expanded, others collapsed.
    expanded: HashMap<SharedString, bool>,
    /// Item id of the last clicked database.
    selected_database: Option<SharedString>,
    /// Tree row to keep selected across rebuilds (columns, tables, connections, …).
    tree_selection: Option<SharedString>,
    /// Open search boxes keyed by database id (filter tables) or table id (filter columns).
    searches: HashMap<SharedString, (Entity<InputState>, Subscription)>,
    /// Cached columns by table item id (`connection-N/database/table`).
    column_cache: HashMap<SharedString, ColumnState>,
    column_tasks: HashMap<SharedString, Task<()>>,
    /// Selected column item ids (`connection-N/database/table/column`).
    selected_columns: HashSet<SharedString>,
    /// Last non-Shift column click; Shift+click ranges from here.
    column_anchor: Option<SharedString>,
    _tree_subscription: Subscription,
}

impl EventEmitter<ObjectTreeEvent> for ObjectTree {}

impl ObjectTree {
    pub fn databases_for_connection(&self, name: &str) -> Vec<String> {
        self.connected_databases(name).unwrap_or_default()
    }

    /// Databases of a connected connection. `None` while it is disconnected
    /// or still connecting. `Some` (possibly empty) once the schema has loaded.
    pub fn connected_databases(&self, name: &str) -> Option<Vec<String>> {
        self.connections
            .iter()
            .find(|conn| conn.config.name == name)
            .and_then(|conn| match &conn.state {
                ConnectionState::Connected(schema) => Some(
                    schema
                        .iter()
                        .map(|database| database.name.clone())
                        .collect(),
                ),
                _ => None,
            })
    }

    /// Connects a selected connection unless it is already connected or connecting.
    pub fn activate_connection(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, needs_password)) = self
            .connections
            .iter()
            .find(|conn| conn.config.name == name)
            .map(|conn| (conn.id, conn.needs_password))
        else {
            return;
        };
        let root_id: SharedString = format!("{CONNECTION_PREFIX}{id}").into();
        self.expanded.insert(root_id.clone(), true);
        self.tree_selection = Some(root_id);
        self.selected_database = None;
        self.rebuild(cx);
        if !self
            .connections
            .iter()
            .any(|conn| conn.id == id && matches!(conn.state, ConnectionState::Connected(_)))
        {
            if needs_password {
                self.open_edit(id, window, cx);
            } else {
                self.connect(id, cx);
            }
        }
    }

    /// Selects a database from the named connected connection and reveals it in the tree.
    pub fn select_database(
        &mut self,
        connection_name: &str,
        database_name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.connections.iter().find(|conn| {
            conn.config.name == connection_name
                && matches!(
                    &conn.state,
                    ConnectionState::Connected(schema)
                        if schema.iter().any(|database| database.name == database_name)
                )
        }) else {
            return;
        };
        let id = conn.id;
        let config = conn.config.clone();
        let database: SharedString = database_name.to_string().into();
        let item_id: SharedString = format!("{CONNECTION_PREFIX}{id}/{database_name}").into();
        let store_id = conn.store_id;
        self.expanded
            .insert(format!("{CONNECTION_PREFIX}{id}").into(), true);
        self.selected_database = Some(item_id.clone());
        self.tree_selection = Some(item_id);
        self.rebuild(cx);
        self.persist_last_selection(store_id, database_name, cx);
        cx.emit(ObjectTreeEvent::DatabaseSelected(Some(SelectedDatabase {
            database,
            config,
        })));
    }

    /// The configuration of the connection named `name`, if it is connected.
    pub fn connected_config(&self, name: &str) -> Option<ConnectionConfig> {
        self.connections
            .iter()
            .find(|c| c.config.name == name && matches!(c.state, ConnectionState::Connected(_)))
            .map(|c| c.config.clone())
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscription = cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
            let (id, expanded) = match event {
                TreeEvent::Expanded(id) => (id, true),
                TreeEvent::Collapsed(id) => (id, false),
            };
            this.expanded.insert(id.clone(), expanded);
            // Saved connections start disconnected; opening one connects it.
            if expanded
                && let Some(conn_id) = root_connection_id(id)
                && this
                    .connections
                    .iter()
                    .any(|c| c.id == conn_id && matches!(c.state, ConnectionState::Disconnected))
            {
                this.connect(conn_id, cx);
            }
            if expanded && is_table_item_id(id) {
                this.ensure_columns_loaded(id.clone(), cx);
            }
            if !expanded && is_table_item_id(id) {
                this.clear_column_selection_under(id);
            }
        });
        let store = Store::default_location();
        let mut this = Self {
            tree,
            connections: Vec::new(),
            next_id: 0,
            store: store.as_ref().ok().cloned(),
            _load_task: None,
            _restore_task: None,
            pending_restore: None,
            expanded: HashMap::default(),
            selected_database: None,
            tree_selection: None,
            searches: HashMap::default(),
            column_cache: HashMap::default(),
            column_tasks: HashMap::default(),
            selected_columns: HashSet::default(),
            column_anchor: None,
            _tree_subscription: subscription,
        };
        match store {
            Ok(store) => this.load_saved(store, cx),
            Err(error) => cx.emit(ObjectTreeEvent::Status(
                format!("无法保存连接：{error}").into(),
            )),
        }
        this.rebuild(cx);
        this
    }

    /// Reads the saved connections in the background.
    fn load_saved(&mut self, store: Store, cx: &mut Context<Self>) {
        let load = cx.background_spawn(async move {
            let backup = store.open_or_reset().await?;
            let saved = store.list_connections().await?;
            let loaded = saved
                .into_iter()
                .map(|saved| {
                    let needs_password = matches!(
                        saved.config.target,
                        ConnectionTarget::Server {
                            save_password: false,
                            ..
                        }
                    );
                    (saved, needs_password)
                })
                .collect::<Vec<_>>();
            Ok::<_, String>((loaded, backup))
        });
        self._load_task = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            _ = this.update(cx, |this, cx| this.finish_load(result, cx));
        }));
    }

    fn finish_load(
        &mut self,
        result: Result<
            (
                Vec<(store::StoredConnection, bool)>,
                Option<std::path::PathBuf>,
            ),
            String,
        >,
        cx: &mut Context<Self>,
    ) {
        self._load_task = None;
        let (loaded, backup) = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                cx.emit(ObjectTreeEvent::Status(
                    format!("读取已保存的连接失败：{error}").into(),
                ));
                return;
            }
        };
        // Saved ones go first, ahead of any added while loading.
        let added = std::mem::take(&mut self.connections);
        for (saved, needs_password) in loaded {
            self.next_id += 1;
            let id = self.next_id;
            self.expanded
                .insert(format!("{CONNECTION_PREFIX}{id}").into(), false);
            self.connections.push(SavedConnection {
                id,
                store_id: Some(saved.id),
                needs_password,
                config: saved.config,
                state: ConnectionState::Disconnected,
                task: None,
            });
        }
        self.connections.extend(added);
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::ConnectionsChanged(
            self.connections
                .iter()
                .map(|conn| conn.config.name.clone())
                .collect(),
        ));
        if let Some(backup) = backup {
            cx.emit(ObjectTreeEvent::Status(
                format!("本地存储已损坏，已备份为 {} 并重新创建", backup.display()).into(),
            ));
        }
        self.schedule_restore_selection(cx);
    }

    /// Writes the last selected connection + database for the next launch.
    fn persist_last_selection(
        &self,
        store_id: Option<i64>,
        database: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let Some(store_id) = store_id else {
            return;
        };
        let database = database.to_string();
        self.persist(
            "记住上次选择",
            async move {
                store
                    .set_setting(LAST_CONNECTION_ID_SETTING, &store_id.to_string())
                    .await?;
                store.set_setting(LAST_DATABASE_SETTING, &database).await?;
                Ok(())
            },
            cx,
        );
    }

    fn persist_last_selection_for_item(
        &self,
        item_id: &str,
        database: &str,
        cx: &mut Context<Self>,
    ) {
        // Nested ids are `connection-N/database[/…]`; only the first segment is the root id.
        let Some(conn_id) = item_id.split('/').next().and_then(root_connection_id) else {
            return;
        };
        let store_id = self
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .and_then(|c| c.store_id);
        self.persist_last_selection(store_id, database, cx);
    }

    /// After saved connections load, reconnect the last selection if the password is stored.
    fn schedule_restore_selection(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let load = cx.background_spawn(async move {
            let store_id = store
                .setting(LAST_CONNECTION_ID_SETTING)
                .await
                .ok()
                .flatten()?
                .parse::<i64>()
                .ok()?;
            let database = store.setting(LAST_DATABASE_SETTING).await.ok().flatten()?;
            if database.is_empty() {
                return None;
            }
            Some((store_id, database))
        });
        self._restore_task = Some(cx.spawn(async move |this, cx| {
            let Some((store_id, database)) = load.await else {
                return;
            };
            _ = this.update(cx, |this, cx| {
                this.begin_restore_selection(store_id, database, cx);
            });
        }));
    }

    fn begin_restore_selection(&mut self, store_id: i64, database: String, cx: &mut Context<Self>) {
        let Some(conn) = self
            .connections
            .iter()
            .find(|c| c.store_id == Some(store_id))
        else {
            return;
        };
        if conn.needs_password {
            return;
        }
        let id = conn.id;
        let name = conn.config.name.clone();
        let already_connected = matches!(
            &conn.state,
            ConnectionState::Connected(schema)
                if schema.iter().any(|db| db.name == database)
        );
        self.pending_restore = Some((store_id, database.clone()));
        self.expanded
            .insert(format!("{CONNECTION_PREFIX}{id}").into(), true);
        if already_connected {
            self.pending_restore = None;
            self.select_database(&name, &database, cx);
            return;
        }
        if matches!(conn.state, ConnectionState::Connecting) {
            self.rebuild(cx);
            return;
        }
        self.connect(id, cx);
    }

    /// Runs a store write in the background, reporting a failure in the status bar.
    fn persist(
        &self,
        action: &'static str,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_spawn(work);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                _ = this.update(cx, |_, cx| {
                    cx.emit(ObjectTreeEvent::Status(
                        format!("{action}失败：{error}").into(),
                    ))
                });
            }
        })
        .detach();
    }

    fn is_expanded(&self, id: &str, root: bool) -> bool {
        self.expanded.get(id).copied().unwrap_or(root)
    }

    /// Database rows: a single click toggles them and selects the database.
    fn on_database_mouse_down(
        &mut self,
        ix: usize,
        item: &TreeItem,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        // Only the first click of a double click toggles, so it doesn't flip back.
        let target = (click_count == 1).then(|| !self.is_expanded(&item.id, false));
        if self.selected_database.as_ref() != Some(&item.id)
            && let Some(config) = self.config_of(&item.id)
        {
            self.selected_database = Some(item.id.clone());
            self.persist_last_selection_for_item(&item.id, item.label.as_ref(), cx);
            cx.emit(ObjectTreeEvent::DatabaseSelected(Some(SelectedDatabase {
                database: item.label.clone(),
                config,
            })));
        }
        if let Some(target) = target {
            self.expanded.insert(item.id.clone(), target);
            self.rebuild(cx);
        }
        self.tree_selection = Some(item.id.clone());
        self.tree.update(cx, |tree, cx| {
            let ix = tree.index_of(&item.id).unwrap_or(ix);
            tree.set_selected_index(Some(ix), cx);
        });
    }

    /// Table rows: a single click selects the table; a double click opens it.
    /// Expansion is only via the chevron.
    fn on_table_mouse_down(
        &mut self,
        ix: usize,
        item: &TreeItem,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        self.tree_selection = Some(item.id.clone());
        self.tree.update(cx, |tree, cx| {
            let ix = tree.index_of(&item.id).unwrap_or(ix);
            tree.set_selected_index(Some(ix), cx);
        });
        if click_count == 2 {
            self.open_table(item, cx);
        }
    }

    /// Opens a filter for the node's children, or closes it.
    ///
    /// `node_id` is a database id (filter tables) or a table id (filter columns).
    fn toggle_search(
        &mut self,
        node_id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.searches.remove(&node_id).is_none() {
            let for_columns = is_table_item_id(&node_id);
            let placeholder = if for_columns {
                "搜索列…"
            } else {
                "按关键字过滤表"
            };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.prune_selected_columns_to_filter(cx);
                    this.rebuild(cx);
                }
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            self.searches.insert(node_id.clone(), (input, subscription));
            self.expanded.insert(node_id.clone(), true);
            if for_columns {
                self.ensure_columns_loaded(node_id, cx);
            }
        }
        self.rebuild(cx);
    }

    fn close_search(&mut self, node_id: &str, cx: &mut Context<Self>) {
        if self.searches.remove(node_id).is_some() {
            self.rebuild(cx);
        }
    }

    /// Closes the filter whose input currently has focus. Returns whether one was closed.
    fn close_focused_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = self.searches.iter().find_map(|(id, (input, _))| {
            let handle = input.read(cx).focus_handle(cx);
            (handle.is_focused(window) || handle.contains_focused(window, cx)).then(|| id.clone())
        });
        if let Some(id) = focused {
            self.close_search(&id, cx);
            true
        } else {
            false
        }
    }

    /// The lowercased filter typed for the node, if its search box is open.
    fn search_keyword(&self, node_id: &str, cx: &App) -> Option<String> {
        let (input, _) = self.searches.get(node_id)?;
        Some(input.read(cx).value().trim().to_lowercase())
    }

    /// Whether a column row is visible under its table's open column filter (if any).
    fn column_passes_table_filter(&self, column_id: &str, cx: &App) -> bool {
        let Some((table_id, name)) = column_id.rsplit_once('/') else {
            return true;
        };
        match self.search_keyword(table_id, cx) {
            None => true,
            Some(k) if k.is_empty() => true,
            Some(k) => !match_ranges(name, &k).is_empty(),
        }
    }

    /// Drops selected columns that the current table filters hide.
    fn prune_selected_columns_to_filter(&mut self, cx: &App) {
        let keep: HashSet<SharedString> = self
            .selected_columns
            .iter()
            .filter(|id| self.column_passes_table_filter(id, cx))
            .cloned()
            .collect();
        self.selected_columns = keep;
        if let Some(anchor) = &self.column_anchor
            && !self.selected_columns.contains(anchor)
        {
            self.column_anchor = self.selected_columns.iter().next().cloned();
        }
    }

    fn config_of(&self, item_id: &str) -> Option<ConnectionConfig> {
        let root = item_id.split('/').next()?;
        let id = root.strip_prefix(CONNECTION_PREFIX)?.parse::<u64>().ok()?;
        self.connections
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.config.clone())
    }

    /// Connection, database and table of a table node, whose id is `<root id>/<database>/<table>`.
    fn table_of(&self, item: &TreeItem) -> Option<(ConnectionConfig, SharedString, SharedString)> {
        let mut parts = item.id.splitn(3, '/');
        let (_, database) = (parts.next()?, parts.next()?);
        let config = self.config_of(&item.id)?;
        Some((config, database.to_string().into(), item.label.clone()))
    }

    fn clear_columns_for_connection(&mut self, id: u64) {
        let prefix = format!("{CONNECTION_PREFIX}{id}/");
        self.column_cache.retain(|k, _| !k.starts_with(&prefix));
        self.column_tasks.retain(|k, _| !k.starts_with(&prefix));
        self.clear_column_selection_under(&format!("{CONNECTION_PREFIX}{id}"));
    }

    /// Drops selected column rows whose id is under `prefix` (`connection-N` or a table id).
    fn clear_column_selection_under(&mut self, prefix: &str) {
        let with_slash = format!("{prefix}/");
        self.selected_columns
            .retain(|id| !id.starts_with(&with_slash));
        if self
            .column_anchor
            .as_ref()
            .is_some_and(|a| a.starts_with(&with_slash))
        {
            self.column_anchor = None;
        }
    }

    /// Click a Ready column row: plain = one; Shift = range; secondary (⌘/Ctrl) = toggle.
    fn on_column_click(
        &mut self,
        column_id: SharedString,
        shift: bool,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((table_id, _)) = column_id.rsplit_once('/') else {
            return;
        };
        let table_id: SharedString = table_id.to_string().into();

        let select_one = |this: &mut Self, id: SharedString| {
            this.selected_columns.clear();
            this.selected_columns.insert(id.clone());
            this.column_anchor = Some(id);
        };

        if shift {
            let keyword = self.search_keyword(&table_id, cx);
            if let Some(ColumnState::Ready(cols)) = self.column_cache.get(&table_id) {
                let ids = visible_column_ids(&table_id, cols, keyword.as_deref());
                let Some(cur_ix) = ids.iter().position(|id| id == &column_id) else {
                    return;
                };
                let Some(anchor_ix) = self
                    .column_anchor
                    .as_ref()
                    .filter(|a| a.starts_with(&format!("{table_id}/")))
                    .and_then(|a| ids.iter().position(|id| id == a))
                else {
                    select_one(self, column_id);
                    self.sync_tree_column_selection(window, cx);
                    cx.notify();
                    return;
                };
                let (lo, hi) = if anchor_ix <= cur_ix {
                    (anchor_ix, cur_ix)
                } else {
                    (cur_ix, anchor_ix)
                };
                self.selected_columns.clear();
                self.selected_columns.extend(ids[lo..=hi].iter().cloned());
            } else {
                select_one(self, column_id);
            }
        } else if secondary {
            if self.selected_columns.contains(&column_id) {
                self.selected_columns.remove(&column_id);
                if self.column_anchor.as_ref() == Some(&column_id) {
                    self.column_anchor = self.selected_columns.iter().next().cloned();
                }
            } else {
                self.selected_columns.insert(column_id.clone());
                self.column_anchor = Some(column_id);
            }
        } else {
            select_one(self, column_id);
        }
        self.sync_tree_column_selection(window, cx);
        cx.notify();
    }

    /// Aligns Tree's single selected_ix with column multi-select (anchor, or clear).
    fn sync_tree_column_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self
            .column_anchor
            .clone()
            .or_else(|| self.selected_columns.iter().next().cloned());
        match id {
            Some(id) => self.select_tree_item(id, window, cx),
            None => {
                self.tree_selection = None;
                self.tree.update(cx, |tree, cx| {
                    tree.focus(window, cx);
                    tree.set_selected_index(None, cx);
                });
            }
        }
    }

    /// Remembers and applies Tree selection so rebuilds do not steal focus.
    fn select_tree_item(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_selection = Some(id.clone());
        self.tree.update(cx, |tree, cx| {
            tree.focus(window, cx);
            if let Some(ix) = tree.index_of(&id) {
                tree.set_selected_index(Some(ix), cx);
            }
        });
    }

    /// After ↑/↓, mirror Tree focus into column multi-select (single column or clear).
    fn sync_column_selection_from_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        match focused.filter(|id| is_column_item_id(id)) {
            Some(id) => {
                self.selected_columns.clear();
                self.selected_columns.insert(id.clone());
                self.column_anchor = Some(id.clone());
                self.select_tree_item(id, window, cx);
                cx.notify();
            }
            None => {
                if !self.selected_columns.is_empty() || self.column_anchor.is_some() {
                    self.selected_columns.clear();
                    self.column_anchor = None;
                    cx.notify();
                }
            }
        }
    }

    /// Shift+↑/↓: keep `column_anchor`, move the active end by `delta`, select the range.
    fn extend_column_selection(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table_id) = self.current_table_id_for_columns(cx) else {
            return;
        };
        let keyword = self.search_keyword(&table_id, cx);
        let Some(ColumnState::Ready(cols)) = self.column_cache.get(&table_id) else {
            return;
        };
        let ids = visible_column_ids(&table_id, cols, keyword.as_deref());
        if ids.is_empty() {
            return;
        }

        // Ensure we have a selection to extend from (tree focus on a column is enough).
        if self.selected_columns.is_empty() {
            let focus = self
                .tree_selection
                .clone()
                .filter(|id| ids.iter().any(|c| c == id))
                .or_else(|| {
                    self.tree
                        .read(cx)
                        .selected_item()
                        .map(|item| item.id.clone())
                        .filter(|id| ids.iter().any(|c| c == id))
                });
            let Some(id) = focus else {
                return;
            };
            self.selected_columns.insert(id.clone());
            self.column_anchor = Some(id);
        }

        let anchor = self
            .column_anchor
            .clone()
            .filter(|a| ids.iter().any(|c| c == a))
            .or_else(|| {
                self.selected_columns
                    .iter()
                    .find(|id| ids.iter().any(|c| c == *id))
                    .cloned()
            })
            .or_else(|| ids.first().cloned());
        let Some(anchor) = anchor else {
            return;
        };
        if self.column_anchor.as_ref() != Some(&anchor) {
            self.column_anchor = Some(anchor.clone());
        }

        let head = self
            .tree_selection
            .clone()
            .filter(|id| ids.iter().any(|c| c == id))
            .or_else(|| {
                // Farthest selected from anchor in the movement direction.
                let anchor_ix = ids.iter().position(|id| id == &anchor)?;
                let selected_ixs: Vec<usize> = ids
                    .iter()
                    .enumerate()
                    .filter(|(_, id)| self.selected_columns.contains(*id))
                    .map(|(ix, _)| ix)
                    .collect();
                if delta < 0 {
                    selected_ixs.into_iter().min().map(|ix| ids[ix].clone())
                } else {
                    selected_ixs.into_iter().max().map(|ix| ids[ix].clone())
                }
                .or_else(|| Some(ids[anchor_ix].clone()))
            })
            .unwrap_or_else(|| anchor.clone());

        let Some(head_ix) = ids.iter().position(|id| id == &head) else {
            return;
        };
        let Some(anchor_ix) = ids.iter().position(|id| id == &anchor) else {
            return;
        };
        let new_ix = (head_ix as isize + delta).clamp(0, (ids.len() - 1) as isize) as usize;
        let new_head = ids[new_ix].clone();
        let (lo, hi) = if anchor_ix <= new_ix {
            (anchor_ix, new_ix)
        } else {
            (new_ix, anchor_ix)
        };
        self.selected_columns.clear();
        self.selected_columns.extend(ids[lo..=hi].iter().cloned());
        self.select_tree_item(new_head, window, cx);
        cx.notify();
    }

    /// Table id for column ops: anchor → any selected column → tree selection (table or column).
    fn current_table_id_for_columns(&self, cx: &App) -> Option<SharedString> {
        if let Some(anchor) = &self.column_anchor
            && let Some((table, _)) = anchor.rsplit_once('/')
        {
            return Some(table.to_string().into());
        }
        if let Some(id) = self.selected_columns.iter().next()
            && let Some((table, _)) = id.rsplit_once('/')
        {
            return Some(table.to_string().into());
        }
        let selected = self.tree.read(cx).selected_item()?.id.clone();
        if is_table_item_id(&selected) {
            return Some(selected);
        }
        // Column id: `connection-N/database/table/column`
        let mut parts = selected.split('/');
        if matches!(
            (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(_), Some(_), Some(_), Some(leaf), None) if !leaf.starts_with('\u{1}')
        ) {
            if let Some((table, _)) = selected.rsplit_once('/') {
                return Some(table.to_string().into());
            }
        }
        None
    }

    /// Table to collapse on ← when a column (multi)selection is active.
    fn table_id_for_column_left(&self, cx: &App) -> Option<SharedString> {
        if !self.selected_columns.is_empty() {
            return self.current_table_id_for_columns(cx);
        }
        let selected = self.tree.read(cx).selected_item()?.id.clone();
        if is_column_item_id(&selected) {
            return selected
                .rsplit_once('/')
                .map(|(table, _)| table.to_string().into());
        }
        None
    }

    /// Clears column selection, collapses the table, and selects that table row.
    fn collapse_columns_to_table(
        &mut self,
        table_id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_column_selection_under(&table_id);
        self.set_node_expanded(table_id, false, window, cx);
    }

    fn selected_expanded_folder_id(&self, cx: &App) -> Option<SharedString> {
        let entry = self.tree.read(cx).selected_entry()?;
        if !entry.is_folder() {
            return None;
        }
        let id = entry.item().id.clone();
        self.is_expanded(&id, entry.is_root()).then_some(id)
    }

    fn selected_collapsed_folder_id(&self, cx: &App) -> Option<SharedString> {
        let entry = self.tree.read(cx).selected_entry()?;
        if !entry.is_folder() {
            return None;
        }
        let id = entry.item().id.clone();
        (!self.is_expanded(&id, entry.is_root())).then_some(id)
    }

    /// Expands or collapses a node via `expanded` + rebuild, with connect/column side effects.
    fn set_node_expanded(
        &mut self,
        id: SharedString,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_root = root_connection_id(&id).is_some() && !id.contains('/');
        if self.is_expanded(&id, is_root) != expanded {
            self.expanded.insert(id.clone(), expanded);
            if !expanded && is_table_item_id(&id) {
                self.clear_column_selection_under(&id);
            }
            // Keep this row selected across rebuild / async column load / connect.
            self.tree_selection = Some(id.clone());
            if expanded && is_database_item_id(&id) {
                if let Some(config) = self.config_of(&id) {
                    let label: Option<SharedString> =
                        id.rsplit_once('/').map(|(_, n)| n.to_string().into());
                    if let Some(database) = label {
                        self.selected_database = Some(id.clone());
                        self.persist_last_selection_for_item(&id, database.as_ref(), cx);
                        cx.emit(ObjectTreeEvent::DatabaseSelected(Some(SelectedDatabase {
                            database,
                            config,
                        })));
                    }
                }
            }
            self.rebuild(cx);
            if expanded {
                if let Some(conn_id) = root_connection_id(&id)
                    && self.connections.iter().any(|c| {
                        c.id == conn_id && matches!(c.state, ConnectionState::Disconnected)
                    })
                {
                    self.connect(conn_id, cx);
                }
                if is_table_item_id(&id) {
                    self.ensure_columns_loaded(id.clone(), cx);
                }
            }
        }
        self.select_tree_item(id, window, cx);
    }

    /// Selects every Ready column under the current table (honours an open column filter).
    fn select_all_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table_id) = self.current_table_id_for_columns(cx) else {
            return;
        };
        let keyword = self.search_keyword(&table_id, cx);
        let Some(ColumnState::Ready(cols)) = self.column_cache.get(&table_id) else {
            return;
        };
        let ids = visible_column_ids(&table_id, cols, keyword.as_deref());
        if ids.is_empty() {
            return;
        }
        self.selected_columns.clear();
        self.selected_columns.extend(ids.iter().cloned());
        self.column_anchor = ids.first().cloned();
        self.sync_tree_column_selection(window, cx);
        cx.notify();
    }

    /// On drag start: keep multi-select if `column_id` is already selected; otherwise
    /// clear and select only this column so the row highlights while dragging.
    fn prepare_column_drag(
        &mut self,
        column_id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_columns.contains(&column_id) {
            return;
        }
        self.selected_columns.clear();
        self.selected_columns.insert(column_id.clone());
        self.column_anchor = Some(column_id);
        self.sync_tree_column_selection(window, cx);
        cx.notify();
    }

    /// Copies selected column names (table order when possible); no-op if none selected.
    fn copy_selected_columns(&mut self, cx: &mut Context<Self>) {
        if self.selected_columns.is_empty() {
            return;
        }
        let names = self.selected_column_names(cx);
        if names.is_empty() {
            return;
        }
        let text = if names.len() == 1 {
            names[0].clone()
        } else {
            names.join(",\n")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let status = if names.len() == 1 {
            format!("已复制列名 {}", names[0])
        } else {
            format!("已复制 {} 个列名", names.len())
        };
        cx.emit(ObjectTreeEvent::Status(status.into()));
    }

    /// Column labels for the current selection, in table order when they share one Ready table.
    ///
    /// Omits columns hidden by an open table column filter.
    fn selected_column_names(&self, cx: &App) -> Vec<String> {
        let mut table_ids: HashSet<&str> = HashSet::new();
        for id in &self.selected_columns {
            if let Some((table, _)) = id.rsplit_once('/') {
                table_ids.insert(table);
            }
        }
        if table_ids.len() == 1 {
            let table_id = *table_ids.iter().next().unwrap();
            let keyword = self.search_keyword(table_id, cx);
            if let Some(ColumnState::Ready(cols)) = self.column_cache.get(table_id) {
                return cols
                    .iter()
                    .filter(|c| {
                        let id: SharedString = format!("{table_id}/{}", c.name).into();
                        self.selected_columns.contains(&id)
                            && column_name_visible(&c.name, keyword.as_deref())
                    })
                    .map(|c| c.name.clone())
                    .collect();
            }
        }
        let mut names: Vec<String> = self
            .selected_columns
            .iter()
            .filter(|id| self.column_passes_table_filter(id, cx))
            .filter_map(|id| id.rsplit_once('/').map(|(_, name)| name.to_string()))
            .collect();
        names.sort();
        names
    }

    /// Lazily loads columns the first time a table node is expanded.
    fn ensure_columns_loaded(&mut self, table_id: SharedString, cx: &mut Context<Self>) {
        if matches!(
            self.column_cache.get(&table_id),
            Some(ColumnState::Ready(_) | ColumnState::Loading)
        ) {
            return;
        }
        self.load_columns(table_id, false, cx);
    }

    /// Discards cached column metadata and reloads it from the database.
    fn refresh_table_columns(&mut self, table_id: SharedString, cx: &mut Context<Self>) {
        let Some((_, database, table)) = self.table_parts(&table_id) else {
            return;
        };
        self.column_tasks.remove(&table_id);
        self.column_cache.remove(&table_id);
        self.clear_column_selection_under(&table_id);
        cx.emit(ObjectTreeEvent::Status(
            format!("正在刷新 {database}.{table} 的字段结构…").into(),
        ));
        self.load_columns(table_id, true, cx);
    }

    fn load_columns(&mut self, table_id: SharedString, refreshing: bool, cx: &mut Context<Self>) {
        let Some(config) = self.config_of(&table_id) else {
            return;
        };
        let Some((_, database, table)) = self.table_parts(&table_id) else {
            return;
        };
        let (database, table) = (database.to_string(), table.to_string());
        self.column_cache
            .insert(table_id.clone(), ColumnState::Loading);
        self.rebuild(cx);

        let load = cx.background_spawn(db::table_columns(config, database.clone(), table.clone()));
        let task_id = table_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = load.await;
            _ = this.update(cx, |this, cx| {
                this.column_tasks.remove(&task_id);
                match result {
                    Ok(cols) => {
                        if refreshing {
                            cx.emit(ObjectTreeEvent::Status(
                                format!(
                                    "已刷新 {}.{} 的字段结构 · {} 列",
                                    database,
                                    table,
                                    cols.len()
                                )
                                .into(),
                            ));
                        }
                        this.column_cache.insert(task_id, ColumnState::Ready(cols));
                    }
                    Err(error) => {
                        if refreshing {
                            cx.emit(ObjectTreeEvent::Status(
                                format!("刷新 {database}.{table} 的字段结构失败：{error}").into(),
                            ));
                        }
                        this.column_cache
                            .insert(task_id, ColumnState::Failed(error.into()));
                    }
                }
                this.rebuild(cx);
            });
        });
        self.column_tasks.insert(table_id, task);
    }

    fn table_parts<'a>(&self, table_id: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
        let mut parts = table_id.splitn(3, '/');
        let (Some(connection), Some(database), Some(table)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        Some((connection, database, table))
    }

    fn open_table(&self, item: &TreeItem, cx: &mut Context<Self>) {
        if let Some((config, database, table)) = self.table_of(item) {
            cx.emit(ObjectTreeEvent::OpenTable {
                config,
                database,
                table,
            });
        }
    }

    fn show_table_detail(&self, item: &TreeItem, cx: &mut Context<Self>) {
        if let Some((config, database, table)) = self.table_of(item) {
            cx.emit(ObjectTreeEvent::ShowTableDetail {
                config,
                database,
                table,
            });
        }
    }

    fn show_table_structure(&self, item: &TreeItem, cx: &mut Context<Self>) {
        if let Some((config, database, table)) = self.table_of(item) {
            cx.emit(ObjectTreeEvent::ShowTableStructure {
                config,
                database,
                table,
            });
        }
    }

    fn create_table(&self, item: &TreeItem, cx: &mut Context<Self>) {
        if let Some(config) = self.config_of(&item.id) {
            cx.emit(ObjectTreeEvent::CreateTable {
                config,
                database: item.label.clone(),
            });
        }
    }

    /// Asks for confirmation before dropping a table (same dialog shape
    /// as 删除连接）.
    fn confirm_drop_table(&self, item: &TreeItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some((config, database, table)) = self.table_of(item) else {
            return;
        };
        let Some(conn_id) = item.id.split('/').next().and_then(root_connection_id) else {
            return;
        };
        let message = format!(
            "确定删除表「{database}.{table}」吗？表中的全部数据将一并删除，此操作不可撤销。"
        );
        let this = cx.entity().downgrade();
        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let this = this.clone();
            let (config, database, table) = (config.clone(), database.clone(), table.clone());
            dialog
                .pt_0()
                .overflow_hidden()
                .title(centering.title(dialog_title("删除表", cx)))
                .w(px(420.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(selectable_text("drop-table-message", &message).text_sm())
                .footer(
                    h_flex()
                        .relative()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(centering.footer_probe())
                        .child(
                            Button::new("cancel")
                                .outline()
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("delete").danger().label("删除").on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                _ = this.update(cx, |this, cx| {
                                    this.drop_table(
                                        conn_id,
                                        config.clone(),
                                        database.clone(),
                                        table.clone(),
                                        cx,
                                    )
                                });
                            },
                        )),
                )
        });
    }

    /// Drops the table and refreshes its database's table list; failures
    /// are reported on the status bar and leave the tree untouched.
    fn drop_table(
        &self,
        conn_id: u64,
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        cx: &mut Context<Self>,
    ) {
        let drop_sql = format!(
            "DROP TABLE {}",
            crate::sql::templates::qualified_table(config.kind, &database, &table)
        );
        let source: SharedString = config.name.clone().into();
        let run = cx.background_spawn(db::run_statements(
            config.clone(),
            Some(database.to_string()),
            vec![drop_sql],
        ));
        cx.spawn(async move |this, cx| {
            let result = run.await;
            _ = this.update(cx, |this, cx| match result {
                Ok(_) => {
                    cx.emit(ObjectTreeEvent::TableDropped {
                        source: source.clone(),
                        database: database.clone(),
                        table: table.clone(),
                    });
                    this.refresh_tables_inner(conn_id, config.clone(), database, cx);
                }
                Err(error) => {
                    cx.emit(ObjectTreeEvent::Status(
                        format!("删除表「{table}」失败：{error}").into(),
                    ));
                }
            });
        })
        .detach();
    }

    /// Adds the connection, saves it and immediately connects to it.
    pub fn add_connection(&mut self, config: ConnectionConfig, cx: &mut Context<Self>) {
        self.next_id += 1;
        let id = self.next_id;
        self.connections.push(SavedConnection {
            id,
            store_id: None,
            needs_password: false,
            config: config.clone(),
            state: ConnectionState::Disconnected,
            task: None,
        });
        cx.emit(ObjectTreeEvent::ConnectionsChanged(
            self.connections
                .iter()
                .map(|conn| conn.config.name.clone())
                .collect(),
        ));
        self.connect(id, cx);

        let Some(store) = self.store.clone() else {
            return;
        };
        let insert = cx.background_spawn(async move { store.insert_connection(&config).await });
        cx.spawn(async move |this, cx| {
            let result = insert.await;
            _ = this.update(cx, |this, cx| {
                let store_id = match result {
                    Ok(store_id) => store_id,
                    Err(error) => {
                        cx.emit(ObjectTreeEvent::Status(
                            format!("保存连接失败：{error}").into(),
                        ));
                        return;
                    }
                };
                match this.connection_mut(id) {
                    Some(conn) => conn.store_id = Some(store_id),
                    // Removed before the save finished.
                    None => this.forget(store_id, cx),
                }
            });
        })
        .detach();
    }

    /// Deletes a saved connection.
    fn forget(&self, store_id: i64, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.persist(
            "删除已保存的连接",
            async move { store.delete_connection(store_id).await },
            cx,
        );
    }

    fn connection_mut(&mut self, id: u64) -> Option<&mut SavedConnection> {
        self.connections.iter_mut().find(|c| c.id == id)
    }

    fn connect(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(conn) = self.connection_mut(id) else {
            return;
        };
        if matches!(conn.state, ConnectionState::Connecting) {
            return;
        }
        let name = conn.config.name.clone();
        if conn.needs_password {
            cx.emit(ObjectTreeEvent::Status(
                format!("「{name}」没有保存密码，请右键选择「连接」输入密码").into(),
            ));
            return;
        }
        let load = cx.background_spawn(db::load_schema(conn.config.clone()));
        conn.state = ConnectionState::Connecting;
        conn.task = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            _ = this.update(cx, |this, cx| this.finish_connect(id, result, cx));
        }));
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::Status(
            format!("正在连接「{name}」…").into(),
        ));
    }

    fn finish_connect(
        &mut self,
        id: u64,
        result: Result<Vec<DatabaseSchema>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.connection_mut(id) else {
            return;
        };
        let connection_name = conn.config.name.clone();
        conn.task = None;
        let conn_store_id = conn.store_id;
        let store_id = conn_store_id.filter(|_| result.is_ok());
        let mut connected_databases: Option<Vec<String>> = None;
        let status = match result {
            Ok(schema) => {
                let status = format!("已连接「{}」 · {} 个数据库", conn.config.name, schema.len());
                connected_databases = Some(
                    schema
                        .iter()
                        .map(|database| database.name.clone())
                        .collect(),
                );
                conn.state = ConnectionState::Connected(schema);
                status
            }
            Err(error) => {
                let status = format!("连接「{}」失败：{error}", conn.config.name);
                conn.state = ConnectionState::Failed(error.into());
                status
            }
        };
        let restore_database = connected_databases.as_ref().and_then(|databases| {
            let (pending_store_id, database) = self.pending_restore.clone()?;
            if Some(pending_store_id) != conn_store_id {
                return None;
            }
            self.pending_restore = None;
            databases
                .iter()
                .any(|name| name == &database)
                .then_some(database)
        });
        self.clear_columns_for_connection(id);
        if let (Some(store), Some(store_id)) = (self.store.clone(), store_id) {
            self.persist(
                "记录连接时间",
                async move { store.touch_connection(store_id).await },
                cx,
            );
        }
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::Status(status.into()));
        cx.emit(ObjectTreeEvent::ConnectionDatabasesChanged {
            name: connection_name.clone().into(),
            databases: connected_databases.clone().unwrap_or_default(),
        });
        if let Some(database) = restore_database {
            self.select_database(&connection_name, &database, cx);
        }
        if let Some(databases) = connected_databases {
            cx.emit(ObjectTreeEvent::ConnectionReady {
                name: connection_name.into(),
                databases,
            });
        }
    }

    /// Shows the connection dialog prefilled with the saved config, then saves and reconnects.
    fn open_edit(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.connections.iter().find(|c| c.id == id) else {
            return;
        };
        let this = cx.entity().downgrade();
        let test_now = !conn.needs_password;
        ConnectionForm::open_edit(&conn.config, test_now, window, cx, move |config, _, cx| {
            _ = this.update(cx, |this, cx| this.replace_and_connect(id, config, cx));
        });
    }

    fn replace_and_connect(&mut self, id: u64, config: ConnectionConfig, cx: &mut Context<Self>) {
        let Some(conn) = self.connection_mut(id) else {
            return;
        };
        conn.config = config.clone();
        conn.needs_password = false;
        conn.state = ConnectionState::Disconnected;
        conn.task = None;
        let store_id = conn.store_id;
        self.connect(id, cx);
        cx.emit(ObjectTreeEvent::ConnectionsChanged(
            self.connections
                .iter()
                .map(|conn| conn.config.name.clone())
                .collect(),
        ));
        if let (Some(store), Some(store_id)) = (self.store.clone(), store_id) {
            self.persist(
                "保存连接",
                async move { store.update_connection(store_id, &config).await },
                cx,
            );
        }
    }

    /// Reloads the tables of a database node, whose id is `<root id>/<database>`.
    fn refresh_database(&self, item: &TreeItem, cx: &mut Context<Self>) {
        let (Some(conn_id), Some(config)) = (
            item.id.split('/').next().and_then(root_connection_id),
            self.config_of(&item.id),
        ) else {
            return;
        };
        self.refresh_tables_inner(conn_id, config, item.label.clone(), cx);
    }

    /// Reloads the table list of `database` on the connection named
    /// `source` (used after a panel executed DDL that may have created
    /// or altered tables).
    pub fn refresh_tables(&mut self, source: &str, database: &str, cx: &mut Context<Self>) {
        let Some((conn_id, config)) = self
            .connections
            .iter()
            .find(|conn| conn.config.name == source)
            .map(|conn| (conn.id, conn.config.clone()))
        else {
            return;
        };
        self.refresh_tables_inner(conn_id, config, database.into(), cx);
    }

    fn refresh_tables_inner(
        &self,
        conn_id: u64,
        config: ConnectionConfig,
        database: SharedString,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ObjectTreeEvent::Status(
            format!("正在刷新 {database} 的表…").into(),
        ));
        let load = cx.background_spawn(db::load_tables(config, database.to_string()));
        cx.spawn(async move |this, cx| {
            let result = load.await;
            _ = this.update(cx, |this, cx| {
                this.finish_refresh(conn_id, database, result, cx)
            });
        })
        .detach();
    }

    fn finish_refresh(
        &mut self,
        conn_id: u64,
        database: SharedString,
        result: Result<Vec<String>, String>,
        cx: &mut Context<Self>,
    ) {
        let tables = match result {
            Ok(tables) => tables,
            Err(error) => {
                cx.emit(ObjectTreeEvent::Status(
                    format!("刷新 {database} 失败：{error}").into(),
                ));
                return;
            }
        };
        let Some(conn) = self.connection_mut(conn_id) else {
            return;
        };
        let ConnectionState::Connected(schema) = &mut conn.state else {
            return;
        };
        let Some(db) = schema.iter_mut().find(|db| db.name == database.as_ref()) else {
            return;
        };
        db.tables = tables;
        let source: SharedString = conn.config.name.clone().into();
        let tables: Vec<SharedString> = db.tables.iter().cloned().map(Into::into).collect();
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::Status(
            format!("已刷新 {database} · {} 张表", tables.len()).into(),
        ));
        cx.emit(ObjectTreeEvent::TablesRefreshed {
            source,
            database,
            tables,
        });
    }

    /// `item` is a database node: its id is `<root id>/<database>`.
    fn open_database(&self, item: &TreeItem, cx: &mut Context<Self>) {
        let Some(config) = self.config_of(&item.id) else {
            return;
        };
        cx.emit(ObjectTreeEvent::OpenDatabase {
            source: config.name.clone().into(),
            config,
            database: item.label.clone(),
            tables: item.children.iter().map(|t| t.label.clone()).collect(),
        });
    }

    fn disconnect(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(conn) = self.connection_mut(id) else {
            return;
        };
        conn.task = None;
        conn.state = ConnectionState::Disconnected;
        let name = conn.config.name.clone();
        let status = format!("已断开「{name}」");
        self.clear_columns_for_connection(id);
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::Status(status.into()));
        cx.emit(ObjectTreeEvent::ConnectionDatabasesChanged {
            name: name.into(),
            databases: Vec::new(),
        });
    }

    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(ix) = self.connections.iter().position(|c| c.id == id) else {
            return;
        };
        let conn = self.connections.remove(ix);
        self.clear_columns_for_connection(id);
        if let Some(store_id) = conn.store_id {
            self.forget(store_id, cx);
        }
        self.rebuild(cx);
        cx.emit(ObjectTreeEvent::ConnectionsChanged(
            self.connections
                .iter()
                .map(|conn| conn.config.name.clone())
                .collect(),
        ));
        cx.emit(ObjectTreeEvent::Status(
            format!("已删除连接「{}」", conn.config.name).into(),
        ));
    }

    fn confirm_remove(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.connections.iter().find(|c| c.id == id) else {
            return;
        };
        let message = format!(
            "确定删除连接「{}」（{}）吗？此操作不可撤销。",
            conn.config.name,
            conn.config.address()
        );
        let this = cx.entity().downgrade();

        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let this = this.clone();
            dialog
                .pt_0()
                .overflow_hidden()
                .title(centering.title(dialog_title("删除连接", cx)))
                .w(px(420.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(selectable_text("remove-connection-message", &message).text_sm())
                .footer(
                    h_flex()
                        .relative()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(centering.footer_probe())
                        .child(
                            Button::new("cancel")
                                .outline()
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("delete").danger().label("删除").on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                _ = this.update(cx, |this, cx| this.remove(id, cx));
                            },
                        )),
                )
        });
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let items = self.connections.iter().map(|conn| {
            let id = format!("{CONNECTION_PREFIX}{}", conn.id);
            let item = TreeItem::new(id.clone(), conn.config.name.clone());
            let status =
                |label: String| TreeItem::new(format!("{id}/status"), label).disabled(true);
            match &conn.state {
                ConnectionState::Connected(schema) => {
                    let open_column_searches: HashSet<SharedString> = self
                        .searches
                        .keys()
                        .filter(|id| is_table_item_id(id))
                        .cloned()
                        .collect();
                    let column_keywords: HashMap<SharedString, String> = open_column_searches
                        .iter()
                        .filter_map(|id| {
                            let kw = self.search_keyword(id, cx)?;
                            (!kw.is_empty()).then(|| (id.clone(), kw))
                        })
                        .collect();
                    item.children(schema.iter().map(|db| {
                        let db_id = format!("{id}/{}", db.name);
                        let keyword = self.search_keyword(&db_id, cx);
                        TreeItem::new(db_id.clone(), db.name.clone()).children(table_items(
                            &db_id,
                            &db.tables,
                            keyword.as_deref(),
                            &self.column_cache,
                            &open_column_searches,
                            &column_keywords,
                        ))
                    }))
                }
                ConnectionState::Disconnected if conn.needs_password => item.child(status(
                    format!("需要密码 · 右键「连接」 · {}", conn.config.address()),
                )),
                ConnectionState::Disconnected => {
                    item.child(status(format!("未连接 · {}", conn.config.address())))
                }
                ConnectionState::Connecting => {
                    item.child(status(format!("连接中… · {}", conn.config.address())))
                }
                ConnectionState::Failed(error) => item.child(status(format!("连接失败 · {error}"))),
            }
        });
        let items: Vec<_> = items.map(|item| self.with_expansion(item, true)).collect();
        let tree_sel = self
            .tree_selection
            .as_ref()
            .filter(|id| contains(&items, id))
            .cloned();
        if self.tree_selection.is_some() && tree_sel.is_none() {
            self.tree_selection = None;
        }
        let selected = tree_sel.or_else(|| {
            self.selected_database
                .as_ref()
                .filter(|id| contains(&items, id))
                .cloned()
        });
        let db_still = self
            .selected_database
            .as_ref()
            .is_some_and(|id| contains(&items, id));
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            if let Some(ix) = selected.as_ref().and_then(|id| tree.index_of(id)) {
                tree.set_selected_index(Some(ix), cx);
            }
        });
        if self.selected_database.is_some() && !db_still {
            self.selected_database = None;
            cx.emit(ObjectTreeEvent::DatabaseSelected(None));
        }
        cx.notify();
    }

    fn with_expansion(&self, mut item: TreeItem, root: bool) -> TreeItem {
        item.children = std::mem::take(&mut item.children)
            .into_iter()
            .map(|child| self.with_expansion(child, false))
            .collect();
        let expanded = self.is_expanded(&item.id, root);
        item.expanded(expanded)
    }

    fn context_menu(
        this: &WeakEntity<Self>,
        entry: &TreeEntry,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        if entry.depth() == 2 {
            let (open, detail, structure, drop, item) = (
                this.clone(),
                this.clone(),
                this.clone(),
                this.clone(),
                entry.item().clone(),
            );
            let open_item = item.clone();
            let structure_item = item.clone();
            let drop_item = item.clone();
            return menu
                .item(PopupMenuItem::new("打开表").icon(IconName::Table).on_click(
                    move |_, _, cx| {
                        _ = open.update(cx, |tree, cx| tree.open_table(&open_item, cx));
                    },
                ))
                .item(PopupMenuItem::new("表详情").icon(IconName::Info).on_click(
                    move |_, _, cx| {
                        _ = detail.update(cx, |tree, cx| tree.show_table_detail(&item, cx));
                    },
                ))
                .item(PopupMenuItem::new("表结构").icon(IconName::List).on_click(
                    move |_, _, cx| {
                        _ = structure.update(cx, |tree, cx| {
                            tree.show_table_structure(&structure_item, cx)
                        });
                    },
                ))
                .separator()
                .item(PopupMenuItem::new("删除表").icon(IconName::Trash).on_click(
                    move |_, window, cx| {
                        _ = drop.update(cx, |tree, cx| {
                            tree.confirm_drop_table(&drop_item, window, cx)
                        });
                    },
                ));
        }
        if entry.depth() == 1 {
            let (open, create, refresh, item) = (
                this.clone(),
                this.clone(),
                this.clone(),
                entry.item().clone(),
            );
            let open_item = item.clone();
            let create_item = item.clone();
            return menu
                .item(
                    PopupMenuItem::new("显示所有表")
                        .icon(IconName::Table)
                        .on_click(move |_, _, cx| {
                            _ = open.update(cx, |tree, cx| tree.open_database(&open_item, cx));
                        }),
                )
                .item(PopupMenuItem::new("新建表").icon(IconName::Plus).on_click(
                    move |_, _, cx| {
                        _ = create.update(cx, |tree, cx| tree.create_table(&create_item, cx));
                    },
                ))
                .item(
                    PopupMenuItem::new("刷新")
                        .icon(IconName::RefreshCw)
                        .on_click(move |_, _, cx| {
                            _ = refresh.update(cx, |tree, cx| tree.refresh_database(&item, cx));
                        }),
                );
        }
        let Some(id) = root_connection_id(&entry.item().id) else {
            return menu;
        };
        let Some((connected, connecting, needs_password)) = this.upgrade().and_then(|tree| {
            let tree = tree.read(cx);
            tree.connections.iter().find(|c| c.id == id).map(|c| {
                (
                    matches!(c.state, ConnectionState::Connected(_)),
                    matches!(c.state, ConnectionState::Connecting),
                    c.needs_password,
                )
            })
        }) else {
            return menu;
        };

        let (connect, edit, disconnect, delete) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        menu.item(
            PopupMenuItem::new(match (connected, needs_password) {
                (true, _) => "重新连接",
                (false, true) => "连接…",
                (false, false) => "连接",
            })
            .icon(IconName::Plug)
            .disabled(connecting)
            .on_click(move |_, window, cx| {
                _ = connect.update(cx, |this, cx| {
                    if needs_password {
                        this.open_edit(id, window, cx);
                    } else {
                        this.connect(id, cx);
                    }
                });
            }),
        )
        .item(
            PopupMenuItem::new("编辑连接…")
                .icon(IconName::Settings)
                .disabled(connecting)
                .on_click(move |_, window, cx| {
                    _ = edit.update(cx, |this, cx| this.open_edit(id, window, cx));
                }),
        )
        .item(
            PopupMenuItem::new(if connecting {
                "取消连接"
            } else {
                "断开连接"
            })
            .icon(IconName::Unplug)
            .disabled(!connected && !connecting)
            .on_click(move |_, _, cx| {
                _ = disconnect.update(cx, |this, cx| this.disconnect(id, cx));
            }),
        )
        .separator()
        .item(
            PopupMenuItem::new("删除连接")
                .icon(IconName::Trash)
                .on_click(move |_, window, cx| {
                    _ = delete.update(cx, |this, cx| this.confirm_remove(id, window, cx));
                }),
        )
    }
}

/// The connection id of a root item (`connection-<id>`).
fn root_connection_id(item_id: &str) -> Option<u64> {
    item_id.strip_prefix(CONNECTION_PREFIX)?.parse().ok()
}

/// Whether `id` is a table node (`connection-N/database/table`), not a search/column row.
fn is_table_item_id(id: &str) -> bool {
    let mut parts = id.split('/');
    let (Some(root), Some(_db), Some(table), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    root_connection_id(root).is_some()
        && table != SEARCH_ROW
        && table != NO_MATCH_ROW
        && !table.starts_with('\u{1}')
}

/// Whether `id` is a column node (`connection-N/database/table/column`).
fn is_column_item_id(id: &str) -> bool {
    let mut parts = id.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(root), Some(_), Some(_), Some(leaf), None)
            if root_connection_id(root).is_some() && !leaf.starts_with('\u{1}')
    )
}

/// Whether `id` is a database node (`connection-N/database`).
fn is_database_item_id(id: &str) -> bool {
    let mut parts = id.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(root), Some(db), None)
            if root_connection_id(root).is_some() && !db.starts_with('\u{1}')
    )
}

/// Whether `name` is shown when a table column filter is open (`keyword` lowercased).
fn column_name_visible(name: &str, keyword: Option<&str>) -> bool {
    keyword.is_none_or(|k| k.is_empty() || !match_ranges(name, k).is_empty())
}

/// Ready column item ids under `table_id`, optionally filtered by an open search keyword.
fn visible_column_ids(
    table_id: &str,
    cols: &[TableColumn],
    keyword: Option<&str>,
) -> Vec<SharedString> {
    cols.iter()
        .filter(|c| column_name_visible(&c.name, keyword))
        .map(|c| format!("{table_id}/{}", c.name).into())
        .collect()
}

/// A table's column rows; with an open search (`keyword`, lowercased) they are filtered and
/// led by the search row, plus a placeholder when nothing matches.
fn column_children(
    table_id: &str,
    state: Option<&ColumnState>,
    keyword: Option<&str>,
) -> Vec<TreeItem> {
    let mut items = match state {
        Some(ColumnState::Ready(cols)) if cols.is_empty() => {
            vec![TreeItem::new(format!("{table_id}/{COLS_EMPTY}"), "（无列）").disabled(true)]
        }
        Some(ColumnState::Ready(cols)) => cols
            .iter()
            .filter(|c| {
                keyword.is_none_or(|k| k.is_empty() || !match_ranges(&c.name, k).is_empty())
            })
            .map(|c| TreeItem::new(format!("{table_id}/{}", c.name), c.name.clone()))
            .collect(),
        Some(ColumnState::Loading) => {
            vec![TreeItem::new(format!("{table_id}/{COLS_LOADING}"), "加载中…").disabled(true)]
        }
        Some(ColumnState::Failed(error)) => {
            vec![TreeItem::new(format!("{table_id}/{COLS_ERROR}"), error.clone()).disabled(true)]
        }
        None => vec![TreeItem::new(format!("{table_id}/{COLS_PLACEHOLDER}"), "…").disabled(true)],
    };
    if keyword.is_some() {
        if items.is_empty() {
            items.push(
                TreeItem::new(format!("{table_id}/{NO_MATCH_ROW}"), "没有匹配的列").disabled(true),
            );
        }
        items.insert(
            0,
            TreeItem::new(format!("{table_id}/{SEARCH_ROW}"), "").disabled(true),
        );
    }
    items
}

/// A database's table rows; with an open search (`keyword`, lowercased) they are filtered and
/// led by the search row, plus a placeholder when nothing matches.
fn table_items(
    db_id: &str,
    tables: &[String],
    keyword: Option<&str>,
    column_cache: &HashMap<SharedString, ColumnState>,
    open_column_searches: &HashSet<SharedString>,
    column_keywords: &HashMap<SharedString, String>,
) -> Vec<TreeItem> {
    let mut items: Vec<_> = tables
        .iter()
        .filter(|t| keyword.is_none_or(|k| k.is_empty() || !match_ranges(t, k).is_empty()))
        .map(|t| {
            let id: SharedString = format!("{db_id}/{t}").into();
            let col_keyword = open_column_searches
                .contains(&id)
                .then(|| column_keywords.get(&id).map(String::as_str).unwrap_or(""));
            TreeItem::new(id.clone(), t.clone()).children(column_children(
                &id,
                column_cache.get(&id),
                col_keyword,
            ))
        })
        .collect();
    if keyword.is_some() {
        if items.is_empty() {
            items.push(
                TreeItem::new(format!("{db_id}/{NO_MATCH_ROW}"), "没有匹配的表").disabled(true),
            );
        }
        items.insert(
            0,
            TreeItem::new(format!("{db_id}/{SEARCH_ROW}"), "").disabled(true),
        );
    }
    items
}

fn contains(items: &[TreeItem], id: &SharedString) -> bool {
    items
        .iter()
        .any(|item| &item.id == id || contains(&item.children, id))
}

/// Drag payload for a table row, whose id is `<root id>/<database>/<table>`.
fn dragged_table(
    root_configs: &HashMap<SharedString, ConnectionConfig>,
    item: &TreeItem,
) -> Option<DraggedTable> {
    let mut parts = item.id.splitn(3, '/');
    let (root, database) = (parts.next()?, parts.next()?);
    Some(DraggedTable {
        config: root_configs.get(root)?.clone(),
        database: database.to_string().into(),
        table: item.label.clone(),
    })
}

impl Render for ObjectTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        // Match ListItem's selected fill; Tree overwrites `.selected()`, so we paint bg ourselves.
        let selected_bg = if theme.list.active_highlight {
            theme.list_active
        } else {
            theme.accent
        };
        let this = cx.entity().downgrade();
        let open = this.clone();
        let root_configs: HashMap<SharedString, ConnectionConfig> = self
            .connections
            .iter()
            .map(|c| {
                (
                    format!("{CONNECTION_PREFIX}{}", c.id).into(),
                    c.config.clone(),
                )
            })
            .collect();
        let searches: HashMap<SharedString, Entity<InputState>> = self
            .searches
            .iter()
            .map(|(id, (input, _))| (id.clone(), input.clone()))
            .collect();
        let keywords: HashMap<SharedString, String> = self
            .searches
            .keys()
            .filter_map(|id| Some((id.clone(), self.search_keyword(id, cx)?)))
            .filter(|(_, keyword)| !keyword.is_empty())
            .collect();
        // name → type for ready column rows (looked up while painting depth ≥ 3).
        let column_types: HashMap<SharedString, String> = self
            .column_cache
            .iter()
            .flat_map(|(table_id, state)| match state {
                ColumnState::Ready(cols) => cols
                    .iter()
                    .filter(|c| !c.data_type.is_empty())
                    .map(|c| (format!("{table_id}/{}", c.name).into(), c.data_type.clone()))
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        // item id → (primary_key, unique) for column row icons.
        let column_flags: HashMap<SharedString, (bool, bool)> = self
            .column_cache
            .iter()
            .flat_map(|(table_id, state)| match state {
                ColumnState::Ready(cols) => cols
                    .iter()
                    .filter(|c| c.primary_key || c.unique)
                    .map(|c| {
                        (
                            format!("{table_id}/{}", c.name).into(),
                            (c.primary_key, c.unique),
                        )
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        let selected_columns = self.selected_columns.clone();
        let drag_column_names: Vec<SharedString> = self
            .selected_column_names(cx)
            .into_iter()
            .map(SharedString::from)
            .collect();
        if self.connections.is_empty() {
            return card(cx).child(card_title("数据源")).child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .px_4()
                    .text_sm()
                    .text_color(muted)
                    .child(Icon::new(IconName::Database).large())
                    .child(selectable_text("no-source-title", "暂无数据源").text_sm())
                    .child(
                        selectable_text("no-source-hint", "点击左上角「新建连接」添加").text_sm(),
                    ),
            );
        }

        card(cx)
            .on_action(cx.listener(|this, _: &CopySelectedColumns, _, cx| {
                this.copy_selected_columns(cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAllColumns, window, cx| {
                this.select_all_columns(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ExtendColumnSelectionUp, window, cx| {
                    this.extend_column_selection(-1, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &ExtendColumnSelectionDown, window, cx| {
                    this.extend_column_selection(1, window, cx);
                }),
            )
            // Capture before Input handles Escape, while the search box still has focus.
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.close_focused_search(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Capture before Tree so ←/→ use ObjectTree's expanded map consistently.
            .capture_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                if let Some(table_id) = this.table_id_for_column_left(cx) {
                    this.collapse_columns_to_table(table_id, window, cx);
                    cx.stop_propagation();
                } else if let Some(id) = this.selected_expanded_folder_id(cx) {
                    this.set_node_expanded(id, false, window, cx);
                    cx.stop_propagation();
                } else if let Some(parent) = this
                    .tree
                    .read(cx)
                    .selected_item()
                    .and_then(|item| item.id.rsplit_once('/'))
                    .map(|(parent, _)| SharedString::from(parent.to_string()))
                {
                    // Already collapsed (or leaf): collapse and select the parent.
                    this.set_node_expanded(parent, false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &SelectRight, window, cx| {
                if let Some(id) = this.selected_collapsed_folder_id(cx) {
                    this.set_node_expanded(id, true, window, cx);
                    cx.stop_propagation();
                }
            }))
            // After Tree moves focus, sync column selection so ⌘C works.
            .capture_action(cx.listener(|_, _: &SelectUp, window, cx| {
                let this = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    _ = this.update(cx, |this, cx| {
                        this.sync_column_selection_from_tree(window, cx);
                    });
                });
            }))
            .capture_action(cx.listener(|_, _: &SelectDown, window, cx| {
                let this = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    _ = this.update(cx, |this, cx| {
                        this.sync_column_selection_from_tree(window, cx);
                    });
                });
            }))
            .child(card_title("数据源"))
            .child(
                div().flex_1().px_1().pb_2().child(
                    tree(&self.tree, move |ix, entry, _selected, _, _| {
                        let item = entry.item();
                        let pad = px(8.) + px(14.) * entry.depth() as f32;
                        if let Some(db_id) = item.id.strip_suffix(&format!("/{SEARCH_ROW}"))
                            && let Some(input) = searches.get(db_id)
                        {
                            return ListItem::new(ix).pl(pad).py_0p5().child(
                                Input::new(input)
                                    .xsmall()
                                    .rounded_none()
                                    .cleanable(true)
                                    .prefix(Icon::new(IconName::Search).xsmall().text_color(muted)),
                            );
                        }
                        let is_column_row = entry.depth() >= 3
                            && !item
                                .id
                                .rsplit_once('/')
                                .is_some_and(|(_, leaf)| leaf.starts_with('\u{1}'));
                        let (icon, color) = match entry.depth() {
                            _ if item.id.ends_with(NO_MATCH_ROW) => {
                                (Icon::new(IconName::Search).small(), Some(muted))
                            }
                            _ if entry.is_disabled() => {
                                (Icon::new(IconName::Unplug).small(), Some(muted))
                            }
                            0 => (
                                root_configs
                                    .get(&item.id)
                                    .map_or(Icon::new(IconName::Database).small(), |c| {
                                        brand::logo(c.kind)
                                    }),
                                None,
                            ),
                            1 => (Icon::new(IconName::Folder).small(), None),
                            2 => (Icon::new(IconName::Table).small(), None),
                            _ if is_column_row => match column_flags.get(&item.id) {
                                Some((true, _)) => (key_icon(muted), Some(muted)),
                                Some((_, true)) => {
                                    (unique_icon(muted).with_size(px(12.)), Some(muted))
                                }
                                _ => (Icon::empty(), Some(muted)),
                            },
                            _ => (Icon::empty(), None),
                        };
                        let chevron = if !entry.is_folder() {
                            Icon::empty()
                        } else if entry.is_expanded() {
                            Icon::new(IconName::ChevronDown)
                        } else {
                            Icon::new(IconName::ChevronRight)
                        };

                        let is_database = entry.depth() == 1 && !entry.is_disabled();
                        let is_table = entry.depth() == 2 && !entry.is_disabled();
                        let searching =
                            (is_database || is_table) && searches.contains_key(&item.id);
                        let is_column = entry.depth() >= 3
                            && !item
                                .id
                                .rsplit_once('/')
                                .is_some_and(|(_, leaf)| leaf.starts_with('\u{1}'));
                        let col_selected = is_column && selected_columns.contains(&item.id);
                        // Same ListItem py_1 for columns and tables: Tree uniform_list uses one row
                        // height; shorter column padding left unpainted gaps between selection fills.
                        ListItem::new(ix)
                            .pl(pad)
                            .when(is_column, |this| this.text_sm())
                            .group("tree-row")
                            .when(col_selected, |this| this.bg(selected_bg))
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .when(!is_column, |this| this.text_sm())
                                    .when_some(color, |this, c| this.text_color(c))
                                    .child(if is_table {
                                        // Only the disclosure arrow expands columns; the table
                                        // name click is reserved for selection / double-click open.
                                        let (open, item_id) = (open.clone(), item.id.clone());
                                        let expand = !entry.is_expanded();
                                        div()
                                            .id(("table-chevron", ix))
                                            .flex_none()
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                move |_, window, cx| {
                                                    cx.stop_propagation();
                                                    _ = open.update(cx, |tree, cx| {
                                                        tree.set_node_expanded(
                                                            item_id.clone(),
                                                            expand,
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                },
                                            )
                                            .child(chevron.xsmall())
                                            .into_any_element()
                                    } else {
                                        chevron.xsmall().into_any_element()
                                    })
                                    .child(if is_column {
                                        let (emit, label) = (open.clone(), item.label.clone());
                                        div()
                                            .flex_none()
                                            .relative()
                                            .w(px(16.))
                                            .h(px(12.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .group_hover("tree-row", |s| s.invisible())
                                                    .child(icon),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .invisible()
                                                    .group_hover("tree-row", |s| s.visible())
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .child(
                                                        Button::new(("copy-col", ix))
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(copy_icon())
                                                            .text_color(muted)
                                                            .on_click(move |_, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        label.to_string(),
                                                                    ),
                                                                );
                                                                _ = emit.update(cx, |_, cx| {
                                                                    cx.emit(
                                                                        ObjectTreeEvent::Status(
                                                                            format!(
                                                                                "已复制列名 {label}"
                                                                            )
                                                                            .into(),
                                                                        ),
                                                                    );
                                                                });
                                                            }),
                                                    ),
                                            )
                                            .into_any_element()
                                    } else {
                                        icon.into_any_element()
                                    })
                                    .child({
                                        let keyword = if entry.depth() == 2 {
                                            item.id
                                                .strip_suffix(&format!("/{}", item.label))
                                                .and_then(|db_id| keywords.get(db_id))
                                        } else if is_column {
                                            item.id
                                                .rsplit_once('/')
                                                .and_then(|(table_id, _)| keywords.get(table_id))
                                        } else {
                                            None
                                        };
                                        let name = match keyword {
                                            Some(keyword) => div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(selectable_highlighted_text(
                                                    ("tree-label", ix),
                                                    &item.label,
                                                    keyword,
                                                ))
                                                .into_any_element(),
                                            None => div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(selectable_text(
                                                    ("tree-label", ix),
                                                    &item.label,
                                                ))
                                                .into_any_element(),
                                        };
                                        let col_type = is_column
                                            .then(|| column_types.get(&item.id))
                                            .flatten()
                                            .cloned();
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .items_center()
                                            .child(name)
                                            .children(col_type.map(|ty| {
                                                div()
                                                    .flex_none()
                                                    .text_xs()
                                                    .line_height(relative(1.))
                                                    .text_color(muted)
                                                    .child(selectable_text(
                                                        ("tree-column-type", ix),
                                                        &ty,
                                                    ))
                                            }))
                                    })
                                    .when(is_database || is_table, |this| {
                                        let (open, node_id) = (open.clone(), item.id.clone());
                                        let refresh_table = open.clone();
                                        let table_id = item.id.clone();
                                        // Keeps the press from reaching the row (expand / open table).
                                        this.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_none()
                                                .when(!searching, |this| {
                                                    this.invisible()
                                                        .group_hover("tree-row", |s| s.visible())
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .when(is_table, |this| {
                                                    this.child(
                                                        Button::new(("refresh-columns", ix))
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(Icon::new(IconName::RefreshCw))
                                                            .on_click(move |_, _, cx| {
                                                                cx.stop_propagation();
                                                                _ = refresh_table.update(
                                                                    cx,
                                                                    |tree, cx| {
                                                                        tree.refresh_table_columns(
                                                                            table_id.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            }),
                                                    )
                                                })
                                                .child(
                                                    Button::new(("search-children", ix))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(Icon::new(IconName::Search))
                                                        .selected(searching)
                                                        .on_click(move |_, window, cx| {
                                                            _ = open.update(cx, |tree, cx| {
                                                                tree.toggle_search(
                                                                    node_id.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                        }),
                                                ),
                                        )
                                    }),
                            )
                            .when(entry.depth() == 1 && !entry.is_disabled(), |this| {
                                let (open, item) = (open.clone(), item.clone());
                                // Runs before the tree row's handler, which would toggle on every click.
                                this.on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                    cx.stop_propagation();
                                    _ = open.update(cx, |tree, cx| {
                                        tree.on_database_mouse_down(
                                            ix,
                                            &item,
                                            event.click_count,
                                            cx,
                                        )
                                    });
                                })
                            })
                            .when(entry.depth() == 2, |this| {
                                let table_prefix = format!("{}/", item.id);
                                let has_col_sel = selected_columns
                                    .iter()
                                    .any(|id| id.starts_with(&table_prefix));
                                let dragged = (!has_col_sel)
                                    .then(|| dragged_table(&root_configs, item))
                                    .flatten();
                                let (open, item) = (open.clone(), item.clone());
                                // Stop Tree's row handler so a name click selects without
                                // expanding; the chevron toggles columns instead.
                                this.on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                    cx.stop_propagation();
                                    _ = open.update(cx, |tree, cx| {
                                        tree.on_table_mouse_down(ix, &item, event.click_count, cx)
                                    });
                                })
                                .when(has_col_sel && !drag_column_names.is_empty(), |this| {
                                    this.on_drag(
                                        DraggedColumns {
                                            names: drag_column_names.clone(),
                                        },
                                        DraggedColumns::preview,
                                    )
                                })
                                .when_some(dragged, |this, dragged| {
                                    this.on_drag(dragged, DraggedTable::preview)
                                })
                            })
                            .when(is_column, |this| {
                                let (open, id) = (open.clone(), item.id.clone());
                                let drag_names: Vec<SharedString> = if col_selected {
                                    drag_column_names.clone()
                                } else {
                                    vec![item.label.clone()]
                                };
                                let (drag_tree, drag_id) = (open.clone(), id.clone());
                                // Tree selects on mouse_down; stop it so only our multi-select drives highlight.
                                this.on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(move |event, window, cx| {
                                    cx.stop_propagation();
                                    let mods = event.modifiers();
                                    let (shift, secondary) = (mods.shift, mods.secondary());
                                    _ = open.update(cx, |tree, cx| {
                                        tree.on_column_click(
                                            id.clone(),
                                            shift,
                                            secondary,
                                            window,
                                            cx,
                                        )
                                    });
                                })
                                .on_drag(
                                    DraggedColumns { names: drag_names },
                                    move |cols, offset, window, cx| {
                                        _ = drag_tree.update(cx, |tree, cx| {
                                            tree.prepare_column_drag(drag_id.clone(), window, cx);
                                        });
                                        DraggedColumns::preview(cols, offset, window, cx)
                                    },
                                )
                            })
                    })
                    .context_menu(move |_, entry, menu, _, cx| {
                        Self::context_menu(&this, entry, menu, cx)
                    }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        ColumnState, NO_MATCH_ROW, SEARCH_ROW, TableColumn, TreeItem, column_children, table_items,
    };

    fn labels(items: &[TreeItem]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_ref()).collect()
    }

    fn col(name: &str) -> TableColumn {
        TableColumn {
            name: name.into(),
            data_type: String::new(),
            comment: String::new(),
            primary_key: false,
            auto_increment: false,
            unique: false,
            indexed: false,
            nullable: true,
            default_value: None,
        }
    }

    #[test]
    fn table_items_follow_the_search() {
        let tables = ["orders", "Order_Items", "users"].map(String::from);
        let cache = HashMap::new();
        let open = HashSet::new();
        let col_kw = HashMap::new();
        assert_eq!(
            labels(&table_items("db", &tables, None, &cache, &open, &col_kw)),
            ["orders", "Order_Items", "users"]
        );

        let items = table_items("db", &tables, Some("order_"), &cache, &open, &col_kw);
        assert_eq!(labels(&items), ["", "Order_Items"]);
        assert_eq!(items[0].id.as_ref(), format!("db/{SEARCH_ROW}"));
        assert!(items[0].is_disabled());
        assert_eq!(items[1].id.as_ref(), "db/Order_Items");

        assert_eq!(
            labels(&table_items(
                "db",
                &tables,
                Some(""),
                &cache,
                &open,
                &col_kw
            )),
            ["", "orders", "Order_Items", "users"]
        );
        let none = table_items("db", &tables, Some("zzz"), &cache, &open, &col_kw);
        assert_eq!(labels(&none), ["", "没有匹配的表"]);
        assert!(none[1].is_disabled());
    }

    #[test]
    fn column_children_follow_the_search() {
        let cols = vec![col("id"), col("user_id"), col("name")];
        let ready = ColumnState::Ready(cols);

        assert_eq!(
            labels(&column_children("t", Some(&ready), None)),
            ["id", "user_id", "name"]
        );

        let items = column_children("t", Some(&ready), Some("user"));
        assert_eq!(labels(&items), ["", "user_id"]);
        assert_eq!(items[0].id.as_ref(), format!("t/{SEARCH_ROW}"));
        assert!(items[0].is_disabled());
        assert_eq!(items[1].id.as_ref(), "t/user_id");

        assert_eq!(
            labels(&column_children("t", Some(&ready), Some(""))),
            ["", "id", "user_id", "name"]
        );
        let none = column_children("t", Some(&ready), Some("zzz"));
        assert_eq!(labels(&none), ["", "没有匹配的列"]);
        assert_eq!(none[1].id.as_ref(), format!("t/{NO_MATCH_ROW}"));
        assert!(none[1].is_disabled());
    }
}
