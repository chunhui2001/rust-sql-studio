use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::db::{self, TableColumn};
use crate::models::ConnectionConfig;
use crate::ui::result_panel::RELOAD_ICON;
use crate::ui::{maximize_icon, minimize_icon, thin_icon};

struct EditableColumn {
    name: Entity<InputState>,
    data_type: SharedString,
    comment: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub enum TableStructureEvent {
    ToggleFullscreen,
}

pub struct TableStructure {
    config: ConnectionConfig,
    database: SharedString,
    table: SharedString,
    columns: Vec<EditableColumn>,
    loading: bool,
    error: Option<SharedString>,
    fullscreen: bool,
    _load_task: Option<Task<()>>,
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
        let mut this = Self {
            config,
            database,
            table,
            columns: Vec::new(),
            loading: true,
            error: None,
            fullscreen: false,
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

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn exit_fullscreen(&mut self, cx: &mut Context<Self>) {
        if self.fullscreen {
            self.fullscreen = false;
            cx.emit(TableStructureEvent::ToggleFullscreen);
            cx.notify();
        }
    }

    fn toggle_fullscreen(&mut self, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
        cx.emit(TableStructureEvent::ToggleFullscreen);
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let config = self.config.clone();
        let database = self.database.to_string();
        let table = self.table.to_string();
        let load = cx.background_spawn(db::table_columns(config, database.clone(), table.clone()));
        self._load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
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
        EditableColumn {
            name,
            data_type: column.data_type.into(),
            comment,
            _subscriptions: vec![name_subscription, comment_subscription],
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
        let fullscreen = self.fullscreen;
        let types = self.type_options();
        let rows = self.columns.iter().enumerate().map(|(ix, column)| {
            let panel = cx.entity().downgrade();
            h_flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .child(Input::new(&column.name).small().w(px(240.)))
                .child(
                    Button::new(("column-type", ix))
                        .outline()
                        .small()
                        .w(px(220.))
                        .justify_between()
                        .label(column.data_type.clone())
                        .icon(Icon::new(IconName::ChevronDown))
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
                .child(Input::new(&column.comment).small().flex_1().min_w_0())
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
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("table-structure-refresh")
                                    .ghost()
                                    .with_size(px(20.))
                                    .p_0()
                                    .icon(thin_icon(RELOAD_ICON, muted))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("table-structure-fullscreen")
                                    .ghost()
                                    .with_size(px(22.))
                                    .p_0()
                                    .icon(if fullscreen {
                                        minimize_icon(muted)
                                    } else {
                                        maximize_icon(muted)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_fullscreen(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .text_sm()
                    .text_color(muted)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().w(px(240.)).child("字段名"))
                    .child(div().w(px(220.)).child("字段类型"))
                    .child(div().flex_1().child("字段注释说明")),
            )
            .child(
                v_flex()
                    .id("table-structure-columns")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .when(self.loading, |this| {
                this.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .text_color(muted)
                        .child("正在读取字段结构…"),
                )
            })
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
    }
}
