use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    combobox::{Combobox, ComboboxEvent, ComboboxState},
    h_flex, h_resizable, resizable_panel,
    searchable_list::SearchableVec,
    tab::{Tab, TabBar},
    v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{About, APP_VERSION};
use crate::db;
use crate::models::{CellValue, ConnectionConfig, QueryResult};
use crate::sql::row_update::{delete_row_sql, insert_row_sql, update_row_sql};
use crate::sql::source::single_table_source;
use crate::sql::{Dialect, executable_statements};
use crate::store::{Store, WORKSPACE_PANEL_LAYOUT_SETTING};
use crate::ui::connection_dialog::ConnectionForm;
use crate::ui::ddl_panel::{DdlPanel, DdlPanelEvent};
use crate::ui::dialog_center::DialogCentering;
use crate::ui::history_panel::{HistoryEvent, HistoryPanel};
use crate::ui::object_tree::{ObjectTree, ObjectTreeEvent, SelectedDatabase};
use crate::ui::result_panel::{
    CreateRowRequest, EditRowRequest, ResultPanel, ResultPanelEvent, ResultSource, ResultTab,
    SaveRowRequest,
};
use crate::ui::row_details::RowDetails;
use crate::ui::row_editor::{edited_cell, original_text};
use crate::ui::saved_sql_panel::{SavedSqlEvent, SavedSqlPanel};
use crate::ui::sql_editor::{RunScope, SqlEditor, SqlEditorEvent};
use crate::ui::table_list::{TableList, TableListEvent};
use crate::ui::table_structure::{TableStructure, TableStructureEvent};
use crate::ui::terminal_panel::{TerminalPanel, TerminalPanelEvent};
use crate::ui::{
    card, copy_icon, dialog_title, maximize_icon, minimize_icon, resize_grip, selectable_text,
    thin_icon,
};

actions!(
    workspace,
    [
        ToggleDetailPanel,
        ToggleSidebar,
        ToggleTerminal,
        ToggleMainFullscreen,
        CancelActiveDrag
    ]
);

/// Key context of the whole main (tabbed) card, so Shift+Esc toggles main
/// fullscreen from anywhere inside it (tab bar, editor, structure, tables).
pub const MAIN_AREA_CONTEXT: &str = "MainArea";

/// Workspace header height: `py_3` above and below a 32px content row.
/// Fullscreen dialogs align their top edge to the panels below it.
pub const HEADER_HEIGHT: Pixels = px(56.);

const SIDEBAR_WIDTH: f32 = 280.;
const RESULTS_HEIGHT: f32 = 220.;
const TERMINAL_HEIGHT: f32 = 160.;
const DDL_WIDTH: f32 = 340.;
// Half of the visual gap between panels; resize handles sit in the middle.
const PANEL_GAP: Pixels = px(6.);
const PREVIEW_LIMIT: usize = 200;

/// Same as kit `panel-left-close`, but stroke-width 1 for the status bar.
const PANEL_LEFT_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/><path d="m16 15-3-3 3-3"/></svg>"#;
/// Same as kit `panel-left-open`, but stroke-width 1 for the status bar.
const PANEL_LEFT_OPEN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/><path d="m14 9 3 3-3 3"/></svg>"#;
/// Lucide Terminal, stroke-width 1 — status-bar placeholder (SQL console).
const TERMINAL_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/></svg>"#;
/// Lucide Bug, stroke-width 1 — placeholder for SQL explain plan.
const BUG_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="m8 2 1.88 1.88"/><path d="M14.12 3.88 16 2"/><path d="M9 7.13v-1a3.003 3.003 0 1 1 6 0v1"/><path d="M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6"/><path d="M12 20v-9"/><path d="M6.53 9C4.6 8.8 3 7.1 3 5"/><path d="M6 13H2"/><path d="M3 21c0-2.1 1.7-3.9 3.8-4"/><path d="M20.97 5c0 2.1-1.6 3.8-3.5 4"/><path d="M22 13h-4"/><path d="M17.2 17c2.1.1 3.8 1.9 3.8 4"/></svg>"#;
/// Lucide Sparkles, stroke-width 1 — status-bar placeholder (AI / assist).
const SPARKLES_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/><path d="M20 3v4"/><path d="M22 5h-4"/><path d="M4 17v2"/><path d="M5 18H3"/></svg>"#;

/// Main window: header, data source sidebar, editor and results (with the SQL history).
pub struct Workspace {
    dialect: Dialect,
    object_tree: Entity<ObjectTree>,
    history: Entity<HistoryPanel>,
    editor: Entity<SqlEditor>,
    results: Entity<ResultPanel>,
    ddl: Entity<DdlPanel>,
    terminal: Entity<TerminalPanel>,
    /// Whether the right-hand detail panel (currently the DDL) is shown.
    detail_open: bool,
    /// Whether the left object-tree sidebar is shown.
    sidebar_open: bool,
    /// Left/right panel visibility to restore after result-table fullscreen ends.
    result_fullscreen_panels: Option<(bool, bool)>,
    /// Store used to persist workspace panel visibility.
    store: Option<Store>,
    /// Do not overwrite saved layout until restoration completes.
    panel_layout_ready: bool,
    /// A user action happened before the asynchronous layout restore completed.
    panel_layout_touched: bool,
    layout_save_task: Option<Task<()>>,
    _layout_load_task: Option<Task<()>>,
    _quit: Subscription,
    /// Whether the terminal panel below results is shown.
    terminal_open: bool,
    /// Whether the main (tabbed) area fills the whole workspace content region.
    main_fullscreen: bool,
    /// Table lists opened beside the SQL editor, one tab per database.
    table_lists: Vec<(Entity<TableList>, Subscription)>,
    table_structures: Vec<(Entity<TableStructure>, Subscription)>,
    /// Which tab fills the main area.
    main_tab: MainTab,
    active_connection: Option<String>,
    selected_database: Option<SelectedDatabase>,
    /// Database chosen from the tray before that connection finished connecting.
    tray_pending_database: Option<(String, String)>,
    connection_picker: Entity<ComboboxState<SearchableVec<SharedString>>>,
    database_picker: Entity<ComboboxState<SearchableVec<SharedString>>>,
    query_task: Option<Task<()>>,
    edit_task: Option<Task<()>>,
    /// Concurrent in-cell UPDATE tasks (must not share `edit_task` or later saves cancel earlier ones).
    cell_edit_tasks: Vec<Task<()>>,
    saved: Entity<SavedSqlPanel>,
    /// Focused when nothing inside is, so window shortcuts still reach the workspace.
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Let the tray pump deliver connection picks to this window.
        let workspace = cx.entity().downgrade();
        crate::ui::tray::register_workspace(cx, workspace);
        let dialect = Dialect::default();
        let object_tree = cx.new(|cx| ObjectTree::new(cx));
        let history = cx.new(HistoryPanel::new);
        let editor = cx.new(|cx| SqlEditor::new(dialect, window, cx));
        let saved = cx.new(SavedSqlPanel::new);
        let results = cx.new(|cx| ResultPanel::new(history.clone(), saved.clone(), cx));
        let ddl = cx.new(|cx| DdlPanel::new(window, cx));
        let terminal = cx.new(|cx| TerminalPanel::new(window, cx));
        let connection_picker = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(Vec::<SharedString>::new()),
                vec![],
                window,
                cx,
            )
            .searchable(true)
        });
        let database_picker = cx.new(|cx| {
            ComboboxState::new(
                SearchableVec::new(Vec::<SharedString>::new()),
                vec![],
                window,
                cx,
            )
            .searchable(true)
        });
        let store = Store::default_location().ok();

        let subscriptions = vec![
            // Cursor moves notify the editor; keep the status bar's line:column in sync.
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &connection_picker,
                window,
                |this, _, event: &ComboboxEvent<SearchableVec<SharedString>>, window, cx| {
                    if let ComboboxEvent::Change(values) = event
                        && let Some(name) = values.first()
                        && this.active_connection.as_deref() != Some(name.as_ref())
                    {
                        this.activate_connection(name.to_string(), window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &database_picker,
                window,
                |this, _, event: &ComboboxEvent<SearchableVec<SharedString>>, _, cx| {
                    if let ComboboxEvent::Change(values) = event
                        && let (Some(connection), Some(database)) =
                            (this.active_connection.clone(), values.first())
                        && this.selected_database.as_ref().is_none_or(|selected| {
                            selected.config.name != connection
                                || selected.database.as_ref() != database.as_ref()
                        })
                    {
                        this.select_connection_database(connection, database.to_string(), cx);
                    }
                },
            ),
            cx.subscribe(&ddl, |this, _, event: &DdlPanelEvent, cx| match event {
                DdlPanelEvent::Close => {
                    this.detail_open = false;
                    this.schedule_panel_layout_save(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(
                &terminal,
                |this, _, event: &TerminalPanelEvent, cx| match event {
                    TerminalPanelEvent::Close => {
                        this.terminal_open = false;
                        this.schedule_panel_layout_save(cx);
                        cx.notify();
                    }
                    TerminalPanelEvent::ToggleFullscreen => {
                        if this.terminal.read(cx).is_fullscreen() {
                            this.main_fullscreen = false;
                            this.results
                                .update(cx, |results, cx| results.exit_table_fullscreen(cx));
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &saved,
                window,
                |this, _, event: &SavedSqlEvent, window, cx| match event {
                    SavedSqlEvent::Append(sql) => {
                        this.set_main_tab(MainTab::Editor, cx);
                        this.editor
                            .update(cx, |editor, cx| editor.append_statement(sql, window, cx));
                    }
                    SavedSqlEvent::Saved(name) => {
                        this.set_status(format!("已保存为「{name}」"), cx)
                    }
                },
            ),
            cx.subscribe_in(
                &history,
                window,
                |this, _, event: &HistoryEvent, window, cx| match event {
                    HistoryEvent::Append(sql) => {
                        this.set_main_tab(MainTab::Editor, cx);
                        this.editor
                            .update(cx, |editor, cx| editor.append_statement(sql, window, cx));
                    }
                    HistoryEvent::Run {
                        sql,
                        connection,
                        database,
                    } => this.run_history(sql, connection, database.clone(), window, cx),
                },
            ),
            cx.subscribe_in(
                &results,
                window,
                |this, _, event: &ResultPanelEvent, window, cx| match event {
                    ResultPanelEvent::DeleteRow(request) => {
                        let request = EditRowRequest {
                            source: request.source.clone(),
                            columns: request.columns.clone(),
                            rows: request.rows.clone(),
                        };
                        this.delete_row(request, window, cx);
                    }
                    ResultPanelEvent::SaveRow(request) => {
                        let request = SaveRowRequest {
                            source: request.source.clone(),
                            columns: request.columns.clone(),
                            row: request.row.clone(),
                            row_ix: request.row_ix,
                            changes: request.changes.clone(),
                            details: request.details.clone(),
                        };
                        this.save_row(request, window, cx);
                    }
                    ResultPanelEvent::CreateRow(request) => {
                        let request = CreateRowRequest {
                            source: request.source.clone(),
                            changes: request.changes.clone(),
                            details: request.details.clone(),
                        };
                        this.create_row(request, window, cx);
                    }
                    ResultPanelEvent::Reload => this.reload_result(window, cx),
                    ResultPanelEvent::ToggleFullscreen => {
                        if this.results.read(cx).is_table_fullscreen() {
                            this.result_fullscreen_panels =
                                Some((this.sidebar_open, this.detail_open));
                            this.sidebar_open = false;
                            this.detail_open = false;
                            this.main_fullscreen = false;
                            this.terminal
                                .update(cx, |term, cx| term.exit_fullscreen(cx));
                        } else if let Some((sidebar_open, detail_open)) =
                            this.result_fullscreen_panels.take()
                        {
                            this.sidebar_open = sidebar_open;
                            this.detail_open = detail_open;
                            this.schedule_panel_layout_save(cx);
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &editor,
                window,
                |this, _, event: &SqlEditorEvent, window, cx| {
                    this.on_editor_event(*event, window, cx);
                },
            ),
            cx.subscribe_in(
                &object_tree,
                window,
                |this, _, event: &ObjectTreeEvent, window, cx| match event {
                    ObjectTreeEvent::Status(status) => this
                        .editor
                        .update(cx, |editor, cx| editor.set_status(status.clone(), cx)),
                    ObjectTreeEvent::OpenDatabase {
                        config,
                        source,
                        database,
                        tables,
                    } => this.show_tables(
                        config.clone(),
                        source.clone(),
                        database.clone(),
                        tables.clone(),
                        window,
                        cx,
                    ),
                    ObjectTreeEvent::OpenTable {
                        config,
                        database,
                        table,
                    } => {
                        this.open_table(config.clone(), database.clone(), table.clone(), window, cx)
                    }
                    ObjectTreeEvent::ShowTableDetail {
                        config,
                        database,
                        table,
                    } => this.show_ddl(config.clone(), database.clone(), table.clone(), window, cx),
                    ObjectTreeEvent::ShowTableStructure {
                        config,
                        database,
                        table,
                    } => this.open_table_structure(
                        config.clone(),
                        database.clone(),
                        table.clone(),
                        window,
                        cx,
                    ),
                    ObjectTreeEvent::CreateTable { config, database } => {
                        this.open_create_table(config.clone(), database.clone(), window, cx)
                    }
                    ObjectTreeEvent::TableDropped {
                        source,
                        database,
                        table,
                    } => {
                        // Close the dropped table's structure panel if open.
                        if let Some(ix) = this
                            .table_structures
                            .iter()
                            .position(|(panel, _)| panel.read(cx).matches(source, database, table))
                        {
                            this.close_table_structure(ix, cx);
                        }
                    }
                    ObjectTreeEvent::TablesRefreshed {
                        source,
                        database,
                        tables,
                    } => {
                        if let Some(ix) = this.table_list_index(source, database, cx) {
                            this.table_lists[ix]
                                .0
                                .update(cx, |list, cx| list.set_tables(tables.clone(), cx));
                        }
                    }
                    ObjectTreeEvent::DatabaseSelected(selected) => {
                        this.select_database(selected.clone(), window, cx)
                    }
                    ObjectTreeEvent::ConnectionReady { name, databases } => {
                        let loaded = this
                            .object_tree
                            .read(cx)
                            .connected_databases(name.as_ref());
                        crate::ui::tray::set_connection_databases(cx, name.to_string(), loaded);
                        let pending_db = match this.tray_pending_database.clone() {
                            Some((connection, database)) if connection == name.as_ref() => {
                                this.tray_pending_database = None;
                                Some(database)
                            }
                            _ => None,
                        };
                        if this.active_connection.as_deref() == Some(name.as_ref()) {
                            let preferred = pending_db
                                .filter(|database| databases.iter().any(|name| name == database))
                                .or_else(|| {
                                    this.selected_database
                                        .as_ref()
                                        .filter(|selected| selected.config.name == name.as_ref())
                                        .map(|selected| selected.database.to_string())
                                        .filter(|database| {
                                            databases.iter().any(|name| name == database)
                                        })
                                })
                                .or_else(|| databases.first().cloned());
                            if let Some(database) = preferred {
                                this.update_database_picker(
                                    databases.clone(),
                                    Some(database.clone()),
                                    window,
                                    cx,
                                );
                                this.object_tree.update(cx, |tree, cx| {
                                    tree.select_database(name, &database, cx)
                                });
                            }
                        }
                    }
                    ObjectTreeEvent::ConnectionsChanged(names) => {
                        this.update_connection_picker(names.clone(), window, cx);
                        let catalog = names
                            .iter()
                            .map(|name| {
                                let databases =
                                    this.object_tree.read(cx).connected_databases(name);
                                (name.clone(), databases)
                            })
                            .collect();
                        crate::ui::tray::set_connections(cx, catalog);
                        crate::ui::tray::set_active(cx, this.active_connection.clone());
                        if let Some((pending, database)) =
                            crate::ui::tray::take_pending_activation(cx)
                            && names.iter().any(|name| name == &pending)
                        {
                            if let Some(database) = database {
                                this.open_tray_database(pending, database, window, cx);
                            } else {
                                this.activate_connection(pending, window, cx);
                            }
                        }
                    }
                    ObjectTreeEvent::ConnectionDatabasesChanged { name, databases } => {
                        let loaded = this.object_tree.read(cx).connected_databases(name.as_ref());
                        crate::ui::tray::set_connection_databases(cx, name.to_string(), loaded);
                        if this.active_connection.as_deref() == Some(name.as_ref()) {
                            if databases.is_empty()
                                && this
                                    .selected_database
                                    .as_ref()
                                    .is_some_and(|selected| selected.config.name == name.as_ref())
                            {
                                this.selected_database = None;
                                crate::ui::tray::set_active_database(cx, None);
                                cx.notify();
                            }
                            this.update_database_picker(databases.clone(), None, window, cx);
                        }
                    }
                },
            ),
        ];

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut this = Self {
            saved,
            focus_handle,
            dialect,
            object_tree,
            history,
            editor,
            results,
            ddl,
            terminal,
            detail_open: false,
            sidebar_open: true,
            result_fullscreen_panels: None,
            store: store.clone(),
            panel_layout_ready: store.is_none(),
            panel_layout_touched: false,
            layout_save_task: None,
            _layout_load_task: None,
            _quit: cx.on_app_quit(|this, _| {
                this.layout_save_task = None;
                let save = if this.panel_layout_ready || this.panel_layout_touched {
                    this.store
                        .clone()
                        .map(|store| (store, this.persisted_panel_layout()))
                } else {
                    None
                };
                async move {
                    if let Some((store, layout)) = save {
                        _ = store
                            .set_setting(WORKSPACE_PANEL_LAYOUT_SETTING, &layout)
                            .await;
                    }
                }
            }),
            terminal_open: false,
            main_fullscreen: false,
            table_lists: Vec::new(),
            table_structures: Vec::new(),
            main_tab: MainTab::Editor,
            active_connection: None,
            selected_database: None,
            tray_pending_database: None,
            connection_picker,
            database_picker,
            query_task: None,
            edit_task: None,
            cell_edit_tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.restore_panel_layout(window, cx);
        this
    }

    fn restore_panel_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            self.panel_layout_ready = true;
            return;
        };
        let load = cx.background_spawn(async move {
            store
                .setting(WORKSPACE_PANEL_LAYOUT_SETTING)
                .await
                .ok()
                .flatten()
                .as_deref()
                .and_then(parse_panel_layout)
        });
        self._layout_load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let layout = load.await;
            _ = this.update_in(cx, |this, _, cx| {
                this.panel_layout_ready = true;
                if !this.panel_layout_touched {
                    if let Some((sidebar, detail, terminal)) = layout {
                        this.sidebar_open = sidebar;
                        this.detail_open = detail;
                        this.terminal_open = terminal;
                    }
                } else {
                    this.schedule_panel_layout_save(cx);
                }
                cx.notify();
            });
        }));
    }

    fn persisted_panel_layout(&self) -> String {
        let (sidebar, detail) = self
            .result_fullscreen_panels
            .unwrap_or((self.sidebar_open, self.detail_open));
        format!(
            "{},{},{}",
            u8::from(sidebar),
            u8::from(detail),
            u8::from(self.terminal_open)
        )
    }

    fn schedule_panel_layout_save(&mut self, cx: &mut Context<Self>) {
        self.panel_layout_touched = true;
        if !self.panel_layout_ready || self.store.is_none() {
            return;
        }
        self.layout_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let saved = this.update(cx, |this, _| {
                (this.store.clone(), this.persisted_panel_layout())
            });
            if let Ok((Some(store), layout)) = saved {
                _ = store
                    .set_setting(WORKSPACE_PANEL_LAYOUT_SETTING, &layout)
                    .await;
            }
        }));
    }

    /// Shows the database in the header; SQL formatting follows its connection type.
    fn select_database(
        &mut self,
        selected: Option<SelectedDatabase>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(kind) = selected.as_ref().map(|s| s.config.kind) {
            self.dialect = kind;
            self.editor
                .update(cx, |editor, cx| editor.set_dialect(kind, cx));
        }
        if let Some(selected) = &selected {
            self.active_connection = Some(selected.config.name.clone());
            crate::ui::tray::set_active(cx, self.active_connection.clone());
        }
        let active_database = selected.as_ref().map(|selected| selected.database.to_string());
        crate::ui::tray::set_active_database(cx, active_database);
        self.selected_database = selected;
        // Keep editor completion pointed at the same connection + database.
        let completion_context = self
            .selected_database
            .as_ref()
            .map(|selected| (selected.config.clone(), selected.database.to_string()));
        self.editor.update(cx, |editor, cx| {
            editor.set_completion_context(completion_context, window, cx)
        });
        if let Some(connection) = self.active_connection.clone() {
            let connection_value: SharedString = connection.clone().into();
            self.connection_picker.update(cx, |picker, cx| {
                picker.set_selected_values(&[connection_value], window, cx)
            });
            let databases = self
                .object_tree
                .read(cx)
                .databases_for_connection(&connection);
            let selected = self
                .selected_database
                .as_ref()
                .map(|selected| selected.database.to_string());
            self.update_database_picker(databases, selected, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn activate_connection(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let switching = self.active_connection.as_deref() != Some(name.as_str());
        if !switching
            && self
                .selected_database
                .as_ref()
                .is_some_and(|selected| selected.config.name == name)
        {
            return;
        }
        self.active_connection = Some(name.clone());
        crate::ui::tray::set_active(cx, Some(name.clone()));
        if switching {
            self.selected_database = None;
            crate::ui::tray::set_active_database(cx, None);
        }
        let connection_value: SharedString = name.clone().into();
        self.connection_picker.update(cx, |picker, cx| {
            picker.set_selected_values(&[connection_value], window, cx)
        });
        let databases = self.object_tree.read(cx).databases_for_connection(&name);
        if let Some(database) = databases.first().cloned() {
            self.update_database_picker(databases, Some(database.clone()), window, cx);
            self.object_tree
                .update(cx, |tree, cx| tree.select_database(&name, &database, cx));
        } else {
            self.update_database_picker(Vec::new(), None, window, cx);
            self.object_tree
                .update(cx, |tree, cx| tree.activate_connection(&name, window, cx));
            cx.notify();
        }
    }

    /// Opens `database` on `name`. Connects first when that connection
    /// has not loaded a schema yet, then selects the database.
    pub(crate) fn open_tray_database(
        &mut self,
        name: String,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connected = self
            .object_tree
            .read(cx)
            .connected_databases(&name)
            .is_some_and(|databases| databases.iter().any(|existing| existing == &database));
        if connected {
            self.tray_pending_database = None;
            self.active_connection = Some(name.clone());
            crate::ui::tray::set_active(cx, Some(name.clone()));
            self.object_tree
                .update(cx, |tree, cx| tree.select_database(&name, &database, cx));
            return;
        }
        if self
            .object_tree
            .read(cx)
            .connected_databases(&name)
            .is_none()
        {
            self.tray_pending_database = Some((name.clone(), database));
            self.activate_connection(name, window, cx);
        }
    }

    fn select_connection_database(
        &mut self,
        connection: String,
        database: String,
        cx: &mut Context<Self>,
    ) {
        self.active_connection = Some(connection.clone());
        self.object_tree.update(cx, |tree, cx| {
            tree.select_database(&connection, &database, cx)
        });
    }

    fn update_connection_picker(
        &mut self,
        names: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .active_connection
            .as_ref()
            .filter(|name| names.contains(name))
            .map(|name| vec![SharedString::from(name.clone())])
            .unwrap_or_default();
        if self.active_connection.is_some() && selected.is_empty() {
            self.active_connection = None;
            crate::ui::tray::set_active(cx, None);
            crate::ui::tray::set_active_database(cx, None);
            self.selected_database = None;
            self.update_database_picker(Vec::new(), None, window, cx);
        }
        self.connection_picker.update(cx, |picker, cx| {
            picker.set_items(
                SearchableVec::new(
                    names
                        .into_iter()
                        .map(SharedString::from)
                        .collect::<Vec<_>>(),
                ),
                window,
                cx,
            );
            picker.set_selected_values(&selected, window, cx);
        });
    }

    fn update_database_picker(
        &mut self,
        databases: Vec<String>,
        selected: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let values: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
        let selected = selected
            .map(SharedString::from)
            .or_else(|| {
                self.selected_database
                    .as_ref()
                    .filter(|database| {
                        Some(database.config.name.as_str()) == self.active_connection.as_deref()
                    })
                    .map(|database| database.database.clone())
            })
            .filter(|selected| values.contains(selected))
            .into_iter()
            .collect::<Vec<_>>();
        self.database_picker.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(values), window, cx);
            picker.set_selected_values(&selected, window, cx);
        });
    }

    /// Opens the right-hand detail panel on the DDL of `table`.
    fn show_ddl(
        &mut self,
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.detail_open = true;
        self.ddl
            .update(cx, |ddl, cx| ddl.show(config, database, table, window, cx));
        self.schedule_panel_layout_save(cx);
        cx.notify();
    }

    fn any_panel_fullscreen(&self, cx: &App) -> bool {
        self.main_fullscreen
            || self.results.read(cx).is_table_fullscreen()
            || self.terminal.read(cx).is_fullscreen()
    }

    /// The single fullscreen switch for the whole main (tabbed) area.
    fn toggle_main_fullscreen(&mut self, cx: &mut Context<Self>) {
        self.main_fullscreen = !self.main_fullscreen;
        if self.main_fullscreen {
            self.results
                .update(cx, |results, cx| results.exit_table_fullscreen(cx));
            self.terminal
                .update(cx, |term, cx| term.exit_fullscreen(cx));
        }
        cx.notify();
    }

    fn on_toggle_main_fullscreen(
        &mut self,
        _: &ToggleMainFullscreen,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_main_fullscreen(cx);
    }

    fn exit_main_fullscreen(&mut self, cx: &mut Context<Self>) {
        if self.main_fullscreen {
            self.main_fullscreen = false;
            cx.notify();
        }
    }

    fn exit_all_panel_fullscreen(&mut self, cx: &mut Context<Self>) {
        self.main_fullscreen = false;
        self.results
            .update(cx, |results, cx| results.exit_table_fullscreen(cx));
        self.terminal
            .update(cx, |term, cx| term.exit_fullscreen(cx));
    }

    /// Cancels an active drag and lets other Escape handlers run when none is active.
    fn cancel_active_drag(
        &mut self,
        _: &CancelActiveDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_active_drag() {
            // Let more specific Escape bindings (e.g. Input → close tree filter) run.
            cx.propagate();
            return;
        }
        cx.stop_active_drag(window);
        self.editor
            .update(cx, |editor, cx| editor.clear_column_drop_caret(cx));
        cx.stop_propagation();
    }

    /// Hides or shows the left sidebar; table fullscreen resizes to the remaining center.
    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        if self.results.read(cx).is_table_fullscreen() {
            self.sidebar_open = !self.sidebar_open;
        } else if self.any_panel_fullscreen(cx) {
            self.exit_all_panel_fullscreen(cx);
            self.sidebar_open = true;
        } else {
            self.sidebar_open = !self.sidebar_open;
        }
        self.schedule_panel_layout_save(cx);
        cx.notify();
    }

    /// Menu 关于: in-app about dialog. (The former global handler +
    /// native `window.prompt` never fired, so About lives here with
    /// the other root-level action handlers.)
    fn show_about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        let version = format!("版本 {APP_VERSION}");
        // Enlarged tray glyph, inked in the theme foreground so it
        // reads on both light and dark dialogs (like the menu bar's
        // template tinting).
        let fg = Rgba::from(cx.theme().foreground);
        let icon = crate::ui::tray::icon_image(
            176,
            (
                (fg.r * 255.) as u8,
                (fg.g * 255.) as u8,
                (fg.b * 255.) as u8,
            ),
        );
        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let icon = icon.clone();
            dialog
                .pt_0()
                .overflow_hidden()
                .title(centering.title(dialog_title("关于 Rust SQL Studio", cx)))
                .w(px(420.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(
                    v_flex()
                        .items_center()
                        .gap_3()
                        .when_some(icon, |this, icon| this.child(img(icon).size(px(72.))))
                        .child(selectable_text("about-version", &version))
                        .child(selectable_text(
                            "about-desc",
                            "纯 Rust 原生桌面数据库客户端，支持 MySQL、PostgreSQL、SQLite。",
                        )),
                )
                .footer(
                    h_flex()
                        .relative()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(centering.footer_probe())
                        .child(
                            Button::new("about-ok")
                                .label("好")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    /// Hides the detail panel, or shows it again with what it last showed.
    /// Table fullscreen keeps its state and resizes to the remaining center area.
    fn toggle_detail_panel(
        &mut self,
        _: &ToggleDetailPanel,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.results.read(cx).is_table_fullscreen() {
            self.detail_open = !self.detail_open;
        } else if self.any_panel_fullscreen(cx) {
            self.exit_all_panel_fullscreen(cx);
            self.detail_open = true;
        } else {
            self.detail_open = !self.detail_open;
        }
        self.schedule_panel_layout_save(cx);
        cx.notify();
    }

    /// Hides or shows the terminal panel below results.
    /// Terminal fullscreen: exit fullscreen and force the panel closed.
    /// Editor/table fullscreen: exit those and force the terminal open.
    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.read(cx).is_fullscreen() {
            self.terminal
                .update(cx, |term, cx| term.exit_fullscreen(cx));
            self.terminal_open = false;
        } else if self.main_fullscreen || self.results.read(cx).is_table_fullscreen() {
            self.main_fullscreen = false;
            self.results
                .update(cx, |results, cx| results.exit_table_fullscreen(cx));
            self.terminal_open = true;
        } else {
            self.terminal_open = !self.terminal_open;
        }
        if self.terminal_open {
            self.terminal
                .update(cx, |term, cx| term.focus_input(window, cx));
        }
        self.schedule_panel_layout_save(cx);
        cx.notify();
    }

    fn set_main_tab(&mut self, tab: MainTab, cx: &mut Context<Self>) {
        // Main fullscreen belongs to the whole tabbed area, not the tab:
        // switching tabs keeps it.
        self.main_tab = tab;
        cx.notify();
    }

    /// The SQL editor and the open table lists as tabs of one card.
    fn render_main(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = vec![Tab::new().label("SQL 编辑器")];
        for (ix, (list, _)) in self.table_lists.iter().enumerate() {
            let database = list.read(cx).database().clone();
            tabs.push(
                Tab::new().label(format!("表 · {database}")).suffix(
                    Button::new(("close-table-list", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Close))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tables(ix, cx);
                        })),
                ),
            );
        }
        for (ix, (structure, _)) in self.table_structures.iter().enumerate() {
            tabs.push(
                Tab::new().label(structure.read(cx).tab_title()).suffix(
                    Button::new(("close-table-structure", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Close))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_table_structure(ix, cx);
                        })),
                ),
            );
        }
        let (selected, content) = match self.main_tab {
            MainTab::Tables(ix) if ix < self.table_lists.len() => {
                (ix + 1, self.table_lists[ix].0.clone().into_any_element())
            }
            MainTab::Structure(ix) if ix < self.table_structures.len() => (
                self.table_lists.len() + ix + 1,
                self.table_structures[ix].0.clone().into_any_element(),
            ),
            _ => (0, self.editor.clone().into_any_element()),
        };
        let selected_structure = match self.main_tab {
            MainTab::Structure(ix) => {
                self.table_structures.get(ix).map(|(panel, _)| panel.clone())
            }
            _ => None,
        };
        let muted = cx.theme().muted_foreground;
        card(cx)
            .key_context(MAIN_AREA_CONTEXT)
            .child(
                h_flex()
                    .items_center()
                    .child(
                        TabBar::new("main-tabs")
                            .underline()
                            .px_2()
                            .flex_1()
                            .min_w_0()
                            .selected_index(selected)
                            .children(tabs)
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                let tab = if *ix == 0 {
                                    MainTab::Editor
                                } else if *ix <= this.table_lists.len() {
                                    MainTab::Tables(ix - 1)
                                } else {
                                    MainTab::Structure(ix - this.table_lists.len() - 1)
                                };
                                this.set_main_tab(tab, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .self_stretch()
                            .flex()
                            .items_center()
                            .pr_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .when_some(selected_structure, |this, structure| {
                                        this.child(
                                            Button::new("table-structure-refresh")
                                                .ghost()
                                                .with_size(px(22.))
                                                .p_0()
                                                .icon(thin_icon(
                                                    crate::ui::result_panel::RELOAD_ICON,
                                                    muted,
                                                ))
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    structure.update(cx, |panel, cx| {
                                                        panel.refresh(window, cx);
                                                    });
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("main-fullscreen")
                                            .ghost()
                                            .with_size(px(22.))
                                            .p_0()
                                            .icon(if self.main_fullscreen {
                                                minimize_icon(muted)
                                            } else {
                                                maximize_icon(muted)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_main_fullscreen(cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }

    /// Index of the open table list of `database` on the connection named `source`.
    fn table_list_index(&self, source: &str, database: &str, cx: &App) -> Option<usize> {
        self.table_lists.iter().position(|(list, _)| {
            let list = list.read(cx);
            list.source() == source && list.database() == database
        })
    }

    fn open_table_structure(
        &mut self,
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self
            .table_structures
            .iter()
            .position(|(panel, _)| panel.read(cx).matches(&config.name, &database, &table))
        {
            self.set_main_tab(MainTab::Structure(ix), cx);
            return;
        }
        let panel = cx.new(|cx| TableStructure::new(config, database, table, window, cx));
        self.push_structure_panel(panel, window, cx);
    }

    /// Opens a blank new-table panel for `database` (several may coexist).
    fn open_create_table(
        &mut self,
        config: ConnectionConfig,
        database: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.new(|cx| TableStructure::new_table(config, database, window, cx));
        self.push_structure_panel(panel, window, cx);
    }

    /// Registers a structure panel and switches to its tab. The panel's
    /// execution event refreshes the object tree's table lists.
    fn push_structure_panel(
        &mut self,
        panel: Entity<TableStructure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &TableStructureEvent, _, cx| {
                let TableStructureEvent::Executed { source, database } = event;
                this.object_tree.update(cx, |tree, cx| {
                    tree.refresh_tables(source, database, cx)
                });
            },
        );
        self.table_structures.push((panel, subscription));
        self.set_main_tab(MainTab::Structure(self.table_structures.len() - 1), cx);
    }

    fn close_table_structure(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.table_structures.len() {
            return;
        }
        drop(self.table_structures.remove(ix));
        let tab = match self.main_tab {
            MainTab::Structure(shown) if shown > ix => MainTab::Structure(shown - 1),
            MainTab::Structure(shown) if shown == ix => {
                if ix > 0 {
                    MainTab::Structure(ix - 1)
                } else if !self.table_lists.is_empty() {
                    MainTab::Tables(self.table_lists.len() - 1)
                } else {
                    MainTab::Editor
                }
            }
            tab => tab,
        };
        self.set_main_tab(tab, cx);
    }

    /// Shows the tables of `database` in their tab, opening one if the database has none yet.
    fn show_tables(
        &mut self,
        config: ConnectionConfig,
        source: SharedString,
        database: SharedString,
        tables: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.table_list_index(&source, &database, cx) {
            self.table_lists[ix]
                .0
                .update(cx, |list, cx| list.set_tables(tables, cx));
            self.set_main_tab(MainTab::Tables(ix), cx);
            return;
        }
        let list = cx.new(|cx| TableList::new(config, source, database, tables, window, cx));
        let subscription = cx.subscribe_in(
            &list,
            window,
            |this, list, event: &TableListEvent, window, cx| {
                let TableListEvent::Open(table) = event;
                let (config, database) = {
                    let list = list.read(cx);
                    (list.config().clone(), list.database().clone())
                };
                this.open_table(config, database, table.clone(), window, cx);
            },
        );
        self.table_lists.push((list, subscription));
        self.set_main_tab(MainTab::Tables(self.table_lists.len() - 1), cx);
    }

    /// Closes the `ix`th table list; closing the shown one shows its left neighbour.
    fn close_tables(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.table_lists.len() {
            return;
        }
        drop(self.table_lists.remove(ix));
        let tab = match self.main_tab {
            MainTab::Tables(shown) if shown > ix => MainTab::Tables(shown - 1),
            MainTab::Tables(shown) if shown == ix => match ix {
                0 => MainTab::Editor,
                ix => MainTab::Tables(ix - 1),
            },
            tab => tab,
        };
        self.set_main_tab(tab, cx);
    }

    /// Appends a `SELECT *` for the table to the SQL editor and loads its rows into the results.
    fn open_table(
        &mut self,
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_main_tab(MainTab::Editor, cx);
        self.set_dialect(config.kind, cx);
        let sql = db::preview_sql(config.kind, &database, &table, PREVIEW_LIMIT);
        self.editor
            .update(cx, |editor, cx| editor.append_statement(&sql, window, cx));
        self.history.update(cx, |h, cx| {
            h.push(sql.clone(), &config, database.clone(), cx)
        });

        let label = format!("{database}.{table}");
        let source = ResultSource {
            config: config.clone(),
            database: database.clone(),
            table,
        };
        self.results.update(cx, |r, cx| {
            r.show(ResultTab::ResultSet, format!("正在查询 {label} …"), cx)
        });
        self.editor.update(cx, |editor, cx| {
            editor.set_status(format!("正在查询 {label} …"), cx)
        });
        let query = cx.background_spawn(db::run_query(
            config,
            Some(database.to_string()),
            sql.clone(),
        ));
        self.query_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = query.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.query_task = None;
                this.show_query_result(&sql, result, &label, source, window, cx);
            });
        }));
        cx.notify();
    }

    fn show_query_result(
        &mut self,
        sql: &str,
        result: Result<QueryResult, String>,
        label: &str,
        source: ResultSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = match result {
            Ok(result) => {
                self.show_results_panel(cx);
                let status = format!(
                    "{label}：{} 行，耗时 {} ms",
                    result.rows.len(),
                    result.elapsed.as_millis()
                );
                let (config, database) = (source.config.clone(), source.database.clone());
                self.results.update(cx, |r, cx| {
                    r.show_result(sql, result, config, database, Some(source), window, cx)
                });
                status
            }
            Err(error) => {
                let message = format!("查询失败：{error}");
                self.results.update(cx, |r, cx| {
                    r.show(ResultTab::ResultSet, message.clone(), cx)
                });
                message
            }
        };
        self.editor
            .update(cx, |editor, cx| editor.set_status(status, cx));
        cx.notify();
    }

    /// Re-run the query and update the existing table in place (keeps fullscreen).
    fn reload_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((sql, config, database)) = self.results.read(cx).refresh_target() else {
            return;
        };
        let statements = executable_statements(&sql);
        if statements.is_empty() {
            self.set_status("没有可重新执行的 SQL", cx);
            return;
        }
        self.set_dialect(config.kind, cx);
        let pending = format!("正在刷新 {database}…");
        self.editor
            .update(cx, |editor, cx| editor.set_status(pending, cx));

        let last = statements.last().cloned().unwrap_or_default();
        let run = cx.background_spawn(db::run_statements(
            config.clone(),
            Some(database.to_string()),
            statements,
        ));
        self.query_task = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = run.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.query_task = None;
                this.show_reload_outcome(&last, outcome, config, database, window, cx);
            });
        }));
        cx.notify();
    }

    fn show_reload_outcome(
        &mut self,
        sql: &str,
        outcome: Result<db::StatementsRun, String>,
        config: ConnectionConfig,
        database: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = match outcome {
            Ok(run) => {
                let elapsed = run.result.elapsed.as_millis();
                if run.result.columns.is_empty() {
                    let message =
                        format!("刷新成功：影响 {} 行，耗时 {elapsed} ms", run.rows_affected);
                    self.set_status(message.clone(), cx);
                    message
                } else {
                    let rows = run.result.rows.len();
                    if self.results.read(cx).has_result_set() {
                        self.results.update(cx, |r, cx| {
                            r.apply_reloaded_result(sql, run.result, window, cx)
                        });
                    } else {
                        let source = result_source(&config, &database, sql);
                        self.results.update(cx, |r, cx| {
                            r.show_result(sql, run.result, config, database, source, window, cx)
                        });
                    }
                    format!("刷新成功：返回 {rows} 行，耗时 {elapsed} ms")
                }
            }
            Err(error) => {
                let message = format!("刷新失败：{error}");
                self.set_status(message.clone(), cx);
                message
            }
        };
        self.editor
            .update(cx, |editor, cx| editor.set_status(status, cx));
        cx.notify();
    }

    fn set_dialect(&mut self, dialect: Dialect, cx: &mut Context<Self>) {
        if self.dialect == dialect {
            return;
        }
        self.dialect = dialect;
        self.editor
            .update(cx, |editor, cx| editor.set_dialect(dialect, cx));
        cx.notify();
    }

    fn on_editor_event(
        &mut self,
        event: SqlEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SqlEditorEvent::Run => {
                let sql = self
                    .editor
                    .update(cx, |editor, cx| editor.sql_to_run(window, cx));
                self.run(sql, window, cx)
            }
            SqlEditorEvent::RunStatement => {
                let sql = self
                    .editor
                    .update(cx, |editor, cx| editor.statement_to_run(window, cx));
                self.run(sql, window, cx)
            }
            SqlEditorEvent::RunGutterStatement => {
                let sql = self
                    .editor
                    .update(cx, |editor, cx| editor.gutter_statement_to_run(window, cx));
                self.run(sql, window, cx)
            }
            SqlEditorEvent::Check => {
                self.editor.update(cx, |editor, cx| {
                    editor.set_status("检查：尚未接入 SQL 引擎", cx)
                });
                self.results.update(cx, |r, cx| {
                    r.show(
                        ResultTab::Ast,
                        "语法检查将基于 sqlparser 实现，并在此显示 AST JSON",
                        cx,
                    )
                });
            }
            SqlEditorEvent::Save => {
                let sql = self.editor.read(cx).text(cx);
                if sql.trim().is_empty() {
                    return self.set_status("编辑区为空，没有可保存的 SQL", cx);
                }
                self.saved
                    .update(cx, |saved, cx| saved.open_save_dialog(sql, window, cx));
            }
        }
    }

    /// Runs `sql`, taken from `scope` of the editor, against the selected database.
    fn run(
        &mut self,
        sql: Result<(String, RunScope), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sql, scope) = match sql {
            Ok(run) => run,
            Err(message) => {
                self.editor
                    .update(cx, |editor, cx| editor.set_status(message, cx));
                return;
            }
        };
        let statements = executable_statements(&sql);
        if statements.is_empty() {
            let message = match scope {
                RunScope::Selection => "选中的内容中没有可执行的 SQL",
                RunScope::Statement => "光标处没有可执行的 SQL",
            };
            self.editor
                .update(cx, |editor, cx| editor.set_status(message, cx));
            return;
        }

        let target = self
            .selected_database
            .as_ref()
            .map(|s| (s.config.clone(), s.database.clone()));
        let Some((config, database)) = target else {
            let message = "请先在左侧选择一个已连接的数据库";
            self.results
                .update(cx, |r, cx| r.show(ResultTab::ResultSet, message, cx));
            self.editor
                .update(cx, |editor, cx| editor.set_status(message, cx));
            return;
        };
        self.set_dialect(config.kind, cx);
        self.execute(sql, statements, config, database, true, window, cx);
    }

    /// Runs a history entry again on the connection and database it ran on.
    fn run_history(
        &mut self,
        sql: &str,
        connection: &str,
        database: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let statements = executable_statements(sql);
        let config = self.object_tree.read(cx).connected_config(connection);
        let problem = match (&config, statements.is_empty()) {
            (_, true) => Some(String::from("这条历史中没有可执行的 SQL")),
            (None, _) => Some(format!(
                "请先在左侧连接「{connection}」，再执行这条历史 SQL"
            )),
            _ => None,
        };
        let (Some(config), None) = (config, problem.clone()) else {
            let message = problem.unwrap_or_default();
            self.results.update(cx, |r, cx| {
                r.show(ResultTab::ResultSet, message.clone(), cx)
            });
            self.editor
                .update(cx, |editor, cx| editor.set_status(message, cx));
            return;
        };
        self.execute(
            sql.to_string(),
            statements,
            config,
            database,
            true,
            window,
            cx,
        );
    }

    /// Runs `statements` (the parts of `sql`) on `database` and shows the outcome.
    fn execute(
        &mut self,
        sql: String,
        statements: Vec<String>,
        config: ConnectionConfig,
        database: SharedString,
        record_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if record_history {
            self.history.update(cx, |h, cx| {
                h.push(sql.clone(), &config, database.clone(), cx)
            });
        }
        let source = match statements.as_slice() {
            [statement] => result_source(&config, &database, statement),
            _ => None,
        };
        let count = statements.len();
        let pending = match count {
            1 => format!("正在 {database} 中执行…"),
            n => format!("正在 {database} 中执行 {n} 条语句…"),
        };
        self.results.update(cx, |r, cx| {
            r.show(ResultTab::ResultSet, pending.clone(), cx)
        });
        self.editor
            .update(cx, |editor, cx| editor.set_status(pending, cx));

        // The rows shown come from the last statement.
        let last = statements.last().cloned().unwrap_or_default();
        let run = cx.background_spawn(db::run_statements(
            config.clone(),
            Some(database.to_string()),
            statements,
        ));
        self.query_task = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = run.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.query_task = None;
                this.show_run_outcome(&last, outcome, config, database, source, window, cx);
            });
        }));
        cx.notify();
    }

    fn show_run_outcome(
        &mut self,
        sql: &str,
        outcome: Result<db::StatementsRun, String>,
        config: ConnectionConfig,
        database: SharedString,
        source: Option<ResultSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = match outcome {
            Ok(run) => {
                self.show_results_panel(cx);
                let prefix = match run.executed {
                    1 => String::from("执行成功"),
                    n => format!("已执行 {n} 条语句，最后一条"),
                };
                let elapsed = run.result.elapsed.as_millis();
                if run.result.columns.is_empty() {
                    let message =
                        format!("{prefix}：影响 {} 行，耗时 {elapsed} ms", run.rows_affected);
                    self.results.update(cx, |r, cx| {
                        r.show(ResultTab::ResultSet, message.clone(), cx)
                    });
                    message
                } else {
                    let rows = run.result.rows.len();
                    self.results.update(cx, |r, cx| {
                        r.show_result(sql, run.result, config, database, source, window, cx)
                    });
                    format!("{prefix}：返回 {rows} 行，耗时 {elapsed} ms")
                }
            }
            Err(error) => {
                let message = format!("执行失败：{error}");
                self.results.update(cx, |r, cx| {
                    r.show(ResultTab::ResultSet, message.clone(), cx)
                });
                message
            }
        };
        self.editor
            .update(cx, |editor, cx| editor.set_status(status, cx));
        cx.notify();
    }

    fn show_results_panel(&mut self, cx: &mut Context<Self>) {
        self.exit_main_fullscreen(cx);
    }

    /// Opens the row editor once the table's primary key is known.
    /// Reads the primary key of the request's table and checks the row carries it, then
    /// calls `then`; otherwise says why the row can't be located for `verb` (编辑 / 删除).
    /// When `details` is set (row-details save), failures are also shown in that dialog.
    fn locate_row(
        &mut self,
        request: EditRowRequest,
        verb: &'static str,
        details: Option<WeakEntity<RowDetails>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(
            &mut Self,
            ResultSource,
            db::TableMeta,
            EditRowRequest,
            &mut Window,
            &mut Context<Self>,
        ) + 'static,
    ) {
        let Some(source) = request.source.clone() else {
            let msg =
                format!("只能{verb}来自单张表的查询结果，例如双击表打开的数据或 SELECT … FROM 表");
            return self.report_row_save_error(details.as_ref(), msg, cx);
        };
        self.set_status(format!("正在读取 {} 的主键…", source.table), cx);
        let meta = cx.background_spawn(db::table_meta(
            source.config.clone(),
            source.database.to_string(),
            source.table.to_string(),
        ));
        self.edit_task = Some(cx.spawn_in(window, async move |this, cx| {
            let meta = meta.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.edit_task = None;
                let table = source.table.clone();
                let meta = match meta {
                    Ok(meta) => meta,
                    Err(error) => {
                        return this.report_row_save_error(
                            details.as_ref(),
                            format!("读取 {table} 的表结构失败：{error}"),
                            cx,
                        );
                    }
                };
                if meta.primary_key.is_empty() {
                    return this.report_row_save_error(
                        details.as_ref(),
                        format!("表 {table} 没有主键，无法定位要{verb}的行"),
                        cx,
                    );
                }
                let missing: Vec<&str> = meta
                    .primary_key
                    .iter()
                    .filter(|key| !request.columns.contains(key))
                    .map(String::as_str)
                    .collect();
                if !missing.is_empty() {
                    let missing = missing.join("、");
                    return this.report_row_save_error(
                        details.as_ref(),
                        format!("结果中缺少主键列 {missing}，无法{verb}"),
                        cx,
                    );
                }
                then(this, source, meta, request, window, cx);
            });
        }));
    }

    /// Status bar + optional row-details dialog feedback.
    fn report_row_save_error(
        &mut self,
        details: Option<&WeakEntity<RowDetails>>,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.set_status(message.clone(), cx);
        if let Some(details) = details.and_then(|d| d.upgrade()) {
            details.update(cx, |details, cx| details.set_feedback(message, cx));
        }
    }

    /// Inserts a row entered in the result panel's create-row dialog.
    fn create_row(
        &mut self,
        request: CreateRowRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = request.source else {
            return self.report_row_save_error(
                Some(&request.details),
                "无法确定要新建数据的表".into(),
                cx,
            );
        };
        let sql = insert_row_sql(
            source.config.kind,
            &source.database,
            &source.table,
            &request.changes,
        );
        let details = request.details;
        self.set_status(format!("正在向 {} 新建数据…", source.table), cx);
        let run = cx.background_spawn(db::run_statements(
            source.config.clone(),
            Some(source.database.to_string()),
            vec![sql.clone()],
        ));
        self.cell_edit_tasks
            .push(cx.spawn_in(window, async move |this, cx| {
                let result = run.await;
                _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(_) => {
                        this.history.update(cx, |history, cx| {
                            history.push(sql, &source.config, source.database.clone(), cx)
                        });
                        this.set_status(format!("已在 {} 新建数据", source.table), cx);
                        window.close_dialog(cx);
                        this.reload_result(window, cx);
                    }
                    Err(error) => {
                        this.report_row_save_error(Some(&details), format!("{error}"), cx)
                    }
                });
            }));
    }

    /// Saves one or more column changes from the row-details dialog.
    fn save_row(&mut self, request: SaveRowRequest, window: &mut Window, cx: &mut Context<Self>) {
        let details = request.details.clone();
        if request.changes.is_empty() {
            window.close_dialog(cx);
            return;
        }
        let locate = EditRowRequest {
            source: request.source.clone(),
            columns: request.columns.clone(),
            rows: vec![request.row.clone()],
        };
        let row_ix = request.row_ix;
        let changes = request.changes.clone();
        let old_row = request.row.clone();
        let columns = request.columns.clone();
        self.locate_row(
            locate,
            "编辑",
            Some(details.clone()),
            window,
            cx,
            move |this, source, meta, _request, window, cx| {
                for (column, _) in &changes {
                    let is_key = meta.primary_key.contains(column);
                    let editable = !is_key && meta.columns.contains(column);
                    if !editable {
                        let reason = if is_key {
                            format!("主键列 {column} 不可修改")
                        } else {
                            format!("{column} 不是表中的列，不可修改")
                        };
                        return this.report_row_save_error(Some(&details), reason, cx);
                    }
                }
                let key: Option<Vec<(String, String)>> = meta
                    .primary_key
                    .iter()
                    .map(|column| {
                        let ix = columns.iter().position(|c| c == column)?;
                        Some((column.clone(), original_text(&old_row[ix])?))
                    })
                    .collect();
                let Some(key) = key else {
                    return this.report_row_save_error(
                        Some(&details),
                        "主键值为 NULL，无法定位要编辑的行".into(),
                        cx,
                    );
                };
                let sql = update_row_sql(
                    source.config.kind,
                    &source.database,
                    &source.table,
                    &changes,
                    &key,
                );
                let applied: Vec<(usize, CellValue)> = changes
                    .iter()
                    .filter_map(|(name, value)| {
                        let col_ix = columns.iter().position(|c| c == name)?;
                        Some((col_ix, edited_cell(&old_row[col_ix], value.clone())))
                    })
                    .collect();
                let table = source.table.clone();
                let n = applied.len();
                this.set_status(format!("正在保存 {table} 的 {n} 个字段…"), cx);
                let run = cx.background_spawn(db::run_statements(
                    source.config.clone(),
                    Some(source.database.to_string()),
                    vec![sql.clone()],
                ));
                this.cell_edit_tasks
                    .push(cx.spawn_in(window, async move |this, cx| {
                        let result = run.await;
                        _ = this.update_in(cx, |this, window, cx| match result {
                            Ok(run) if run.rows_affected == 0 => this.report_row_save_error(
                                Some(&details),
                                format!(
                                    "没有行被更新：{table} 中这一行可能已被修改或删除，请重新查询"
                                ),
                                cx,
                            ),
                            Ok(_) => {
                                for (col_ix, value) in applied {
                                    this.results.update(cx, |r, cx| {
                                        r.apply_cell(row_ix, col_ix, value, cx)
                                    });
                                }
                                this.history.update(cx, |h, cx| {
                                    h.push(sql, &source.config, source.database.clone(), cx)
                                });
                                this.set_status(format!("已更新 {table} 的 1 行"), cx);
                                window.close_dialog(cx);
                            }
                            Err(error) => {
                                this.report_row_save_error(Some(&details), format!("{error}"), cx)
                            }
                        });
                    }));
            },
        );
    }

    /// Asks for confirmation, then deletes the selected row(s) by primary key.
    fn delete_row(&mut self, request: EditRowRequest, window: &mut Window, cx: &mut Context<Self>) {
        if request.rows.is_empty() {
            return;
        }
        self.locate_row(
            request,
            "删除",
            None,
            window,
            cx,
            |this, source, meta, request, window, cx| {
                let mut keys = Vec::with_capacity(request.rows.len());
                for row in &request.rows {
                    let key: Option<Vec<(String, String)>> = meta
                        .primary_key
                        .iter()
                        .map(|column| {
                            let ix = request.columns.iter().position(|c| c == column)?;
                            Some((column.clone(), original_text(&row[ix])?))
                        })
                        .collect();
                    let Some(key) = key else {
                        return this.set_status("主键值为 NULL，无法定位要删除的行", cx);
                    };
                    keys.push(key);
                }
                let statements: Vec<String> = keys
                    .iter()
                    .map(|key| {
                        delete_row_sql(source.config.kind, &source.database, &source.table, key)
                    })
                    .collect();
                let sql = statements.join("\n");
                let n = request.rows.len();
                this.set_status(format!("确认删除 {} 的 {} 行", source.table, n), cx);
                let workspace = cx.entity().downgrade();
                let message = if n == 1 {
                    format!("确定从 {} 中删除这一行吗？此操作不可撤销。", source.table)
                } else {
                    format!(
                        "确定从 {} 中删除 {} 行吗？此操作不可撤销。",
                        source.table, n
                    )
                };
                let centering = DialogCentering::default();
                window.open_dialog(cx, move |dialog, window, cx| {
                    let muted = cx.theme().muted_foreground;
                    let (workspace, source, statements, sql, rows) = (
                        workspace.clone(),
                        source.clone(),
                        statements.clone(),
                        sql.clone(),
                        request.rows.clone(),
                    );
                    dialog
                        .pt_0()
                        .overflow_hidden()
                        .title(centering.title(dialog_title("删除", cx)))
                        .w(px(520.))
                        .margin_top(centering.margin_top(window))
                        .opacity(centering.reveal_opacity())
                        .child(
                            v_flex()
                                .gap_2()
                                .child(selectable_text("delete-row-message", &message).text_sm())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(selectable_text("delete-row-sql", &sql).text_xs()),
                                ),
                        )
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
                                        let (source, statements, sql, rows) = (
                                            source.clone(),
                                            statements.clone(),
                                            sql.clone(),
                                            rows.clone(),
                                        );
                                        _ = workspace.update(cx, |this, cx| {
                                            this.run_row_delete(
                                                source, statements, sql, rows, window, cx,
                                            )
                                        });
                                    },
                                )),
                        )
                });
            },
        );
    }

    fn run_row_delete(
        &mut self,
        source: ResultSource,
        statements: Vec<String>,
        sql_history: String,
        rows: Vec<Vec<CellValue>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let table = source.table.clone();
        let n = rows.len();
        self.set_status(format!("正在删除 {table} 的 {n} 行…"), cx);
        let run = cx.background_spawn(db::run_statements(
            source.config.clone(),
            Some(source.database.to_string()),
            statements,
        ));
        self.edit_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            _ = this.update(cx, |this, cx| {
                this.edit_task = None;
                match result {
                    Ok(run) if run.rows_affected == 0 => this.set_status(
                        format!("没有行被删除：{table} 中这些行可能已被修改或删除，请重新查询"),
                        cx,
                    ),
                    Ok(run) => {
                        this.results.update(cx, |r, cx| {
                            for row in &rows {
                                r.remove_row(row, cx);
                            }
                        });
                        this.history.update(cx, |h, cx| {
                            h.push(sql_history, &source.config, source.database.clone(), cx)
                        });
                        let affected = run.rows_affected;
                        this.set_status(format!("已删除 {table} 的 {affected} 行"), cx);
                    }
                    Err(error) => this.set_status(format!("删除失败：{error}"), cx),
                }
            });
        }));
    }

    fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_status(status, cx));
    }

    fn open_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = cx.entity();
        ConnectionForm::open(self.dialect, window, cx, move |config, _, cx| {
            workspace.update(cx, |this, cx| this.add_connection(config, cx));
        });
    }

    fn add_connection(&mut self, config: ConnectionConfig, cx: &mut Context<Self>) {
        self.set_dialect(config.kind, cx);
        self.object_tree
            .update(cx, |tree, cx| tree.add_connection(config, cx));
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let connection_selector = Combobox::new(&self.connection_picker)
            .w(px(190.))
            .placeholder("选择连接")
            .search_placeholder("搜索连接")
            .menu_max_h(px(320.));
        let database_selector = Combobox::new(&self.database_picker)
            .w(px(220.))
            .placeholder("选择数据库")
            .search_placeholder("搜索数据库")
            .menu_max_h(px(320.))
            .empty(|_, cx| {
                div()
                    .p_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(selectable_text(
                        "workspace-no-available-databases",
                        "当前连接暂无可用数据库",
                    ))
            });

        let current_database_name = self
            .selected_database
            .as_ref()
            .map(|selected| selected.database.clone());
        let copy_database_button = current_database_name.map(|database| {
            Button::new("copy-database-name")
                .ghost()
                .xsmall()
                .icon(copy_icon())
                .text_color(muted)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(database.to_string()));
                    this.set_status(format!("已复制数据库名 {database}"), cx);
                }))
        });

        // Total height is HEADER_HEIGHT (py_3 x2 + 32px row); keep in sync.
        h_flex()
            .justify_between()
            .px_4()
            .py_3()
            .child(
                Button::new("new-connection")
                    .outline()
                    .icon(Icon::new(IconName::DatabasePlus))
                    .label("新建连接")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_new_connection(window, cx)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(connection_selector)
                    .child(selectable_text("workspace-source-separator", "/").text_color(muted))
                    .child(database_selector)
                    .children(copy_database_button),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let sidebar_open = self.sidebar_open;
        let terminal_open = self.terminal_open;
        let cursor = self.editor.read(cx).cursor_label(cx);

        h_flex()
            .w_full()
            .h(px(32.))
            .px_4()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                // No button chrome: the glyph lines up with px_4; hover darkens one step.
                div()
                    .id("toggle-sidebar")
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .hover(|this| this.text_color(theme.foreground))
                    .child(
                        Icon::default()
                            .data(if sidebar_open {
                                PANEL_LEFT_CLOSE
                            } else {
                                PANEL_LEFT_OPEN
                            })
                            .small(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sidebar(&ToggleSidebar, window, cx)
                    })),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        selectable_text("workspace-cursor-position", &cursor)
                            .font_family(theme.mono_font_family.clone()),
                    )
                    .child(selectable_text("workspace-dialect-label", self.dialect.label()))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("status-terminal")
                                    .ghost()
                                    .with_size(px(20.))
                                    .p_0()
                                    .icon(Icon::default().data(TERMINAL_ICON).text_color(
                                        if terminal_open {
                                            theme.foreground
                                        } else {
                                            theme.muted_foreground
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_terminal(&ToggleTerminal, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("status-debug")
                                    .ghost()
                                    .with_size(px(20.))
                                    .p_0()
                                    .icon(
                                        Icon::default()
                                            .data(BUG_ICON)
                                            .text_color(theme.muted_foreground),
                                    )
                                    .on_click(|_, _, _| {
                                        // TODO: open explain plan UI
                                    }),
                            )
                            .child(
                                Button::new("status-sparkles")
                                    .ghost()
                                    .with_size(px(20.))
                                    .p_0()
                                    .icon(
                                        Icon::default()
                                            .data(SPARKLES_ICON)
                                            .text_color(theme.muted_foreground),
                                    )
                                    .on_click(|_, _, _| {
                                        // TODO: assist / AI entry point
                                    }),
                            ),
                    ),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::show_about))
            .on_action(cx.listener(Self::toggle_detail_panel))
            .on_action(cx.listener(Self::on_toggle_main_fullscreen))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::cancel_active_drag))
            .bg(theme.muted)
            .text_color(theme.foreground)
            .child(self.render_header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_2()
                    .child(if self.main_fullscreen {
                        div()
                            .size_full()
                            .min_h_0()
                            .child(self.render_main(cx))
                            .into_any_element()
                    } else if self.terminal.read(cx).is_fullscreen() {
                        div()
                            .size_full()
                            .min_h_0()
                            .child(self.terminal.clone())
                            .into_any_element()
                    } else {
                        h_resizable("workspace-columns")
                            .with_handle_appearance(resize_grip::three_dots())
                            .when(self.sidebar_open, |this| {
                                this.child(
                                    resizable_panel()
                                        .size(px(SIDEBAR_WIDTH))
                                        .size_range(px(180.)..px(520.))
                                        .pr(PANEL_GAP)
                                        .child(self.object_tree.clone()),
                                )
                            })
                            .child(
                                resizable_panel()
                                    .size_range(px(360.)..Pixels::MAX)
                                    .when(self.sidebar_open, |this| this.pl(PANEL_GAP))
                                    .when(self.detail_open, |this| this.pr(PANEL_GAP))
                                    .child(if self.results.read(cx).is_table_fullscreen() {
                                        div()
                                            .size_full()
                                            .min_h_0()
                                            .child(self.results.clone())
                                            .into_any_element()
                                    } else {
                                        v_resizable("workspace-main")
                                            .with_handle_appearance(resize_grip::three_dots())
                                            .child(
                                                resizable_panel()
                                                    .size_range(px(160.)..Pixels::MAX)
                                                    .pb(PANEL_GAP)
                                                    .child(self.render_main(cx)),
                                            )
                                            .child(
                                                resizable_panel()
                                                    .size(px(RESULTS_HEIGHT))
                                                    .size_range(px(100.)..Pixels::MAX)
                                                    .pt(PANEL_GAP)
                                                    .when(self.terminal_open, |this| {
                                                        this.pb(PANEL_GAP)
                                                    })
                                                    .child(self.results.clone()),
                                            )
                                            .when(self.terminal_open, |this| {
                                                this.child(
                                                    resizable_panel()
                                                        .size(px(TERMINAL_HEIGHT))
                                                        .size_range(px(80.)..Pixels::MAX)
                                                        .pt(PANEL_GAP)
                                                        .child(self.terminal.clone()),
                                                )
                                            })
                                            .into_any_element()
                                    }),
                            )
                            .when(self.detail_open, |this| {
                                this.child(
                                    resizable_panel()
                                        .size(px(DDL_WIDTH))
                                        .size_range(px(220.)..px(800.))
                                        .pl(PANEL_GAP)
                                        .child(self.ddl.clone()),
                                )
                            })
                            .into_any_element()
                    }),
            )
            .child(self.render_status_bar(cx))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Editor,
    /// The table list at this index of `Workspace::table_lists`.
    Tables(usize),
    /// The table-structure editor at this index of `Workspace::table_structures`.
    Structure(usize),
}

fn parse_panel_layout(value: &str) -> Option<(bool, bool, bool)> {
    let mut parts = value.split(',');
    let parse = |value: Option<&str>| match value? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    let layout = (
        parse(parts.next()),
        parse(parts.next()),
        parse(parts.next()),
    );
    if parts.next().is_some() {
        return None;
    }
    Some((layout.0?, layout.1?, layout.2?))
}

#[cfg(test)]
mod panel_layout_tests {
    use super::parse_panel_layout;

    #[test]
    fn parses_panel_visibility_settings() {
        assert_eq!(parse_panel_layout("1,0,1"), Some((true, false, true)));
        assert_eq!(parse_panel_layout("0,0,0"), Some((false, false, false)));
        assert_eq!(parse_panel_layout("1,1"), None);
        assert_eq!(parse_panel_layout("1,2,0"), None);
        assert_eq!(parse_panel_layout("1,0,1,1"), None);
    }
}

/// Where the rows of a single-table query come from, for editing them.
fn result_source(config: &ConnectionConfig, database: &str, sql: &str) -> Option<ResultSource> {
    let found = single_table_source(sql)?;
    let (database, table) = match (config.kind, found.qualifier) {
        (Dialect::MySql, Some(database)) => (database, found.table),
        (Dialect::PostgreSql, Some(schema)) => {
            (database.to_string(), format!("{schema}.{}", found.table))
        }
        (_, _) => (database.to_string(), found.table),
    };
    Some(ResultSource {
        config: config.clone(),
        database: database.into(),
        table: table.into(),
    })
}
