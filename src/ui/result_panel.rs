use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{TextSelection, actions::Cancel};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, h_resizable,
    input::{Escape, IndentInline, Input, InputEvent, InputState, OutdentInline, Search},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    resizable_panel,
    scroll::{Scrollbar, ScrollbarMode},
    searchable_list::SearchableVec,
    select::{SelectEvent, SelectState},
    tab::{Tab, TabBar},
    table::{ColumnSort, DataTable, TableEvent, TableState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::db;
use crate::models::{CellValue, ConnectionConfig, QueryResult};
use crate::sql::filter_sql::{FilterOperator, OrderDir, filtered_query_sql};
use crate::ui::dialog_center::DialogCentering;
use crate::ui::history_panel::HistoryPanel;
use crate::ui::result_grid::{ColumnFilter, ResultGrid, SaveCellEdit};
use crate::ui::row_details::RowDetails;
use crate::ui::saved_sql_panel::SavedSqlPanel;
use crate::ui::workspace::HEADER_HEIGHT;
use crate::ui::{
    card, copy_icon, dialog_title, enlarge_icon, key_icon, maximize_icon, minimize_icon, one_line,
    plus_icon, resize_grip, selectable_flash_text, selectable_highlighted_text, selectable_text,
    shrink_icon, thin_icon, unique_icon,
};

/// Lucide Eye, stroke-width 1 — 「查看」菜单项.
const EYE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/></svg>"#;

actions!(
    result_panel,
    [
        OpenResultFilters,
        ToggleTableFullscreen,
        ReloadResults,
        SelectAllRows
    ]
);

/// Key context while the result table (or its filter boxes) can receive shortcuts.
pub const RESULT_TABLE_CONTEXT: &str = "ResultTable";

/// Default DataTable header row height (`Size::Medium.table_row_height()`).
const DEFAULT_HEADER_HEIGHT: Pixels = px(32.);

/// Header height while the column filter boxes are shown under the names.
/// 4 (pt) + 24 (name) + 20 (xsmall input) + 8 (bottom = cell pl/pr).
const FILTER_HEADER_HEIGHT: Pixels = px(56.);

const COLUMNS_PANEL_WIDTH: Pixels = px(240.);
const COLUMNS_PANEL_MIN: Pixels = px(160.);
const COLUMNS_PANEL_MAX: Pixels = px(480.);

/// Same as kit icons, but stroke-width 1 (one px thinner).
const SEARCH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/></svg>"#;
pub(crate) const RELOAD_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>"#;
const COLUMNS_2_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/></svg>"#;
const DOWNLOAD_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/></svg>"#;

/// Mute-colored checkbox for the COLUMNS panel (stock Checkbox uses theme primary).
fn grey_checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    muted: Hsla,
    check_fg: Hsla,
) -> Stateful<Div> {
    let fill = if disabled {
        muted.opacity(0.5)
    } else {
        muted.opacity(0.7)
    };
    div()
        .id(id)
        .flex_none()
        .size_3()
        .rounded(px(3.))
        .bg(if checked { fill } else { muted.opacity(0.25) })
        .flex()
        .items_center()
        .justify_center()
        .when(!disabled, |this| this.cursor_pointer())
        .when(checked, |this| {
            this.child(Icon::new(IconName::Check).size_2().text_color(check_fg))
        })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResultTab {
    #[default]
    ResultSet,
    ExplainPlan,
    Ast,
    History,
    Saved,
}

impl ResultTab {
    const ALL: [ResultTab; 5] = [
        ResultTab::ResultSet,
        ResultTab::ExplainPlan,
        ResultTab::Ast,
        ResultTab::History,
        ResultTab::Saved,
    ];

    fn label(self) -> &'static str {
        match self {
            ResultTab::ResultSet => "结果集",
            ResultTab::ExplainPlan => "执行计划",
            ResultTab::Ast => "AST",
            ResultTab::History => "SQL 历史",
            ResultTab::Saved => "已保存 SQL",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            ResultTab::ResultSet => "执行后显示结果表格、耗时和错误信息",
            ResultTab::ExplainPlan => "执行后显示 EXPLAIN 执行计划",
            ResultTab::Ast => "检查后显示 AST JSON",
            ResultTab::History | ResultTab::Saved => "",
        }
    }
}

/// The table a result set was read from, when its rows map back to table rows.
#[derive(Clone)]
pub struct ResultSource {
    pub config: ConnectionConfig,
    pub database: SharedString,
    pub table: SharedString,
}

pub struct EditRowRequest {
    pub source: Option<ResultSource>,
    pub columns: Vec<String>,
    /// One or more rows to delete (multi-select).
    pub rows: Vec<Vec<CellValue>>,
}

/// Save from the row-details dialog (one or more column changes).
pub struct SaveRowRequest {
    pub source: Option<ResultSource>,
    pub columns: Vec<String>,
    pub row: Vec<CellValue>,
    pub row_ix: usize,
    /// `(column name, new value)`; `None` value means SQL NULL.
    pub changes: Vec<(String, Option<String>)>,
    /// Open row-details dialog body; failures are shown here instead of closing.
    pub details: WeakEntity<RowDetails>,
}

/// Save a newly entered row from the row-details-style dialog.
pub struct CreateRowRequest {
    pub source: Option<ResultSource>,
    pub changes: Vec<(String, Option<String>)>,
    /// Open create-row dialog body; failures are shown here instead of closing.
    pub details: WeakEntity<RowDetails>,
}

pub enum ResultPanelEvent {
    /// 「删除」 was chosen for the selected row(s).
    DeleteRow(EditRowRequest),
    /// Row-details「保存」: multi-column UPDATE for one row.
    SaveRow(SaveRowRequest),
    /// Create-row dialog「保存」: INSERT one row.
    CreateRow(CreateRowRequest),
    /// Re-run the result query and update rows in place (keeps COLUMNS / fullscreen).
    Reload,
    /// Table fullscreen toggled; Workspace should re-layout.
    ToggleFullscreen,
}

struct ResultSet {
    table: Entity<TableState<ResultGrid>>,
    /// The statement whose rows these are, on one line (footer).
    sql: SharedString,
    /// Full SQL to re-run for refresh.
    query: String,
    /// SQL that produced this result set; header filters only append to it.
    base_query: String,
    config: ConnectionConfig,
    database: SharedString,
    columns: usize,
    elapsed_ms: u128,
    /// Watch the column filter boxes while filtering is on.
    filter_subscriptions: Vec<Subscription>,
    /// Enter watchers for open in-cell edits, keyed by `(row_ix, col_ix)`.
    edit_subscriptions: HashMap<(usize, usize), Subscription>,
    source: Option<ResultSource>,
    _subscription: Subscription,
}

/// Right-click menu anchored on a result cell (built-in table menu only handles row clicks).
struct CellContextMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _dismiss: Subscription,
}

/// Query output: result set, explain plan, AST and SQL history tabs.
pub struct ResultPanel {
    active: ResultTab,
    history: Entity<HistoryPanel>,
    saved: Entity<SavedSqlPanel>,
    message: Option<SharedString>,
    result_set: Option<ResultSet>,
    /// COLUMNS side panel next to the result toolbar.
    columns_panel_open: bool,
    /// Filter box under the COLUMNS header (shown after clicking search).
    columns_search: Option<Entity<InputState>>,
    columns_search_open: bool,
    /// Brief highlight on the footer SQL after copy.
    sql_copied_flash: bool,
    /// Result table fills the workspace content area.
    table_fullscreen: bool,
    cell_menu: Option<CellContextMenu>,
    /// Owns ResultTable shortcuts without focusing DataTable (avoids keyboard focus ring).
    result_table_focus: FocusHandle,
    /// Filter column whose Enter triggered a reload; refocused when it lands.
    pending_filter_focus: Option<usize>,
}

impl EventEmitter<ResultPanelEvent> for ResultPanel {}

impl ResultPanel {
    pub fn new(
        history: Entity<HistoryPanel>,
        saved: Entity<SavedSqlPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            active: ResultTab::default(),
            history,
            saved,
            message: None,
            result_set: None,
            columns_panel_open: false,
            columns_search: None,
            columns_search_open: false,
            sql_copied_flash: false,
            table_fullscreen: false,
            cell_menu: None,
            result_table_focus: cx.focus_handle(),
            pending_filter_focus: None,
        }
    }

    /// Whether the result table is expanded to fill the workspace content area.
    pub fn is_table_fullscreen(&self) -> bool {
        self.table_fullscreen
    }

    fn toggle_table_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table_fullscreen = !self.table_fullscreen;
        // TabBar / layout remount leave focus outside ResultTable; restore so ⌘I etc. keep working.
        if self.result_set.is_some() {
            window.focus(&self.result_table_focus, cx);
        }
        cx.emit(ResultPanelEvent::ToggleFullscreen);
        cx.notify();
    }

    pub fn exit_table_fullscreen(&mut self, cx: &mut Context<Self>) {
        if !self.table_fullscreen {
            return;
        }
        self.table_fullscreen = false;
        cx.emit(ResultPanelEvent::ToggleFullscreen);
        cx.notify();
    }

    pub fn show(
        &mut self,
        tab: ResultTab,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.active = tab;
        self.message = Some(message.into());
        self.exit_table_fullscreen(cx);
        cx.notify();
    }

    pub fn show_result(
        &mut self,
        sql: &str,
        result: QueryResult,
        config: ConnectionConfig,
        database: SharedString,
        source: Option<ResultSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (columns, elapsed_ms) = (result.columns.len(), result.elapsed.as_millis());
        let panel = cx.entity().downgrade();
        let on_sort = {
            let panel = panel.clone();
            move |col_ix: usize, sort: ColumnSort, window: &mut Window, cx: &mut App| {
                _ = panel.update(cx, |this, cx| {
                    this.apply_sort(col_ix, sort, window, cx);
                });
            }
        };
        let grid = ResultGrid::new(result, on_sort);
        // cell_selectable so double-click emits DoubleClickedCell (not only DoubleClickedRow).
        let table = cx.new(|cx| {
            TableState::new(grid, window, cx)
                .cell_selectable(true)
                .row_header(false)
                .col_movable(false)
        });
        let subscription = cx.subscribe_in(
            &table,
            window,
            |this, table, event: &TableEvent, window, cx| {
                match event {
                    TableEvent::DoubleClickedCell(row_ix, _)
                    | TableEvent::DoubleClickedRow(row_ix) => {
                        this.open_row_details(*row_ix, window, cx);
                    }
                    TableEvent::SelectRow(row_ix) => {
                        TextSelection::clear(window, cx);
                        table.update(cx, |table, cx| {
                            if table.delegate_mut().on_row_selected(*row_ix) {
                                cx.notify();
                            }
                        });
                    }
                    TableEvent::SelectCell(row_ix, _) => {
                        // Shift/⌘ already handled in row mouse_down (`extending`).
                        // Plain first click: select the whole row (table alone escalates only on re-click).
                        TextSelection::clear(window, cx);
                        table.update(cx, |table, cx| {
                            let grid = table.delegate_mut();
                            if std::mem::take(&mut grid.extending) {
                                return;
                            }
                            grid.select_single_row(*row_ix);
                            cx.notify();
                        });
                    }
                    TableEvent::SelectColumn(_) | TableEvent::ClearSelection => {
                        TextSelection::clear(window, cx);
                        table.update(cx, |table, cx| {
                            if table.delegate_mut().clear_multi_select() {
                                cx.notify();
                            }
                        });
                    }
                    TableEvent::RightClickedCell(row_ix, col_ix) => {
                        TextSelection::clear(window, cx);
                        table.update(cx, |table, cx| {
                            let grid = table.delegate_mut();
                            if !grid.is_row_selected(*row_ix) {
                                grid.select_single_row(*row_ix);
                                cx.notify();
                            }
                        });
                        this.open_table_menu(Some(*row_ix), table, window, cx);
                        let _ = col_ix;
                    }
                    TableEvent::RightClickedRow(Some(row_ix)) => {
                        TextSelection::clear(window, cx);
                        table.update(cx, |table, cx| {
                            let grid = table.delegate_mut();
                            if !grid.is_row_selected(*row_ix) {
                                grid.select_single_row(*row_ix);
                                cx.notify();
                            }
                        });
                        this.open_table_menu(Some(*row_ix), table, window, cx);
                    }
                    // Also emitted on left-click selection; do not open a menu.
                    TableEvent::RightClickedRow(None) => {}
                    _ => {}
                }
            },
        );
        self.result_set = Some(ResultSet {
            table: table.clone(),
            sql: one_line(sql).into(),
            query: sql.to_string(),
            base_query: sql.to_string(),
            config,
            database,
            columns,
            elapsed_ms,
            filter_subscriptions: Vec::new(),
            edit_subscriptions: HashMap::new(),
            source: source.clone(),
            _subscription: subscription,
        });
        self.active = ResultTab::ResultSet;
        self.message = None;
        self.columns_panel_open = false;
        self.columns_search = None;
        self.columns_search_open = false;
        self.sql_copied_flash = false;
        self.cell_menu = None;
        if let Some(source) = source {
            self.load_primary_key(source, table.clone(), cx);
        }
        // Prefer ResultTable shortcuts without DataTable's keyboard focus-visible ring.
        window.focus(&self.result_table_focus, cx);
        cx.notify();
    }

    /// Fetches table PK / UNIQUE columns and marks them on the grid (silent on error).
    fn load_primary_key(
        &mut self,
        source: ResultSource,
        table: Entity<TableState<ResultGrid>>,
        cx: &mut Context<Self>,
    ) {
        let meta = cx.background_spawn(db::table_meta(
            source.config.clone(),
            source.database.to_string(),
            source.table.to_string(),
        ));
        cx.spawn(async move |this, cx| {
            let Ok(meta) = meta.await else {
                return;
            };
            _ = this.update(cx, |this, cx| {
                let Some(set) = &this.result_set else {
                    return;
                };
                // Ignore stale replies after a newer result replaced the table.
                if !set.table.entity_id().eq(&table.entity_id()) {
                    return;
                }
                set.table.update(cx, |table, cx| {
                    table.delegate_mut().set_primary_key(meta.primary_key);
                    table
                        .delegate_mut()
                        .set_auto_increment_columns(meta.auto_increment_columns);
                    table.delegate_mut().set_unique_columns(meta.unique_columns);
                    table.refresh(cx);
                    cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn flash_sql_copied(&mut self, cx: &mut Context<Self>) {
        self.sql_copied_flash = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            _ = this.update(cx, |this, cx| {
                this.sql_copied_flash = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_columns_panel(&mut self, cx: &mut Context<Self>) {
        self.columns_panel_open = !self.columns_panel_open;
        if !self.columns_panel_open {
            self.columns_search_open = false;
        }
        cx.notify();
    }

    fn toggle_columns_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.columns_search_open = !self.columns_search_open;
        if self.columns_search_open && self.columns_search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索列…"));
            // Re-render the panel list as the filter text changes.
            cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            self.columns_search = Some(input);
        }
        if self.columns_search_open {
            if let Some(input) = &self.columns_search {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        cx.notify();
    }

    /// SQL and connection used to produce the current result set, for refresh.
    pub fn refresh_target(&self) -> Option<(String, ConnectionConfig, SharedString)> {
        let set = self.result_set.as_ref()?;
        Some((set.query.clone(), set.config.clone(), set.database.clone()))
    }

    /// Whether the result panel currently holds a live table (not only a message).
    pub fn has_result_set(&self) -> bool {
        self.result_set.is_some()
    }

    /// Apply a re-run result to the existing table, preserving COLUMNS visibility.
    ///
    /// Panics if there is no live result set; call [`Self::has_result_set`] first.
    pub fn apply_reloaded_result(
        &mut self,
        sql: &str,
        result: QueryResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_filter_focus = self.pending_filter_focus.take();
        let Some(set) = &mut self.result_set else {
            return;
        };
        let columns = result.columns.len();
        let elapsed_ms = result.elapsed.as_millis();
        set.sql = one_line(sql).into();
        set.query = sql.to_string();
        set.columns = columns;
        set.elapsed_ms = elapsed_ms;
        set.edit_subscriptions.clear();
        set.table.update(cx, |table, cx| {
            table.delegate_mut().replace_query_result(result, cx);
            table.refresh(cx);
            cx.notify();
        });
        // Re-wire filter Change watchers if column filters survived the reload.
        set.filter_subscriptions.clear();
        let table = set.table.clone();
        let filter_inputs = table.read(cx).delegate().filter_inputs();
        if let Some(inputs) = &filter_inputs {
            let mut subscriptions: Vec<Subscription> = inputs
                .iter()
                .enumerate()
                .map(|(ix, input)| {
                    let table = table.clone();
                    cx.subscribe(input, move |this, _, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            this.cancel_all_cell_edits(cx);
                            table.update(cx, |table, cx| {
                                table.delegate_mut().refresh_rows(cx);
                                cx.notify();
                            });
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            this.pending_filter_focus = Some(ix);
                            this.apply_filter_sql(cx);
                        }
                        _ => {}
                    })
                })
                .collect();
            if let Some(operators) = table.read(cx).delegate().filter_operators() {
                subscriptions.extend(Self::operator_subscriptions(&table, &operators, cx));
            }
            set.filter_subscriptions = subscriptions;
        }
        self.message = None;
        self.active = ResultTab::ResultSet;
        self.sql_copied_flash = false;
        // After a filter Enter, give the caret back to that filter box.
        let refocused = pending_filter_focus
            .and_then(|ix| {
                filter_inputs
                    .as_ref()
                    .and_then(|inputs| inputs.get(ix).cloned())
            })
            .map(|input| input.update(cx, |input, cx| input.focus(window, cx)))
            .is_some();
        if !refocused {
            window.focus(&self.result_table_focus, cx);
        }
        cx.notify();
    }

    /// Table right-click menu: view row (when a row is targeted) + reload.
    fn open_table_menu(
        &mut self,
        row_ix: Option<usize>,
        table: &Entity<TableState<ResultGrid>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        let panel = cx.entity().downgrade();
        let soft = |label: SharedString| {
            PopupMenuItem::element(move |_, cx| {
                div()
                    .child(
                        selectable_text(label.clone(), &label)
                            .text_sm()
                            .text_color(cx.theme().foreground),
                    )
            })
        };
        let icon_color = cx.theme().foreground;
        let grid = table.read(cx).delegate();
        let mut rows = grid.selected_row_values();
        if rows.is_empty() {
            if let Some(row_ix) = row_ix {
                if let Some(row) = grid.row(row_ix).cloned() {
                    rows.push(row);
                }
            }
        }
        let menu = PopupMenu::build(window, cx, |menu, _, _| {
            let menu = if let Some(row_ix) = row_ix {
                let mut menu = menu.item(
                    soft("查看".into())
                        .icon(Icon::default().data(EYE_ICON).text_color(icon_color))
                        .on_click({
                            let panel = panel.clone();
                            move |_, window, cx| {
                                _ = panel.update(cx, |this, cx| {
                                    this.open_row_details(row_ix, window, cx);
                                });
                            }
                        }),
                );
                if !rows.is_empty() {
                    menu = menu.item(
                        soft("删除".into())
                            .icon(Icon::new(IconName::Trash).text_color(icon_color))
                            .on_click({
                                let panel = panel.clone();
                                let rows = rows.clone();
                                move |_, _, cx| {
                                    _ = panel.update(cx, |this, cx| {
                                        let source =
                                            this.result_set.as_ref().and_then(|s| s.source.clone());
                                        let columns = this
                                            .result_set
                                            .as_ref()
                                            .map(|s| s.table.read(cx).delegate().columns().to_vec())
                                            .unwrap_or_default();
                                        cx.emit(ResultPanelEvent::DeleteRow(EditRowRequest {
                                            source,
                                            columns,
                                            rows: rows.clone(),
                                        }));
                                    });
                                }
                            }),
                    );
                }
                menu.separator()
            } else {
                menu
            };
            menu.item(
                soft("刷新".into())
                    .icon(Icon::default().data(RELOAD_ICON).text_color(icon_color))
                    .on_click({
                        let panel = panel.clone();
                        move |_, _, cx| {
                            _ = panel.update(cx, |_, cx| cx.emit(ResultPanelEvent::Reload));
                        }
                    }),
            )
        });
        menu.focus_handle(cx).focus(window, cx);
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.cell_menu = None;
            cx.notify();
        });
        self.cell_menu = Some(CellContextMenu {
            menu,
            position,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    /// Dialog: create a new row using the current result's columns.
    fn open_new_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &self.result_set else {
            return;
        };
        let source = set.source.clone();
        let grid = set.table.read(cx).delegate();
        let columns = grid.columns().to_vec();
        let primary_key: Vec<bool> = (0..columns.len())
            .map(|ix| grid.is_primary_key(ix))
            .collect();
        let auto_increment: Vec<bool> = (0..columns.len())
            .map(|ix| grid.is_auto_increment(ix))
            .collect();
        let unique: Vec<bool> = (0..columns.len())
            .map(|ix| grid.is_unique_column(ix))
            .collect();
        let values = vec![CellValue::Text(String::new()); columns.len()];
        let details = cx.new(|cx| {
            RowDetails::new_for_insert(
                columns,
                values,
                &primary_key,
                &unique,
                &auto_increment,
                window,
                cx,
            )
        });
        let panel = cx.entity().downgrade();
        let centering = DialogCentering::default();
        let fullscreen_was = std::rc::Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, window, cx| {
            let state = details.read(cx);
            let expanded = state.feedback_expanded();
            let fullscreen = state.fullscreen();
            if fullscreen_was.get() && !fullscreen {
                // Leaving fullscreen: the probes measured fullscreen
                // geometry; forget it so the dialog re-centers below.
                centering.reset();
            }
            fullscreen_was.set(fullscreen);
            let feedback = state
                .feedback()
                .map(|feedback| (feedback.message.clone(), cx.theme().danger));
            let save_details = details.clone();
            let tag_details = details.clone();
            let details_for_fullscreen = details.clone();
            let panel_save = panel.clone();
            let source = source.clone();
            let muted = cx.theme().muted_foreground;
            // Fullscreen geometry mirrors the row-details dialog: frame
            // corners land on the panels area below the workspace header.
            let dialog = if fullscreen {
                dialog.h(window.viewport_size().height - HEADER_HEIGHT - px(8.))
            } else {
                dialog
            };
            dialog
                .pt_0()
                .close_button(false)
                .title(
                    centering.title(
                        div()
                            .relative()
                            .child(dialog_title("新建行", cx))
                            // Top-right corner (the built-in close button is
                            // disabled above); strip centers it vertically.
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-8.))
                                    .flex()
                                    .items_center()
                                    .child(
                                        Button::new("create-row-fullscreen")
                                            .ghost()
                                            .with_size(px(24.))
                                            .p_0()
                                            .icon(if fullscreen {
                                                shrink_icon(muted)
                                            } else {
                                                enlarge_icon(muted)
                                            })
                                            .on_click(move |_, _, cx| {
                                                _ = details_for_fullscreen.update(
                                                    cx,
                                                    |details, cx| {
                                                        details.toggle_fullscreen(cx);
                                                    },
                                                );
                                            }),
                                    ),
                            ),
                    ),
                )
                .w(if fullscreen {
                    window.viewport_size().width
                } else {
                    px(600.)
                })
                .margin_top(if fullscreen {
                    HEADER_HEIGHT
                } else {
                    centering.margin_top(window)
                })
                .opacity(centering.reveal_opacity())
                .child(details.clone())
                .footer(
                    v_flex()
                        .relative()
                        .w_full()
                        .child(centering.footer_probe())
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .justify_end()
                                .child(
                                    Button::new("cancel-create-row")
                                        .outline()
                                        .label("取消")
                                        .on_click(|_, window, cx| window.close_dialog(cx)),
                                )
                                .children(feedback.as_ref().map(|_| {
                                    let tip = if expanded {
                                        "点击收起详情"
                                    } else {
                                        "点击查看详情"
                                    };
                                    let danger = cx.theme().danger;
                                    div()
                                        .id("create-row-feedback-tag")
                                        .cursor_pointer()
                                        .child(
                                            h_flex()
                                                .gap_1()
                                                .items_center()
                                                .child(
                                                    Icon::new(IconName::Info)
                                                        .xsmall()
                                                        .text_color(danger),
                                                )
                                                .child(
                                                    div().child(
                                                        selectable_text(
                                                            "create-row-failure-label",
                                                            "新建失败",
                                                        )
                                                        .text_sm()
                                                        .text_color(danger),
                                                    ),
                                                ),
                                        )
                                        .on_click(move |_, _, cx| {
                                            _ = tag_details.update(cx, |details, cx| {
                                                details.toggle_feedback_expanded(cx);
                                            });
                                        })
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tip).build(window, cx)
                                        })
                                }))
                                .child(div().flex_1())
                                .child(
                                    Button::new("save-create-row")
                                        .primary()
                                        .label("新建")
                                        .on_click(move |_, _, cx| {
                                            let changes = save_details.read(cx).changes(cx);
                                            _ = save_details.update(cx, |details, cx| {
                                                details.clear_feedback(cx);
                                            });
                                            _ = panel_save.update(cx, |_, cx| {
                                                cx.emit(ResultPanelEvent::CreateRow(
                                                    CreateRowRequest {
                                                        source: source.clone(),
                                                        changes,
                                                        details: save_details.downgrade(),
                                                    },
                                                ));
                                            });
                                        }),
                                ),
                        )
                        .when(expanded, |this| {
                            this.children(feedback.map(|(message, color)| {
                                h_flex()
                                    .id("create-row-feedback-detail")
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top_full()
                                    .mt(px(17.))
                                    .items_start()
                                    .gap_1()
                                    .w_full()
                                    .min_w_0()
                                    .pl_3()
                                    .pr_2()
                                    .pt_1()
                                    .pb_2()
                                    .bg(cx.theme().muted)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .rounded_b(cx.theme().radius_lg)
                                    .occlude()
                                    .child(
                                        div().flex_1().min_w_0().text_sm().text_color(color).child(
                                            selectable_text(
                                                "create-row-feedback-message",
                                                &message,
                                            ),
                                        ),
                                    )
                            }))
                        }),
                )
        });
    }

    /// Dialog: editable field/value form for one result row, with search.
    fn open_row_details(&mut self, row_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.cell_menu = None;
        let Some(set) = &self.result_set else {
            return;
        };
        let grid = set.table.read(cx).delegate();
        let Some(row) = grid.row(row_ix) else {
            return;
        };
        let columns = grid.columns().to_vec();
        let primary_key: Vec<bool> = (0..columns.len())
            .map(|ix| grid.is_primary_key(ix))
            .collect();
        let unique: Vec<bool> = (0..columns.len())
            .map(|ix| grid.is_unique_column(ix))
            .collect();
        let values: Vec<CellValue> = columns
            .iter()
            .enumerate()
            .map(|(col_ix, _)| {
                if let Some(edit) = grid.edit_at(row_ix, col_ix) {
                    let text = edit.input.read(cx).value().to_string();
                    if text.is_empty() {
                        CellValue::Null
                    } else {
                        CellValue::Text(text)
                    }
                } else {
                    row.get(col_ix).cloned().unwrap_or(CellValue::Null)
                }
            })
            .collect();
        let original_row = values.clone();

        let details =
            cx.new(|cx| RowDetails::new(columns, values, &primary_key, &unique, window, cx));
        let panel = cx.entity().downgrade();
        let centering = DialogCentering::default();
        let fullscreen_was = std::rc::Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, window, cx| {
            let details_for_save = details.clone();
            let details_for_delete = details.clone();
            let details_for_tag = details.clone();
            let details_for_fullscreen = details.clone();
            let panel_save = panel.clone();
            let panel_delete = panel.clone();
            let original_for_save = original_row.clone();
            let original_for_delete = original_row.clone();
            let state = details.read(cx);
            let expanded = state.feedback_expanded();
            let fullscreen = state.fullscreen();
            if fullscreen_was.get() && !fullscreen {
                // Leaving fullscreen: the probes measured fullscreen
                // geometry; forget it so the dialog re-centers below.
                centering.reset();
            }
            fullscreen_was.set(fullscreen);
            let feedback = state
                .feedback()
                .map(|f| (f.message.clone(), cx.theme().danger));
            // Fullscreen: fix the surface height so the frame's corners
            // land on the panels area below the workspace header (top at
            // the header's bottom edge, bottom 8px above the window edge,
            // matching the content area's px_4 / pb_2 insets horizontally).
            let dialog = if fullscreen {
                dialog.h(window.viewport_size().height - HEADER_HEIGHT - px(8.))
            } else {
                dialog
            };
            let muted = cx.theme().muted_foreground;
            dialog
                .pt_0()
                .close_button(false)
                // No overflow_hidden: absolute detail hangs below the footer out of flow.
                .title(
                    centering.title(
                        div()
                            .relative()
                            .child(dialog_title("行详情", cx))
                            // Top-right corner, where the built-in close
                            // button used to sit (now disabled above). The
                            // strip stretches over the title bar's full
                            // height so the button centers vertically; its
                            // -8 right offset compensates the title area's
                            // 16px side padding, landing the button 8px
                            // from the dialog's right edge like the old X.
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-8.))
                                    .flex()
                                    .items_center()
                                    .child(
                                        Button::new("row-details-fullscreen")
                                            .ghost()
                                            .with_size(px(24.))
                                            .p_0()
                                            .icon(if fullscreen {
                                                shrink_icon(muted)
                                            } else {
                                                enlarge_icon(muted)
                                            })
                                            .on_click(move |_, _, cx| {
                                                _ = details_for_fullscreen.update(
                                                    cx,
                                                    |details, cx| {
                                                        details.toggle_fullscreen(cx);
                                                    },
                                                );
                                            }),
                                    ),
                            ),
                    ),
                )
                .w(if fullscreen {
                    window.viewport_size().width
                } else {
                    px(600.)
                })
                .margin_top(if fullscreen {
                    HEADER_HEIGHT
                } else {
                    centering.margin_top(window)
                })
                .opacity(centering.reveal_opacity())
                .child(details.clone())
                .footer(
                    v_flex()
                        .relative()
                        .w_full()
                        .child(centering.footer_probe())
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .justify_end()
                                .child(
                                    Button::new("close-row-details")
                                        .outline()
                                        .label("关闭")
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                        }),
                                )
                                .children(feedback.as_ref().map(|_| {
                                    let tip = if expanded {
                                        "点击收起详情"
                                    } else {
                                        "点击查看详情"
                                    };
                                    let tag_details = details_for_tag.clone();
                                    let danger = cx.theme().danger;
                                    div()
                                        .id("row-details-feedback-tag")
                                        .cursor_pointer()
                                        .child(
                                            h_flex()
                                                .gap_1()
                                                .items_center()
                                                .child(
                                                    Icon::new(IconName::Info)
                                                        .xsmall()
                                                        .text_color(danger),
                                                )
                                                .child(
                                                    div().child(
                                                        selectable_text(
                                                            "edit-row-failure-label",
                                                            "保存失败",
                                                        )
                                                        .text_sm()
                                                        .text_color(danger),
                                                    ),
                                                ),
                                        )
                                        .on_click(move |_, _, cx| {
                                            _ = tag_details.update(cx, |details, cx| {
                                                details.toggle_feedback_expanded(cx);
                                            });
                                        })
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tip).build(window, cx)
                                        })
                                }))
                                .child(div().flex_1())
                                .child(
                                    Button::new("delete-row-details")
                                        .danger()
                                        .label("删除")
                                        .on_click(move |_, window, cx| {
                                            window.close_dialog(cx);
                                            _ = panel_delete.update(cx, |this, cx| {
                                                let source = this
                                                    .result_set
                                                    .as_ref()
                                                    .and_then(|s| s.source.clone());
                                                let columns =
                                                    details_for_delete.read(cx).columns().to_vec();
                                                cx.emit(ResultPanelEvent::DeleteRow(
                                                    EditRowRequest {
                                                        source,
                                                        columns,
                                                        rows: vec![original_for_delete.clone()],
                                                    },
                                                ));
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("save-row-details")
                                        .primary()
                                        .label("保存")
                                        .on_click(move |_, window, cx| {
                                            let changes = details_for_save.read(cx).changes(cx);
                                            if changes.is_empty() {
                                                window.close_dialog(cx);
                                                return;
                                            }
                                            _ = details_for_save.update(cx, |details, cx| {
                                                details.clear_feedback(cx);
                                            });
                                            _ = panel_save.update(cx, |this, cx| {
                                                let source = this
                                                    .result_set
                                                    .as_ref()
                                                    .and_then(|s| s.source.clone());
                                                let columns =
                                                    details_for_save.read(cx).columns().to_vec();
                                                cx.emit(ResultPanelEvent::SaveRow(
                                                    SaveRowRequest {
                                                        source,
                                                        columns,
                                                        row: original_for_save.clone(),
                                                        row_ix,
                                                        changes,
                                                        details: details_for_save.downgrade(),
                                                    },
                                                ));
                                            });
                                        }),
                                ),
                        )
                        .when(expanded, |this| {
                            this.children(feedback.map(|(msg, color)| {
                                h_flex()
                                    .id("row-details-feedback-detail")
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top_full()
                                    .mt(px(17.))
                                    .items_start()
                                    .gap_1()
                                    .w_full()
                                    .min_w_0()
                                    .pl_3()
                                    .pr_2()
                                    .pt_1()
                                    .pb_2()
                                    .bg(cx.theme().muted)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .rounded_b(cx.theme().radius_lg)
                                    .occlude()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .max_h(px(96.))
                                            .overflow_hidden()
                                            .text_xs()
                                            .text_color(color)
                                            .child(
                                                selectable_text("row-details-feedback-text", &msg)
                                                    .text_xs(),
                                            ),
                                    )
                                    .child(
                                        Button::new("copy-row-details-feedback")
                                            .ghost()
                                            .xsmall()
                                            .icon(copy_icon())
                                            .text_color(cx.theme().muted_foreground)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    msg.to_string(),
                                                ))
                                            }),
                                    )
                            }))
                        }),
                )
        });
        cx.notify();
    }

    pub fn cancel_all_cell_edits(&mut self, cx: &mut Context<Self>) {
        let Some(set) = &mut self.result_set else {
            return;
        };
        set.edit_subscriptions.clear();
        set.table.update(cx, |table, cx| {
            table.delegate_mut().cancel_edit();
            cx.notify();
        });
    }

    /// Updates one displayed cell after a successful single-column UPDATE.
    pub fn apply_cell(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        value: CellValue,
        cx: &mut Context<Self>,
    ) {
        let Some(set) = &self.result_set else {
            return;
        };
        let table = set.table.clone();
        let flash = table.update(cx, |table, cx| {
            table.delegate_mut().apply_cell(row_ix, col_ix, value);
            let done = !table.delegate().is_editing_row(row_ix);
            if done {
                table.delegate_mut().flash_saved(row_ix);
            }
            cx.notify();
            done
        });
        if !flash {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            _ = this.update(cx, |this, cx| {
                let Some(set) = &this.result_set else {
                    return;
                };
                set.table.update(cx, |table, cx| {
                    table.delegate_mut().clear_saved_flash(row_ix);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Moves focus to the next/previous column filter; scrolls that column into view.
    fn focus_adjacent_filter(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(set) = &self.result_set else {
            return;
        };
        let table = set.table.clone();
        let Some(col_ix) = table.update(cx, |table, cx| {
            table.delegate().focus_adjacent_filter(forward, window, cx)
        }) else {
            return;
        };
        table.update(cx, |table, cx| {
            if let Some(table_col) = table.delegate().table_col_for_data(col_ix) {
                table.scroll_to_col(table_col, cx);
            }
        });
    }

    /// Rebuilds the SELECT from column filters / sort and re-runs it against
    /// the database (table-source result sets only).
    fn apply_filter_sql(&mut self, cx: &mut Context<Self>) {
        let Some(sql) = self.rebuild_source_sql(cx) else {
            return;
        };
        if let Some(set) = &mut self.result_set {
            set.query = sql.clone();
            set.sql = one_line(&sql).into();
        }
        cx.emit(ResultPanelEvent::Reload);
        cx.notify();
    }

    /// Header sort: with a table source, rewrite ORDER BY and reload; otherwise sort in memory.
    fn apply_sort(
        &mut self,
        _col_ix: usize,
        _sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_filter_focus = None;
        let Some(set) = &self.result_set else {
            return;
        };
        if set.source.is_none() {
            set.table.update(cx, |table, cx| {
                table.delegate_mut().refresh_rows(cx);
                cx.notify();
            });
            return;
        }
        let Some(sql) = self.rebuild_source_sql(cx) else {
            return;
        };
        if let Some(set) = &mut self.result_set {
            set.query = sql.clone();
            set.sql = one_line(&sql).into();
        }
        cx.emit(ResultPanelEvent::Reload);
        cx.notify();
    }

    /// The base query plus header filter / sort additions, or `None` when the
    /// result did not come from a single table.
    fn rebuild_source_sql(&self, cx: &App) -> Option<String> {
        let set = self.result_set.as_ref()?;
        set.source.as_ref()?;
        let grid = set.table.read(cx).delegate();
        let pairs = grid.filter_pairs(cx);
        let order = match grid.sort() {
            Some((ix, ColumnSort::Ascending)) => grid
                .columns()
                .get(ix)
                .map(|name| (name.as_str(), OrderDir::Asc)),
            Some((ix, ColumnSort::Descending)) => grid
                .columns()
                .get(ix)
                .map(|name| (name.as_str(), OrderDir::Desc)),
            _ => None,
        };
        Some(filtered_query_sql(
            set.config.kind,
            &set.base_query,
            &pairs,
            order,
        ))
    }

    /// Opens column filters if they are not already shown (⌘F).
    fn open_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &self.result_set else {
            return;
        };
        if set.table.read(cx).delegate().is_filtering() {
            return;
        }
        self.toggle_filters(window, cx);
    }

    /// Subscriptions that re-run the local row filter when an operator changes.
    fn operator_subscriptions(
        table: &Entity<TableState<ResultGrid>>,
        operators: &[Entity<SelectState<SearchableVec<SharedString>>>],
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        operators
            .iter()
            .map(|operator| {
                let table = table.clone();
                cx.subscribe(
                    operator,
                    move |this, _, event: &SelectEvent<SearchableVec<SharedString>>, cx| {
                        if matches!(event, SelectEvent::Confirm(_)) {
                            this.cancel_all_cell_edits(cx);
                            table.update(cx, |table, cx| {
                                table.delegate_mut().refresh_rows(cx);
                                cx.notify();
                            });
                            cx.notify();
                        }
                    },
                )
            })
            .collect()
    }

    /// Shows a filter box under every column name, or hides them and shows all rows again.
    fn toggle_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &mut self.result_set else {
            return;
        };
        let table = set.table.clone();
        // Filtering rebuilds the row list; drop open edits so indices stay valid.
        set.edit_subscriptions.clear();
        if table.read(cx).delegate().is_filtering() {
            self.pending_filter_focus = None;
            set.filter_subscriptions.clear();
            table.update(cx, |table, cx| {
                table.delegate_mut().set_filters(None, cx);
                cx.notify();
            });
            // Clear only the header-filter additions: restore the query that
            // produced this table (its own conditions stay) and re-run it.
            if set.query != set.base_query {
                set.query = set.base_query.clone();
                set.sql = one_line(&set.base_query).into();
                cx.emit(ResultPanelEvent::Reload);
            } else {
                set.sql = one_line(&set.query).into();
            }
        } else {
            let like_ix = FilterOperator::LABELS
                .iter()
                .position(|label| *label == "like")
                .unwrap_or_default();
            let filters: Vec<ColumnFilter> = (0..set.columns)
                .map(|_| {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder("过滤"));
                    let operator = cx.new(|cx| {
                        SelectState::new(
                            SearchableVec::new(
                                FilterOperator::LABELS
                                    .iter()
                                    .map(|label| SharedString::from(*label))
                                    .collect::<Vec<_>>(),
                            ),
                            Some(IndexPath::new(like_ix)),
                            window,
                            cx,
                        )
                        .searchable(false)
                    });
                    ColumnFilter { input, operator }
                })
                .collect();
            let inputs: Vec<Entity<InputState>> =
                filters.iter().map(|filter| filter.input.clone()).collect();
            let operators: Vec<Entity<SelectState<SearchableVec<SharedString>>>> = filters
                .iter()
                .map(|filter| filter.operator.clone())
                .collect();
            let mut subscriptions: Vec<Subscription> = inputs
                .iter()
                .enumerate()
                .map(|(ix, input)| {
                    let table = table.clone();
                    cx.subscribe(input, move |this, _, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            this.cancel_all_cell_edits(cx);
                            table.update(cx, |table, cx| {
                                table.delegate_mut().refresh_rows(cx);
                                cx.notify();
                            });
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            this.pending_filter_focus = Some(ix);
                            this.apply_filter_sql(cx);
                        }
                        _ => {}
                    })
                })
                .collect();
            subscriptions.extend(Self::operator_subscriptions(&table, &operators, cx));
            set.filter_subscriptions = subscriptions;
            if let Some(first) = inputs.first() {
                first.update(cx, |input, cx| input.focus(window, cx));
            }
            table.update(cx, |table, cx| {
                table.delegate_mut().set_filters(Some(filters), cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Whether the result table (not a message) is what the result-set tab shows.
    fn shows_table(&self) -> bool {
        self.active == ResultTab::ResultSet && self.message.is_none() && self.result_set.is_some()
    }

    /// Drops a deleted row from the result set.
    pub fn remove_row(&mut self, row: &[CellValue], cx: &mut Context<Self>) {
        self.cancel_all_cell_edits(cx);
        if let Some(set) = &self.result_set {
            set.table.update(cx, |table, cx| {
                table.delegate_mut().remove_row(row);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn export_suggested_stem(&self) -> String {
        self.result_set
            .as_ref()
            .and_then(|set| set.source.as_ref())
            .map(|s| s.table.to_string())
            .unwrap_or_else(|| "result".into())
    }

    /// Write `contents` via the system save dialog (`extension` without the dot).
    fn save_export_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        contents: Vec<u8>,
        suggested: String,
        extension: &'static str,
        fail_title: &'static str,
    ) {
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = picked.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension(extension);
            }
            if let Err(err) = std::fs::write(&path, contents) {
                _ = this.update_in(cx, |_, window, cx| {
                    let detail = err.to_string();
                    let _ =
                        window.prompt(PromptLevel::Warning, fail_title, Some(&detail), &["好"], cx);
                });
            }
        })
        .detach();
    }

    /// Save the current result table as CSV via the system save dialog.
    fn export_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &self.result_set else {
            return;
        };
        let csv = set.table.read(cx).delegate().to_csv().into_bytes();
        let suggested = format!("{}.csv", self.export_suggested_stem());
        self.save_export_file(window, cx, csv, suggested, "csv", "导出 CSV 失败");
    }

    /// Save INSERT statements for the current result table.
    fn export_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &self.result_set else {
            return;
        };
        let kind = set.config.kind;
        let (database, table) = match &set.source {
            Some(source) => (Some(source.database.as_ref()), source.table.as_ref()),
            None => (None, "result"),
        };
        let sql = set
            .table
            .read(cx)
            .delegate()
            .to_insert_sql(kind, database, table)
            .into_bytes();
        let suggested = format!("{}.sql", self.export_suggested_stem());
        self.save_export_file(window, cx, sql, suggested, "sql", "导出 SQL 失败");
    }

    /// Save the current result table as an Excel workbook.
    fn export_excel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = &self.result_set else {
            return;
        };
        match set.table.read(cx).delegate().to_xlsx() {
            Ok(bytes) => {
                let suggested = format!("{}.xlsx", self.export_suggested_stem());
                self.save_export_file(window, cx, bytes, suggested, "xlsx", "导出 Excel 失败");
            }
            Err(err) => {
                let _ = window.prompt(
                    PromptLevel::Warning,
                    "导出 Excel 失败",
                    Some(&err),
                    &["好"],
                    cx,
                );
            }
        }
    }

    /// Vertical tool strip left of the result grid (table view selected; others placeholders).
    /// Top padding matches header height so icon tops sit on the header bottom edge.
    fn render_result_toolbar(&self, filtering: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let header_h = if filtering {
            FILTER_HEADER_HEIGHT
        } else {
            DEFAULT_HEADER_HEIGHT
        };
        let panel = cx.entity().downgrade();
        v_flex()
            .flex_none()
            .w(px(28.))
            .pt(header_h + px(2.))
            .px_1()
            .gap_1()
            .items_center()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("result-view-reload")
                    .ghost()
                    .with_size(px(20.))
                    .p_0()
                    .icon(thin_icon(RELOAD_ICON, muted))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ResultPanelEvent::Reload))),
            )
            .child(
                Button::new("result-view-columns")
                    .ghost()
                    .with_size(px(20.))
                    .p_0()
                    .icon(thin_icon(COLUMNS_2_ICON, muted))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_columns_panel(cx))),
            )
            .child(
                Button::new("result-view-download")
                    .ghost()
                    .with_size(px(20.))
                    .p_0()
                    .icon(thin_icon(DOWNLOAD_ICON, muted))
                    .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                        let panel_csv = panel.clone();
                        let panel_sql = panel.clone();
                        let panel_xlsx = panel.clone();
                        menu.item(PopupMenuItem::new("CSV").on_click(move |_, window, cx| {
                            _ = panel_csv.update(cx, |this, cx| this.export_csv(window, cx));
                        }))
                        .item(PopupMenuItem::new("SQL").on_click(move |_, window, cx| {
                            _ = panel_sql.update(cx, |this, cx| this.export_sql(window, cx));
                        }))
                        .item(PopupMenuItem::new("Excel").on_click(move |_, window, cx| {
                            _ = panel_xlsx.update(cx, |this, cx| this.export_excel(window, cx));
                        }))
                    }),
            )
    }

    /// COLUMNS side panel: checkboxes to show/hide result columns.
    fn render_columns_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(set) = &self.result_set else {
            return div().into_any_element();
        };
        let table = set.table.clone();
        let grid = table.read(cx).delegate();
        let columns = grid.columns().to_vec();
        let query = self
            .columns_search
            .as_ref()
            .map(|input| input.read(cx).value().to_lowercase())
            .unwrap_or_default();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let check_fg = cx.theme().background;
        let all_on = grid.all_columns_visible();
        let total = columns.len();

        let rows: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
            .map(|(ix, name)| {
                let checked = table.read(cx).delegate().is_column_visible(ix);
                let required = table.read(cx).delegate().is_column_required(ix);
                let is_pk = table.read(cx).delegate().is_primary_key(ix);
                let is_unique = table.read(cx).delegate().is_unique_column(ix);
                let type_label = table.read(cx).delegate().column_type_label(ix).to_string();
                let table = table.clone();
                let label = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .when(is_pk, |this| this.child(key_icon(muted).flex_none()))
                    .when(is_unique, |this| {
                        this.child(unique_icon(muted).with_size(px(12.)).flex_none())
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .line_height(relative(1.))
                            .text_color(muted)
                            .child(
                                selectable_highlighted_text(("col-vis-name", ix), name, &query)
                                    .text_sm(),
                            ),
                    )
                    .into_any_element();
                h_flex()
                    .id(("column-row", ix))
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .child(
                        grey_checkbox(("col-vis", ix), checked, required, muted, check_fg).when(
                            !required,
                            |this| {
                                this.on_click(cx.listener({
                                    let table = table.clone();
                                    move |_, _, _, cx| {
                                        table.update(cx, |table, cx| {
                                            table.delegate_mut().set_column_visible(ix, !checked);
                                            table.refresh(cx);
                                            cx.notify();
                                        });
                                        cx.notify();
                                    }
                                }))
                            },
                        ),
                    )
                    .child(label)
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .line_height(relative(1.))
                            .text_color(muted)
                            .child(selectable_text(("column-type-label", ix), &type_label)),
                    )
                    .into_any_element()
            })
            .collect();

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        grey_checkbox("col-vis-all", all_on, false, muted, check_fg).on_click(
                            cx.listener({
                                let table = table.clone();
                                move |_, _, _, cx| {
                                    table.update(cx, |table, cx| {
                                        table.delegate_mut().set_all_columns_visible(!all_on);
                                        table.refresh(cx);
                                        cx.notify();
                                    });
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .line_height(relative(1.))
                            .font_bold()
                            .text_color(muted)
                            .child(selectable_text(
                                "columns-menu-title",
                                &format!("COLUMNS ({total})"),
                            )),
                    )
                    .child(
                        Button::new("columns-search")
                            .ghost()
                            .xsmall()
                            .selected(self.columns_search_open)
                            .icon(Icon::new(IconName::Search).text_color(muted))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_columns_search(window, cx);
                            })),
                    ),
            )
            .when(self.columns_search_open, |this| {
                this.child(
                    div().px_2().py_1().border_b_1().border_color(border).child(
                        self.columns_search
                            .as_ref()
                            .map(|input| {
                                Input::new(input)
                                    .xsmall()
                                    .w_full()
                                    .rounded_none()
                                    .cleanable(true)
                                    .into_any_element()
                            })
                            .unwrap_or_else(|| div().into_any_element()),
                    ),
                )
            })
            .child(
                v_flex()
                    .id("columns-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_1()
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        match self.active {
            ResultTab::History => return self.history.clone().into_any_element(),
            ResultTab::Saved => return self.saved.clone().into_any_element(),
            _ => {}
        }
        if let (ResultTab::ResultSet, None, Some(result_set)) =
            (self.active, &self.message, &self.result_set)
        {
            let table = result_set.table.clone();
            let horizontal = table.read(cx).horizontal_scroll_handle.clone();
            let filtering = table.read(cx).delegate().is_filtering();
            let focus = self.result_table_focus.clone();
            return v_flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        // h_flex defaults to items_center; stretch so DataTable gets full height.
                        .items_stretch()
                        .child(self.render_result_toolbar(filtering, cx))
                        .child({
                            let table_pane = div()
                                .relative()
                                .size_full()
                                .min_h_0()
                                .min_w_0()
                                // Own focus handle: ResultTable shortcuts without DataTable focus ring.
                                .key_context(RESULT_TABLE_CONTEXT)
                                .track_focus(&focus)
                                // Empty viewport below data rows has no table hit target; open refresh-only menu.
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, _, window, cx| {
                                        let Some(set) = this.result_set.as_ref() else {
                                            return;
                                        };
                                        let table = set.table.clone();
                                        let targeted = {
                                            let state = table.read(cx);
                                            state.right_clicked_row().is_some()
                                                || state.right_clicked_cell().is_some()
                                        };
                                        if targeted {
                                            return;
                                        }
                                        TextSelection::clear(window, cx);
                                        this.open_table_menu(None, &table, window, cx);
                                    }),
                                )
                                .on_action(cx.listener(|this, _: &SaveCellEdit, window, cx| {
                                    let Some(set) = &this.result_set else {
                                        return;
                                    };
                                    set.table.update(cx, |table, cx| {
                                        table.delegate().defer_save_all(window, cx);
                                    });
                                }))
                                .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                                    let Some(set) = &this.result_set else {
                                        return;
                                    };
                                    set.table.update(cx, |table, cx| {
                                        if table.delegate_mut().select_all_rows() {
                                            cx.notify();
                                        }
                                    });
                                }))
                                // Filter inputs are not searchable; Input propagates Search (⌘F).
                                // OpenResultFilters / ReloadResults / ToggleTableFullscreen: card root.
                                .on_action(cx.listener(|this, _: &Search, window, cx| {
                                    this.open_filters(window, cx);
                                }))
                                // Single-line Input binds Tab → IndentInline; cycle filter boxes instead.
                                // Esc: filter first, else exit table fullscreen.
                                .when(filtering, |this| {
                                    this.on_action(cx.listener(
                                        |this, _: &IndentInline, window, cx| {
                                            this.focus_adjacent_filter(true, window, cx);
                                        },
                                    ))
                                    .on_action(cx.listener(
                                        |this, _: &OutdentInline, window, cx| {
                                            this.focus_adjacent_filter(false, window, cx);
                                        },
                                    ))
                                    .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                                        this.toggle_filters(window, cx);
                                    }))
                                    .on_action(cx.listener(|this, _: &Escape, window, cx| {
                                        this.toggle_filters(window, cx);
                                    }))
                                })
                                .when(self.table_fullscreen && !filtering, |this| {
                                    this.on_action(cx.listener(|this, _: &Cancel, _, cx| {
                                        this.exit_table_fullscreen(cx);
                                    }))
                                    .on_action(cx.listener(|this, _: &Escape, _, cx| {
                                        this.exit_table_fullscreen(cx);
                                    }))
                                })
                                .child(
                                    DataTable::new(&table)
                                        // stripe(true) also paints empty filler rows to fill the viewport.
                                        .stripe(false)
                                        .bordered(false)
                                        .scrollbar_visible(true, false)
                                        .when(filtering, |table| {
                                            table.header_row_height(FILTER_HEADER_HEIGHT)
                                        }),
                                )
                                // The table's own one fades out when idle (theme default), so wide
                                // results would look unscrollable.
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom_0()
                                        .h(Scrollbar::width())
                                        .child(
                                            Scrollbar::horizontal(&horizontal)
                                                .mode(ScrollbarMode::Always)
                                                .viewport_from_layout(),
                                        ),
                                );

                            if self.columns_panel_open {
                                h_resizable("result-columns")
                                    .with_handle_appearance(resize_grip::border_line())
                                    .child(
                                        resizable_panel()
                                            .size(COLUMNS_PANEL_WIDTH)
                                            .size_range(COLUMNS_PANEL_MIN..COLUMNS_PANEL_MAX)
                                            .child(self.render_columns_panel(cx)),
                                    )
                                    .child(
                                        resizable_panel()
                                            .size_range(px(200.)..Pixels::MAX)
                                            .child(table_pane),
                                    )
                                    .into_any_element()
                            } else {
                                table_pane.flex_1().into_any_element()
                            }
                        }),
                )
                .child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .gap_3()
                        .text_xs()
                        .text_color(muted)
                        .child(
                            h_flex()
                                .id("result-sql-row")
                                .group("result-sql")
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h_4()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(if self.sql_copied_flash {
                                            selectable_flash_text("result-sql", &result_set.sql)
                                                .text_xs()
                                        } else {
                                            selectable_text("result-sql", &result_set.sql).text_xs()
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .invisible()
                                        .group_hover("result-sql", |s| s.visible())
                                        .child({
                                            let sql = result_set.sql.clone();
                                            Button::new("copy-result-sql")
                                                .ghost()
                                                .xsmall()
                                                .icon(copy_icon())
                                                .text_color(muted)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(sql.to_string()),
                                                    );
                                                    this.flash_sql_copied(cx);
                                                }))
                                        }),
                                ),
                        )
                        .child(div().flex_none().child({
                            let grid = result_set.table.read(cx).delegate();
                            let rows = match (grid.row_count(), grid.total_row_count()) {
                                (shown, total) if shown == total => format!("{total} 行"),
                                (shown, total) => format!("{shown} / {total} 行"),
                            };
                            let summary = format!(
                                "{rows} · {} 列 · 耗时 {} ms",
                                result_set.columns, result_set.elapsed_ms
                            );
                            selectable_text("result-summary", &summary).text_xs()
                        })),
                )
                .into_any_element();
        }

        let body = match &self.message {
            Some(msg) => msg.clone(),
            None => self.active.placeholder().into(),
        };
        v_flex()
            .id("result-body")
            .flex_1()
            .overflow_y_scroll()
            .p_3()
            .text_sm()
            .text_color(muted)
            .child(selectable_text("result-message", &body).text_sm())
            .into_any_element()
    }
}

impl Render for ResultPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ix = ResultTab::ALL
            .iter()
            .position(|t| *t == self.active)
            .unwrap_or_default();
        let showing_table = self.shows_table();

        // TabBar suffix buttons sit outside the table pane; keep ResultTable context on the card
        // so ⌘I / ⌘F / Shift+Esc still work after clicking those controls (e.g. after fullscreen).
        let result_focus = self.result_table_focus.clone();
        card(cx)
            .when(showing_table, |this| {
                this.key_context(RESULT_TABLE_CONTEXT)
                    .track_focus(&result_focus)
                    .on_action(cx.listener(|this, _: &OpenResultFilters, window, cx| {
                        this.open_filters(window, cx);
                    }))
                    .on_action(cx.listener(|_, _: &ReloadResults, _, cx| {
                        cx.emit(ResultPanelEvent::Reload);
                    }))
                    .on_action(cx.listener(|this, _: &ToggleTableFullscreen, window, cx| {
                        this.toggle_table_fullscreen(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                        let Some(set) = &this.result_set else {
                            return;
                        };
                        set.table.update(cx, |table, cx| {
                            if table.delegate_mut().select_all_rows() {
                                cx.notify();
                            }
                        });
                    }))
            })
            .child(
                TabBar::new("result-tabs")
                    .underline()
                    .px_2()
                    .selected_index(active_ix)
                    .children(ResultTab::ALL.map(|t| Tab::new().label(t.label())))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.active = ResultTab::ALL[*ix];
                        this.message = None;
                        if this.active != ResultTab::ResultSet {
                            this.exit_table_fullscreen(cx);
                        }
                        cx.notify();
                    }))
                    .when(showing_table, |bar| {
                        let filtering = self
                            .result_set
                            .as_ref()
                            .is_some_and(|set| set.table.read(cx).delegate().is_filtering());
                        let muted = cx.theme().muted_foreground;
                        let fullscreen = self.table_fullscreen;
                        bar.suffix(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(
                                    Button::new("filter-results")
                                        .ghost()
                                        .with_size(px(22.))
                                        .p_0()
                                        .icon(thin_icon(SEARCH_ICON, muted))
                                        .selected(filtering)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_filters(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("result-tab-new-row")
                                        .ghost()
                                        .with_size(px(22.))
                                        .p_0()
                                        .icon(plus_icon(muted))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_new_row(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("result-table-fullscreen")
                                        .ghost()
                                        .with_size(px(22.))
                                        .p_0()
                                        .icon(if fullscreen {
                                            minimize_icon(muted)
                                        } else {
                                            maximize_icon(muted)
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_table_fullscreen(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(self.render_body(cx))
            .children(self.cell_menu.as_ref().map(|cell| {
                deferred(
                    anchored()
                        .position(cell.position)
                        .snap_to_window_with_margin(px(8.))
                        .child(cell.menu.clone()),
                )
                .with_priority(1)
            }))
    }
}
