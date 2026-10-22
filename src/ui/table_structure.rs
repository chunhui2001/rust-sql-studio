use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    combobox::{Combobox, ComboboxEvent, ComboboxState},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable_panel,
    searchable_list::SearchableVec,
    tooltip::Tooltip,
    v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::db::{self, TableColumn, TableKeyRow};
use crate::models::ConnectionConfig;
use crate::ui::resize_grip;
use crate::ui::statement_gutter::{
    CurrentLineHighlight, EDITOR_GAP, EDITOR_TEXT_INSET, LineNumberGutter,
};
use crate::ui::table_drag::DraggedStructureRow;
use crate::ui::{
    check_icon, close_icon, delete_icon, delete_slash_icon, edit_icon, fk_icon, grip_icon,
    index_icon, key_icon, moved_down_icon, moved_up_icon, new_row_icon, plus_icon, revert_icon,
    selectable_text, star_icon, unique_icon,
};

/// Header fill: one step darker than the interface's main gray.
const BAND_BG: Hsla = hsla(0., 0., 0.92, 1.);

/// Content-modified marker color: a saturated deep orange (≈ #E35D0F) that
/// stays legible on white, hover, and current-row fills — `theme.warning`
/// is too pale for that.
const MODIFIED_MARKER_COLOR: Hsla = hsla(0.065, 0.92, 0.46, 1.);

actions!(table_structure, [FocusCellUp, FocusCellDown, CloseDdlPanel]);

/// Key context on the wrappers of cell text inputs that take part in
/// Up/Down focus movement between rows (bound in `app.rs`).
pub const STRUCTURE_INPUT_CONTEXT: &str = "TableStructureInput";

/// Which text input of a structure table currently holds focus.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CellFocus {
    Column(usize, ColumnInput),
    Key(usize),
}

/// The text-input columns of the fields table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnInput {
    Name,
    Default,
    Comment,
}

/// Resizable column widths (px) of the fields table. Session-only state:
/// reset to these defaults every time a table is (re)loaded.
#[derive(Clone, Copy)]
struct ColumnWidths {
    name: f32,
    data_type: f32,
    not_null: f32,
    default_value: f32,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            name: 240.,
            data_type: 220.,
            not_null: 72.,
            default_value: 180.,
        }
    }
}

/// Resizable column widths (px) of the index/constraint table.
#[derive(Clone, Copy)]
struct KeyWidths {
    name: f32,
    kind: f32,
    algorithm: f32,
    columns: f32,
    auto_increment: f32,
}

impl Default for KeyWidths {
    fn default() -> Self {
        Self {
            name: 240.,
            kind: 110.,
            algorithm: 100.,
            columns: 220.,
            auto_increment: 100.,
        }
    }
}

/// One resizable column: (fields table, column ix) or (index table, column ix).
#[derive(Clone, Copy, PartialEq, Eq)]
enum WidthTarget {
    Column(usize),
    Key(usize),
}

/// An in-progress header column drag.
#[derive(Clone, Copy)]
struct ColDrag {
    target: WidthTarget,
    start_x: f32,
    start_width: f32,
}

/// Direction a loaded row was dragged away from its original position.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MoveDir {
    Up,
    Down,
}

/// An in-progress row reorder drag in one of the two structure tables:
/// the source row plus the insertion position under the cursor, if any.
#[derive(Clone, Copy)]
struct RowDrag {
    keys_table: bool,
    from: usize,
    target: Option<usize>,
}

/// Moves `vec[from]` to insertion position `target` (0..=len) and returns
/// the index the item lands on.
fn reorder<T>(vec: &mut Vec<T>, from: usize, target: usize) -> usize {
    let item = vec.remove(from);
    let dest = if target > from { target - 1 } else { target };
    vec.insert(dest, item);
    dest
}

const MAX_COLUMN_WIDTH: f32 = 640.;

/// DDL preview panel heights (px): drag range and initial height.
const DDL_MIN_HEIGHT: f32 = 80.;
const DDL_MAX_HEIGHT: f32 = 480.;
const DDL_DEFAULT_HEIGHT: f32 = 180.;

/// An in-progress vertical drag of the DDL panel's top edge.
#[derive(Clone, Copy)]
struct DdlDrag {
    start_y: f32,
    start_height: f32,
}

struct EditableColumn {
    is_new: bool,
    /// Position among the loaded rows (`None` for panel-added rows); the
    /// baseline for the "order changed" marker.
    orig_ix: Option<usize>,
    move_dir: Option<MoveDir>,
    /// Marked for deletion via the row's delete button (loaded rows only;
    /// panel-added rows are removed outright instead).
    pending_delete: bool,
    /// Values as loaded, compared against the live inputs at render time
    /// for the "content modified" marker.
    orig_name: String,
    orig_data_type: SharedString,
    orig_nullable: bool,
    orig_default: String,
    orig_comment: String,
    name: Entity<InputState>,
    data_type: SharedString,
    primary_key: bool,
    auto_increment: bool,
    unique: bool,
    indexed: bool,
    nullable: bool,
    default_value: Entity<InputState>,
    comment: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

struct EditableIndex {
    name: Entity<InputState>,
    kind: SharedString,
    algorithm: SharedString,
    columns: Entity<ComboboxState<SearchableVec<SharedString>>>,
    _subscriptions: Vec<Subscription>,
}

struct KeyRow {
    is_new: bool,
    orig_ix: Option<usize>,
    move_dir: Option<MoveDir>,
    pending_delete: bool,
    /// Editable values as initially built (algorithm already has its
    /// fallback applied), for the "content modified" marker.
    orig_name: String,
    orig_kind: SharedString,
    orig_algorithm: SharedString,
    orig_columns: Vec<SharedString>,
    orig_auto_increment: bool,
    source: TableKeyRow,
    editable: Option<EditableIndex>,
    primary_auto_increment: bool,
}

/// Emitted after the pending SQL ran successfully, so the workspace can
/// refresh the object tree's table lists.
pub enum TableStructureEvent {
    Executed {
        source: SharedString,
        database: SharedString,
    },
}

pub struct TableStructure {
    config: ConnectionConfig,
    database: SharedString,
    table: SharedString,
    /// New-table mode: the table does not exist yet, `table` stays empty
    /// until a successful execution turns this into a structure panel.
    creating: bool,
    table_name_input: Entity<InputState>,
    columns: Vec<EditableColumn>,
    keys: Vec<KeyRow>,
    active_column_row: Option<usize>,
    active_key_row: Option<usize>,
    column_widths: ColumnWidths,
    key_widths: KeyWidths,
    col_drag: Option<ColDrag>,
    row_drag: Option<RowDrag>,
    focused_cell: Option<CellFocus>,
    ddl_open: bool,
    ddl_height: f32,
    ddl_editor: Entity<EditorState>,
    ddl_drag: Option<DdlDrag>,
    columns_scroll: ScrollHandle,
    keys_scroll: ScrollHandle,
    loading: bool,
    error: Option<SharedString>,
    /// Whether the pending SQL is currently executing.
    executing: bool,
    /// Last execution failure, shown inside the overlay (the panel's own
    /// error area is dimmed by the scrim while the overlay is open).
    ddl_error: Option<SharedString>,
    _load_task: Option<Task<()>>,
    _exec_task: Option<Task<()>>,
}

impl EventEmitter<TableStructureEvent> for TableStructure {}

impl TableStructure {
    pub fn new(
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::construct(config, database, table, false, window, cx);
        this.load(window, cx);
        this
    }

    /// A blank new-table panel: no database round-trip, one empty column
    /// row to start from. A successful execution converts it into the
    /// structure panel of the created table.
    pub fn new_table(
        config: ConnectionConfig,
        database: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::construct(config, database, SharedString::default(), true, window, cx);
        this.add_column(window, cx);
        this.table_name_input
            .update(cx, |state, cx| state.focus(window, cx));
        this
    }

    fn construct(
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        creating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ddl_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(false)
                .soft_wrap(false)
                .folding(false)
        });
        let table_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("表名"));
        Self {
            config,
            database,
            table,
            creating,
            table_name_input,
            columns: Vec::new(),
            keys: Vec::new(),
            active_column_row: None,
            active_key_row: None,
            column_widths: ColumnWidths::default(),
            key_widths: KeyWidths::default(),
            col_drag: None,
            row_drag: None,
            focused_cell: None,
            ddl_open: false,
            ddl_height: DDL_DEFAULT_HEIGHT,
            ddl_editor,
            ddl_drag: None,
            columns_scroll: ScrollHandle::new(),
            keys_scroll: ScrollHandle::new(),
            loading: !creating,
            error: None,
            executing: false,
            ddl_error: None,
            _load_task: None,
            _exec_task: None,
        }
    }

    pub fn matches(&self, source: &str, database: &str, table: &str) -> bool {
        self.config.name == source
            && self.database.as_ref() == database
            && self.table.as_ref() == table
    }

    /// Workspace tab label: structure panels name their table, a
    /// new-table panel is just 「新建表」 until it is created.
    pub fn tab_title(&self) -> String {
        if self.creating {
            "新建表".to_string()
        } else {
            format!("结构 · {}", self.table)
        }
    }

    fn column_width(&self, target: WidthTarget) -> f32 {
        match target {
            WidthTarget::Column(0) => self.column_widths.name,
            WidthTarget::Column(1) => self.column_widths.data_type,
            WidthTarget::Column(2) => self.column_widths.not_null,
            WidthTarget::Column(_) => self.column_widths.default_value,
            WidthTarget::Key(0) => self.key_widths.name,
            WidthTarget::Key(1) => self.key_widths.kind,
            WidthTarget::Key(2) => self.key_widths.algorithm,
            WidthTarget::Key(3) => self.key_widths.columns,
            WidthTarget::Key(_) => self.key_widths.auto_increment,
        }
    }

    fn set_column_width(&mut self, target: WidthTarget, width: f32) {
        // Per-column minimums keep a column from being dragged away entirely.
        let min = match target {
            WidthTarget::Column(0) => 80.,
            WidthTarget::Column(1) => 90.,
            WidthTarget::Column(2) => 56.,
            WidthTarget::Column(_) => 70.,
            WidthTarget::Key(0) => 80.,
            WidthTarget::Key(1) => 90.,
            WidthTarget::Key(2) => 70.,
            WidthTarget::Key(3) => 110.,
            WidthTarget::Key(_) => 70.,
        };
        let width = width.clamp(min, MAX_COLUMN_WIDTH);
        match target {
            WidthTarget::Column(0) => self.column_widths.name = width,
            WidthTarget::Column(1) => self.column_widths.data_type = width,
            WidthTarget::Column(2) => self.column_widths.not_null = width,
            WidthTarget::Column(_) => self.column_widths.default_value = width,
            WidthTarget::Key(0) => self.key_widths.name = width,
            WidthTarget::Key(1) => self.key_widths.kind = width,
            WidthTarget::Key(2) => self.key_widths.algorithm = width,
            WidthTarget::Key(3) => self.key_widths.columns = width,
            WidthTarget::Key(_) => self.key_widths.auto_increment = width,
        }
    }

    /// Resizes the DDL overlay for an in-progress top-edge drag. Called
    /// from both the panel root and the overlay itself: the overlay
    /// occludes the tables, which cuts the root out of the hit chain
    /// while the pointer is over the overlay, so each side covers the
    /// area the other cannot see.
    fn follow_ddl_drag(&mut self, y: f32) {
        if let Some(drag) = self.ddl_drag {
            self.ddl_height =
                (drag.start_height + drag.start_y - y).clamp(DDL_MIN_HEIGHT, DDL_MAX_HEIGHT);
        }
    }

    /// Follows a row drag over one table's row container: converts the
    /// cursor position into an insertion index (rows are a fixed 32px
    /// pitch) and stores it for the insertion-line rendering.
    fn update_row_drag_target(
        &mut self,
        keys_table: bool,
        e: &DragMoveEvent<DraggedStructureRow>,
        cx: &mut Context<Self>,
    ) {
        if e.drag(cx).keys != keys_table {
            return;
        }
        let len = if keys_table {
            self.keys.len()
        } else {
            self.columns.len()
        };
        let scroll_y = if keys_table {
            self.keys_scroll.offset().y
        } else {
            self.columns_scroll.offset().y
        };
        let pos = e.event.position;
        let target = if e.bounds.contains(&pos) {
            let y = f32::from(pos.y) - f32::from(e.bounds.top()) - f32::from(scroll_y);
            Some(((y / 32.).floor() as i64).clamp(0, len as i64) as usize)
        } else {
            None
        };
        if let Some(drag) = self.row_drag.as_mut() {
            if drag.keys_table == keys_table && drag.target != target {
                drag.target = target;
                cx.notify();
            }
        }
    }

    /// Commits a row drag dropped on its own table: moves the row to the
    /// insertion position and lets the current-row highlight follow it.
    fn finish_row_drag(
        &mut self,
        keys_table: bool,
        dropped: &DraggedStructureRow,
        cx: &mut Context<Self>,
    ) {
        // Any drop ends the drag state, even one landing on the other table
        // (which then simply doesn't reorder anything).
        let Some(drag) = self.row_drag.take() else {
            return;
        };
        if dropped.keys == keys_table && drag.keys_table == keys_table {
            if let Some(target) = drag.target {
                if keys_table {
                    let dest = reorder(&mut self.keys, dropped.row, target);
                    self.active_key_row = Some(dest);
                    // Only the dragged row earns the "order changed" marker:
                    // it keeps it until dragged back to its original rank
                    // among the loaded rows.
                    if let Some(orig) = self.keys[dest].orig_ix {
                        let rank = self.keys[..dest]
                            .iter()
                            .filter(|row| row.orig_ix.is_some())
                            .count();
                        self.keys[dest].move_dir = match rank.cmp(&orig) {
                            std::cmp::Ordering::Less => Some(MoveDir::Up),
                            std::cmp::Ordering::Greater => Some(MoveDir::Down),
                            std::cmp::Ordering::Equal => None,
                        };
                    }
                } else {
                    let dest = reorder(&mut self.columns, dropped.row, target);
                    self.active_column_row = Some(dest);
                    if let Some(orig) = self.columns[dest].orig_ix {
                        let rank = self.columns[..dest]
                            .iter()
                            .filter(|row| row.orig_ix.is_some())
                            .count();
                        self.columns[dest].move_dir = match rank.cmp(&orig) {
                            std::cmp::Ordering::Less => Some(MoveDir::Up),
                            std::cmp::Ordering::Greater => Some(MoveDir::Down),
                            std::cmp::Ordering::Equal => None,
                        };
                    }
                }
            }
        }
        cx.notify();
    }

    /// Up/Down inside a cell text input: focus the same column's input one
    /// row up or down. The fields table stays in its column and stops at
    /// the ends; the index table hops between rows that have a name input.
    fn focus_cell_vertical(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.focused_cell else {
            return;
        };
        let target: Option<Entity<InputState>> = match focus {
            CellFocus::Column(row, input) => {
                let next = if up {
                    row.checked_sub(1)
                } else if row + 1 < self.columns.len() {
                    Some(row + 1)
                } else {
                    None
                };
                next.map(|row| {
                    let column = &self.columns[row];
                    match input {
                        ColumnInput::Name => column.name.clone(),
                        ColumnInput::Default => column.default_value.clone(),
                        ColumnInput::Comment => column.comment.clone(),
                    }
                })
            }
            CellFocus::Key(row) => {
                let candidates: Vec<usize> = if up {
                    (0..row).rev().collect()
                } else {
                    (row + 1..self.keys.len()).collect()
                };
                candidates.into_iter().find_map(|ix| {
                    self.keys[ix]
                        .editable
                        .as_ref()
                        .map(|editable| editable.name.clone())
                })
            }
        };
        if let Some(input) = target {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    /// Whether a loaded column's editable values differ from what was
    /// loaded (the orange pencil marker's condition).
    fn column_modified(&self, column: &EditableColumn, cx: &App) -> bool {
        !column.is_new
            && !column.pending_delete
            && (column.name.read(cx).value() != column.orig_name.as_str()
                || column.data_type != column.orig_data_type
                || column.nullable != column.orig_nullable
                || column.default_value.read(cx).value() != column.orig_default.as_str()
                || column.comment.read(cx).value() != column.orig_comment.as_str())
    }

    /// Whether a loaded index/constraint row's editable values differ.
    fn key_modified(&self, key: &KeyRow, cx: &App) -> bool {
        !key.is_new
            && !key.pending_delete
            && match &key.editable {
                Some(editable) => {
                    let mut selected: Vec<String> = editable
                        .columns
                        .read(cx)
                        .selected_values()
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    let mut orig: Vec<String> =
                        key.orig_columns.iter().map(ToString::to_string).collect();
                    selected.sort();
                    orig.sort();
                    editable.name.read(cx).value() != key.orig_name.as_str()
                        || editable.kind != key.orig_kind
                        || editable.algorithm != key.orig_algorithm
                        || selected != orig
                        || key.primary_auto_increment != key.orig_auto_increment
                }
                None => key.primary_auto_increment != key.orig_auto_increment,
            }
    }

    /// Restores a loaded column row's editable values from the loaded
    /// snapshot (the revert button next to its delete button). Row order
    /// is untouched: a moved row keeps its move marker.
    fn revert_column(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(column) = self.columns.get(ix) else {
            return;
        };
        let (name, default_value, comment) = (
            column.name.clone(),
            column.default_value.clone(),
            column.comment.clone(),
        );
        let (orig_name, orig_default, orig_comment) = (
            column.orig_name.clone(),
            column.orig_default.clone(),
            column.orig_comment.clone(),
        );
        // The name input's Change subscription refreshes the index rows'
        // column options back to the restored name.
        name.update(cx, |state, cx| state.set_value(orig_name, window, cx));
        default_value.update(cx, |state, cx| state.set_value(orig_default, window, cx));
        comment.update(cx, |state, cx| state.set_value(orig_comment, window, cx));
        if let Some(column) = self.columns.get_mut(ix) {
            column.data_type = column.orig_data_type.clone();
            column.nullable = column.orig_nullable;
        }
        cx.notify();
    }

    /// Restores a loaded index row's editable values from the snapshot it
    /// was built with (the revert button next to its delete button).
    fn revert_key(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.keys.get(ix) else {
            return;
        };
        let orig_auto_increment = key.orig_auto_increment;
        let editable = key.editable.as_ref().map(|editable| {
            (
                editable.name.clone(),
                editable.columns.clone(),
                key.orig_name.clone(),
                key.orig_kind.clone(),
                key.orig_algorithm.clone(),
                key.orig_columns.clone(),
            )
        });
        if let Some((name, columns, orig_name, orig_kind, orig_algorithm, orig_columns)) = editable
        {
            name.update(cx, |state, cx| state.set_value(orig_name, window, cx));
            columns.update(cx, |state, cx| {
                state.set_selected_values(&orig_columns, window, cx)
            });
            if let Some(Some(editable)) = self.keys.get_mut(ix).map(|key| &mut key.editable) {
                editable.kind = orig_kind;
                editable.algorithm = orig_algorithm;
            }
        }
        if let Some(key) = self.keys.get_mut(ix) {
            key.primary_auto_increment = orig_auto_increment;
        }
        cx.notify();
    }

    /// Any pending change in either table (drives the Apply/Cancel buttons).
    fn has_changes(&self, cx: &App) -> bool {
        self.columns.iter().any(|column| {
            column.is_new
                || column.pending_delete
                || column.move_dir.is_some()
                || self.column_modified(column, cx)
        }) || self.keys.iter().any(|key| {
            key.is_new || key.pending_delete || key.move_dir.is_some() || self.key_modified(key, cx)
        })
    }

    /// Translates the panel's pending edits into the SQL shown in the
    /// preview editor when 应用 is clicked.
    fn generate_ddl_sql(&self, cx: &App) -> String {
        if self.creating {
            return self.generate_create_sql(cx);
        }
        use crate::sql::alter::{ColumnChange, ColumnSpec, KeyChange};

        let column_name = |column: &EditableColumn| column.name.read(cx).value().to_string();
        let current_spec = |column: &EditableColumn| ColumnSpec {
            name: column_name(column),
            data_type: column.data_type.to_string(),
            nullable: column.nullable,
            default_value: column.default_value.read(cx).value().to_string(),
            comment: column.comment.read(cx).value().to_string(),
            auto_increment: column.auto_increment,
        };

        let mut columns = Vec::new();
        for (ix, column) in self.columns.iter().enumerate() {
            if column.pending_delete {
                columns.push(ColumnChange::Dropped {
                    name: column.orig_name.clone(),
                });
                continue;
            }
            if column.is_new {
                let after = self.columns[..ix]
                    .iter()
                    .rev()
                    .find(|c| !c.pending_delete)
                    .map(|c| column_name(c));
                columns.push(ColumnChange::Added {
                    spec: current_spec(column),
                    after,
                });
                continue;
            }
            let moved_after = column.move_dir.map(|_| {
                self.columns[..ix]
                    .iter()
                    .rev()
                    .find(|c| !c.pending_delete && !c.is_new)
                    .map(|c| column_name(c))
            });
            columns.push(ColumnChange::Existing {
                orig: ColumnSpec {
                    name: column.orig_name.clone(),
                    data_type: column.orig_data_type.to_string(),
                    nullable: column.orig_nullable,
                    default_value: column.orig_default.clone(),
                    comment: column.orig_comment.clone(),
                    auto_increment: column.auto_increment,
                },
                current: current_spec(column),
                moved_after,
            });
        }

        let make_create = |key: &KeyRow| -> KeyChange {
            let editable = key.editable.as_ref().expect("editable index row");
            let columns: Vec<String> = editable
                .columns
                .read(cx)
                .selected_values()
                .iter()
                .map(ToString::to_string)
                .collect();
            let name = editable.name.read(cx).value().trim().to_string();
            let name = if name.is_empty() {
                // Fallback: idx_<table>_<columns>, SQL-identifier safe.
                let base = self.table.rsplit('.').next().unwrap_or(&self.table);
                let mut raw = format!("idx_{base}");
                for col in &columns {
                    raw.push('_');
                    raw.push_str(col);
                }
                raw.chars()
                    .map(|ch| {
                        if ch.is_alphanumeric() || ch == '_' {
                            ch
                        } else {
                            '_'
                        }
                    })
                    .collect()
            } else {
                name
            };
            KeyChange::Create {
                name,
                unique: editable.kind.as_ref() == "唯一索引",
                algorithm: editable.algorithm.to_string(),
                columns,
            }
        };

        let mut keys = Vec::new();
        let mut creates = Vec::new();
        for key in &self.keys {
            let kind = key
                .editable
                .as_ref()
                .map_or(key.source.kind.as_ref(), |e| e.kind.as_ref());
            let is_plain_index = kind == "索引" || kind == "唯一索引";
            let display_name = key.editable.as_ref().map_or_else(
                || key.source.name.clone(),
                |e| e.name.read(cx).value().to_string(),
            );
            if key.pending_delete {
                if is_plain_index {
                    keys.push(KeyChange::Drop {
                        name: key.orig_name.clone(),
                    });
                } else {
                    keys.push(KeyChange::Manual {
                        description: format!("删除{kind}「{display_name}」"),
                    });
                }
                continue;
            }
            if key.is_new {
                if is_plain_index {
                    creates.push(make_create(key));
                } else {
                    keys.push(KeyChange::Manual {
                        description: format!("新增{kind}「{display_name}」"),
                    });
                }
                continue;
            }
            if self.key_modified(key, cx) {
                if is_plain_index {
                    keys.push(KeyChange::Drop {
                        name: key.orig_name.clone(),
                    });
                    creates.push(make_create(key));
                } else {
                    keys.push(KeyChange::Manual {
                        description: format!("修改{kind}「{}」", key.orig_name),
                    });
                }
            }
        }
        keys.extend(creates);

        crate::sql::alter::alter_table_sql(
            self.config.kind,
            &self.database,
            &self.table,
            &columns,
            &keys,
        )
    }

    /// Assembles the CREATE TABLE preview for a new-table panel: columns
    /// in panel order (unnamed rows skipped and noted), the primary key
    /// from the 「主键索引」 rows, indexes from the remaining editable rows.
    fn generate_create_sql(&self, cx: &App) -> String {
        use crate::sql::alter::ColumnSpec;
        use crate::sql::create::{create_table_sql, CreateKey};

        let table = self.table_name_input.read(cx).value().trim().to_string();
        if table.is_empty() {
            return "-- 请先填写表名".to_string();
        }
        let mut columns: Vec<ColumnSpec> = Vec::new();
        let mut skipped = 0;
        for column in &self.columns {
            let name = column.name.read(cx).value().trim().to_string();
            if name.is_empty() {
                skipped += 1;
                continue;
            }
            columns.push(ColumnSpec {
                name,
                data_type: column.data_type.to_string(),
                nullable: column.nullable,
                default_value: column.default_value.read(cx).value().to_string(),
                comment: column.comment.read(cx).value().to_string(),
                auto_increment: false,
            });
        }
        if columns.is_empty() {
            return "-- 请至少填写一个字段名".to_string();
        }
        let mut primary_key: Vec<String> = Vec::new();
        let mut primary_auto_increment = false;
        let mut keys: Vec<CreateKey> = Vec::new();
        for key in &self.keys {
            if key.pending_delete {
                continue;
            }
            let Some(editable) = &key.editable else {
                continue;
            };
            let selected: Vec<String> = editable
                .columns
                .read(cx)
                .selected_values()
                .iter()
                .map(ToString::to_string)
                .collect();
            match editable.kind.as_ref() {
                "主键索引" => {
                    for name in &selected {
                        if !primary_key.contains(name) {
                            primary_key.push(name.clone());
                        }
                    }
                    primary_auto_increment |= key.primary_auto_increment;
                }
                "唯一索引" | "索引" => {
                    let name = editable.name.read(cx).value().trim().to_string();
                    let name = if name.is_empty() {
                        // Fallback: idx_<table>_<columns>, SQL-identifier safe
                        // (same rule as the structure panel's index creation).
                        let mut raw = format!("idx_{table}");
                        for col in &selected {
                            raw.push('_');
                            raw.push_str(col);
                        }
                        raw.chars()
                            .map(|ch| {
                                if ch.is_alphanumeric() || ch == '_' {
                                    ch
                                } else {
                                    '_'
                                }
                            })
                            .collect()
                    } else {
                        name
                    };
                    keys.push(CreateKey {
                        name,
                        unique: editable.kind.as_ref() == "唯一索引",
                        algorithm: editable.algorithm.to_string(),
                        columns: selected,
                    });
                }
                _ => {}
            }
        }
        if primary_auto_increment
            && let Some(first) = primary_key.first()
            && let Some(spec) = columns.iter_mut().find(|spec| &spec.name == first)
        {
            spec.auto_increment = true;
        }
        let mut sql = create_table_sql(
            self.config.kind,
            &self.database,
            &table,
            &columns,
            &primary_key,
            &keys,
        );
        if skipped > 0 {
            sql.push_str(&format!("\n-- 已跳过 {skipped} 个未填写字段名的字段行"));
        }
        sql
    }

    /// Discards everything typed into a new-table panel, back to one
    /// blank column row (the new-table counterpart of reloading).
    fn reset_new_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table_name_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.columns.clear();
        self.keys.clear();
        self.active_column_row = None;
        self.active_key_row = None;
        self.ddl_open = false;
        self.ddl_error = None;
        self.add_column(window, cx);
        cx.notify();
    }

    /// Runs the preview editor's SQL against the database. On success the
    /// overlay closes and the panel reloads (a new-table panel first
    /// becomes the created table's structure panel); on failure the error
    /// stays visible inside the overlay for a fix-and-retry.
    fn execute_ddl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.executing {
            return;
        }
        let sql = self.ddl_editor.read(cx).value().to_string();
        let statements = crate::sql::statements::executable_statements(&sql);
        if statements.is_empty() {
            self.ddl_error = Some("没有可执行的语句".into());
            cx.notify();
            return;
        }
        self.executing = true;
        self.ddl_error = None;
        cx.notify();
        let run = cx.background_spawn(db::run_statements(
            self.config.clone(),
            Some(self.database.to_string()),
            statements,
        ));
        self._exec_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.executing = false;
                this._exec_task = None;
                match result {
                    Ok(_) => {
                        this.ddl_open = false;
                        this.ddl_error = None;
                        if this.creating {
                            this.table = this
                                .table_name_input
                                .read(cx)
                                .value()
                                .trim()
                                .to_string()
                                .into();
                            this.creating = false;
                        }
                        cx.emit(TableStructureEvent::Executed {
                            source: this.config.name.clone().into(),
                            database: this.database.clone(),
                        });
                        this.load(window, cx);
                    }
                    Err(error) => {
                        this.ddl_error = Some(format!("执行失败：{error}").into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refresh_index_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<SharedString> = self
            .columns
            .iter()
            .map(|column| SharedString::from(column.name.read(cx).value().to_string()))
            .filter(|name| !name.trim().is_empty())
            .collect();
        for row in &self.keys {
            if let Some(editable) = &row.editable {
                editable.columns.update(cx, |state, cx| {
                    let selected = state.selected_values();
                    state.set_items(SearchableVec::new(names.clone()), window, cx);
                    state.set_selected_values(&selected, window, cx);
                });
            }
        }
    }

    fn add_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let data_type = self.type_options().first().copied().unwrap_or_default();
        let column = TableColumn {
            name: String::new(),
            data_type: data_type.to_string(),
            comment: String::new(),
            primary_key: false,
            auto_increment: false,
            unique: false,
            indexed: false,
            nullable: true,
            default_value: None,
        };
        let row_ix = self.columns.len();
        self.columns
            .push(self.editable_column(column, row_ix, true, window, cx));
        self.active_column_row = Some(row_ix);
        self.columns_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn add_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let columns: Vec<TableColumn> = self
            .columns
            .iter()
            .map(|column| TableColumn {
                name: column.name.read(cx).value().to_string(),
                data_type: column.data_type.to_string(),
                comment: column.comment.read(cx).value().to_string(),
                primary_key: column.primary_key,
                auto_increment: column.auto_increment,
                unique: column.unique,
                indexed: column.indexed,
                nullable: column.nullable,
                default_value: {
                    let value = column.default_value.read(cx).value().to_string();
                    (!value.is_empty()).then_some(value)
                },
            })
            .collect();
        let algorithm = self
            .index_algorithm_options()
            .first()
            .copied()
            .unwrap_or_default();
        let row = self.key_row(
            TableKeyRow {
                name: String::new(),
                kind: "索引".into(),
                columns: String::new(),
                detail: algorithm.into(),
            },
            &columns,
            true,
            self.keys.len(),
            window,
            cx,
        );
        self.keys.push(row);
        self.keys_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        // Column widths are session-only: reopening a table restores defaults.
        self.column_widths = ColumnWidths::default();
        self.key_widths = KeyWidths::default();
        self.col_drag = None;
        self.row_drag = None;
        self.focused_cell = None;
        self.ddl_open = false;
        self.ddl_drag = None;
        let config = self.config.clone();
        let database = self.database.to_string();
        let table = self.table.to_string();
        let load = cx.background_spawn(async move {
            let columns = db::table_columns(config.clone(), database.clone(), table.clone()).await;
            // Indexes/constraints are auxiliary: never block the column list.
            let keys = if columns.is_ok() {
                db::table_keys(config, database, table)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            (columns, keys)
        });
        self._load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let (result, keys) = load.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                this.active_column_row = None;
                this.active_key_row = None;
                match result {
                    Ok(columns) => {
                        this.keys = keys
                            .into_iter()
                            .enumerate()
                            .map(|(ix, key)| this.key_row(key, &columns, false, ix, window, cx))
                            .collect();
                        this.columns = columns
                            .into_iter()
                            .enumerate()
                            .map(|(ix, column)| this.editable_column(column, ix, false, window, cx))
                            .collect();
                    }
                    Err(error) => {
                        this.keys.clear();
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A new-table panel has nothing to reload yet; refresh just
        // resets it to blank.
        if self.creating {
            self.reset_new_table(window, cx);
        } else {
            self.load(window, cx);
        }
    }

    fn editable_column(
        &self,
        column: TableColumn,
        row_ix: usize,
        is_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> EditableColumn {
        let orig_name = column.name.clone();
        let orig_comment = column.comment.clone();
        let orig_default = column.default_value.clone().unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("字段名")
                .default_value(column.name)
        });
        let comment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("字段说明")
                .default_value(column.comment)
        });
        let default_value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("默认值")
                .default_value(column.default_value.clone().unwrap_or_default())
        });
        // Per-input subscription: keeps the current row lit and records
        // which cell holds focus for Up/Down row navigation.
        let cell_notify = |input: ColumnInput| {
            move |this: &mut TableStructure,
                  _: Entity<InputState>,
                  event: &InputEvent,
                  cx: &mut Context<TableStructure>| {
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::Focus => {
                        this.active_column_row = Some(row_ix);
                        this.focused_cell = Some(CellFocus::Column(row_ix, input));
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        if this.active_column_row == Some(row_ix) {
                            this.active_column_row = None;
                        }
                        if this.focused_cell == Some(CellFocus::Column(row_ix, input)) {
                            this.focused_cell = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            }
        };
        let name_subscription = cx.subscribe_in(
            &name,
            window,
            move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.refresh_index_columns(window, cx);
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.active_column_row = Some(row_ix);
                    this.focused_cell = Some(CellFocus::Column(row_ix, ColumnInput::Name));
                    cx.notify();
                }
                InputEvent::Blur => {
                    if this.active_column_row == Some(row_ix) {
                        this.active_column_row = None;
                    }
                    if this.focused_cell == Some(CellFocus::Column(row_ix, ColumnInput::Name)) {
                        this.focused_cell = None;
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        let comment_subscription = cx.subscribe(&comment, cell_notify(ColumnInput::Comment));
        let default_subscription = cx.subscribe(&default_value, cell_notify(ColumnInput::Default));
        EditableColumn {
            is_new,
            orig_ix: (!is_new).then_some(row_ix),
            move_dir: None,
            pending_delete: false,
            orig_name,
            orig_data_type: column.data_type.clone().into(),
            orig_nullable: column.nullable,
            orig_default,
            orig_comment,
            name,
            data_type: column.data_type.into(),
            primary_key: column.primary_key,
            auto_increment: column.auto_increment,
            unique: column.unique,
            indexed: column.indexed,
            nullable: column.nullable,
            default_value,
            comment,
            _subscriptions: vec![
                name_subscription,
                comment_subscription,
                default_subscription,
            ],
        }
    }

    fn key_row(
        &self,
        source: TableKeyRow,
        table_columns: &[TableColumn],
        is_new: bool,
        row_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> KeyRow {
        let is_index = matches!(source.kind.as_str(), "主键索引" | "唯一索引" | "索引");
        let primary_auto_increment = source.kind == "主键索引"
            && source.columns.split(", ").any(|name| {
                table_columns.iter().any(|column| {
                    column.name == name && column.primary_key && column.auto_increment
                })
            });
        let algorithm = if source.detail.is_empty()
            && self.config.kind == crate::sql::Dialect::Sqlite
            && is_index
        {
            "BTREE"
        } else {
            source.detail.as_str()
        };
        let orig_columns: Vec<SharedString> = source
            .columns
            .split(", ")
            .filter(|name| !name.is_empty())
            .map(SharedString::from)
            .collect();
        let editable = is_index.then(|| {
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("索引名称")
                    .default_value(source.name.clone())
            });
            let selected_columns: Vec<SharedString> = source
                .columns
                .split(", ")
                .filter(|name| !name.is_empty())
                .map(SharedString::from)
                .collect();
            let available_columns = table_columns
                .iter()
                .filter(|column| !column.name.trim().is_empty())
                .map(|column| SharedString::from(column.name.clone()))
                .collect::<Vec<_>>();
            let selected_indices = selected_columns
                .iter()
                .filter_map(|selected| {
                    available_columns
                        .iter()
                        .position(|column| column == selected)
                        .map(IndexPath::new)
                })
                .collect();
            let columns = cx.new(|cx| {
                ComboboxState::new(
                    SearchableVec::new(available_columns.to_vec()),
                    selected_indices,
                    window,
                    cx,
                )
                .multiple(true)
                .searchable(true)
            });
            let name_subscription =
                cx.subscribe(&name, move |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::Focus => {
                        this.active_key_row = Some(row_ix);
                        this.focused_cell = Some(CellFocus::Key(row_ix));
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        if this.active_key_row == Some(row_ix) {
                            this.active_key_row = None;
                        }
                        if this.focused_cell == Some(CellFocus::Key(row_ix)) {
                            this.focused_cell = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                });
            let columns_subscription = cx.subscribe(
                &columns,
                |_: &mut TableStructure,
                 _: Entity<ComboboxState<SearchableVec<SharedString>>>,
                 _: &ComboboxEvent<SearchableVec<SharedString>>,
                 cx| cx.notify(),
            );
            EditableIndex {
                name,
                kind: source.kind.clone().into(),
                algorithm: algorithm.into(),
                columns,
                _subscriptions: vec![name_subscription, columns_subscription],
            }
        });
        KeyRow {
            is_new,
            orig_ix: (!is_new).then_some(row_ix),
            move_dir: None,
            pending_delete: false,
            orig_name: source.name.clone(),
            orig_kind: source.kind.clone().into(),
            orig_algorithm: algorithm.into(),
            orig_columns,
            orig_auto_increment: primary_auto_increment,
            source,
            editable,
            primary_auto_increment,
        }
    }

    fn type_options(&self) -> &'static [&'static str] {
        match self.config.kind {
            crate::sql::Dialect::MySql => &[
                "INT",
                "BIGINT",
                "VARCHAR(255)",
                "TEXT",
                "DATETIME",
                "DECIMAL(10,2)",
                "BOOLEAN",
            ],
            crate::sql::Dialect::PostgreSql => &[
                "SMALLINT",
                "INTEGER",
                "BIGINT",
                "VARCHAR(255)",
                "TEXT",
                "TIMESTAMP",
                "BOOLEAN",
                "NUMERIC",
            ],
            crate::sql::Dialect::Sqlite => &["INTEGER", "TEXT", "REAL", "BLOB", "NUMERIC"],
        }
    }

    fn index_algorithm_options(&self) -> &'static [&'static str] {
        match self.config.kind {
            crate::sql::Dialect::MySql => &["BTREE", "HASH", "RTREE"],
            crate::sql::Dialect::PostgreSql => &["btree", "hash", "gist", "gin", "brin", "spgist"],
            crate::sql::Dialect::Sqlite => &["BTREE"],
        }
    }
}

/// One header cell of a structure table. A transparent handle straddling the
/// gap after the cell resizes the column: it carries an always-visible
/// divider hairline (deepening on hover/drag), and pressing it starts a
/// [`ColDrag`] that the panel root follows via mouse-move/up.
fn header_cell(
    label: &'static str,
    width: f32,
    target: WidthTarget,
    dragging: bool,
    panel: WeakEntity<TableStructure>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let group = SharedString::from(format!(
        "structure-col-{}-{}",
        match target {
            WidthTarget::Column(_) => "c",
            WidthTarget::Key(_) => "k",
        },
        match target {
            WidthTarget::Column(ix) | WidthTarget::Key(ix) => ix,
        }
    ));
    // Always-visible hairline like the result table's header dividers;
    // deepens on hover, and turns solid while dragging.
    let line = if dragging {
        theme.muted_foreground
    } else {
        theme.table_row_border
    };
    div()
        .relative()
        .w(px(width))
        .flex_none()
        .h(px(32.))
        .flex()
        .items_center()
        .pl_2()
        .child(
            div()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(selectable_text(label, label)),
        )
        .child(
            div()
                .group(group.clone())
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(-12.))
                .w(px(13.))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                .child(
                    div()
                        .w(px(1.))
                        .h_full()
                        .bg(line)
                        .group_hover(group, |style| style.bg(theme.border)),
                )
                .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                    cx.stop_propagation();
                    let start_x = f32::from(e.position.x);
                    _ = panel.update(cx, |this, cx| {
                        this.col_drag = Some(ColDrag {
                            target,
                            start_x,
                            start_width: this.column_width(target),
                        });
                        cx.notify();
                    });
                }),
        )
}

impl Render for TableStructure {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let types = self.type_options();
        let algorithms = self.index_algorithm_options();
        let column_widths = self.column_widths;
        let key_widths = self.key_widths;
        let rows = self.columns.iter().enumerate().map(|(ix, column)| {
            let panel = cx.entity().downgrade();
            let is_active = self.active_column_row == Some(ix);
            let modified = self.column_modified(column, cx);
            h_flex()
                .id(("column-row", ix))
                .h(px(32.))
                .items_center()
                .gap_3()
                .pl_3()
                .pr_4()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .bg(if is_active {
                    theme.tokens.table_active.background
                } else {
                    theme.background.into()
                })
                .when(!is_active, |this| {
                    this.hover(|s| s.bg(theme.tokens.table_hover))
                })
                .when(
                    matches!(self.row_drag, Some(drag) if !drag.keys_table && drag.from == ix),
                    |this| this.opacity(0.45),
                )
                .on_mouse_down(MouseButton::Left, {
                    let panel = panel.clone();
                    move |_, _, cx| {
                        _ = panel.update(cx, |this, cx| {
                            this.active_column_row = Some(ix);
                            cx.notify();
                        });
                    }
                })
                .child({
                    let badge_color = theme.foreground;
                    let modified = self.column_modified(column, cx);
                    let marker = if column.primary_key {
                        Some((key_icon(badge_color).into_any_element(), "主键"))
                    } else if column.unique {
                        Some((
                            unique_icon(badge_color)
                                .with_size(px(12.))
                                .into_any_element(),
                            "唯一键",
                        ))
                    } else if column.indexed {
                        Some((
                            index_icon(badge_color)
                                .with_size(px(12.))
                                .into_any_element(),
                            "索引",
                        ))
                    } else {
                        None
                    };
                    div()
                        .id(("column-index", ix))
                        .w(px(88.))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .gap_1()
                        .child({
                            let grip_panel = panel.clone();
                            div()
                                .id(("column-grip", ix))
                                .w(px(14.))
                                .flex_none()
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor(CursorStyle::OpenHand)
                                .child(grip_icon(muted).with_size(px(12.)))
                                .on_drag(
                                    DraggedStructureRow {
                                        keys: false,
                                        row: ix,
                                        label: SharedString::from(
                                            column.name.read(cx).value().to_string(),
                                        ),
                                    },
                                    move |dragged, offset, window, cx| {
                                        _ = grip_panel.update(cx, |this, cx| {
                                            this.row_drag = Some(RowDrag {
                                                keys_table: false,
                                                from: ix,
                                                target: None,
                                            });
                                            cx.notify();
                                        });
                                        DraggedStructureRow::preview(dragged, offset, window, cx)
                                    },
                                )
                        })
                        .child(div().flex_1())
                        .when(column.pending_delete, |this| {
                            this.child(
                                div()
                                    .id(("column-pending-delete", ix))
                                    .child(delete_icon(theme.danger).with_size(px(12.)))
                                    .tooltip(|window, cx| Tooltip::new("待删除").build(window, cx)),
                            )
                        })
                        .when(column.is_new, |this| {
                            this.child(
                                div()
                                    .id(("column-new", ix))
                                    .child(new_row_icon(theme.success).with_size(px(12.)))
                                    .tooltip(|window, cx| Tooltip::new("新增行").build(window, cx)),
                            )
                        })
                        .when(modified, |this| {
                            this.child(
                                div()
                                    .id(("column-edited", ix))
                                    .child(edit_icon(MODIFIED_MARKER_COLOR).with_size(px(12.)))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("内容已修改").build(window, cx)
                                    }),
                            )
                        })
                        .when_some(column.move_dir, |this, dir| {
                            let color = theme.tokens.table_active_border.color;
                            let (icon, tip) = match dir {
                                MoveDir::Up => (
                                    moved_up_icon(color).with_size(px(12.)).into_any_element(),
                                    "已上移",
                                ),
                                MoveDir::Down => (
                                    moved_down_icon(color).with_size(px(12.)).into_any_element(),
                                    "已下移",
                                ),
                            };
                            this.child(
                                div()
                                    .id(("column-moved", ix))
                                    .child(icon)
                                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
                            )
                        })
                        .children(marker.map(|(icon, tip)| {
                            div()
                                .id(("column-badge", ix))
                                .child(icon)
                                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                        }))
                })
                .child(
                    div()
                        .w(px(column_widths.name))
                        .flex_none()
                        .key_context(STRUCTURE_INPUT_CONTEXT)
                        .child(
                            Input::new(&column.name)
                                .small()
                                .w_full()
                                .disabled(column.pending_delete),
                        ),
                )
                .child(
                    Button::new(("column-type", ix))
                        .outline()
                        .small()
                        .disabled(column.pending_delete)
                        .w(px(column_widths.data_type))
                        .label(column.data_type.clone())
                        .dropdown_caret(true)
                        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                            types.iter().fold(menu, |menu, kind| {
                                let kind = (*kind).to_string();
                                let panel = panel.clone();
                                menu.item(PopupMenuItem::new(kind.clone()).on_click(
                                    move |_, _, cx| {
                                        _ = panel.update(cx, |this, cx| {
                                            if let Some(column) = this.columns.get_mut(ix) {
                                                column.data_type = kind.clone().into();
                                            }
                                            cx.notify();
                                        });
                                    },
                                ))
                            })
                        }),
                )
                .child(
                    div()
                        .w(px(column_widths.not_null))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_start()
                        .child({
                            let panel = cx.entity().downgrade();
                            // Column reads as NOT NULL: checked means non-nullable,
                            // the inverse of the stored `nullable` flag.
                            Checkbox::new(("column-nullable", ix))
                                .label(if column.nullable { "可空" } else { "非空" })
                                .checked(!column.nullable)
                                .disabled(column.pending_delete)
                                .on_click(move |checked: &bool, _, cx| {
                                    let checked = *checked;
                                    _ = panel.update(cx, |this, cx| {
                                        if let Some(column) = this.columns.get_mut(ix) {
                                            column.nullable = !checked;
                                        }
                                        cx.notify();
                                    });
                                })
                        }),
                )
                .child(
                    div()
                        .w(px(column_widths.default_value))
                        .flex_none()
                        .key_context(STRUCTURE_INPUT_CONTEXT)
                        .child(
                            Input::new(&column.default_value)
                                .small()
                                .w_full()
                                .disabled(column.pending_delete),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(80.))
                        .key_context(STRUCTURE_INPUT_CONTEXT)
                        .child(
                            Input::new(&column.comment)
                                .small()
                                .w_full()
                                .disabled(column.pending_delete),
                        ),
                )
                .child(div().flex_1().min_w_0())
                // Revert slot + delete button grouped tightly: the row's
                // own 12px gap would push them too far apart. The slot is
                // fixed-width so the delete button never shifts sideways
                // when the revert button appears. The modified check
                // already excludes new and pending-delete rows, so the
                // revert button vanishes as soon as delete is clicked.
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(2.))
                        .child(div().w(px(24.)).flex_none().when(modified, |this| {
                            this.child(
                                Button::new(("revert-column", ix))
                                    .ghost()
                                    .with_size(px(24.))
                                    .p_0()
                                    .icon(revert_icon(muted))
                                    .tooltip("放弃修改")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.revert_column(ix, window, cx);
                                    })),
                            )
                        }))
                        .child(
                            Button::new(("delete-column", ix))
                                .ghost()
                                .with_size(px(24.))
                                .p_0()
                                .icon(if column.pending_delete {
                                    delete_slash_icon(muted)
                                } else {
                                    delete_icon(muted)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // Panel-added rows are removed outright; loaded
                                    // rows are only marked (click again to unmark).
                                    if this.columns.get(ix).is_some_and(|column| column.is_new) {
                                        this.columns.remove(ix);
                                        this.refresh_index_columns(window, cx);
                                        cx.notify();
                                    } else if let Some(column) = this.columns.get_mut(ix) {
                                        column.pending_delete = !column.pending_delete;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
        });
        let key_rows = self.keys.iter().enumerate().map(|(ix, key)| {
            let kind = key
                .editable
                .as_ref()
                .map_or(key.source.kind.as_ref(), |editable| editable.kind.as_ref());
            let is_active = self.active_key_row == Some(ix);
            let modified = self.key_modified(key, cx);
            h_flex()
                .id(("key-row", ix))
                .items_center()
                .gap_3()
                .pl_3()
                .pr_4()
                .h(px(32.))
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .bg(if is_active {
                    theme.tokens.table_active.background
                } else {
                    theme.background.into()
                })
                .when(!is_active, |this| {
                    this.hover(|s| s.bg(theme.tokens.table_hover))
                })
                .when(
                    matches!(self.row_drag, Some(drag) if drag.keys_table && drag.from == ix),
                    |this| this.opacity(0.45),
                )
                .on_mouse_down(MouseButton::Left, {
                    let panel = cx.entity().downgrade();
                    move |_, _, cx| {
                        _ = panel.update(cx, |this, cx| {
                            this.active_key_row = Some(ix);
                            cx.notify();
                        });
                    }
                })
                .child({
                    let badge_color = theme.foreground;
                    let modified = self.key_modified(key, cx);
                    let (icon, tip) = match kind {
                        "主键索引" => (key_icon(badge_color).into_any_element(), "主键索引"),
                        "唯一索引" => (
                            unique_icon(badge_color)
                                .with_size(px(12.))
                                .into_any_element(),
                            "唯一索引",
                        ),
                        "外键" => (fk_icon(badge_color).into_any_element(), "外键"),
                        "检查" => (
                            check_icon(badge_color)
                                .with_size(px(12.))
                                .into_any_element(),
                            "检查约束",
                        ),
                        _ => (
                            index_icon(badge_color)
                                .with_size(px(12.))
                                .into_any_element(),
                            "索引",
                        ),
                    };
                    div()
                        .id(("key-index", ix))
                        .w(px(88.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child({
                            let grip_panel = cx.entity().downgrade();
                            let label = key
                                .editable
                                .as_ref()
                                .map(|editable| {
                                    SharedString::from(editable.name.read(cx).value().to_string())
                                })
                                .unwrap_or_else(|| SharedString::from(key.source.name.clone()));
                            div()
                                .id(("key-grip", ix))
                                .w(px(14.))
                                .flex_none()
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor(CursorStyle::OpenHand)
                                .child(grip_icon(muted).with_size(px(12.)))
                                .on_drag(
                                    DraggedStructureRow {
                                        keys: true,
                                        row: ix,
                                        label,
                                    },
                                    move |dragged, offset, window, cx| {
                                        _ = grip_panel.update(cx, |this, cx| {
                                            this.row_drag = Some(RowDrag {
                                                keys_table: true,
                                                from: ix,
                                                target: None,
                                            });
                                            cx.notify();
                                        });
                                        DraggedStructureRow::preview(dragged, offset, window, cx)
                                    },
                                )
                        })
                        .child(div().flex_1())
                        .when(key.pending_delete, |this| {
                            this.child(
                                div()
                                    .id(("key-pending-delete", ix))
                                    .child(delete_icon(theme.danger).with_size(px(12.)))
                                    .tooltip(|window, cx| Tooltip::new("待删除").build(window, cx)),
                            )
                        })
                        .when(key.is_new, |this| {
                            this.child(
                                div()
                                    .id(("key-new", ix))
                                    .child(new_row_icon(theme.success).with_size(px(12.)))
                                    .tooltip(|window, cx| Tooltip::new("新增行").build(window, cx)),
                            )
                        })
                        .when(modified, |this| {
                            this.child(
                                div()
                                    .id(("key-edited", ix))
                                    .child(edit_icon(MODIFIED_MARKER_COLOR).with_size(px(12.)))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("内容已修改").build(window, cx)
                                    }),
                            )
                        })
                        .when_some(key.move_dir, |this, dir| {
                            let color = theme.tokens.table_active_border.color;
                            let (icon, tip) = match dir {
                                MoveDir::Up => (
                                    moved_up_icon(color).with_size(px(12.)).into_any_element(),
                                    "已上移",
                                ),
                                MoveDir::Down => (
                                    moved_down_icon(color).with_size(px(12.)).into_any_element(),
                                    "已下移",
                                ),
                            };
                            this.child(
                                div()
                                    .id(("key-moved", ix))
                                    .child(icon)
                                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
                            )
                        })
                        .child(
                            div()
                                .id(("key-badge", ix))
                                .child(icon)
                                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
                        )
                })
                .child(if let Some(editable) = &key.editable {
                    div()
                        .w(px(key_widths.name))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .key_context(STRUCTURE_INPUT_CONTEXT)
                        .child(
                            Input::new(&editable.name)
                                .small()
                                .w_full()
                                .disabled(key.pending_delete),
                        )
                        .flex_none()
                        .into_any_element()
                } else {
                    div()
                        .w(px(key_widths.name))
                        .flex_none()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(selectable_text(("index-name-label", ix), &key.source.name))
                        .into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    let panel = cx.entity().downgrade();
                    div()
                        .w(px(key_widths.kind))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Button::new(("index-type", ix))
                                .outline()
                                .small()
                                .disabled(key.pending_delete)
                                .w(px(key_widths.kind))
                                .label(editable.kind.clone())
                                .dropdown_caret(true)
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                    ["主键索引", "唯一索引", "索引"].into_iter().fold(
                                        menu,
                                        |menu, kind| {
                                            let panel = panel.clone();
                                            let kind = SharedString::from(kind);
                                            menu.item(PopupMenuItem::new(kind.clone()).on_click(
                                                move |_, _, cx| {
                                                    _ = panel.update(cx, |this, cx| {
                                                        if let Some(Some(editable)) = this
                                                            .keys
                                                            .get_mut(ix)
                                                            .map(|row| &mut row.editable)
                                                        {
                                                            editable.kind = kind.clone();
                                                        }
                                                        cx.notify();
                                                    });
                                                },
                                            ))
                                        },
                                    )
                                }),
                        )
                        .into_any_element()
                } else {
                    div()
                        .w(px(key_widths.kind))
                        .flex_none()
                        .child(selectable_text(("index-kind-label", ix), &key.source.kind))
                        .into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    let panel = cx.entity().downgrade();
                    div()
                        .w(px(key_widths.algorithm))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Button::new(("index-algorithm", ix))
                                .outline()
                                .small()
                                .disabled(key.pending_delete)
                                .w(px(key_widths.algorithm))
                                .label(editable.algorithm.clone())
                                .dropdown_caret(true)
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                    algorithms.iter().fold(menu, |menu, algorithm| {
                                        let panel = panel.clone();
                                        let algorithm = SharedString::from(*algorithm);
                                        menu.item(PopupMenuItem::new(algorithm.clone()).on_click(
                                            move |_, _, cx| {
                                                _ = panel.update(cx, |this, cx| {
                                                    if let Some(Some(editable)) = this
                                                        .keys
                                                        .get_mut(ix)
                                                        .map(|row| &mut row.editable)
                                                    {
                                                        editable.algorithm = algorithm.clone();
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    })
                                }),
                        )
                        .into_any_element()
                } else {
                    div()
                        .w(px(key_widths.algorithm))
                        .flex_none()
                        .into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    div()
                        .w(px(key_widths.columns))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Combobox::new(&editable.columns)
                                .small()
                                .disabled(key.pending_delete)
                                .h(px(24.))
                                .w(px(key_widths.columns))
                                .relative()
                                .top(px(4.))
                                .placeholder("选择字段")
                                .search_placeholder("搜索字段")
                                .menu_max_h(px(240.)),
                        )
                        .into_any_element()
                } else {
                    div()
                        .w(px(key_widths.columns))
                        .flex_none()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(selectable_text(
                            ("index-columns-label", ix),
                            &key.source.columns,
                        ))
                        .into_any_element()
                })
                .child(if kind == "主键索引" {
                    let panel = cx.entity().downgrade();
                    div()
                        .w(px(key_widths.auto_increment))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Checkbox::new(("index-auto-increment", ix))
                                .checked(key.primary_auto_increment)
                                .disabled(key.pending_delete)
                                .on_click(move |checked: &bool, _, cx| {
                                    let checked = *checked;
                                    _ = panel.update(cx, |this, cx| {
                                        if let Some(key) = this.keys.get_mut(ix) {
                                            key.primary_auto_increment = checked;
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            selectable_text(
                                ("index-auto-increment-label", ix),
                                if key.primary_auto_increment {
                                    "主键自增"
                                } else {
                                    "非自增"
                                },
                            )
                            .text_sm(),
                        )
                        .into_any_element()
                } else {
                    div()
                        .w(px(key_widths.auto_increment))
                        .flex_none()
                        .into_any_element()
                })
                .child(div().flex_1().min_w_0())
                // Same tightly grouped revert slot + delete button as
                // the fields table.
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(2.))
                        .child(div().w(px(24.)).flex_none().when(modified, |this| {
                            this.child(
                                Button::new(("revert-index", ix))
                                    .ghost()
                                    .with_size(px(24.))
                                    .p_0()
                                    .icon(revert_icon(muted))
                                    .tooltip("放弃修改")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.revert_key(ix, window, cx);
                                    })),
                            )
                        }))
                        .child(
                            Button::new(("delete-index", ix))
                                .ghost()
                                .with_size(px(24.))
                                .p_0()
                                .icon(if key.pending_delete {
                                    delete_slash_icon(muted)
                                } else {
                                    delete_icon(muted)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.keys.get(ix).is_some_and(|key| key.is_new) {
                                        this.keys.remove(ix);
                                        cx.notify();
                                    } else if let Some(key) = this.keys.get_mut(ix) {
                                        key.pending_delete = !key.pending_delete;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
        });
        // Row lists with the reorder insertion line woven in at the drag
        // target position.
        let drop_line = || {
            div()
                .h(px(2.))
                .flex_none()
                .bg(theme.tokens.table_active_border.color)
                .into_any_element()
        };
        let mut column_elements: Vec<AnyElement> = Vec::new();
        for (ix, row) in rows.enumerate() {
            if matches!(self.row_drag, Some(drag) if !drag.keys_table && drag.target == Some(ix)) {
                column_elements.push(drop_line());
            }
            column_elements.push(row.into_any_element());
        }
        if matches!(self.row_drag, Some(drag) if !drag.keys_table && drag.target == Some(self.columns.len()))
        {
            column_elements.push(drop_line());
        }
        let mut key_elements: Vec<AnyElement> = Vec::new();
        for (ix, row) in key_rows.enumerate() {
            if matches!(self.row_drag, Some(drag) if drag.keys_table && drag.target == Some(ix)) {
                key_elements.push(drop_line());
            }
            key_elements.push(row.into_any_element());
        }
        if matches!(self.row_drag, Some(drag) if drag.keys_table && drag.target == Some(self.keys.len()))
        {
            key_elements.push(drop_line());
        }
        let has_changes = self.has_changes(cx);
        let ddl_gutter = if self.ddl_open {
            let line_count = self.ddl_editor.read(cx).value().match_indices('\n').count() + 1;
            Some(LineNumberGutter::measure(line_count, window, cx))
        } else {
            None
        };
        v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            // Follows an in-progress header column drag started by a
            // `header_cell` handle anywhere inside this panel.
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some(drag) = this.col_drag {
                    let width = drag.start_width + f32::from(e.position.x) - drag.start_x;
                    this.set_column_width(drag.target, width);
                    cx.notify();
                }
                if this.ddl_drag.is_some() {
                    this.follow_ddl_drag(f32::from(e.position.y));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let mut changed = false;
                    if this.col_drag.take().is_some() {
                        changed = true;
                    }
                    if this.ddl_drag.take().is_some() {
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            // Up/Down in a cell input are always consumed here — even at a
            // table edge — so the keystroke can't fall through to the
            // input's own MoveUp/MoveDown and carry focus out of the table.
            .on_action(cx.listener(|this, _: &FocusCellUp, window, cx| {
                cx.stop_propagation();
                this.focus_cell_vertical(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusCellDown, window, cx| {
                cx.stop_propagation();
                this.focus_cell_vertical(false, window, cx);
            }))
            // Escape closes the pending-SQL overlay; with the overlay
            // closed, let other Escape handlers (drag cancel, dialogs,
            // tree filter) run instead.
            .on_action(cx.listener(|this, _: &CloseDdlPanel, _, cx| {
                if this.ddl_open {
                    this.ddl_open = false;
                    cx.stop_propagation();
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .child(
                h_flex()
                    .h(px(34.))
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .child(star_icon().with_size(px(20.)))
                    .child(if self.creating {
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_base().child("新建表"))
                            .child(
                                div().w(px(220.)).child(
                                    Input::new(&self.table_name_input).small(),
                                ),
                            )
                            .into_any_element()
                    } else {
                        selectable_text(
                            SharedString::from(format!("table-structure-title-{}", self.table)),
                            &format!("{} · 表结构", self.table),
                        )
                        .text_base()
                        .into_any_element()
                    })
                    .child(div().flex_1())
                    .child(
                        h_flex().items_center().gap_1().child(
                            Button::new("add-table-column")
                                .ghost()
                                .with_size(px(24.))
                                .p_0()
                                .disabled(self.loading)
                                .icon(plus_icon(muted))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_column(window, cx);
                                })),
                        ),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("table-structure-split")
                        .with_handle_appearance(resize_grip::line_with_dots())
                        .child(
                            resizable_panel().size_range(px(120.)..Pixels::MAX).child(
                                v_flex()
                                    .size_full()
                                    .min_h_0()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_3()
                                            .pl_3()
                                            .pr_4()
                                            .text_sm()
                                            .text_color(theme.foreground)
                                            .bg(linear_gradient(
                                                180.,
                                                linear_color_stop(hsla(0., 0., 0.98, 1.), 0.),
                                                linear_color_stop(BAND_BG, 1.),
                                            ))
                                            .border_b_1()
                                            .border_color(theme.border)
                                            .child(div().w(px(88.)).flex_none().h(px(32.)))
                                            .child(header_cell(
                                                "字段名",
                                                column_widths.name,
                                                WidthTarget::Column(0),
                                                self.col_drag.is_some_and(|drag| {
                                                    drag.target == WidthTarget::Column(0)
                                                }),
                                                cx.entity().downgrade(),
                                                cx,
                                            ))
                                            .child(header_cell(
                                                "字段类型",
                                                column_widths.data_type,
                                                WidthTarget::Column(1),
                                                self.col_drag.is_some_and(|drag| {
                                                    drag.target == WidthTarget::Column(1)
                                                }),
                                                cx.entity().downgrade(),
                                                cx,
                                            ))
                                            .child(header_cell(
                                                "非空",
                                                column_widths.not_null,
                                                WidthTarget::Column(2),
                                                self.col_drag.is_some_and(|drag| {
                                                    drag.target == WidthTarget::Column(2)
                                                }),
                                                cx.entity().downgrade(),
                                                cx,
                                            ))
                                            .child(header_cell(
                                                "默认值",
                                                column_widths.default_value,
                                                WidthTarget::Column(3),
                                                self.col_drag.is_some_and(|drag| {
                                                    drag.target == WidthTarget::Column(3)
                                                }),
                                                cx.entity().downgrade(),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .pl_2()
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(selectable_text(
                                                        "table-column-description-header",
                                                        "字段注释说明",
                                                    )),
                                            )
                                            .child(div().flex_1().min_w_0())
                                            .child(div().w(px(24.)).flex_none()),
                                    )
                                    .child(
                                        v_flex()
                                            .id("table-structure-columns")
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .track_scroll(&self.columns_scroll)
                                            .on_drag_move(cx.listener(
                                                |this,
                                                 e: &DragMoveEvent<DraggedStructureRow>,
                                                 _,
                                                 cx| {
                                                    this.update_row_drag_target(false, e, cx);
                                                },
                                            ))
                                            .on_drop(cx.listener(
                                                |this,
                                                 dropped: &DraggedStructureRow,
                                                 _,
                                                 cx| {
                                                    this.finish_row_drag(false, dropped, cx);
                                                },
                                            ))
                                            .children(column_elements),
                                    ),
                            ),
                        )
                        .child(
                            resizable_panel()
                                .size(px(240.))
                                .size_range(px(108.)..Pixels::MAX)
                                .child(
                                    v_flex()
                                        .size_full()
                                        .min_h_0()
                                        .child(
                                            h_flex()
                                                .h(px(34.))
                                                .items_center()
                                                .px_4()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(star_icon().with_size(px(20.)))
                                                        .child(
                                                            selectable_text(
                                                                "table-keys-title",
                                                                &format!(
                                                                    "索引与约束 · {}",
                                                                    self.keys.len()
                                                                ),
                                                            )
                                                            .text_sm(),
                                                        )
                                                        .flex_1(),
                                                )
                                                .child(
                                                    Button::new("add-table-index")
                                                        .ghost()
                                                        .with_size(px(24.))
                                                        .p_0()
                                                        .disabled(self.loading)
                                                        .icon(plus_icon(muted))
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.add_index(window, cx);
                                                            },
                                                        )),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .h(px(32.))
                                                .items_center()
                                                .gap_3()
                                                .pl_3()
                                                .pr_4()
                                                .text_sm()
                                                .text_color(theme.foreground)
                                                .bg(linear_gradient(
                                                    180.,
                                                    linear_color_stop(hsla(0., 0., 0.98, 1.), 0.),
                                                    linear_color_stop(BAND_BG, 1.),
                                                ))
                                                .border_b_1()
                                                .border_t_1()
                                                .border_color(theme.border)
                                                .child(div().w(px(88.)).flex_none().h(px(32.)))
                                                .child(header_cell(
                                                    "名称",
                                                    key_widths.name,
                                                    WidthTarget::Key(0),
                                                    self.col_drag.is_some_and(|drag| {
                                                        drag.target == WidthTarget::Key(0)
                                                    }),
                                                    cx.entity().downgrade(),
                                                    cx,
                                                ))
                                                .child(header_cell(
                                                    "类型",
                                                    key_widths.kind,
                                                    WidthTarget::Key(1),
                                                    self.col_drag.is_some_and(|drag| {
                                                        drag.target == WidthTarget::Key(1)
                                                    }),
                                                    cx.entity().downgrade(),
                                                    cx,
                                                ))
                                                .child(header_cell(
                                                    "索引算法",
                                                    key_widths.algorithm,
                                                    WidthTarget::Key(2),
                                                    self.col_drag.is_some_and(|drag| {
                                                        drag.target == WidthTarget::Key(2)
                                                    }),
                                                    cx.entity().downgrade(),
                                                    cx,
                                                ))
                                                .child(header_cell(
                                                    "字段",
                                                    key_widths.columns,
                                                    WidthTarget::Key(3),
                                                    self.col_drag.is_some_and(|drag| {
                                                        drag.target == WidthTarget::Key(3)
                                                    }),
                                                    cx.entity().downgrade(),
                                                    cx,
                                                ))
                                                .child(
                                                    div()
                                                        .w(px(key_widths.auto_increment))
                                                        .flex_none()
                                                        .h(px(32.)),
                                                )
                                                .child(div().flex_1().min_w_0())
                                                .child(div().w(px(24.)).flex_none()),
                                        )
                                        .child(
                                            v_flex()
                                                .id("table-structure-keys")
                                                .flex_1()
                                                .min_h_0()
                                                .overflow_y_scroll()
                                                .track_scroll(&self.keys_scroll)
                                                .on_drag_move(cx.listener(
                                                    |this,
                                                     e: &DragMoveEvent<DraggedStructureRow>,
                                                     _,
                                                     cx| {
                                                        this.update_row_drag_target(true, e, cx);
                                                    },
                                                ))
                                                .on_drop(cx.listener(
                                                    |this,
                                                     dropped: &DraggedStructureRow,
                                                     _,
                                                     cx| {
                                                        this.finish_row_drag(true, dropped, cx);
                                                    },
                                                ))
                                                .children(key_elements),
                                        )
                                        .when(
                                            !self.loading
                                                && self.error.is_none()
                                                && self.keys.is_empty(),
                                            |this| {
                                                this.child(
                                                    div()
                                                        .px_4()
                                                        .py_2()
                                                        .text_sm()
                                                        .text_color(muted)
                                                        .child(selectable_text(
                                                            "table-no-keys",
                                                            "没有索引或约束",
                                                        )),
                                                )
                                            },
                                        ),
                                ),
                        ),
                ),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(selectable_text("table-structure-error", &error)),
                )
            })
            .when(
                !self.loading && self.error.is_none() && self.columns.is_empty(),
                |this| {
                    this.child(
                        div()
                            .px_4()
                            .py_2()
                            .text_sm()
                            .text_color(muted)
                            .child(selectable_text("table-no-columns", "没有字段")),
                    )
                },
            )
            // Scrim over everything above the overlay: dims the tables
            // while the overlay is open; clicking it dismisses the
            // overlay. Its bottom edge tracks the overlay height (and
            // tucks 16px behind it so the overlay's rounded top corners
            // show dimmed table, not bright gaps).
            .when(self.ddl_open, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .bottom(px(36. + self.ddl_height - 16.))
                        .occlude()
                        .bg(hsla(0., 0., 0., 0.35))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.ddl_open = false;
                                cx.notify();
                            }),
                        )
                        // Like the overlay, the scrim's occlusion cuts
                        // the panel root out of the hit chain; track an
                        // in-progress height drag here too so releasing
                        // over the scrim can't leave the drag stuck.
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                            if this.ddl_drag.is_some() {
                                this.follow_ddl_drag(f32::from(e.position.y));
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.ddl_drag.take().is_some() {
                                    cx.notify();
                                }
                            }),
                        ),
                )
            })
            // Floating overlay: anchored above the bottom toolbar and
            // painted over the tables, so opening or resizing it never
            // reflows the split area above.
            .when(self.ddl_open, |this| {
                this.child(
                    v_flex()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(36.))
                        .h(px(self.ddl_height))
                        .occlude()
                        .shadow_md()
                        .border_t_1()
                        .border_color(theme.border)
                        .rounded_tl(px(16.))
                        .rounded_tr(px(16.))
                        .bg(theme.background)
                        // The overlay's occlusion cuts the panel root out
                        // of the hit chain, so the root's mouse tracking
                        // goes blind while the pointer is over the overlay
                        // (dragging down). Track the drag here too; the
                        // root keeps covering the tables above the overlay.
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                            if this.ddl_drag.is_some() {
                                this.follow_ddl_drag(f32::from(e.position.y));
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.ddl_drag.take().is_some() {
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            h_flex()
                                .h(px(36.))
                                .flex_none()
                                .items_center()
                                .pl_3()
                                // 7px right inset matches the close
                                // button's 7px top inset ((36 - 22) / 2).
                                .pr(px(7.))
                                .bg(theme.muted)
                                .border_b_1()
                                .border_color(theme.border)
                                // Follow the overlay's rounded top corners
                                // so the gray fill doesn't square them off.
                                .rounded_tl(px(16.))
                                .rounded_tr(px(16.))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme.foreground)
                                        .child(selectable_text(
                                            "table-pending-sql-heading",
                                            "待执行的 SQL",
                                        )),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("close-ddl-panel")
                                        .ghost()
                                        .with_size(px(22.))
                                        .p_0()
                                        .icon(close_icon(muted))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ddl_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        // Rendered after the title bar so its three dots
                        // stay visible on top of the title's gray fill.
                        .child(
                            // Top-edge drag strip: grows/shrinks the panel
                            // vertically (tracked by the root and overlay).
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor(CursorStyle::ResizeUpDown)
                                .child(
                                    h_flex().gap(px(3.)).children((0..3).map(|_| {
                                        div()
                                            .size(px(3.))
                                            .rounded_full()
                                            .bg(muted.opacity(0.55))
                                    })),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, e: &MouseDownEvent, _, _| {
                                        this.ddl_drag = Some(DdlDrag {
                                            start_y: f32::from(e.position.y),
                                            start_height: this.ddl_height,
                                        });
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .relative()
                                .when_some(ddl_gutter.as_ref(), |this, gutter| {
                                    this.pl(gutter.width + EDITOR_GAP - EDITOR_TEXT_INSET)
                                })
                                .child(CurrentLineHighlight::render(self.ddl_editor.clone()))
                                .child(
                                    Editor::new(&self.ddl_editor)
                                        .bordered(false)
                                        .size_full(),
                                )
                                .when_some(ddl_gutter, |this, gutter| {
                                    let width = gutter.width;
                                    this.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(width)
                                            .w(px(1.))
                                            .bg(theme.border),
                                    )
                                    .child(gutter.render(self.ddl_editor.clone()))
                                }),
                        )
                        // Execution failures surface inside the overlay:
                        // the panel's own error area sits under the scrim.
                        .when_some(self.ddl_error.clone(), |this, error| {
                            this.child(
                                div()
                                    .flex_none()
                                    .px_3()
                                    .py_2()
                                    .border_t_1()
                                    .border_color(theme.border)
                                    .text_sm()
                                    .text_color(theme.danger)
                                    .child(error),
                            )
                        }),
                )
            })
            // Bottom toolbar: fixed height, always pinned to the panel's
            // bottom edge by the flex_1 split area above it.
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_none()
                    .relative()
                    .overflow_hidden()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(diagonal_grid_background())
                    .when(self.loading, |this| {
                        this.child(
                            selectable_text("table-loading-columns", "正在读取字段结构…")
                                .text_sm()
                                .text_color(muted),
                        )
                    })
                    .child(div().flex_1())
                    .when(!self.ddl_open, |this| {
                        this.child(
                            div().bg(theme.background).child(
                                Button::new("structure-cancel")
                                    .outline()
                                    .small()
                                    .label("取消")
                                    .disabled(self.loading || !has_changes)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        // Discard every pending change: a
                                        // new-table panel resets to blank,
                                        // a structure panel reloads from
                                        // the database.
                                        if this.creating {
                                            this.reset_new_table(window, cx);
                                        } else {
                                            this.load(window, cx);
                                        }
                                    })),
                            ),
                        )
                        .child(
                            div().bg(theme.background).child(
                                Button::new("structure-apply")
                                    .primary()
                                    .small()
                                    .label("应用")
                                    .disabled(self.loading || !has_changes)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let sql = this.generate_ddl_sql(cx);
                                        this.ddl_open = true;
                                        this.ddl_error = None;
                                        this.ddl_editor.update(cx, |editor, cx| {
                                            editor.set_value(sql, window, cx);
                                        });
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .when(self.ddl_open, |this| {
                        this.child(
                            Button::new("structure-execute")
                                .primary()
                                .small()
                                .label(if self.executing { "执行中…" } else { "执行" })
                                .disabled(self.loading || self.executing)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.execute_ddl(window, cx);
                                })),
                        )
                    }),
            )
    }
}

fn diagonal_grid_background() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let spacing = px(10.);
                let thickness = px(1.);
                let start = bounds.left() - bounds.size.height;
                let mut x = start;
                while x < bounds.right() {
                    let mut path = PathBuilder::fill();
                    path.move_to(point(x, bounds.bottom()));
                    path.line_to(point(x + bounds.size.height, bounds.top()));
                    path.line_to(point(x + bounds.size.height - thickness, bounds.top()));
                    path.line_to(point(x - thickness, bounds.bottom()));
                    path.close();
                    if let Some(path) = path.build().ok() {
                        window.paint_path(path, rgb(0xE5E5E5));
                    }
                    x += spacing;
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
