use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::models::ConnectionConfig;
use crate::sql::Dialect;
use crate::store::{HISTORY_LIMIT, HistoryRecord, Store};
use crate::ui::dialog_center::DialogCentering;
use crate::ui::{brand, dialog_title, one_line, selectable_text};

#[derive(Clone)]
pub enum HistoryEvent {
    /// Add the SQL to the editor.
    Append(SharedString),
    /// Run the SQL again on the connection and database it last ran on.
    Run {
        sql: SharedString,
        connection: SharedString,
        database: SharedString,
    },
}

/// Same SQL against the same connection and database is one entry.
type EntryKey = (SharedString, SharedString, SharedString);

struct Entry {
    /// Row id in the local store, once saved.
    id: Option<i64>,
    sql: SharedString,
    connection: SharedString,
    kind: Dialect,
    database: SharedString,
    remark: Option<SharedString>,
    run_count: i64,
    /// Local time of the last run; empty until the store has answered.
    executed_at: SharedString,
}

impl Entry {
    fn key(&self) -> EntryKey {
        (
            self.sql.clone(),
            self.connection.clone(),
            self.database.clone(),
        )
    }

    fn update_from(&mut self, record: HistoryRecord) {
        self.id = Some(record.id);
        self.remark = record.remark.map(Into::into);
        self.run_count = record.run_count;
        self.executed_at = record.executed_at.into();
    }
}

impl From<HistoryRecord> for Entry {
    fn from(record: HistoryRecord) -> Self {
        Self {
            id: Some(record.id),
            sql: record.sql.into(),
            connection: record.connection_name.into(),
            kind: record.kind,
            database: record.database.into(),
            remark: record.remark.map(Into::into),
            run_count: record.run_count,
            executed_at: record.executed_at.into(),
        }
    }
}

/// Executed SQL with the connection and database it ran against, saved in the local store.
/// Shown as a tab of the result panel; clicking an entry loads it back into the editor.
pub struct HistoryPanel {
    entries: Vec<Entry>,
    store: Option<Store>,
    error: Option<SharedString>,
    _load_task: Option<Task<()>>,
    _remark_subscription: Option<Subscription>,
}

impl EventEmitter<HistoryEvent> for HistoryPanel {}

impl HistoryPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = Store::default_location().ok();
        let mut this = Self {
            entries: Vec::new(),
            store: store.clone(),
            error: None,
            _load_task: None,
            _remark_subscription: None,
        };
        if let Some(store) = store {
            let load = cx.background_spawn(async move { store.list_history(HISTORY_LIMIT).await });
            this._load_task = Some(cx.spawn(async move |this, cx| {
                let result = load.await;
                _ = this.update(cx, |this, cx| {
                    match result {
                        // Runs recorded while loading stay on top.
                        Ok(records) => {
                            let keys: Vec<_> = this.entries.iter().map(Entry::key).collect();
                            this.entries.extend(
                                records
                                    .into_iter()
                                    .map(Entry::from)
                                    .filter(|entry| !keys.contains(&entry.key())),
                            );
                        }
                        Err(error) => {
                            this.error = Some(format!("读取 SQL 历史失败：{error}").into())
                        }
                    }
                    cx.notify();
                });
            }));
        }
        this
    }

    /// Records a run of `sql` against `database` of `config`.
    pub fn push(
        &mut self,
        sql: impl Into<SharedString>,
        config: &ConnectionConfig,
        database: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let sql: SharedString = sql.into().trim().to_string().into();
        if sql.is_empty() {
            return;
        }
        let key: EntryKey = (sql.clone(), config.name.clone().into(), database.into());
        let entry = match self.entries.iter().position(|e| e.key() == key) {
            Some(ix) => {
                let mut entry = self.entries.remove(ix);
                entry.run_count += 1;
                entry.executed_at = SharedString::default();
                entry
            }
            None => Entry {
                id: None,
                sql: key.0.clone(),
                connection: key.1.clone(),
                kind: config.kind,
                database: key.2.clone(),
                remark: None,
                run_count: 1,
                executed_at: SharedString::default(),
            },
        };
        self.entries.insert(0, entry);
        cx.notify();

        let Some(store) = self.store.clone() else {
            return;
        };
        let kind = config.kind;
        let saved = key.clone();
        let record = cx.background_spawn(async move {
            store
                .record_history(&saved.0, &saved.1, kind, &saved.2)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = record.await;
            _ = this.update(cx, |this, cx| {
                match result {
                    Ok(record) => {
                        if let Some(entry) = this.entries.iter_mut().find(|e| e.key() == key) {
                            entry.update_from(record);
                        }
                    }
                    Err(error) => this.error = Some(format!("保存 SQL 历史失败：{error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a store write in the background, showing a failure above the list.
    fn persist(
        &self,
        action: &'static str,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_spawn(work);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                _ = this.update(cx, |this, cx| {
                    this.error = Some(format!("{action}失败：{error}").into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_remark(&mut self, key: &EntryKey, remark: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.iter_mut().find(|e| &e.key() == key) else {
            return;
        };
        let remark = remark.trim().to_string();
        entry.remark = (!remark.is_empty()).then(|| remark.clone().into());
        if let (Some(store), Some(id)) = (self.store.clone(), entry.id) {
            self.persist(
                "保存备注",
                async move { store.set_history_remark(id, &remark).await },
                cx,
            );
        }
        cx.notify();
    }

    fn delete(&mut self, key: &EntryKey, cx: &mut Context<Self>) {
        let Some(ix) = self.entries.iter().position(|e| &e.key() == key) else {
            return;
        };
        let entry = self.entries.remove(ix);
        if let (Some(store), Some(id)) = (self.store.clone(), entry.id) {
            self.persist(
                "删除历史记录",
                async move { store.delete_history(id).await },
                cx,
            );
        }
        cx.notify();
    }

    fn open_remark_dialog(&mut self, key: EntryKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.iter().find(|e| e.key() == key) else {
            return;
        };
        let current = entry.remark.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如：每日订单对账")
                .default_value(current)
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let panel = cx.entity().downgrade();
        let save = {
            let (panel, input, key) = (panel.clone(), input.clone(), key.clone());
            move |window: &mut Window, cx: &mut App| {
                let remark = input.read(cx).value().to_string();
                _ = panel.update(cx, |this, cx| this.set_remark(&key, &remark, cx));
                window.close_dialog(cx);
            }
        };
        self._remark_subscription = Some(cx.subscribe_in(&input, window, {
            let save = save.clone();
            move |_, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    save(window, cx);
                }
            }
        }));

        let sql = entry.sql.clone();
        let target = target_label(&entry.connection, &entry.database);
        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let muted = cx.theme().muted_foreground;
            let save = save.clone();
            dialog
                .pt_0()
                .overflow_hidden()
                .title(centering.title(dialog_title("编辑备注", cx)))
                .w(px(480.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            v_flex()
                                .gap_1()
                                .text_xs()
                                .text_color(muted)
                                .child(selectable_text("remark-target", &target).text_xs())
                                .child(
                                    div()
                                        .max_h(px(72.))
                                        .overflow_hidden()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(selectable_text("remark-sql", &sql).text_xs()),
                                ),
                        )
                        .child(Input::new(&input).cleanable(true)),
                )
                .footer(
                    h_flex()
                        .relative()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(centering.footer_probe())
                        .child(
                            Button::new("cancel")
                                .outline()
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("save")
                                .primary()
                                .label("保存")
                                .on_click(move |_, window, cx| save(window, cx)),
                        ),
                )
        });
    }
}

fn target_label(connection: &str, database: &str) -> String {
    if database.is_empty() {
        connection.to_string()
    } else {
        format!("{connection} / {database}")
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, foreground, danger) = (
            theme.muted_foreground,
            theme.list_hover,
            theme.foreground,
            theme.danger,
        );
        let mono = theme.mono_font_family.clone();

        let error = self.error.clone().map(|error| {
            div()
                .px_3()
                .py_1()
                .text_color(danger)
                .child(selectable_text("history-error", &error).text_xs())
        });
        if self.entries.is_empty() {
            return v_flex()
                .flex_1()
                .children(error)
                .child(
                    div().p_3().text_sm().text_color(muted).child(
                        selectable_text(
                            "history-empty",
                            "执行过的 SQL 会显示在这里，双击可追加到编辑器，右键可复制或执行",
                        )
                        .text_sm(),
                    ),
                )
                .into_any_element();
        }

        let rows = self.entries.iter().enumerate().map(|(ix, entry)| {
            let key = entry.key();
            let has_remark = entry.remark.is_some();
            let mut meta = target_label(&entry.connection, &entry.database);
            meta.push_str(" · ");
            meta.push_str(if entry.executed_at.is_empty() {
                "刚刚"
            } else {
                &entry.executed_at
            });
            if entry.run_count > 1 {
                meta.push_str(&format!(" · 执行 {} 次", entry.run_count));
            }
            let sql = entry.sql.clone();
            let run = HistoryEvent::Run {
                sql: entry.sql.clone(),
                connection: entry.connection.clone(),
                database: entry.database.clone(),
            };
            let (edit_key, delete_key) = (key.clone(), key);
            let panel = cx.entity().downgrade();

            h_flex()
                .id(ix)
                .group("history-row")
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .on_click(cx.listener({
                    let sql = sql.clone();
                    move |_, event: &ClickEvent, _, cx| {
                        if event.click_count() >= 2 {
                            cx.emit(HistoryEvent::Append(sql.clone()));
                        }
                    }
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .when_some(entry.remark.clone(), |this, remark| {
                                    this.child(
                                        div().flex_none().max_w(relative(0.5)).truncate().child(
                                            selectable_text(("history-remark", ix), &remark)
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(foreground),
                                        ),
                                    )
                                })
                                .child(
                                    div().flex_1().min_w_0().truncate().child(
                                        selectable_text(("history-sql", ix), &one_line(&entry.sql))
                                            .text_sm()
                                            .font_family(mono.clone())
                                            .text_color(if has_remark {
                                                muted
                                            } else {
                                                foreground
                                            }),
                                    ),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .text_xs()
                                .text_color(muted)
                                .child(brand::logo(entry.kind).size(px(12.)))
                                .child(
                                    div()
                                        .truncate()
                                        .child(selectable_text(("history-meta", ix), &meta)),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .invisible()
                        .group_hover("history-row", |s| s.visible())
                        .child(
                            Button::new(("edit-remark", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Pencil))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_remark_dialog(edit_key.clone(), window, cx);
                                })),
                        )
                        .child(
                            Button::new(("delete-history", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Trash))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete(&delete_key, cx);
                                })),
                        ),
                )
                .context_menu(move |menu, _, _| {
                    let (copy, panel) = (sql.clone(), panel.clone());
                    let run = run.clone();
                    menu.item(
                        PopupMenuItem::new("复制 SQL")
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                            }),
                    )
                    .item(
                        PopupMenuItem::new("执行 SQL")
                            .icon(IconName::Play)
                            .on_click(move |_, _, cx| {
                                _ = panel.update(cx, |_, cx| cx.emit(run.clone()));
                            }),
                    )
                })
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .children(error)
            .child(
                v_flex()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1()
                    .children(rows),
            )
            .into_any_element()
    }
}
