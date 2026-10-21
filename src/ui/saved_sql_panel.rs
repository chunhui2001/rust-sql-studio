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

use crate::store::{SavedSql, Store};
use crate::ui::dialog_center::DialogCentering;
use crate::ui::{dialog_title, one_line, selectable_text};

pub enum SavedSqlEvent {
    /// Add the SQL to the editor.
    Append(SharedString),
    /// The editor's SQL was saved under this name.
    Saved(SharedString),
}

struct Entry {
    id: i64,
    name: SharedString,
    sql: SharedString,
    /// Local time of the last save.
    updated_at: SharedString,
}

impl From<SavedSql> for Entry {
    fn from(saved: SavedSql) -> Self {
        Self {
            id: saved.id,
            name: saved.name.into(),
            sql: saved.sql.into(),
            updated_at: saved.updated_at.into(),
        }
    }
}

/// SQL saved by name from the editor (⌘S).
pub struct SavedSqlPanel {
    entries: Vec<Entry>,
    store: Option<Store>,
    error: Option<SharedString>,
    /// Offered again the next time the editor is saved.
    last_name: Option<SharedString>,
    _load_task: Option<Task<()>>,
    _name_subscription: Option<Subscription>,
}

impl EventEmitter<SavedSqlEvent> for SavedSqlPanel {}

impl SavedSqlPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = Store::default_location().ok();
        let mut this = Self {
            entries: Vec::new(),
            store: store.clone(),
            error: None,
            last_name: None,
            _load_task: None,
            _name_subscription: None,
        };
        if let Some(store) = store {
            let load = cx.background_spawn(async move { store.list_saved_sql().await });
            this._load_task = Some(cx.spawn(async move |this, cx| {
                let result = load.await;
                _ = this.update(cx, |this, cx| {
                    match result {
                        // Entries saved while loading stay on top.
                        Ok(saved) => {
                            let ids: Vec<_> = this.entries.iter().map(|e| e.id).collect();
                            this.entries.extend(
                                saved
                                    .into_iter()
                                    .map(Entry::from)
                                    .filter(|e| !ids.contains(&e.id)),
                            );
                        }
                        Err(error) => {
                            this.error = Some(format!("读取已保存的 SQL 失败：{error}").into())
                        }
                    }
                    cx.notify();
                });
            }));
        }
        this
    }

    /// Asks for a name and saves `sql` under it; a name already in use is overwritten.
    pub fn open_save_dialog(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如：清除用户银行卡")
                .default_value(self.last_name.clone().unwrap_or_default())
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let panel = cx.entity().downgrade();
        let save = {
            let (panel, input, sql) = (panel.clone(), input.clone(), sql.clone());
            move |window: &mut Window, cx: &mut App| {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    return;
                }
                _ = panel.update(cx, |this, cx| this.save(name, sql.clone(), cx));
                window.close_dialog(cx);
            }
        };
        self._name_subscription = Some(cx.subscribe_in(&input, window, {
            let save = save.clone();
            move |_, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    save(window, cx);
                }
            }
        }));

        let names: Vec<SharedString> = self.entries.iter().map(|e| e.name.clone()).collect();
        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let muted = cx.theme().muted_foreground;
            let warning = cx.theme().warning;
            let name = input.read(cx).value().trim().to_string();
            let overwrites = names.iter().any(|n| n.as_ref() == name);
            let save = save.clone();
            dialog
                .pt_0()
                .overflow_hidden()
                .title(centering.title(dialog_title("保存 SQL", cx)))
                .w(px(480.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            div()
                                .max_h(px(96.))
                                .overflow_hidden()
                                .text_xs()
                                .text_color(muted)
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(selectable_text("save-sql-preview", &sql).text_xs()),
                        )
                        .child(Input::new(&input).cleanable(true))
                        .when(overwrites, |this| {
                            this.child(
                                div().text_xs().text_color(warning).child(
                                    selectable_text(
                                        "save-sql-overwrite",
                                        "已有同名的 SQL，保存后将覆盖它",
                                    )
                                    .text_xs(),
                                ),
                            )
                        }),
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

    fn save(&mut self, name: String, sql: String, cx: &mut Context<Self>) {
        self.last_name = Some(name.clone().into());
        let Some(store) = self.store.clone() else {
            self.error = Some("无法保存：没有可用的数据目录".into());
            cx.notify();
            return;
        };
        let save = cx.background_spawn(async move { store.save_sql(&name, &sql).await });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            _ = this.update(cx, |this, cx| {
                match result {
                    Ok(saved) => {
                        let entry = Entry::from(saved);
                        this.entries.retain(|e| e.id != entry.id);
                        let name = entry.name.clone();
                        this.entries.insert(0, entry);
                        this.error = None;
                        cx.emit(SavedSqlEvent::Saved(name));
                    }
                    Err(error) => this.error = Some(format!("保存 SQL 失败：{error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, id: i64, cx: &mut Context<Self>) {
        self.entries.retain(|e| e.id != id);
        cx.notify();
        let Some(store) = self.store.clone() else {
            return;
        };
        let delete = cx.background_spawn(async move { store.delete_saved_sql(id).await });
        cx.spawn(async move |this, cx| {
            if let Err(error) = delete.await {
                _ = this.update(cx, |this, cx| {
                    this.error = Some(format!("删除已保存的 SQL 失败：{error}").into());
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for SavedSqlPanel {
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
                .child(selectable_text("saved-sql-error", &error).text_xs())
        });
        if self.entries.is_empty() {
            return v_flex()
                .flex_1()
                .children(error)
                .child(
                    div().p_3().text_sm().text_color(muted).child(
                        selectable_text(
                            "saved-sql-empty",
                            "在 SQL 编辑区按 ⌘S 可命名保存当前内容，保存后显示在这里，双击可追加到编辑器",
                        )
                        .text_sm(),
                    ),
                )
                .into_any_element();
        }

        let panel = cx.entity().downgrade();
        let rows = self.entries.iter().enumerate().map(|(ix, entry)| {
            let (id, sql) = (entry.id, entry.sql.clone());
            let panel = panel.clone();
            h_flex()
                .id(("saved-sql", ix))
                .group("saved-sql-row")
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
                            cx.emit(SavedSqlEvent::Append(sql.clone()));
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
                                .child(
                                    div().flex_none().max_w(relative(0.5)).truncate().child(
                                        selectable_text(("saved-sql-name", ix), &entry.name)
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(foreground),
                                    ),
                                )
                                .child(
                                    div().flex_1().min_w_0().truncate().child(
                                        selectable_text(
                                            ("saved-sql-sql", ix),
                                            &one_line(&entry.sql),
                                        )
                                        .text_sm()
                                        .font_family(mono.clone())
                                        .text_color(muted),
                                    ),
                                ),
                        )
                        .child(div().text_xs().text_color(muted).child(selectable_text(
                            ("saved-sql-date", ix),
                            &format!("保存于 {}", entry.updated_at),
                        ))),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .invisible()
                        .group_hover("saved-sql-row", |s| s.visible())
                        .child(
                            Button::new(("delete-saved-sql", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Trash))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete(id, cx);
                                })),
                        ),
                )
                .context_menu(move |menu, _, _| {
                    let (copy, panel) = (sql.clone(), panel.clone());
                    menu.item(
                        PopupMenuItem::new("复制 SQL")
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                            }),
                    )
                    .item(
                        PopupMenuItem::new("删除").icon(IconName::Trash).on_click(
                            move |_, _, cx| {
                                _ = panel.update(cx, |this, cx| this.delete(id, cx));
                            },
                        ),
                    )
                })
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .children(error)
            .child(
                v_flex()
                    .id("saved-sql-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1()
                    .children(rows),
            )
            .into_any_element()
    }
}
