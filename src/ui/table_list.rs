use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use std::ops::Range;

use crate::models::ConnectionConfig;
use crate::ui::{selectable_highlighted_text, selectable_text};

const TILE_WIDTH: Pixels = px(200.);

/// How the tables are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableView {
    /// Fixed-width tiles wrapping across the panel.
    Grid,
    /// One table per full-width row.
    List,
}

pub enum TableListEvent {
    Open(SharedString),
}

/// Tables of one database as a grid of tiles, shown in place of the SQL editor.
pub struct TableList {
    config: ConnectionConfig,
    source: SharedString,
    database: SharedString,
    tables: Vec<SharedString>,
    selected: Option<usize>,
    view: TableView,
    filter: Entity<InputState>,
    _filter_subscription: Subscription,
}

impl EventEmitter<TableListEvent> for TableList {}

impl TableList {
    pub fn new(
        config: ConnectionConfig,
        source: SharedString,
        database: SharedString,
        tables: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("过滤表名"));
        let subscription = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        filter.update(cx, |input, cx| input.focus(window, cx));
        Self {
            config,
            source,
            database,
            tables,
            selected: None,
            view: TableView::Grid,
            filter,
            _filter_subscription: subscription,
        }
    }

    pub fn source(&self) -> &SharedString {
        &self.source
    }

    /// Replaces the tables after a refresh, keeping the selection if that table still exists.
    pub fn set_tables(&mut self, tables: Vec<SharedString>, cx: &mut Context<Self>) {
        let selected = self.selected.and_then(|ix| self.tables.get(ix).cloned());
        self.selected = selected.and_then(|name| tables.iter().position(|t| *t == name));
        self.tables = tables;
        cx.notify();
    }

    pub fn database(&self) -> &SharedString {
        &self.database
    }

    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    /// Tables whose name contains the filter text (ignoring case), with the matched byte ranges.
    fn visible_tables(&self, cx: &App) -> Vec<(usize, Vec<Range<usize>>)> {
        let query = self.filter.read(cx).value().trim().to_string();
        self.tables
            .iter()
            .enumerate()
            .filter_map(|(ix, table)| {
                let ranges = match_ranges(table, &query);
                (query.is_empty() || !ranges.is_empty()).then_some((ix, ranges))
            })
            .collect()
    }

    fn on_table_click(&mut self, ix: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        if event.click_count() >= 2 {
            cx.emit(TableListEvent::Open(self.tables[ix].clone()));
        }
        cx.notify();
    }
}

/// A header toggle switching to `view`; highlighted while `view` is the current one.
fn view_button(view: TableView, current: TableView, cx: &mut Context<TableList>) -> Button {
    let (id, svg): (&str, &[u8]) = match view {
        TableView::Grid => (
            "table-view-grid",
            include_bytes!("../../assets/icons/layout-grid.svg"),
        ),
        TableView::List => (
            "table-view-list",
            include_bytes!("../../assets/icons/layout-list.svg"),
        ),
    };
    Button::new(id)
        .ghost()
        .small()
        .icon(Icon::default().data(svg))
        .selected(view == current)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.view = view;
            cx.notify();
        }))
}

/// Case-insensitive occurrences of `query` in `text` as byte ranges of `text`; adjacent ones merged.
pub(crate) fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    // Lowercasing may change byte lengths, so map each lowered byte back to its source char.
    let mut lowered = String::with_capacity(text.len());
    let mut origin = Vec::with_capacity(text.len());
    for (start, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            lowered.push(lower);
            origin.extend(std::iter::repeat_n(
                (start, start + ch.len_utf8()),
                lower.len_utf8(),
            ));
        }
    }

    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (at, _) in lowered.match_indices(&query) {
        let start = origin[at].0;
        let end = origin[at + query.len() - 1].1;
        match ranges.last_mut() {
            Some(last) if start <= last.end => last.end = last.end.max(end),
            _ => ranges.push(start..end),
        }
    }
    ranges
}

impl Render for TableList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, primary, accent, radius) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.accent,
            theme.radius,
        );
        let mono = theme.mono_font_family.clone();
        let visible = self.visible_tables(cx);
        let count = if visible.len() == self.tables.len() {
            format!("{} · {} 张表", self.source, self.tables.len())
        } else {
            format!(
                "{} · 显示 {} / {} 张表",
                self.source,
                visible.len(),
                self.tables.len()
            )
        };

        let header = h_flex()
            .pl_3()
            .pr_2()
            .pt_2()
            .pb_2()
            .gap_2()
            .child(
                selectable_text("table-list-database", &self.database)
                    .text_base()
                    .font_semibold(),
            )
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(muted)
                    .child(selectable_text("table-count", &count).text_sm()),
            )
            .child(view_button(TableView::Grid, self.view, cx))
            .child(view_button(TableView::List, self.view, cx));

        let filter_bar = div().px_3().pb_2().child(
            Input::new(&self.filter)
                .small()
                .cleanable(true)
                .prefix(Icon::new(IconName::Search).small().text_color(muted)),
        );

        let empty = if self.tables.is_empty() {
            Some(SharedString::from("该数据库下没有表"))
        } else if visible.is_empty() {
            let query = self.filter.read(cx).value();
            Some(format!("没有匹配「{}」的表", query.trim()).into())
        } else {
            None
        };

        let body =
            if let Some(message) = empty {
                div()
                    .p_4()
                    .text_sm()
                    .text_color(muted)
                    .child(selectable_text("table-list-message", &message).text_sm())
                    .into_any_element()
            } else {
                let view = self.view;
                let items =
                    visible.into_iter().map(|(ix, _ranges)| {
                        let table = &self.tables[ix];
                        let selected = self.selected == Some(ix);
                        let query = self.filter.read(cx).value().trim().to_lowercase();
                        h_flex()
                            .id(ix)
                            .gap_2()
                            .px_3()
                            .rounded(radius)
                            .map(|this| match view {
                                TableView::Grid => this
                                    .w(TILE_WIDTH)
                                    .py_2()
                                    .border_1()
                                    .border_color(if selected { primary } else { border }),
                                TableView::List => this.w_full().py_1(),
                            })
                            .when(selected, |this| this.bg(accent))
                            .hover(|this| this.bg(accent))
                            .cursor_pointer()
                            .text_sm()
                            .font_family(mono.clone())
                            .tooltip({
                                let table = table.clone();
                                move |window, cx| Tooltip::new(table.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Table).small().text_color(muted))
                            .child(div().flex_1().min_w_0().truncate().child(
                                selectable_highlighted_text(("table-name", ix), table, &query),
                            ))
                            .on_click(cx.listener(move |this, event, _, cx| {
                                this.on_table_click(ix, event, cx)
                            }))
                    });
                div()
                    .id("table-grid")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .child(match view {
                        TableView::Grid => h_flex().flex_wrap().gap_2().children(items),
                        TableView::List => v_flex().children(items),
                    })
                    .into_any_element()
            };

        // Framed by the workspace's tab card.
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(header)
            .child(filter_bar)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::match_ranges;

    #[test]
    fn matches_case_insensitively() {
        assert_eq!(match_ranges("UserLog_user", "user"), vec![0..4, 8..12]);
        assert!(match_ranges("orders", "user").is_empty());
        assert!(match_ranges("orders", "").is_empty());
    }

    #[test]
    fn maps_back_to_original_bytes() {
        // 'İ' lowercases to two chars; ranges must still index the original string.
        let text = "İx_用户表";
        let ranges = match_ranges(text, "用户");
        assert_eq!(&text[ranges[0].clone()], "用户");
        assert_eq!(&text[match_ranges(text, "x")[0].clone()], "x");
    }

    #[test]
    fn merges_adjacent_matches() {
        assert_eq!(match_ranges("aaaa", "aa"), vec![0..4]);
    }
}
