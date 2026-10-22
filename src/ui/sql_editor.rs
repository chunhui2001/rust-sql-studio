use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::input::{CompletionProvider, Rope};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Position, Range as LspRange, TextEdit,
};

use gpui_kit::assets::IconName;
use gpui_kit::component::v_flex;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{PopupMenu, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::db;
use crate::models::ConnectionConfig;
use crate::sql::completion::{self, CompletionScene};
use crate::sql::templates::{Template, qualified_table, table_statement};
use crate::sql::variables::{self, Variable};
use crate::sql::{Dialect, executable_statements, format_sql, split_statements};
use crate::store::{
    EDITOR_SQL_CURSOR_SETTING, EDITOR_SQL_SCROLL_SETTING, EDITOR_SQL_SETTING, Store,
};
use crate::ui::selectable_text;
use crate::ui::statement_gutter::{EDITOR_GAP, EDITOR_TEXT_INSET, Gutter, SqlOutline};
use crate::ui::table_drag::{DraggedColumns, DraggedTable};

const VARIABLE_INPUT_WIDTH: f32 = 200.;

actions!(sql_editor, [ToggleComment, SaveSql, RunStatement]);

/// Key context of the SQL text area, for its shortcuts.
pub const KEY_CONTEXT: &str = "SqlEditor";

/// How long typing must pause before the editor text is saved.
const SAVE_DELAY: Duration = Duration::from_millis(500);

const DEFAULT_SQL: &str = "SELECT id, name\nFROM users\nWHERE age > 18\nORDER BY id DESC;";

/// Which part of the editor a run executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunScope {
    Selection,
    /// The statement under the caret.
    Statement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlEditorEvent {
    Run,
    /// Run the selection as one block, or the statement under the caret when nothing is selected.
    RunStatement,
    /// Run the statement under the caret, ignoring any text selection.
    RunGutterStatement,
    Check,
    /// Save the editor's text under a name (⌘S).
    Save,
}

/// Statement menu shown where a table was dropped.
struct DropMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _dismiss: Subscription,
}

/// Vertical insert marker while dragging column names over the editor.
struct ColumnDropCaret {
    /// Byte offset where names will be inserted (to the right of the bar).
    offset: usize,
    /// Top of the bar in window coordinates.
    origin: Point<Pixels>,
    height: Pixels,
}

/// Value box for one `${name}` variable in the SQL.
struct VariableInput {
    name: SharedString,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// Schema snapshot shared between the editor and its completion
/// provider: the current connection's tables plus column lists fetched
/// lazily as statements start referencing them.
#[derive(Default)]
struct CompletionSchema {
    config: Option<ConnectionConfig>,
    database: String,
    tables: Vec<String>,
    /// (name, type) pairs by table name as the database reports it.
    columns: HashMap<String, Vec<(String, String)>>,
    /// Tables whose columns are being fetched right now.
    fetching: HashSet<String>,
}

impl CompletionSchema {
    fn columns_of(&self, table: &str) -> Option<&Vec<(String, String)>> {
        self.columns
            .get(table)
            .or_else(|| {
                self.columns
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(table))
                    .map(|(_, columns)| columns)
            })
    }
}

/// Turns the shared schema snapshot into editor completion items:
/// dot-qualified columns, table names after FROM/JOIN, and referenced
/// columns + tables + keywords everywhere else.
struct SqlCompletionProvider {
    schema: Rc<RefCell<CompletionSchema>>,
}

/// LSP position (UTF-16 character) of a byte offset in `text`.
fn lsp_position(text: &str, byte_offset: usize) -> Position {
    let before = &text[..byte_offset.min(text.len())];
    let line = before.matches('\n').count() as u32;
    let last_line = before.rsplit('\n').next().unwrap_or("");
    Position {
        line,
        character: last_line.encode_utf16().count() as u32,
    }
}

impl SqlCompletionProvider {
    fn build_items(&self, text: &str, offset: usize) -> Vec<CompletionItem> {
        let word = completion::current_word(text, offset);
        let prefix = word.prefix.to_lowercase();
        let matches = |label: &str| {
            prefix.is_empty() || label.to_lowercase().starts_with(&prefix)
        };
        let range = LspRange {
            start: lsp_position(text, word.start),
            end: lsp_position(text, offset),
        };
        let make_item = |label: &str, kind: CompletionItemKind, detail: String| CompletionItem {
            label: label.to_string(),
            kind: Some(kind),
            detail: Some(detail),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: label.to_string(),
            })),
            ..Default::default()
        };
        let schema = self.schema.borrow();
        let mut items = Vec::new();
        match completion::scene(text, offset) {
            CompletionScene::Qualified { qualifier } => {
                let refs = completion::table_refs(text);
                let table = completion::resolve_table(&refs, &qualifier);
                if let Some(columns) = schema.columns_of(table) {
                    for (name, data_type) in columns {
                        if matches(name) {
                            items.push(make_item(
                                name,
                                CompletionItemKind::FIELD,
                                data_type.clone(),
                            ));
                        }
                    }
                }
            }
            CompletionScene::Table => {
                for table in &schema.tables {
                    if matches(table) {
                        items.push(make_item(table, CompletionItemKind::CLASS, "表".to_string()));
                    }
                }
            }
            CompletionScene::General => {
                let mut seen: HashSet<String> = HashSet::new();
                for table_ref in completion::table_refs(text) {
                    let Some(columns) = schema.columns_of(&table_ref.table) else {
                        continue;
                    };
                    for (name, data_type) in columns {
                        if matches(name) && seen.insert(name.to_lowercase()) {
                            items.push(make_item(
                                name,
                                CompletionItemKind::FIELD,
                                format!("{} · {}", table_ref.table, data_type),
                            ));
                        }
                    }
                }
                for table in &schema.tables {
                    if matches(table) {
                        items.push(make_item(table, CompletionItemKind::CLASS, "表".to_string()));
                    }
                }
                for keyword in completion::KEYWORDS {
                    if matches(keyword) {
                        items.push(make_item(
                            keyword,
                            CompletionItemKind::KEYWORD,
                            "关键词".to_string(),
                        ));
                    }
                }
            }
        }
        items
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        !new_text.is_empty()
            && new_text
                .chars()
                .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.')
    }

    fn completions(
        &self,
        rope: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let items = self.build_items(&rope.to_string(), offset);
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
}

/// Toolbar (run / format / check) plus the SQL code editor.
pub struct SqlEditor {
    editor: Entity<EditorState>,
    outline: Rc<SqlOutline>,
    dialect: Dialect,
    status: SharedString,
    drop_menu: Option<DropMenu>,
    /// Insert bar while dragging [`DraggedColumns`] over the editor.
    column_drop_caret: Option<ColumnDropCaret>,
    columns_task: Option<Task<()>>,
    /// In order of first use in the SQL.
    variables: Vec<VariableInput>,
    /// Where the text is kept for the next start; `None` without a data directory.
    store: Option<Store>,
    /// Off until the saved text has been restored, so the sample SQL can't overwrite it.
    saving: bool,
    save_task: Option<Task<()>>,
    scroll_save_task: Option<Task<()>>,
    _load_task: Option<Task<()>>,
    _subscription: Subscription,
    /// Completion schema shared with the editor's completion provider.
    completion_schema: Rc<RefCell<CompletionSchema>>,
    _schema_task: Option<Task<()>>,
    _prefetch_tasks: Vec<Task<()>>,
    /// Keeps this view notifying when the caret moves, not only when the text changes.
    _cursor: Subscription,
    _quit: Subscription,
}

impl EventEmitter<SqlEditorEvent> for SqlEditor {}

impl SqlEditor {
    pub fn new(dialect: Dialect, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                // Line numbers are drawn by our own gutter, which maps buffer
                // lines straight to rows.
                .line_number(false)
                .soft_wrap(false)
                .folding(false)
                .default_value(DEFAULT_SQL)
        });
        let completion_schema = Rc::new(RefCell::new(CompletionSchema::default()));
        editor.update(cx, |state, _| {
            state.lsp_mut().completion_provider = Some(Rc::new(SqlCompletionProvider {
                schema: completion_schema.clone(),
            }));
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_outline(window, cx);
                    this.prefetch_completion_columns(window, cx);
                }
            },
        );
        let cursor = cx.observe(&editor, |_, _, cx| cx.notify());
        let mut this = Self {
            outline: Rc::new(SqlOutline::new(DEFAULT_SQL)),
            editor,
            dialect,
            status: "就绪".into(),
            drop_menu: None,
            column_drop_caret: None,
            columns_task: None,
            variables: Vec::new(),
            store: Store::default_location().ok(),
            saving: false,
            save_task: None,
            scroll_save_task: None,
            _load_task: None,
            _subscription: subscription,
            completion_schema,
            _schema_task: None,
            _prefetch_tasks: Vec::new(),
            _cursor: cursor,
            _quit: cx.on_app_quit(|this, cx| {
                let save = this.save_now(cx);
                async move {
                    if let Some(save) = save {
                        save.await;
                    }
                }
            }),
        };
        this.sync_variables(window, cx);
        this.restore_saved_text(window, cx);
        this
    }

    /// Replaces the sample SQL with the text saved by the last run, if any,
    /// and restores the caret and scroll offset.
    fn restore_saved_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let load = cx.background_spawn(async move {
            let text = store.setting(EDITOR_SQL_SETTING).await.ok().flatten();
            let cursor = store
                .setting(EDITOR_SQL_CURSOR_SETTING)
                .await
                .ok()
                .flatten()
                .and_then(|s| s.parse::<usize>().ok());
            let scroll = store
                .setting(EDITOR_SQL_SCROLL_SETTING)
                .await
                .ok()
                .flatten()
                .as_deref()
                .and_then(parse_scroll_setting);
            (text, cursor, scroll)
        });
        self._load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let (saved, cursor, scroll) = load.await;
            _ = this.update_in(cx, |this, window, cx| {
                let untouched = this.text(cx) == DEFAULT_SQL;
                if let Some(saved) = saved.filter(|_| untouched) {
                    this.editor
                        .update(cx, |editor, cx| editor.set_value(saved, window, cx));
                    this.refresh_outline(window, cx);
                }
                if let Some(offset) = cursor {
                    this.restore_cursor(offset, cx);
                }
                // After caret restore so scroll_to does not overwrite the saved viewport.
                if let Some(scroll) = scroll {
                    this.restore_scroll(scroll, cx);
                }
                this.saving = true;
            });
        }));
    }

    fn restore_cursor(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let offset = offset.min(editor.value().len());
            editor.set_selected_range(offset..offset, cx);
        });
    }

    fn restore_scroll(&mut self, offset: Point<Pixels>, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_scroll_offset(offset, cx));
    }

    /// Saves the text once typing pauses.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let save = this.update(cx, |this, cx| this.save_now(cx)).ok().flatten();
            if let Some(save) = save {
                save.await;
            }
        }));
    }

    /// Persists scroll after the wheel/trackpad pauses.
    fn schedule_scroll_save(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            return;
        }
        self.scroll_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            _ = this.update(cx, |this, cx| this.save_scroll(cx));
        }));
    }

    fn save_now(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let store = self.store.clone().filter(|_| self.saving)?;
        let text = self.text(cx);
        let cursor = self.editor.read(cx).cursor();
        let scroll = format_scroll_setting(self.editor.read(cx).scroll_offset());
        Some(cx.background_spawn(async move {
            _ = store.set_setting(EDITOR_SQL_SETTING, &text).await;
            _ = store
                .set_setting(EDITOR_SQL_CURSOR_SETTING, &cursor.to_string())
                .await;
            _ = store.set_setting(EDITOR_SQL_SCROLL_SETTING, &scroll).await;
        }))
    }

    /// Persists the caret and scroll after a click in the editor.
    fn save_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone().filter(|_| self.saving) else {
            return;
        };
        let cursor = self.editor.read(cx).cursor();
        let scroll = format_scroll_setting(self.editor.read(cx).scroll_offset());
        cx.background_spawn(async move {
            _ = store
                .set_setting(EDITOR_SQL_CURSOR_SETTING, &cursor.to_string())
                .await;
            _ = store.set_setting(EDITOR_SQL_SCROLL_SETTING, &scroll).await;
        })
        .detach();
    }

    fn save_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone().filter(|_| self.saving) else {
            return;
        };
        let scroll = format_scroll_setting(self.editor.read(cx).scroll_offset());
        cx.background_spawn(async move {
            _ = store.set_setting(EDITOR_SQL_SCROLL_SETTING, &scroll).await;
        })
        .detach();
    }

    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    /// Runs complete statements intersecting the selection, or the statement under the
    /// caret when nothing is selected, with variables substituted.
    pub fn sql_to_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(String, RunScope), String> {
        let (text, selection, cursor) = {
            let editor = self.editor.read(cx);
            (
                editor.value().to_string(),
                editor.selected_range(),
                editor.cursor(),
            )
        };
        let (range, scope) = if selection.is_empty() {
            (
                statement_range_for_cursor(&self.outline, cursor).map(|(range, _)| range),
                RunScope::Statement,
            )
        } else if let Some(range) = self.outline.statement_range_for_selection(selection) {
            (Some(range), RunScope::Selection)
        } else {
            (
                statement_range_for_cursor(&self.outline, cursor).map(|(range, _)| range),
                RunScope::Statement,
            )
        };
        if let Some(range) = &range {
            let editor = self.editor.clone();
            let selection = range.clone();
            // TODO: Button handling still clears this deferred selection in the UI; restore it
            // only after the click/focus sequence has fully settled.
            window.defer(cx, move |window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    editor.set_selected_range(selection, cx);
                });
            });
        }
        let sql = range.map_or("", |range| &text[range]);
        self.substitute(sql, cx).map(|sql| (sql, scope))
    }

    /// The selected text, or the statement under the caret when nothing is selected,
    /// with variables substituted.
    pub fn statement_to_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(String, RunScope), String> {
        let selected = self.editor.read(cx).selected_text().to_string();
        if !selected.trim().is_empty() {
            return self
                .substitute(&selected, cx)
                .map(|sql| (sql, RunScope::Selection));
        }
        self.gutter_statement_to_run(window, cx)
    }

    /// Run the statement under the caret, ignoring any selection in the editor.
    pub fn gutter_statement_to_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(String, RunScope), String> {
        let (text, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        let selected = statement_range_for_cursor(&self.outline, cursor);
        let sql = if let Some((range, _)) = selected {
            let editor = self.editor.clone();
            let selection = range.clone();
            // TODO: Button handling still clears this deferred selection in the UI; restore it
            // only after the click/focus sequence has fully settled.
            window.defer(cx, move |window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    editor.set_selected_range(selection, cx);
                });
            });
            &text[range]
        } else {
            ""
        };
        self.substitute(sql, cx)
            .map(|sql| (sql, RunScope::Statement))
    }

    fn substitute(&self, sql: &str, cx: &App) -> Result<String, String> {
        let values: HashMap<String, String> = self
            .variables
            .iter()
            .map(|v| (v.name.to_string(), v.input.read(cx).value().to_string()))
            .collect();
        variables::substitute(sql, &values)
            .map_err(|missing| format!("请先填写变量：{}", missing.join("、")))
    }

    /// Adds `sql` as a new statement at the bottom, keeping what is already there,
    /// and puts the caret at its end.
    pub fn append_statement(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let (range, insert) = append_edit(&editor.value(), sql);
            editor.set_selected_range(range, cx);
            editor.replace(insert.as_str(), window, cx);
            let end = editor.value().len();
            editor.set_selected_range(end..end, cx);
        });
        self.refresh_outline(window, cx);
    }

    /// Comments out the lines of the selection (or the caret's line) with `-- `,
    /// or uncomments them when they all are comments already.
    fn toggle_comment(&mut self, _: &ToggleComment, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let (range, replacement, selection) =
                toggle_comment_edit(&editor.value(), editor.selected_range());
            editor.set_selected_range(range, cx);
            editor.replace(replacement.as_str(), window, cx);
            editor.set_selected_range(selection, cx);
        });
        self.refresh_outline(window, cx);
    }

    fn refresh_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.outline = Rc::new(SqlOutline::new(&self.text(cx)));
        self.sync_variables(window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// One input per variable in the SQL; inputs of variables still in use keep their value.
    fn sync_variables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = variables::variables(&self.text(cx));
        if found.len() == self.variables.len()
            && found
                .iter()
                .zip(&self.variables)
                .all(|(f, v)| f.name == v.name.as_ref())
        {
            return;
        }
        let mut old = std::mem::take(&mut self.variables);
        self.variables = found
            .into_iter()
            .map(
                |var| match old.iter().position(|v| v.name.as_ref() == var.name) {
                    Some(ix) => old.swap_remove(ix),
                    None => self.variable_input(var, window, cx),
                },
            )
            .collect();
    }

    fn variable_input(
        &self,
        var: Variable,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> VariableInput {
        let input =
            cx.new(|cx| InputState::new(window, cx).default_value(var.default.unwrap_or_default()));
        let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                cx.emit(SqlEditorEvent::Run);
            }
        });
        VariableInput {
            name: var.name.into(),
            input,
            _subscription: subscription,
        }
    }

    /// Cursor as `line:column`, 1-based; with a selection, also the span size.
    pub fn cursor_label(&self, cx: &App) -> SharedString {
        let editor = self.editor.read(cx);
        let pos = editor.cursor_position();
        let selection =
            (!editor.selected_range().is_empty()).then(|| editor.selected_text().to_string());
        format_cursor_label(
            pos.line as usize + 1,
            pos.character as usize + 1,
            selection.as_deref(),
        )
        .into()
    }

    pub fn set_status(&mut self, status: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = status.into();
        cx.notify();
    }

    pub fn set_dialect(&mut self, dialect: Dialect, cx: &mut Context<Self>) {
        self.dialect = dialect;
        self.set_status(format!("已切换到 {} 方言", dialect.label()), cx);
    }

    /// Points completion at a connection + database (or clears it):
    /// resets the schema snapshot and reloads the table list in the
    /// background. Columns follow lazily as statements reference tables.
    pub fn set_completion_context(
        &mut self,
        context: Option<(ConnectionConfig, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut schema = self.completion_schema.borrow_mut();
            *schema = CompletionSchema::default();
            if let Some((config, database)) = &context {
                schema.config = Some(config.clone());
                schema.database = database.clone();
            }
        }
        self._prefetch_tasks.clear();
        let Some((config, database)) = context else {
            return;
        };
        let load = cx.background_spawn(db::load_tables(config, database.clone()));
        self._schema_task = Some(cx.spawn_in(window, async move |this, cx| {
            let tables = load.await.unwrap_or_default();
            _ = this.update_in(cx, |this, _, _| {
                let mut schema = this.completion_schema.borrow_mut();
                // Ignore a stale load if the context moved on meanwhile.
                if schema.database == database {
                    schema.tables = tables;
                }
            });
        }));
    }

    /// Fetches the columns of every table the current text references
    /// that completion does not know yet, so dot-completion is ready by
    /// the time the user asks for it.
    fn prefetch_completion_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        let (config, database, todo) = {
            let mut schema = self.completion_schema.borrow_mut();
            let Some(config) = schema.config.clone() else {
                return;
            };
            let mut todo = Vec::new();
            for table_ref in completion::table_refs(&text) {
                if schema.columns_of(&table_ref.table).is_none()
                    && schema.fetching.insert(table_ref.table.clone())
                {
                    todo.push(table_ref.table);
                }
            }
            (config, schema.database.clone(), todo)
        };
        for table in todo {
            let load = cx.background_spawn(db::table_columns(
                config.clone(),
                database.clone(),
                table.clone(),
            ));
            let schema = self.completion_schema.clone();
            self._prefetch_tasks
                .push(cx.spawn_in(window, async move |_, cx| {
                    let result = load.await;
                    _ = cx.update(|_, _| {
                        let mut schema = schema.borrow_mut();
                        schema.fetching.remove(&table);
                        let columns = result
                            .map(|columns| {
                                columns
                                    .into_iter()
                                    .map(|column| (column.name, column.data_type))
                                    .collect()
                            })
                            .unwrap_or_default();
                        schema.columns.insert(table, columns);
                    });
                }));
        }
    }

    /// Formats the selected text, or the whole document when nothing is
    /// selected. The replacement is a single undoable edit and stays selected.
    fn format_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialect = self.dialect;
        let formatted_selection = self.editor.update(cx, |editor, cx| {
            let has_selection = !editor.selected_range().is_empty();
            if !has_selection {
                editor.select_all(window, cx);
            }
            let range = editor.selected_range();
            let original = editor.selected_text().to_string();
            let formatted = format_sql(&original, dialect);
            if formatted != original {
                editor.replace(formatted.as_str(), window, cx);
                editor.set_selected_range(range.start..range.start + formatted.len(), cx);
            }
            editor.focus(window, cx);
            has_selection
        });
        self.refresh_outline(window, cx);

        self.set_status(
            if formatted_selection {
                "已格式化选中的 SQL"
            } else {
                "未选中文本，已格式化全部 SQL"
            },
            cx,
        );
    }

    /// Line under `position`, which may be past the last line.
    fn line_at(&self, position: Point<Pixels>, cx: &App) -> usize {
        let state = self.editor.read(cx);
        let Some(line_height) = state.line_height() else {
            return usize::MAX;
        };
        let top = state.input_bounds().origin.y + state.scroll_offset().y;
        ((position.y - top) / line_height).floor().max(0.) as usize
    }

    /// Byte offset under `position` (line from Y, column estimated from monospace width).
    fn offset_at_position(&self, position: Point<Pixels>, cx: &App) -> usize {
        let line = self.line_at(position, cx);
        let state = self.editor.read(cx);
        let text = state.value();
        let (line_start, content) = line_start_content(&text, line);
        let bounds = state.input_bounds();
        let scroll = state.scroll_offset();
        let char_w = cx.theme().mono_font_size * 0.6;
        if char_w <= px(0.) {
            return line_start;
        }
        let x = (position.x - bounds.origin.x - scroll.x).max(px(0.));
        let col = (x / char_w).floor() as usize;
        let byte_off: usize = content.chars().take(col).map(|c| c.len_utf8()).sum();
        line_start + byte_off.min(content.len())
    }

    /// Insert bar geometry for `offset`, aligned with [`Self::offset_at_position`].
    fn caret_for_offset(&self, offset: usize, cx: &App) -> Option<ColumnDropCaret> {
        let state = self.editor.read(cx);
        let line_height = state.line_height()?;
        let text = state.value();
        let (line, line_start) = line_index_at_offset(&text, offset);
        let col = text
            .get(line_start..offset.min(text.len()))
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let char_w = cx.theme().mono_font_size * 0.6;
        let bounds = state.input_bounds();
        let scroll = state.scroll_offset();
        let origin = point(
            bounds.origin.x + scroll.x + char_w * col as f32,
            bounds.origin.y + scroll.y + line_height * line as f32,
        );
        Some(ColumnDropCaret {
            offset,
            origin,
            height: line_height,
        })
    }

    fn on_columns_drag_move(
        &mut self,
        event: &DragMoveEvent<DraggedColumns>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = event.event.position;
        let caret = if event.bounds.contains(&pos) {
            let offset = self.offset_at_position(pos, cx);
            self.caret_for_offset(offset, cx)
        } else {
            None
        };
        if self
            .column_drop_caret
            .as_ref()
            .map(|c| (c.offset, c.origin))
            != caret.as_ref().map(|c| (c.offset, c.origin))
        {
            self.column_drop_caret = caret;
            cx.notify();
        }
    }

    fn on_columns_dropped(
        &mut self,
        dropped: &DraggedColumns,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self
            .column_drop_caret
            .as_ref()
            .map(|c| c.offset)
            .unwrap_or_else(|| self.offset_at_position(window.mouse_position(), cx));
        self.column_drop_caret = None;
        if dropped.names.is_empty() {
            cx.notify();
            return;
        }
        let text = if dropped.names.len() == 1 {
            dropped.names[0].to_string()
        } else {
            dropped
                .names
                .iter()
                .map(|n| n.as_ref())
                .collect::<Vec<_>>()
                .join(",\n")
        };
        let n = dropped.names.len();
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(offset..offset, cx);
            editor.insert(text.as_str(), window, cx);
            let end = offset + text.len();
            editor.set_selected_range(end..end, cx);
            editor.focus(window, cx);
        });
        self.refresh_outline(window, cx);
        self.set_status(
            if n == 1 {
                format!("已插入列名 {}", dropped.names[0])
            } else {
                format!("已插入 {n} 个列名")
            },
            cx,
        );
    }

    fn on_table_dropped(
        &mut self,
        dropped: &DraggedTable,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        let line = self.line_at(position, cx);
        let this = cx.entity().downgrade();
        let menu = PopupMenu::build(window, cx, |mut menu, _, _| {
            let target = qualified_table(dropped.config.kind, &dropped.database, &dropped.table);
            for template in Template::ALL {
                let label = match template {
                    Template::Select => format!("SELECT * FROM {target}"),
                    Template::Insert => format!("INSERT INTO {target}"),
                    Template::Update => format!("UPDATE {target}"),
                    Template::Delete => format!("DELETE FROM {target}"),
                    Template::Name => "插入表名".into(),
                };
                if template == Template::Name {
                    menu = menu.separator();
                }
                let (this, dropped) = (this.clone(), dropped.clone());
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    _ = this.update(cx, |editor, cx| {
                        editor.insert_template(template, &dropped, line, window, cx)
                    });
                }));
            }
            menu
        });
        menu.focus_handle(cx).focus(window, cx);
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.drop_menu = None;
            cx.notify();
        });
        self.drop_menu = Some(DropMenu {
            menu,
            position,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    fn insert_template(
        &mut self,
        template: Template,
        dropped: &DraggedTable,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let DraggedTable {
            config,
            database,
            table,
        } = dropped.clone();
        if !template.needs_columns() {
            let sql = table_statement(template, config.kind, &database, &table, &[]);
            self.insert_at_line(line, &sql, window, cx);
            return;
        }
        self.set_status(format!("正在读取 {table} 的列…"), cx);
        let kind = config.kind;
        let columns = cx.background_spawn(db::table_columns(
            config,
            database.to_string(),
            table.to_string(),
        ));
        self.columns_task = Some(cx.spawn_in(window, async move |this, cx| {
            let columns = columns.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.columns_task = None;
                let (columns, status) = match columns {
                    Ok(columns) if !columns.is_empty() => (
                        columns.into_iter().map(|c| c.name).collect::<Vec<_>>(),
                        None,
                    ),
                    Ok(_) => (
                        Vec::new(),
                        Some(format!("未读取到 {table} 的列，已使用占位符")),
                    ),
                    Err(error) => (Vec::new(), Some(format!("读取 {table} 的列失败：{error}"))),
                };
                let sql = table_statement(template, kind, &database, &table, &columns);
                this.insert_at_line(line, &sql, window, cx);
                if let Some(status) = status {
                    this.set_status(status, cx);
                }
            });
        }));
    }

    /// Inserts `sql` on `line` when it is blank, otherwise on a new line after it.
    fn insert_at_line(
        &mut self,
        line: usize,
        sql: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.value();
            let (offset, blank) = line_end(&text, line);
            let insert = if blank {
                sql.to_string()
            } else {
                format!("\n{sql}")
            };
            editor.set_selected_range(offset..offset, cx);
            editor.insert(insert.as_str(), window, cx);
            let end = offset + insert.len();
            editor.set_selected_range(end - sql.len()..end, cx);
            editor.focus(window, cx);
        });
        self.refresh_outline(window, cx);
        self.set_status("已插入 SQL，按需修改 ? 与 <条件> 后运行", cx);
    }

    fn tool_button(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .icon(Icon::new(icon))
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
    }

    /// Clears the column-drag insert bar (e.g. after Esc cancels the drag).
    pub fn clear_column_drop_caret(&mut self, cx: &mut Context<Self>) {
        if self.column_drop_caret.take().is_some() {
            cx.notify();
        }
    }
}

fn statement_range_for_cursor(
    outline: &SqlOutline,
    cursor: usize,
) -> Option<(std::ops::Range<usize>, bool)> {
    outline
        .statement_range_at(cursor)
        .map(|range| (range, false))
        .or_else(|| {
            outline
                .nearest_statement_range(cursor)
                .map(|range| (range, true))
        })
}

/// The edit toggling `-- ` comments on the lines touched by `selection`: the range to
/// replace, its replacement and the selection afterwards. A selection ending at the start
/// of a line leaves that line alone. Comments go at the smallest indent of the non-blank
/// lines; blank lines are skipped unless all lines are blank.
fn toggle_comment_edit(
    text: &str,
    selection: Range<usize>,
) -> (Range<usize>, String, Range<usize>) {
    let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |i| i + 1);
    let last = if selection.end > selection.start && selection.end == line_start(selection.end) {
        selection.end - 1
    } else {
        selection.end
    };
    let start = line_start(selection.start);
    let end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    let lines: Vec<&str> = text[start..end].split('\n').collect();

    let indent = |line: &str| line.len() - line.trim_start().len();
    let code: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let uncomment = !code.is_empty() && code.iter().all(|l| l.trim_start().starts_with("--"));
    let column = code.iter().map(|l| indent(l)).min().unwrap_or(0);

    // Per line: where the change happens and how many bytes it adds (or removes).
    let mut edits = Vec::with_capacity(lines.len());
    let replaced: Vec<String> = lines
        .iter()
        .map(|line| {
            if uncomment {
                let at = indent(line);
                let marker = if line[at..].starts_with("-- ") { 3 } else { 2 };
                if line.trim().is_empty() {
                    edits.push((at, 0isize));
                    return line.to_string();
                }
                edits.push((at, -(marker as isize)));
                format!("{}{}", &line[..at], &line[at + marker..])
            } else if code.is_empty() || !line.trim().is_empty() {
                edits.push((column, 3));
                format!("{}-- {}", &line[..column], &line[column..])
            } else {
                edits.push((0, 0));
                line.to_string()
            }
        })
        .collect();
    let replacement = replaced.join("\n");

    let selection = if selection.is_empty() {
        let (at, delta) = edits[0];
        let col = selection.start - start;
        let col = match delta {
            d if d >= 0 && col >= at => col + d as usize,
            d if d < 0 && col >= at => at.max((col as isize + d) as usize),
            _ => col,
        };
        start + col..start + col
    } else {
        start..start + replacement.len()
    };
    (start..end, replacement, selection)
}

fn format_scroll_setting(offset: Point<Pixels>) -> String {
    format!("{},{}", f32::from(offset.x), f32::from(offset.y))
}

fn parse_scroll_setting(value: &str) -> Option<Point<Pixels>> {
    let (x, y) = value.split_once(',')?;
    Some(point(px(x.parse().ok()?), px(y.parse().ok()?)))
}

/// Status-bar cursor text: `line:column`, plus selection size when `selection` is set.
fn format_cursor_label(line: usize, column: usize, selection: Option<&str>) -> String {
    let Some(selected) = selection else {
        return format!("{line}:{column}");
    };
    let characters = selected.chars().count();
    let lines = selected.chars().filter(|&c| c == '\n').count() + 1;
    let line_unit = if lines == 1 { "line" } else { "lines" };
    let char_unit = if characters == 1 {
        "character"
    } else {
        "characters"
    };
    format!("{line}:{column} ({lines} {line_unit}, {characters} {char_unit})")
}

/// The range of `text` to replace and its replacement for appending `sql` as a new
/// statement: trailing whitespace gives way to a blank line, and an unterminated last
/// statement gets its `;` first (on its own line if the text ends in a line comment).
fn append_edit(text: &str, sql: &str) -> (Range<usize>, String) {
    let end = text.trim_end().len();
    if end == 0 {
        return (0..text.len(), sql.to_string());
    }
    let unterminated = split_statements(text).last().is_some_and(|range| {
        let statement = &text[range.clone()];
        !statement.trim_end().ends_with(';') && !executable_statements(statement).is_empty()
    });
    let last_line = text[..end].rsplit('\n').next().unwrap_or_default();
    let terminator = match unterminated {
        false => "",
        true if last_line.contains("--") || last_line.contains('#') => "\n;",
        true => ";",
    };
    (end..text.len(), format!("{terminator}\n\n{sql}"))
}

/// Offset of the end of `line` (clamped to the last line) and whether that line is blank.
fn line_end(text: &str, line: usize) -> (usize, bool) {
    let (start, content) = line_start_content(text, line);
    (start + content.len(), content.trim().is_empty())
}

/// Start byte offset and content of `line` (clamped to the last line).
fn line_start_content(text: &str, line: usize) -> (usize, &str) {
    let mut start = 0;
    for (ix, content) in text.split('\n').enumerate() {
        let end = start + content.len();
        if ix == line || end == text.len() {
            return (start, content);
        }
        start = end + 1;
    }
    (text.len(), "")
}

/// Line index and start byte offset containing `offset`.
fn line_index_at_offset(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let mut start = 0;
    for (ix, content) in text.split('\n').enumerate() {
        let end = start + content.len();
        if offset <= end || end == text.len() {
            return (ix, start);
        }
        start = end + 1;
    }
    (0, 0)
}

impl Render for SqlEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let gutter = Gutter::measure(&self.outline, window, cx);
        let theme = cx.theme();
        let (border, muted, success) = (theme.border, theme.muted_foreground, theme.success);
        let (radius, label_bg) = (theme.radius, theme.muted);
        // Framed by the workspace's tab card.
        v_flex()
            .size_full()
            .overflow_hidden()
            .key_context(KEY_CONTEXT)
            .child(
                h_flex()
                    .h(px(40.))
                    .px_2()
                    .py_1p5()
                    .gap_1()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        Self::tool_button("run", IconName::Play, "运行", cx, |_, _, cx| {
                            cx.emit(SqlEditorEvent::Run)
                        })
                        .text_color(success),
                    )
                    .child(Self::tool_button(
                        "format",
                        IconName::WandSparkles,
                        "格式化",
                        cx,
                        Self::format_selection,
                    ))
                    .child(Self::tool_button(
                        "check",
                        IconName::CircleCheck,
                        "检查",
                        cx,
                        |_, _, cx| cx.emit(SqlEditorEvent::Check),
                    )),
            )
            .child(
                div()
                    .on_action(cx.listener(Self::toggle_comment))
                    .on_action(cx.listener(|_, _: &SaveSql, _, cx| cx.emit(SqlEditorEvent::Save)))
                    .on_action(cx.listener(|_, _: &RunStatement, _, cx| {
                        cx.emit(SqlEditorEvent::RunStatement)
                    }))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    // Leaves exactly EDITOR_GAP between the gutter and the text.
                    .pl(gutter.width + EDITOR_GAP - EDITOR_TEXT_INSET)
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.save_cursor(cx)),
                    )
                    .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                        this.schedule_scroll_save(cx);
                    }))
                    .child(Editor::new(&self.editor).bordered(false).size_full())
                    .child(gutter.render(self.editor.clone(), self.outline.clone(), {
                        let run = cx.listener(|_, _: &(), _, cx| {
                            cx.emit(SqlEditorEvent::RunGutterStatement)
                        });
                        move |window: &mut Window, cx: &mut App| run(&(), window, cx)
                    }))
                    .drag_over::<DraggedTable>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(Self::on_table_dropped))
                    .drag_over::<DraggedColumns>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drag_move(cx.listener(Self::on_columns_drag_move))
                    .on_drop(cx.listener(Self::on_columns_dropped)),
            )
            .children(self.column_drop_caret.as_ref().map(|caret| {
                deferred(
                    anchored()
                        .position(caret.origin)
                        .child(div().w(px(2.)).h(caret.height).bg(cx.theme().foreground)),
                )
                .with_priority(1)
            }))
            .children(self.drop_menu.as_ref().map(|drop| {
                deferred(
                    anchored()
                        .position(drop.position)
                        .snap_to_window_with_margin(px(8.))
                        .child(drop.menu.clone()),
                )
                .with_priority(1)
            }))
            .when(!self.variables.is_empty(), |this| {
                this.child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(border)
                        .children(self.variables.iter().enumerate().map(|(ix, var)| {
                            h_flex()
                                .items_stretch()
                                .w(px(VARIABLE_INPUT_WIDTH))
                                .border_1()
                                .border_color(border)
                                .rounded(radius)
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .px_2()
                                        .bg(label_bg)
                                        .border_r_1()
                                        .border_color(border)
                                        .text_xs()
                                        .text_color(muted)
                                        .child(selectable_text(
                                            ("sql-completion-name", ix),
                                            &var.name,
                                        )),
                                )
                                .child(
                                    Input::new(&var.input)
                                        .small()
                                        .cleanable(true)
                                        .bordered(false)
                                        .focus_bordered(false)
                                        .flex_1(),
                                )
                        })),
                )
            })
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(selectable_text("editor-status", &self.status).text_xs()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        append_edit, format_cursor_label, line_end, statement_range_for_cursor, toggle_comment_edit,
    };
    use crate::ui::statement_gutter::SqlOutline;

    #[test]
    fn cursor_label_reports_selection_size() {
        assert_eq!(format_cursor_label(18, 1, None), "18:1");
        assert_eq!(
            format_cursor_label(18, 1, Some("hello")),
            "18:1 (1 line, 5 characters)"
        );
        assert_eq!(
            format_cursor_label(18, 1, Some("a")),
            "18:1 (1 line, 1 character)"
        );
        assert_eq!(
            format_cursor_label(18, 1, Some("one\ntwo\nthree\nfour\nfive\nsix\nseven")),
            "18:1 (7 lines, 33 characters)"
        );
    }

    #[test]
    fn gutter_run_uses_the_statement_under_the_caret() {
        let text = "SELECT 1;\nSELECT * FROM docker;\nSELECT 3;";
        let outline = SqlOutline::new(text);
        let cursor = text.find("docker").unwrap() + 2;
        let range = statement_range_for_cursor(&outline, cursor).unwrap().0;
        assert_eq!(&text[range], "SELECT * FROM docker;");
    }

    fn toggle(text: &str, selection: std::ops::Range<usize>) -> (String, std::ops::Range<usize>) {
        let (range, replacement, selection) = toggle_comment_edit(text, selection);
        let mut out = text.to_string();
        out.replace_range(range, &replacement);
        (out, selection)
    }

    #[test]
    fn toggles_the_caret_line() {
        let text = "SELECT 1;\n  SELECT 2;\nSELECT 3;";
        let caret = text.find("2;").unwrap();
        let (commented, at) = toggle(text, caret..caret);
        assert_eq!(commented, "SELECT 1;\n  -- SELECT 2;\nSELECT 3;");
        assert_eq!(&commented[at.start..at.start + 2], "2;");
        let (back, at) = toggle(&commented, at);
        assert_eq!(back, text);
        assert_eq!(at, caret..caret);
        assert_eq!(toggle("--x", 3..3), ("x".to_string(), 1..1));
    }

    #[test]
    fn toggles_the_selected_lines_at_their_smallest_indent() {
        let text = "BEGIN;\n  DELETE FROM t\n\n    WHERE id = 1;\nCOMMIT;";
        let from = text.find("ELETE").unwrap();
        let to = text.find("COMMIT").unwrap();
        let (commented, selection) = toggle(text, from..to);
        assert_eq!(
            commented,
            "BEGIN;\n  -- DELETE FROM t\n\n  --   WHERE id = 1;\nCOMMIT;"
        );
        assert_eq!(
            &commented[selection.clone()],
            "  -- DELETE FROM t\n\n  --   WHERE id = 1;"
        );
        let (back, _) = toggle(&commented, selection);
        assert_eq!(back, text);
    }

    #[test]
    fn mixed_lines_get_commented() {
        let text = "-- note\nSELECT 1;";
        let (out, _) = toggle(text, 0..text.len());
        assert_eq!(out, "-- -- note\n-- SELECT 1;");
        assert_eq!(toggle("", 0..0).0, "-- ");
    }

    #[test]
    fn appends_as_a_separate_statement() {
        let sql = "SELECT * FROM t LIMIT 100;";
        assert_eq!(append_edit("", sql), (0..0, sql.to_string()));
        assert_eq!(append_edit(" \n ", sql), (0..3, sql.to_string()));
        assert_eq!(
            append_edit("SELECT 1;\n\n", sql),
            (9..11, format!("\n\n{sql}"))
        );
        assert_eq!(append_edit("SELECT 1", sql), (8..8, format!(";\n\n{sql}")));
        assert_eq!(
            append_edit("SELECT 1 -- one\n", sql),
            (15..16, format!("\n;\n\n{sql}"))
        );
        assert_eq!(
            append_edit("SELECT 1;\n-- note", sql),
            (17..17, format!("\n\n{sql}"))
        );
    }

    #[test]
    fn line_end_finds_line_and_blankness() {
        let text = "SELECT 1;\n\n  \nSELECT 2;";
        assert_eq!(line_end(text, 0), (9, false));
        assert_eq!(line_end(text, 1), (10, true));
        assert_eq!(line_end(text, 2), (13, true));
        assert_eq!(line_end(text, 3), (text.len(), false));
        assert_eq!(line_end(text, 99), (text.len(), false));
        assert_eq!(line_end("", 5), (0, true));
        assert_eq!(line_end("a\n", 7), (2, true));
    }
}
