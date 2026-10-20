use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable_panel,
    tooltip::Tooltip,
    v_flex, v_resizable, ActiveTheme as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::db::{self, TableColumn, TableKeyRow};
use crate::models::ConnectionConfig;
use crate::ui::resize_grip;
use crate::ui::result_panel::RELOAD_ICON;
use crate::ui::{check_icon, fk_icon, index_icon, key_icon, thin_icon, unique_icon};

/// Header fill: one step darker than the interface's main gray.
const BAND_BG: Hsla = hsla(0., 0., 0.92, 1.);

struct EditableColumn {
    name: Entity<InputState>,
    data_type: SharedString,
    primary_key: bool,
    unique: bool,
    indexed: bool,
    nullable: bool,
    default_value: Entity<InputState>,
    comment: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub struct TableStructure {
    config: ConnectionConfig,
    database: SharedString,
    table: SharedString,
    columns: Vec<EditableColumn>,
    keys: Vec<TableKeyRow>,
    loading: bool,
    error: Option<SharedString>,
    _load_task: Option<Task<()>>,
}

impl TableStructure {
    pub fn new(
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            config,
            database,
            table,
            columns: Vec::new(),
            keys: Vec::new(),
            loading: true,
            error: None,
            _load_task: None,
        };
        this.load(window, cx);
        this
    }

    pub fn matches(&self, source: &str, database: &str, table: &str) -> bool {
        self.config.name == source
            && self.database.as_ref() == database
            && self.table.as_ref() == table
    }

    pub fn table(&self) -> &SharedString {
        &self.table
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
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
                this.keys = keys;
                match result {
                    Ok(columns) => {
                        this.columns = columns
                            .into_iter()
                            .map(|column| this.editable_column(column, window, cx))
                            .collect();
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn editable_column(
        &self,
        column: TableColumn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> EditableColumn {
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
        let notify = |_: &mut TableStructure,
                      _: Entity<InputState>,
                      event: &InputEvent,
                      cx: &mut Context<TableStructure>| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        };
        let name_subscription = cx.subscribe(&name, notify);
        let comment_subscription = cx.subscribe(&comment, notify);
        let default_subscription = cx.subscribe(&default_value, notify);
        EditableColumn {
            name,
            data_type: column.data_type.into(),
            primary_key: column.primary_key,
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
}

impl Render for TableStructure {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let types = self.type_options();
        let rows = self.columns.iter().enumerate().map(|(ix, column)| {
            let panel = cx.entity().downgrade();
            h_flex()
                .items_center()
                .gap_3()
                .pr_4()
                .border_b_1()
                .border_color(theme.border)
                .bg(if ix % 2 == 1 {
                    theme.muted
                } else {
                    theme.background
                })
                .child({
                    let badge_color = theme.foreground;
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
                    match marker {
                        Some((icon, tip)) => div()
                            .id(("column-index", ix))
                            .w(px(36.))
                            .h(px(36.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(icon)
                            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                            .into_any_element(),
                        None => div().w(px(36.)).h(px(36.)).into_any_element(),
                    }
                })
                .child(Input::new(&column.name).small().w(px(240.)))
                .child(
                    Button::new(("column-type", ix))
                        .outline()
                        .small()
                        .w(px(220.))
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
                        .w(px(72.))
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
                .child(Input::new(&column.default_value).small().w(px(180.)))
                .child(Input::new(&column.comment).small().flex_1().min_w_0())
        });
        let key_rows = self.keys.iter().enumerate().map(|(ix, key)| {
            h_flex()
                .items_center()
                .gap_3()
                .pr_4()
                .h(px(32.))
                .border_b_1()
                .border_color(theme.border)
                .bg(if ix % 2 == 1 {
                    theme.muted
                } else {
                    theme.background
                })
                .text_sm()
                .child({
                    let badge_color = theme.foreground;
                    let (icon, tip) = match key.kind.as_str() {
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
                        .w(px(36.))
                        .flex()
                        .justify_end()
                        .child(icon)
                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                })
                .child(
                    div()
                        .w(px(240.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(key.name.clone()),
                )
                .child(div().w(px(110.)).child(key.kind.clone()))
                .child(
                    div()
                        .w(px(220.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(key.columns.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(muted)
                        .child(key.detail.clone()),
                )
        });
        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                h_flex()
                    .h(px(40.))
                    .px_2()
                    .py_1p5()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .child(div().text_base().child(format!("{} · 表结构", self.table)))
                    .child(div().flex_1())
                    .child(
                        h_flex().items_center().gap_1().child(
                            Button::new("table-structure-refresh")
                                .ghost()
                                .with_size(px(20.))
                                .p_0()
                                .icon(thin_icon(RELOAD_ICON, muted))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.load(window, cx);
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
                                            .child(div().w(px(36.)).h(px(36.)))
                                            .child(div().w(px(240.)).child("字段名"))
                                            .child(div().w(px(220.)).child("字段类型"))
                                            .child(div().w(px(72.)).child("非空"))
                                            .child(div().w(px(180.)).child("默认值"))
                                            .child(div().flex_1().child("字段注释说明")),
                                    )
                                    .child(
                                        v_flex()
                                            .id("table-structure-columns")
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .children(rows),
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
                                            h_flex().h(px(32.)).items_center().px_4().child(
                                                div().text_sm().child(format!(
                                                    "索引与约束 · {}",
                                                    self.keys.len()
                                                )),
                                            ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_3()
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
                                                .child(div().w(px(36.)).h(px(32.)))
                                                .child(
                                                    div()
                                                        .w(px(240.))
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .child("名称"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(110.))
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .child("类型"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(220.))
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .child("字段"),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .child("详情"),
                                                ),
                                        )
                                        .child(
                                            v_flex()
                                                .id("table-structure-keys")
                                                .flex_1()
                                                .min_h_0()
                                                .overflow_y_scroll()
                                                .children(key_rows),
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
                                                        .child("没有索引或约束"),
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
                        .child(error),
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
                            .child("没有字段"),
                    )
                },
            )
            // Bottom toolbar: fixed height, always pinned to the panel's
            // bottom edge by the flex_1 split area above it. Buttons go here.
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_none()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .when(self.loading, |this| {
                        this.child(div().text_sm().text_color(muted).child("正在读取字段结构…"))
                    }),
            )
    }
}
