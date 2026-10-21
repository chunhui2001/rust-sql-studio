use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;

use crate::models::ConnectionConfig;
use crate::ui::{grip_icon, selectable_text};

/// A table being dragged from the data source tree onto the SQL editor.
#[derive(Clone)]
pub struct DraggedTable {
    pub config: ConnectionConfig,
    pub database: SharedString,
    pub table: SharedString,
}

impl DraggedTable {
    pub fn preview(
        &self,
        _: Point<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Entity<TableDragPreview> {
        let table = self.table.clone();
        cx.new(|_| TableDragPreview { table })
    }
}

/// Selected column names dragged from the object tree onto the SQL editor.
#[derive(Clone)]
pub struct DraggedColumns {
    pub names: Vec<SharedString>,
}

impl DraggedColumns {
    /// No follow-cursor chip; the editor drop caret shows the insert point.
    pub fn preview(
        &self,
        _: Point<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Entity<ColumnsDragPreview> {
        cx.new(|_| ColumnsDragPreview)
    }
}

/// The chip that follows the cursor while dragging.
pub struct TableDragPreview {
    table: SharedString,
}

impl Render for TableDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_sm()
            .text_color(theme.popover_foreground)
            .child(
                Icon::new(IconName::Table)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .child(selectable_text("drag-table-preview-name", &self.table).text_sm())
    }
}

/// A row of a table-structure table being dragged by its grip handle to a
/// new position. `keys` tells the index/constraint table's rows apart from
/// the fields table's, so a drop only lands in its own table.
#[derive(Clone)]
pub struct DraggedStructureRow {
    pub keys: bool,
    pub row: usize,
    pub label: SharedString,
}

impl DraggedStructureRow {
    pub fn preview(
        &self,
        _: Point<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Entity<StructureRowDragPreview> {
        let label = self.label.clone();
        cx.new(|_| StructureRowDragPreview { label })
    }
}

/// The chip that follows the cursor while reordering a structure row.
pub struct StructureRowDragPreview {
    label: SharedString,
}

impl Render for StructureRowDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_sm()
            .text_color(theme.popover_foreground)
            .child(grip_icon(theme.muted_foreground).with_size(px(12.)))
            .child(selectable_text("drag-structure-preview-label", &self.label).text_sm())
    }
}

/// Invisible drag preview for column names (drop caret is the only cue).
pub struct ColumnsDragPreview;

impl Render for ColumnsDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
