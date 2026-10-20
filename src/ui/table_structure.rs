use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    combobox::{Combobox, ComboboxEvent, ComboboxState},
    h_flex,
    input::{Input, InputEvent, InputState},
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
use crate::ui::result_panel::RELOAD_ICON;
use crate::ui::{
    check_icon, delete_icon, fk_icon, index_icon, key_icon, plus_icon, star_icon, thin_icon,
    unique_icon,
};

/// Header fill: one step darker than the interface's main gray.
const BAND_BG: Hsla = hsla(0., 0., 0.92, 1.);

struct EditableColumn {
    is_new: bool,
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
    source: TableKeyRow,
    editable: Option<EditableIndex>,
    primary_auto_increment: bool,
}

pub struct TableStructure {
    config: ConnectionConfig,
    database: SharedString,
    table: SharedString,
    columns: Vec<EditableColumn>,
    keys: Vec<KeyRow>,
    columns_scroll: ScrollHandle,
    keys_scroll: ScrollHandle,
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
            columns_scroll: ScrollHandle::new(),
            keys_scroll: ScrollHandle::new(),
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
        self.columns
            .push(self.editable_column(column, true, window, cx));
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
                match result {
                    Ok(columns) => {
                        this.keys = keys
                            .into_iter()
                            .map(|key| this.key_row(key, &columns, false, window, cx))
                            .collect();
                        this.columns = columns
                            .into_iter()
                            .map(|column| this.editable_column(column, false, window, cx))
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

    fn editable_column(
        &self,
        column: TableColumn,
        is_new: bool,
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
        let name_subscription =
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_index_columns(window, cx);
                    cx.notify();
                }
            });
        let comment_subscription = cx.subscribe(&comment, notify);
        let default_subscription = cx.subscribe(&default_value, notify);
        EditableColumn {
            is_new,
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
            let name_subscription = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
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

impl Render for TableStructure {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let types = self.type_options();
        let algorithms = self.index_algorithm_options();
        let rows = self.columns.iter().enumerate().map(|(ix, column)| {
            let panel = cx.entity().downgrade();
            h_flex()
                .h(px(32.))
                .items_center()
                .gap_3()
                .pl_3()
                .pr_4()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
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
                            .flex_none()
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(icon)
                            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                            .into_any_element(),
                        None => div().w(px(36.)).flex_none().h(px(32.)).into_any_element(),
                    }
                })
                .child(Input::new(&column.name).small().w(px(240.)).flex_none())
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
                .child(div().flex_1().min_w_0())
                .child(
                    Button::new(("delete-column", ix))
                        .ghost()
                        .with_size(px(24.))
                        .p_0()
                        .icon(delete_icon(muted))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.columns.get(ix).is_some_and(|column| column.is_new) {
                                this.columns.remove(ix);
                                this.refresh_index_columns(window, cx);
                                cx.notify();
                            }
                        })),
                )
        });
        let key_rows = self.keys.iter().enumerate().map(|(ix, key)| {
            let kind = key
                .editable
                .as_ref()
                .map_or(key.source.kind.as_ref(), |editable| editable.kind.as_ref());
            h_flex()
                .items_center()
                .gap_3()
                .pl_3()
                .pr_4()
                .h(px(32.))
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child({
                    let badge_color = theme.foreground;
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
                        .w(px(36.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .child(icon)
                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                })
                .child(if let Some(editable) = &key.editable {
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(Input::new(&editable.name).small().w(px(240.)))
                        .flex_none()
                        .into_any_element()
                } else {
                    div()
                        .w(px(240.))
                        .flex_none()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(key.source.name.clone())
                        .into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    let panel = cx.entity().downgrade();
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Button::new(("index-type", ix))
                                .outline()
                                .small()
                                .w(px(110.))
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
                        .w(px(110.))
                        .child(key.source.kind.clone())
                        .into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    let panel = cx.entity().downgrade();
                    div()
                        .w(px(100.))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Button::new(("index-algorithm", ix))
                                .outline()
                                .small()
                                .w(px(100.))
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
                    div().w(px(100.)).flex_none().into_any_element()
                })
                .child(if let Some(editable) = &key.editable {
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(
                            Combobox::new(&editable.columns)
                                .small()
                                .h(px(24.))
                                .w(px(220.))
                                .relative()
                                .top(px(4.))
                                .placeholder("选择字段")
                                .search_placeholder("搜索字段")
                                .menu_max_h(px(240.)),
                        )
                        .into_any_element()
                } else {
                    div()
                        .w(px(220.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(key.source.columns.clone())
                        .into_any_element()
                })
                .child(if kind == "主键索引" {
                    let panel = cx.entity().downgrade();
                    div()
                        .w(px(100.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Checkbox::new(("index-auto-increment", ix))
                                .checked(key.primary_auto_increment)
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
                        .child(div().text_sm().child(if key.primary_auto_increment {
                            "主键自增"
                        } else {
                            "非自增"
                        }))
                        .into_any_element()
                } else {
                    div().w(px(100.)).flex_none().into_any_element()
                })
                .child(div().flex_1().min_w_0())
                .child(
                    Button::new(("delete-index", ix))
                        .ghost()
                        .with_size(px(24.))
                        .p_0()
                        .icon(delete_icon(muted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.keys.get(ix).is_some_and(|key| key.is_new) {
                                this.keys.remove(ix);
                                cx.notify();
                            }
                        })),
                )
        });
        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .items_center()
                    .child(star_icon(muted).with_size(px(16.)))
                    .child(div().text_base().child(format!("{} · 表结构", self.table)))
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("add-table-column")
                                    .ghost()
                                    .with_size(px(24.))
                                    .p_0()
                                    .disabled(self.loading)
                                    .icon(plus_icon(muted))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_column(window, cx);
                                    })),
                            )
                            .child(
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
                                            .child(div().w(px(36.)).flex_none().h(px(32.)))
                                            .child(
                                                div()
                                                    .w(px(240.))
                                                    .flex_none()
                                                    .pl_2()
                                                    .child("字段名"),
                                            )
                                            .child(div().w(px(220.)).pl_2().child("字段类型"))
                                            .child(div().w(px(72.)).pl_2().child("非空"))
                                            .child(div().w(px(180.)).pl_2().child("默认值"))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .pl_2()
                                                    .child("字段注释说明"),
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
                                            h_flex()
                                                .h(px(32.))
                                                .items_center()
                                                .px_4()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(star_icon(muted).with_size(px(16.)))
                                                        .child(div().text_sm().child(format!(
                                                            "索引与约束 · {}",
                                                            self.keys.len()
                                                        )))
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
                                                .child(div().w(px(36.)).flex_none().h(px(32.)))
                                                .child(
                                                    div()
                                                        .w(px(240.))
                                                        .flex_none()
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .pl_2()
                                                        .child("名称"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(110.))
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .pl_2()
                                                        .child("类型"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(100.))
                                                        .flex_none()
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .pl_2()
                                                        .child("索引算法"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(220.))
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .pl_2()
                                                        .child("字段"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(100.))
                                                        .flex_none()
                                                        .h(px(32.))
                                                        .flex()
                                                        .items_center()
                                                        .pl_2(),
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
