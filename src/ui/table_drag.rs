use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;

use crate::models::ConnectionConfig;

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
            .child(self.table.clone())
    }
}

/// Invisible drag preview for column names (drop caret is the only cue).
pub struct ColumnsDragPreview;

impl Render for ColumnsDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
