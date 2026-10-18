use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, h_flex,
    input::{Escape, Input, InputState},
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
    table::{Column, ColumnSort, TableDelegate, TableState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::export::write_xlsx;
use crate::models::{CellValue, QueryResult};
use crate::sql::Dialect;
use crate::sql::row_update::cell_sql_literal;
use crate::sql::templates::{qualified_table, quote_ident};
use crate::ui::{key_icon, selectable_text, unique_icon};

actions!(result_grid, [SaveCellEdit]);

/// Key context while an in-cell edit Input is focused (⌘S → save).
pub const CELL_EDIT_CONTEXT: &str = "ResultCellEdit";

/// Top band for column names = default header content height (32px row − 4+4 cell padding).
/// Must match the unfiltered content box so names do not jump when filters open.
const HEADER_NAME_BAND: Pixels = px(24.);

/// Table delegate showing a [`QueryResult`]; header sort may re-query or sort in memory.
pub struct ResultGrid {
    result: QueryResult,
    /// Row order as loaded, restored when sorting is cleared.
    original_rows: Vec<Vec<CellValue>>,
    /// Per data column: whether it appears in the table (COLUMNS panel checkboxes).
    visible: Vec<bool>,
    /// Primary-key column names from table metadata (may be empty).
    primary_key: Vec<String>,
    /// Unique-constraint column names from table metadata (may overlap PK).
    unique_columns: Vec<String>,
    /// Called with the row chosen for 「删除该行」 in the context menu.
    on_delete: Rc<dyn Fn(Vec<CellValue>, &mut Window, &mut App)>,
    /// Called when 「重新执行查询」 is chosen in the context menu.
    on_refresh: Rc<dyn Fn(&mut Window, &mut App)>,
    /// Header sort changed: data column index and new direction (`Default` = cleared).
    on_sort: Rc<dyn Fn(usize, ColumnSort, &mut Window, &mut App)>,
    /// One filter box per column, shown under the column names while set.
    filters: Option<Vec<Entity<InputState>>>,
    sort: Option<(usize, ColumnSort)>,
    /// Rows highlighted by shift-click or drag; the table itself selects one row at most.
    selected_rows: Option<RangeInclusive<usize>>,
    /// Where a shift-click or drag range starts.
    anchor: Option<usize>,
    /// A multi-select gesture is under way, so the row selection it causes keeps the range.
    extending: bool,
    /// Open in-cell edits (several cells may be edited at once).
    edits: Vec<CellEdit>,
    /// Rows that just saved successfully; show a check briefly instead of the row number.
    saved_flash: HashSet<usize>,
}

pub struct CellEdit {
    pub row_ix: usize,
    pub col_ix: usize,
    pub input: Entity<InputState>,
    /// Commit the typed text (Enter or the save icon in the row-number column).
    pub on_save: Rc<dyn Fn(String, &mut Window, &mut App)>,
    /// Discard this cell's draft (Escape).
    pub on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl ResultGrid {
    pub fn new(
        result: QueryResult,
        on_delete: impl Fn(Vec<CellValue>, &mut Window, &mut App) + 'static,
        on_refresh: impl Fn(&mut Window, &mut App) + 'static,
        on_sort: impl Fn(usize, ColumnSort, &mut Window, &mut App) + 'static,
    ) -> Self {
        let visible = vec![true; result.columns.len()];
        Self {
            original_rows: result.rows.clone(),
            result,
            visible,
            primary_key: Vec::new(),
            unique_columns: Vec::new(),
            on_delete: Rc::new(on_delete),
            on_refresh: Rc::new(on_refresh),
            on_sort: Rc::new(on_sort),
            filters: None,
            sort: None,
            selected_rows: None,
            anchor: None,
            extending: false,
            edits: Vec::new(),
            saved_flash: HashSet::new(),
        }
    }

    /// Replace primary-key column names (from `table_meta`).
    pub fn set_primary_key(&mut self, primary_key: Vec<String>) {
        self.primary_key = primary_key;
    }

    /// Replace unique-constraint column names (from `table_meta`).
    pub fn set_unique_columns(&mut self, unique_columns: Vec<String>) {
        self.unique_columns = unique_columns;
    }

    pub fn is_primary_key(&self, data_ix: usize) -> bool {
        self.columns()
            .get(data_ix)
            .is_some_and(|name| self.primary_key.iter().any(|pk| pk == name))
    }

    /// Unique constraint column that is not also a primary key (PK keeps the key icon only).
    pub fn is_unique_column(&self, data_ix: usize) -> bool {
        if self.is_primary_key(data_ix) {
            return false;
        }
        self.columns()
            .get(data_ix)
            .is_some_and(|name| self.unique_columns.iter().any(|u| u == name))
    }

    /// Whether data column `data_ix` is shown in the table.
    pub fn is_column_visible(&self, data_ix: usize) -> bool {
        self.visible.get(data_ix).copied().unwrap_or(false)
    }

    /// Primary-key columns (and a column named `id`) cannot be hidden.
    pub fn is_column_required(&self, data_ix: usize) -> bool {
        if self.is_primary_key(data_ix) {
            return true;
        }
        self.columns()
            .get(data_ix)
            .is_some_and(|name| name.eq_ignore_ascii_case("id"))
    }

    pub fn set_column_visible(&mut self, data_ix: usize, visible: bool) {
        if !visible && self.is_column_required(data_ix) {
            return;
        }
        if let Some(slot) = self.visible.get_mut(data_ix) {
            *slot = visible;
        }
    }

    pub fn set_all_columns_visible(&mut self, visible: bool) {
        for ix in 0..self.visible.len() {
            if !visible && self.is_column_required(ix) {
                continue;
            }
            if let Some(slot) = self.visible.get_mut(ix) {
                *slot = visible;
            }
        }
    }

    pub fn all_columns_visible(&self) -> bool {
        !self.visible.is_empty() && self.visible.iter().all(|&v| v)
    }

    /// Replace query data in place, remapping column visibility by name.
    pub fn replace_query_result(&mut self, result: QueryResult, cx: &App) {
        let previous: HashMap<String, bool> = self
            .result
            .columns
            .iter()
            .zip(self.visible.iter())
            .map(|(name, &on)| (name.clone(), on))
            .collect();
        self.visible = result
            .columns
            .iter()
            .map(|name| {
                if name.eq_ignore_ascii_case("id") {
                    true
                } else {
                    previous.get(name).copied().unwrap_or(true)
                }
            })
            .collect();
        // Drop filter inputs whose column count no longer matches.
        if self
            .filters
            .as_ref()
            .is_some_and(|filters| filters.len() != result.columns.len())
        {
            self.filters = None;
        }
        // Keep sort so the header icon survives a server-side ORDER BY reload.
        if self
            .sort
            .is_some_and(|(col_ix, _)| col_ix >= result.columns.len())
        {
            self.sort = None;
        }
        self.original_rows = result.rows.clone();
        self.result = result;
        self.refresh_rows(cx);
    }

    /// Current header sort, if any.
    pub fn sort(&self) -> Option<(usize, ColumnSort)> {
        self.sort
    }

    /// Database type name for the COLUMNS panel, or empty if unknown.
    pub fn column_type_label(&self, data_ix: usize) -> &str {
        self.result
            .column_types
            .get(data_ix)
            .map(String::as_str)
            .unwrap_or("")
    }

    /// Table column index (incl. row-number col) for a visible data column, if shown.
    pub fn table_col_for_data(&self, data_ix: usize) -> Option<usize> {
        if !self.is_column_visible(data_ix) {
            return None;
        }
        let nth = self.visible[..data_ix].iter().filter(|&&v| v).count();
        Some(nth + 1)
    }

    /// Maps a table column index to a data column index (skips hidden columns).
    pub fn table_to_data_col(&self, table_col_ix: usize) -> Option<usize> {
        let visible_ix = table_col_ix.checked_sub(1)?;
        self.visible
            .iter()
            .enumerate()
            .filter(|(_, v)| **v)
            .nth(visible_ix)
            .map(|(data_ix, _)| data_ix)
    }

    fn visible_data_count(&self) -> usize {
        self.visible.iter().filter(|&&v| v).count()
    }

    pub fn edit_at(&self, row_ix: usize, col_ix: usize) -> Option<&CellEdit> {
        self.edits
            .iter()
            .find(|e| e.row_ix == row_ix && e.col_ix == col_ix)
    }

    pub fn is_editing_row(&self, row_ix: usize) -> bool {
        self.edits.iter().any(|e| e.row_ix == row_ix)
    }

    /// Puts an input in data column `col_ix` of `row_ix` (keeps other open edits).
    pub fn begin_edit(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        input: Entity<InputState>,
        on_save: Rc<dyn Fn(String, &mut Window, &mut App)>,
        on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
    ) -> bool {
        if self.result.rows.get(row_ix).and_then(|row| row.get(col_ix)).is_none() {
            return false;
        }
        self.saved_flash.remove(&row_ix);
        if let Some(existing) = self
            .edits
            .iter_mut()
            .find(|e| e.row_ix == row_ix && e.col_ix == col_ix)
        {
            *existing = CellEdit {
                row_ix,
                col_ix,
                input,
                on_save,
                on_cancel,
            };
        } else {
            self.edits.push(CellEdit {
                row_ix,
                col_ix,
                input,
                on_save,
                on_cancel,
            });
        }
        true
    }

    pub fn cancel_edit_at(&mut self, row_ix: usize, col_ix: usize) {
        self.edits
            .retain(|e| !(e.row_ix == row_ix && e.col_ix == col_ix));
    }

    pub fn cancel_edit(&mut self) {
        self.edits.clear();
        self.saved_flash.clear();
    }

    pub fn flash_saved(&mut self, row_ix: usize) {
        self.saved_flash.insert(row_ix);
    }

    pub fn clear_saved_flash(&mut self, row_ix: usize) {
        self.saved_flash.remove(&row_ix);
    }

    pub fn is_saved_flash(&self, row_ix: usize) -> bool {
        self.saved_flash.contains(&row_ix)
    }

    /// Queues a commit for every open edit on `row_ix` (row save icon).
    fn defer_save_row(&self, row_ix: usize, window: &mut Window, cx: &mut App) {
        let saves: Vec<_> = self
            .edits
            .iter()
            .filter(|e| e.row_ix == row_ix)
            .map(|e| (e.input.read(cx).value().to_string(), e.on_save.clone()))
            .collect();
        Self::defer_saves(saves, window, cx);
    }

    /// Queues a commit for every open edit in the grid (⌘S).
    pub(crate) fn defer_save_all(&self, window: &mut Window, cx: &mut App) {
        let saves: Vec<_> = self
            .edits
            .iter()
            .map(|e| (e.input.read(cx).value().to_string(), e.on_save.clone()))
            .collect();
        Self::defer_saves(saves, window, cx);
    }

    fn defer_saves(
        saves: Vec<(String, Rc<dyn Fn(String, &mut Window, &mut App)>)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.defer(cx, move |window, cx| {
            for (text, on_save) in saves {
                on_save(text, window, cx);
            }
        });
    }

    /// Rows shown, after filtering.
    pub fn row_count(&self) -> usize {
        self.result.rows.len()
    }

    pub fn total_row_count(&self) -> usize {
        self.original_rows.len()
    }

    /// Follows the table selecting `row_ix`; returns whether the highlight changed.
    pub fn on_row_selected(&mut self, row_ix: usize) -> bool {
        if std::mem::take(&mut self.extending) {
            return false;
        }
        let new = row_ix..=row_ix;
        let changed = self.selected_rows.as_ref() != Some(&new);
        self.anchor = Some(row_ix);
        self.selected_rows = Some(new);
        changed
    }

    /// Highlights `row_ix` as the sole selected row (e.g. right-click / row-number click).
    pub fn select_single_row(&mut self, row_ix: usize) {
        self.anchor = Some(row_ix);
        self.selected_rows = Some(row_ix..=row_ix);
        self.extending = true;
    }

    pub fn is_row_selected(&self, row_ix: usize) -> bool {
        self.selected_rows
            .as_ref()
            .is_some_and(|rows| rows.contains(&row_ix))
    }

    /// Returns whether the highlight changed.
    pub fn clear_multi_select(&mut self) -> bool {
        self.anchor = None;
        self.extending = false;
        self.selected_rows.take().is_some()
    }

    pub fn is_filtering(&self) -> bool {
        self.filters.is_some()
    }

    /// Non-empty column filters as `(column name, trimmed text)`.
    pub fn filter_pairs(&self, cx: &App) -> Vec<(String, String)> {
        let Some(filters) = &self.filters else {
            return Vec::new();
        };
        self.result
            .columns
            .iter()
            .zip(filters.iter())
            .filter_map(|(name, input)| {
                let value = input.read(cx).value().trim().to_string();
                (!value.is_empty()).then(|| (name.clone(), value))
            })
            .collect()
    }

    pub fn set_filters(&mut self, filters: Option<Vec<Entity<InputState>>>, cx: &App) {
        self.filters = filters;
        self.refresh_rows(cx);
    }

    /// Filter inputs currently shown under column headers, if any.
    pub fn filter_inputs(&self) -> Option<Vec<Entity<InputState>>> {
        self.filters.clone()
    }

    /// Focuses the next (`forward`) or previous filter box; wraps at the ends.
    /// Returns the data-column index that received focus, if any.
    pub fn focus_adjacent_filter(
        &self,
        forward: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        let filters = self.filters.as_ref()?;
        if filters.is_empty() {
            return None;
        }
        let current = filters
            .iter()
            .position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        let next = match current {
            Some(i) if forward => (i + 1) % filters.len(),
            Some(0) => filters.len() - 1,
            Some(i) => i - 1,
            None if forward => 0,
            None => filters.len() - 1,
        };
        filters[next].update(cx, |input, cx| input.focus(window, cx));
        Some(next)
    }

    /// Recomputes the shown rows: the loaded ones that pass the filters, in the chosen order.
    pub fn refresh_rows(&mut self, cx: &App) {
        let filters: Vec<String> = self
            .filters
            .iter()
            .flatten()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .collect();
        let mut rows: Vec<_> = self
            .original_rows
            .iter()
            .filter(|row| row_matches(row, &filters))
            .cloned()
            .collect();
        match self.sort {
            Some((col_ix, ColumnSort::Ascending)) => rows.sort_by(|a, b| a[col_ix].compare(&b[col_ix])),
            Some((col_ix, ColumnSort::Descending)) => rows.sort_by(|a, b| b[col_ix].compare(&a[col_ix])),
            _ => {}
        }
        self.result.rows = rows;
        self.clear_multi_select();
        self.cancel_edit(); // also clears saved_flash
    }

    pub fn columns(&self) -> &[String] {
        &self.result.columns
    }

    pub fn row(&self, row_ix: usize) -> Option<&Vec<CellValue>> {
        self.result.rows.get(row_ix)
    }

    /// Text for the clipboard when copying a table cell (`Null` → empty; row header → 1-based index).
    pub fn clipboard_text(&self, row_ix: usize, table_col_ix: usize) -> String {
        match self.table_to_data_col(table_col_ix) {
            Some(col_ix) => match self.result.rows.get(row_ix).and_then(|row| row.get(col_ix)) {
                Some(CellValue::Null) | None => String::new(),
                Some(value) => value.display(),
            },
            None => (row_ix + 1).to_string(),
        }
    }

    /// CSV of currently visible columns and displayed rows (filtered/sorted).
    pub fn to_csv(&self) -> String {
        let col_ixs: Vec<usize> = (0..self.result.columns.len())
            .filter(|&i| self.is_column_visible(i))
            .collect();
        let mut out = String::new();
        push_csv_row(
            &mut out,
            col_ixs.iter().map(|&i| self.result.columns[i].as_str()),
        );
        for row in &self.result.rows {
            push_csv_row(
                &mut out,
                col_ixs.iter().map(|&i| csv_cell(row.get(i).unwrap_or(&CellValue::Null))),
            );
        }
        out
    }

    /// XLSX bytes for currently visible columns and displayed rows.
    pub fn to_xlsx(&self) -> Result<Vec<u8>, String> {
        let col_ixs: Vec<usize> = (0..self.result.columns.len())
            .filter(|&i| self.is_column_visible(i))
            .collect();
        let headers: Vec<&str> = col_ixs
            .iter()
            .map(|&i| self.result.columns[i].as_str())
            .collect();
        const NULL: CellValue = CellValue::Null;
        let rows: Vec<Vec<&CellValue>> = self
            .result
            .rows
            .iter()
            .map(|row| {
                col_ixs
                    .iter()
                    .map(|&i| row.get(i).unwrap_or(&NULL))
                    .collect()
            })
            .collect();
        write_xlsx(&headers, &rows)
    }

    /// One `INSERT` per displayed row for visible columns.
    ///
    /// When `database` is `Some`, the target is a qualified table name; otherwise
    /// only `table` is quoted (e.g. fallback name `result`).
    pub fn to_insert_sql(&self, kind: Dialect, database: Option<&str>, table: &str) -> String {
        let col_ixs: Vec<usize> = (0..self.result.columns.len())
            .filter(|&i| self.is_column_visible(i))
            .collect();
        let target = match database {
            Some(database) => qualified_table(kind, database, table),
            None => quote_ident(kind, table),
        };
        let columns = col_ixs
            .iter()
            .map(|&i| quote_ident(kind, &self.result.columns[i]))
            .collect::<Vec<_>>()
            .join(", ");
        let mut out = String::new();
        for row in &self.result.rows {
            let values = col_ixs
                .iter()
                .map(|&i| cell_sql_literal(kind, row.get(i).unwrap_or(&CellValue::Null)))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "INSERT INTO {target} ({columns}) VALUES ({values});\n"
            ));
        }
        out
    }

    /// Updates one cell by displayed row index; keeps `original_rows` in sync.
    pub fn apply_cell(&mut self, row_ix: usize, col_ix: usize, value: CellValue) {
        let Some(shown) = self.result.rows.get(row_ix) else {
            return;
        };
        if col_ix >= shown.len() {
            return;
        }
        let before = shown.clone();
        self.result.rows[row_ix][col_ix] = value.clone();
        if let Some(orig) = self
            .original_rows
            .iter_mut()
            .find(|row| row.as_slice() == before.as_slice())
        {
            if let Some(orig_cell) = orig.get_mut(col_ix) {
                *orig_cell = value;
            }
        }
    }

    /// Drops the row equal to `row`, also from the unsorted order.
    pub fn remove_row(&mut self, row: &[CellValue]) {
        for rows in [&mut self.result.rows, &mut self.original_rows] {
            if let Some(ix) = rows.iter().position(|r| r.as_slice() == row) {
                rows.remove(ix);
            }
        }
        self.clear_multi_select();
        self.cancel_edit();
    }

    fn column_sort(&self, col_ix: usize) -> ColumnSort {
        match self.sort {
            Some((ix, sort)) if ix == col_ix => sort,
            _ => ColumnSort::Default,
        }
    }

    /// Cycles the column through descending, ascending and unsorted, like the table's own icon.
    /// Notifies `on_sort` so the panel can re-query (or fall back to in-memory sort).
    /// Deferred: we are inside a `TableState` update; reading/updating the table synchronously panics.
    fn toggle_sort(&mut self, col_ix: usize, window: &mut Window, cx: &mut App) {
        let sort = match self.column_sort(col_ix) {
            ColumnSort::Default => ColumnSort::Descending,
            ColumnSort::Descending => ColumnSort::Ascending,
            ColumnSort::Ascending => ColumnSort::Default,
        };
        self.sort = match sort {
            ColumnSort::Default => None,
            other => Some((col_ix, other)),
        };
        let on_sort = self.on_sort.clone();
        window.defer(cx, move |window, cx| {
            on_sort(col_ix, sort, window, cx);
        });
    }

    fn render_sort_icon(&self, col_ix: usize, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let (icon, active) = match self.column_sort(col_ix) {
            ColumnSort::Ascending => (IconName::SortAscending, true),
            ColumnSort::Descending => (IconName::SortDescending, true),
            ColumnSort::Default => (IconName::ChevronsUpDown, false),
        };
        div()
            .id(("sort-column", col_ix))
            .flex_none()
            .p(px(2.))
            .rounded(cx.theme().radius / 2.)
            .when(!active, |this| this.opacity(0.5))
            .hover(|this| this.bg(cx.theme().secondary).opacity(1.))
            .active(|this| this.bg(cx.theme().secondary_active))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |table, _, window, cx| {
                cx.stop_propagation();
                table.delegate_mut().toggle_sort(col_ix, window, cx);
                cx.notify();
            }))
            .child(Icon::new(icon).size_3().text_color(cx.theme().secondary_foreground))
    }

    fn is_numeric_column(&self, col_ix: usize) -> bool {
        self.result
            .rows
            .iter()
            .map(|row| &row[col_ix])
            .find(|v| **v != CellValue::Null)
            .is_some_and(CellValue::is_numeric)
    }
}

impl TableDelegate for ResultGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.visible_data_count() + 1
    }

    fn rows_count(&self, _: &App) -> usize {
        self.result.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let Some(col_ix) = self.table_to_data_col(col_ix) else {
            return Column::new("row-number", "")
                .width(48.)
                .fixed_left()
                .resizable(false)
                .movable(false)
                .selectable(false);
        };
        let name = self.result.columns[col_ix].clone();
        // Not `.sortable()`: the table would center its own sort icon in the header,
        // below the name once the filter row is shown; `render_th` draws it instead.
        let column = Column::new(name.clone(), name).width(140.);
        if self.is_numeric_column(col_ix) {
            column.text_right()
        } else {
            column
        }
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(col_ix) = self.table_to_data_col(col_ix) else {
            return v_flex().flex_1();
        };
        let name = self.result.columns[col_ix].clone();
        let is_pk = self.is_primary_key(col_ix);
        let is_unique = self.is_unique_column(col_ix);
        let muted = cx.theme().muted_foreground;
        // Absolutely pin name + sort to the top of the content box so the table
        // header's items_center cannot shift them when the filter row appears.
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .w_full()
            .h_full()
            .self_stretch()
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(HEADER_NAME_BAND)
                    .items_center()
                    .gap_1()
                    .when(is_pk, |this| {
                        this.child(key_icon(muted))
                    })
                    .when(is_unique, |this| {
                        this.child(unique_icon(muted).with_size(px(12.)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(selectable_text(("col-name", col_ix), &name)),
                    )
                    .child(self.render_sort_icon(col_ix, cx)),
            )
            .when_some(self.filters.as_ref().and_then(|f| f.get(col_ix)), |this, input| {
                this.child(
                    // Typing and clicking here must not sort or drag the column.
                    div()
                        .id(("column-filter", col_ix))
                        .pt(HEADER_NAME_BAND)
                        .w_full()
                        .min_w_0()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            Input::new(input)
                                .xsmall()
                                .w_full()
                                .rounded_none()
                                .cleanable(true)
                                .font_family(cx.theme().mono_font_family.clone()),
                        ),
                )
            })
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let tr = div().id(("row", row_ix));
        // The table also asks for the empty rows it pads the area with.
        if row_ix >= self.result.rows.len() {
            return tr;
        }
        let selected = self.selected_rows.as_ref().is_some_and(|rows| rows.contains(&row_ix));
        // DataTable applies table_hover after our style unless its own selected_row()
        // matches; cover that hover bg so selected_rows keep table_active.
        let active = cx.theme().tokens.table_active;
        tr.when(selected, |tr| {
            tr.relative()
                .bg(active)
                .child(div().absolute().inset_0().bg(active))
        })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, e: &MouseDownEvent, _, cx| {
                    let anchor = if e.modifiers.shift {
                        table
                            .delegate()
                            .anchor
                            .or(table.selected_row())
                            .unwrap_or(row_ix)
                    } else {
                        row_ix
                    };
                    let grid = table.delegate_mut();
                    grid.anchor = Some(anchor);
                    grid.selected_rows = Some(row_range(anchor, row_ix));
                    grid.extending = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |table, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let Some(anchor) = table.delegate().anchor else {
                    return;
                };
                let grid = table.delegate_mut();
                let range = row_range(anchor, row_ix);
                if grid.selected_rows.as_ref() == Some(&range) {
                    return;
                }
                grid.selected_rows = Some(range);
                grid.extending = true;
                cx.notify();
            }))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(col_ix) = self.table_to_data_col(col_ix) else {
            let selected = self.is_row_selected(row_ix);
            let fg = cx.theme().foreground;
            if self.is_editing_row(row_ix) {
                let muted = cx.theme().muted_foreground;
                return div()
                    .id(("save-edit", row_ix))
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(muted)
                    .hover(|this| this.text_color(cx.theme().foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |table, _, window, cx| {
                            cx.stop_propagation();
                            table.delegate().defer_save_row(row_ix, window, cx);
                        }),
                    )
                    .children(selected.then(|| row_select_marker(fg)))
                    .child(Icon::new(IconName::Pencil).size_3())
                    .into_any_element();
            }
            if self.is_saved_flash(row_ix) {
                return div()
                    .id(("saved-flash", row_ix))
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().muted_foreground)
                    .children(selected.then(|| row_select_marker(fg)))
                    .child(Icon::new(IconName::CircleCheck).size_3())
                    .into_any_element();
            }
            // Clicking the row number selects the whole row (Shift extends from anchor).
            return div()
                .id(("row-number-cell", row_ix))
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(cx.theme().muted_foreground)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |table, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let anchor = if e.modifiers.shift {
                            table
                                .delegate()
                                .anchor
                                .or(table.selected_row())
                                .unwrap_or(row_ix)
                        } else {
                            row_ix
                        };
                        let grid = table.delegate_mut();
                        grid.anchor = Some(anchor);
                        grid.selected_rows = Some(row_range(anchor, row_ix));
                        grid.extending = true;
                        cx.notify();
                    }),
                )
                .children(selected.then(|| row_select_marker(fg)))
                .child((row_ix + 1).to_string())
                .into_any_element();
        };
        if let Some(edit) = self.edit_at(row_ix, col_ix) {
            let on_cancel = edit.on_cancel.clone();
            let focus = edit.input.read(cx).focus_handle(cx);
            let border = if focus.is_focused(window) {
                cx.theme().ring
            } else {
                cx.theme().border
            };
            return div()
                .id(SharedString::from(format!("edit-cell-{row_ix}-{col_ix}")))
                .key_context(CELL_EDIT_CONTEXT)
                .track_focus(&focus)
                .size_full()
                .bg(cx.theme().background)
                .border_1()
                .border_color(border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                // Input propagates Escape when it has nothing else to dismiss.
                .on_action(move |_: &Escape, window, cx| {
                    let on_cancel = on_cancel.clone();
                    // Defer: on_cancel drops the Enter subscription while handling Escape.
                    window.defer(cx, move |window, cx| on_cancel(window, cx));
                })
                .on_action(cx.listener(|table, _: &SaveCellEdit, window, cx| {
                    table.delegate().defer_save_all(window, cx);
                }))
                .child(
                    Input::new(&edit.input)
                        .xsmall()
                        .w_full()
                        .rounded_none()
                        .bordered(false)
                        .focus_bordered(false)
                        .font_family(cx.theme().mono_font_family.clone()),
                )
                .into_any_element();
        }
        let value = &self.result.rows[row_ix][col_ix];
        let text = div()
            .truncate()
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(cx.theme().foreground)
            .child(value.display());
        if *value == CellValue::Null {
            text.italic().text_color(cx.theme().muted_foreground).into_any_element()
        } else {
            text.into_any_element()
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let muted = |label: SharedString| {
            PopupMenuItem::element(move |_, cx| {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(label.clone())
            })
        };
        let icon_color = cx.theme().muted_foreground;
        let on_refresh = self.on_refresh.clone();
        let menu = menu.item(
            muted("重新执行查询".into())
                .icon(Icon::new(IconName::RefreshCw).text_color(icon_color))
                .on_click(move |_, window, cx| on_refresh(window, cx)),
        );
        let Some(row) = self.row(row_ix).cloned() else {
            return menu;
        };
        let on_delete = self.on_delete.clone();
        menu.item(
            muted("删除该行".into())
                .icon(Icon::new(IconName::Trash).text_color(icon_color))
                .on_click(move |_, window, cx| on_delete(row.clone(), window, cx)),
        )
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        match self.table_to_data_col(col_ix) {
            Some(col_ix) => self.result.rows[row_ix][col_ix].display(),
            None => (row_ix + 1).to_string(),
        }
    }
}

/// The rows from `anchor` to `row_ix`, whichever comes first.
fn row_range(anchor: usize, row_ix: usize) -> RangeInclusive<usize> {
    anchor.min(row_ix)..=anchor.max(row_ix)
}

/// Solid triangle flush to the left edge of the row-number cell (does not affect layout width).
fn row_select_marker(color: Hsla) -> impl IntoElement {
    // Points right; fill only so it reads as a solid marker.
    const TRI: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="6" height="8" viewBox="0 0 6 8" fill="currentColor"><path d="M0 0v8l6-4z"/></svg>"#;
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .child(Icon::default().data(TRI).text_color(color).with_size(px(6.)))
}

/// Whether every non-empty filter (lowercased, one per column) occurs in its cell, ignoring case.
fn row_matches(row: &[CellValue], filters: &[String]) -> bool {
    row.iter()
        .zip(filters)
        .all(|(cell, filter)| filter.is_empty() || cell.display().to_lowercase().contains(filter.as_str()))
}

fn csv_cell(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        other => other.display(),
    }
}

fn push_csv_field(out: &mut String, field: &str) {
    if field.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
    } else {
        out.push_str(field);
    }
}

fn push_csv_row(out: &mut String, fields: impl IntoIterator<Item = impl AsRef<str>>) {
    let mut first = true;
    for field in fields {
        if !first {
            out.push(',');
        }
        first = false;
        push_csv_field(out, field.as_ref());
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{CellValue, ResultGrid, push_csv_field, row_matches, row_range};
    use crate::models::QueryResult;

    #[test]
    fn shift_click_ranges_span_anchor_and_row() {
        assert_eq!(row_range(3, 7), 3..=7);
        assert_eq!(row_range(3, 1), 1..=3);
        assert_eq!(row_range(4, 4), 4..=4);
    }

    #[test]
    fn rows_match_every_column_filter() {
        let row = [CellValue::Int(42), CellValue::Text("Alice@Example.com".into()), CellValue::Null];
        let filters = |f: [&str; 3]| f.map(String::from);
        assert!(row_matches(&row, &filters(["", "", ""])));
        assert!(row_matches(&row, &filters(["4", "example", ""])));
        assert!(row_matches(&row, &filters(["", "", "null"])));
        assert!(!row_matches(&row, &filters(["43", "", ""])));
        assert!(!row_matches(&row, &filters(["42", "bob", ""])));
        assert!(row_matches(&row, &[]));
    }

    #[test]
    fn csv_field_quotes_special_chars() {
        let mut out = String::new();
        push_csv_field(&mut out, "a,b");
        assert_eq!(out, "\"a,b\"");
        out.clear();
        push_csv_field(&mut out, "say \"hi\"");
        assert_eq!(out, "\"say \"\"hi\"\"\"");
        out.clear();
        push_csv_field(&mut out, "plain");
        assert_eq!(out, "plain");
    }

    #[test]
    fn to_csv_exports_visible_columns_and_nulls() {
        let grid = ResultGrid::new(
            QueryResult {
                columns: vec!["id".into(), "name".into(), "note".into()],
                column_types: vec!["int".into(); 3],
                rows: vec![
                    vec![
                        CellValue::Int(1),
                        CellValue::Text("Alice, Bob".into()),
                        CellValue::Null,
                    ],
                    vec![
                        CellValue::Int(2),
                        CellValue::Text("say \"hi\"".into()),
                        CellValue::Text("ok".into()),
                    ],
                ],
                elapsed: Duration::ZERO,
            },
            |_, _, _| {},
            |_, _| {},
            |_, _, _, _| {},
        );
        assert_eq!(
            grid.to_csv(),
            "id,name,note\n1,\"Alice, Bob\",\n2,\"say \"\"hi\"\"\",ok\n"
        );
    }

    #[test]
    fn to_insert_sql_builds_one_statement_per_row() {
        use crate::sql::Dialect;
        let grid = ResultGrid::new(
            QueryResult {
                columns: vec!["id".into(), "name".into()],
                column_types: vec!["int".into(), "text".into()],
                rows: vec![
                    vec![CellValue::Int(1), CellValue::Text("it's".into())],
                    vec![CellValue::Int(2), CellValue::Null],
                ],
                elapsed: Duration::ZERO,
            },
            |_, _, _| {},
            |_, _| {},
            |_, _, _, _| {},
        );
        assert_eq!(
            grid.to_insert_sql(Dialect::MySql, Some("db"), "t"),
            "INSERT INTO `db`.`t` (`id`, `name`) VALUES (1, 'it''s');\n\
             INSERT INTO `db`.`t` (`id`, `name`) VALUES (2, NULL);\n"
        );
    }
}
