use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IndexPath, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    combobox::{Combobox, ComboboxState},
    form::{field, v_form},
    h_flex,
    input::{Input, InputEvent, InputState},
    searchable_list::SearchableVec,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

use crate::db;
use crate::models::{ConnectionConfig, ConnectionTarget};
use crate::sql::Dialect;
use crate::ui::dialog_center::DialogCentering;
use crate::ui::{copy_icon, dialog_title, selectable_text};

enum Feedback {
    Error(SharedString),
    Success(SharedString),
}

/// Form for a new database connection, shown inside a dialog.
pub struct ConnectionForm {
    kind: Dialect,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    /// Save the password with the connection.
    save_password: bool,
    databases: Entity<ComboboxState<SearchableVec<SharedString>>>,
    path: Entity<InputState>,
    feedback: Option<Feedback>,
    /// When true, show the full success/error message under the status tag.
    feedback_expanded: bool,
    test_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ConnectionForm {
    /// Builds the form, prefilled from `config` when reconnecting.
    fn new(
        kind: Dialect,
        config: Option<&ConnectionConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = config.map_or(kind, |c| c.kind);
        let default_port = kind
            .default_port()
            .map(|p| p.to_string())
            .unwrap_or_default();
        let (mut host, mut port, mut user, mut password, mut path) = (
            "localhost".to_string(),
            default_port,
            String::new(),
            String::new(),
            String::new(),
        );
        let mut selected = Vec::new();
        let mut save_password = true;
        match config.map(|c| &c.target) {
            Some(ConnectionTarget::Server {
                host: h,
                port: p,
                user: u,
                password: pw,
                save_password: save,
                databases,
            }) => {
                (host, port, user, password) = (h.clone(), p.to_string(), u.clone(), pw.clone());
                save_password = *save;
                selected = databases.iter().cloned().map(SharedString::from).collect();
            }
            Some(ConnectionTarget::File { path: p }) => path = p.clone(),
            None => {}
        }

        let mut input = |placeholder: &str, value: &str, masked: bool| {
            let (placeholder, value) = (placeholder.to_string(), value.to_string());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
                    .masked(masked)
            })
        };
        let (name, host, port, user, password, path) = (
            input("例如：本地开发库", config.map_or("", |c| &c.name), false),
            input("localhost", &host, false),
            input("端口", &port, false),
            input("root", &user, false),
            input("密码", &password, true),
            input("/path/to/database.db", &path, false),
        );
        let select_on_focus = [&name, &host, &port, &user, &password, &path].map(|input| {
            cx.subscribe_in(input, window, |_, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Focus) {
                    input.update(cx, |input, cx| input.select_all(window, cx));
                }
            })
        });
        // Until the list is loaded, offer the saved selection so it stays visible.
        let databases = cx.new(|cx| {
            let indices = (0..selected.len()).map(IndexPath::new).collect();
            ComboboxState::new(SearchableVec::new(selected), indices, window, cx)
                .multiple(true)
                .searchable(true)
        });

        Self {
            kind,
            name,
            host,
            port,
            user,
            password,
            save_password,
            databases,
            path,
            feedback: None,
            feedback_expanded: false,
            test_task: None,
            _subscriptions: select_on_focus.into(),
        }
    }

    fn set_feedback(&mut self, feedback: Feedback, expand: bool, cx: &mut Context<Self>) {
        self.feedback = Some(feedback);
        self.feedback_expanded = expand;
        cx.notify();
    }

    /// Opens an empty form in a dialog; `on_save` receives the validated config.
    pub fn open(
        kind: Dialect,
        window: &mut Window,
        cx: &mut App,
        on_save: impl Fn(ConnectionConfig, &mut Window, &mut App) + 'static,
    ) {
        let form = cx.new(|cx| Self::new(kind, None, window, cx));
        form.update(cx, |form, cx| {
            form.name.update(cx, |s, cx| s.focus(window, cx))
        });
        Self::show(form, "新建数据库连接", "保存", window, cx, on_save);
    }

    /// Opens the form prefilled with `config`; with `test_now` it also connects right away
    /// to load the database list, otherwise it focuses the password.
    pub fn open_edit(
        config: &ConnectionConfig,
        test_now: bool,
        window: &mut Window,
        cx: &mut App,
        on_save: impl Fn(ConnectionConfig, &mut Window, &mut App) + 'static,
    ) {
        let form = cx.new(|cx| Self::new(config.kind, Some(config), window, cx));
        form.update(cx, |form, cx| {
            if test_now {
                // Show Info label but keep the detail row collapsed.
                form.test_connection(false, window, cx);
            } else {
                form.password.update(cx, |s, cx| s.focus(window, cx));
            }
        });
        Self::show(form, "编辑连接", "确认", window, cx, on_save);
    }

    fn show(
        form: Entity<Self>,
        title: &'static str,
        save_label: &'static str,
        window: &mut Window,
        cx: &mut App,
        on_save: impl Fn(ConnectionConfig, &mut Window, &mut App) + 'static,
    ) {
        let on_save = Rc::new(on_save);
        let centering = DialogCentering::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            let (form, on_save) = (form.clone(), on_save.clone());
            let form_state = form.read(cx);
            let testing = form_state.test_task.is_some();
            let expanded = form_state.feedback_expanded;
            let feedback = form_state.feedback.as_ref().map(|feedback| match feedback {
                Feedback::Error(msg) => (msg.clone(), cx.theme().danger, false),
                Feedback::Success(msg) => (msg.clone(), cx.theme().success, true),
            });
            let test_form = form.clone();
            let tag_form = form.clone();
            let save_form = form.clone();
            dialog
                .pt_0()
                // No overflow_hidden: absolute detail hangs below the footer out of flow.
                .title(centering.title(dialog_title(title, cx)))
                .w(px(480.))
                .margin_top(centering.margin_top(window))
                .opacity(centering.reveal_opacity())
                .child(form.clone())
                .footer(
                    v_flex()
                        .relative()
                        .w_full()
                        .child(centering.footer_probe())
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .children(feedback.as_ref().map(|(_, _, ok)| {
                                    let label = if *ok { "连接成功" } else { "连接失败" };
                                    let color = if *ok {
                                        cx.theme().success
                                    } else {
                                        cx.theme().danger
                                    };
                                    let tip = if expanded {
                                        "点击收起详情"
                                    } else {
                                        "点击查看详情"
                                    };
                                    let tag_form = tag_form.clone();
                                    div()
                                        .id("connection-feedback-tag")
                                        .cursor_pointer()
                                        .child(
                                            h_flex()
                                                .gap_1()
                                                .items_center()
                                                .child(
                                                    Icon::new(IconName::Info)
                                                        .xsmall()
                                                        .text_color(color),
                                                )
                                                .child(
                                                    selectable_text(
                                                        "connection-feedback-status",
                                                        label,
                                                    )
                                                    .text_sm()
                                                    .text_color(color),
                                                ),
                                        )
                                        .on_click(move |_, _, cx| {
                                            tag_form.update(cx, |form, cx| {
                                                form.feedback_expanded = !form.feedback_expanded;
                                                cx.notify();
                                            });
                                        })
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tip).build(window, cx)
                                        })
                                }))
                                .child(div().flex_1())
                                .child(
                                    Button::new("cancel")
                                        .outline()
                                        .label("取消")
                                        .on_click(|_, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("test-connection")
                                        .outline()
                                        .label(if testing {
                                            "测试中…"
                                        } else {
                                            "测试连接"
                                        })
                                        .loading(testing)
                                        .on_click(move |_, window, cx| {
                                            test_form.update(cx, |form, cx| {
                                                form.test_connection(true, window, cx)
                                            });
                                        }),
                                )
                                .child(Button::new("save").primary().label(save_label).on_click(
                                    move |_, window, cx| {
                                        if let Some(config) =
                                            save_form.update(cx, |form, cx| form.submit(cx))
                                        {
                                            window.close_dialog(cx);
                                            on_save(config, window, cx);
                                        }
                                    },
                                )),
                        )
                        .when(expanded, |this| {
                            // Out of flow so expand/collapse does not change Positioner size.
                            this.children(feedback.map(|(msg, color, _)| {
                                h_flex()
                                    .id("connection-feedback-detail")
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top_full()
                                    // Clear dialog pb(16) + 1px border so detail sits below the white surface.
                                    .mt(px(17.))
                                    .items_start()
                                    .gap_1()
                                    .w_full()
                                    .min_w_0()
                                    .pl_3()
                                    .pr_2()
                                    .pt_1()
                                    .pb_2()
                                    .bg(cx.theme().muted)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .rounded_b(cx.theme().radius_lg)
                                    // Outside layout bounds; without this, presses hit the backdrop and dismiss.
                                    .occlude()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .max_h(px(96.))
                                            .overflow_hidden()
                                            .text_xs()
                                            .text_color(color)
                                            .child(
                                                selectable_text("connection-feedback-text", &msg)
                                                    .text_xs(),
                                            ),
                                    )
                                    .child(
                                        Button::new("copy-feedback")
                                            .ghost()
                                            .xsmall()
                                            .icon(copy_icon())
                                            .text_color(cx.theme().muted_foreground)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    msg.to_string(),
                                                ))
                                            }),
                                    )
                            }))
                        }),
                )
        });
    }

    fn set_kind(&mut self, kind: Dialect, window: &mut Window, cx: &mut Context<Self>) {
        let old_port = self
            .kind
            .default_port()
            .map(|p| p.to_string())
            .unwrap_or_default();
        let new_port = kind
            .default_port()
            .map(|p| p.to_string())
            .unwrap_or_default();
        // Follow the default port unless the user typed a custom one.
        self.port.update(cx, |port, cx| {
            let current = port.value();
            if current.is_empty() || current.as_ref() == old_port {
                port.set_value(new_port, window, cx);
            }
        });
        self.kind = kind;
        self.feedback = None;
        self.feedback_expanded = false;
        self.test_task = None;
        self.set_databases(Vec::new(), window, cx);
        cx.notify();
    }

    fn selected_databases(&self, cx: &App) -> Vec<String> {
        self.databases
            .read(cx)
            .selected_values()
            .into_iter()
            .map(|db| db.to_string())
            .collect()
    }

    /// Replaces the dropdown options, keeping selected entries that still exist.
    fn set_databases(
        &mut self,
        databases: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.databases.read(cx).selected_values();
        let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
        self.databases.update(cx, |combobox, cx| {
            combobox.set_items(SearchableVec::new(items), window, cx);
            combobox.set_selected_values(&selected, window, cx);
        });
    }

    /// Validates the inputs; on failure shows the error and returns `None`.
    fn submit(&mut self, cx: &mut Context<Self>) -> Option<ConnectionConfig> {
        match self.build(true, cx) {
            Ok(config) => Some(config),
            Err(error) => {
                self.set_feedback(Feedback::Error(error.into()), true, cx);
                None
            }
        }
    }

    /// When `expand` is false (opening edit), show the Info label but leave
    /// the detail tip row collapsed for both success and failure.
    fn test_connection(&mut self, expand: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.test_task.is_some() {
            return;
        }
        let config = match self.build(false, cx) {
            Ok(config) => config,
            Err(error) => {
                self.set_feedback(Feedback::Error(error.into()), true, cx);
                return;
            }
        };

        // Keep prior feedback until the result arrives so the reserved strip doesn't blink empty.
        let probe = cx.background_spawn(db::test_connection(config));
        self.test_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = probe.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.test_task = None;
                match result {
                    Ok(info) => {
                        let count = info.databases.len();
                        this.set_databases(info.databases, window, cx);
                        let message = if this.kind == Dialect::Sqlite {
                            format!(
                                "{} · 耗时 {} ms",
                                info.server_version,
                                info.elapsed.as_millis()
                            )
                        } else {
                            format!(
                                "{} · 耗时 {} ms · 可访问 {count} 个数据库",
                                info.server_version,
                                info.elapsed.as_millis()
                            )
                        };
                        this.set_feedback(Feedback::Success(message.into()), expand, cx);
                    }
                    Err(error) => {
                        this.set_feedback(Feedback::Error(format!("{error}").into()), expand, cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    fn build(&self, require_name: bool, cx: &App) -> Result<ConnectionConfig, String> {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let name = value(&self.name);
        if require_name && name.is_empty() {
            return Err("请填写连接名称".into());
        }

        let target = if self.kind == Dialect::Sqlite {
            let path = value(&self.path);
            if path.is_empty() {
                return Err("请填写数据库文件路径".into());
            }
            ConnectionTarget::File { path }
        } else {
            let host = value(&self.host);
            if host.is_empty() {
                return Err("请填写主机地址".into());
            }
            let port = value(&self.port)
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or("端口必须是 1–65535 之间的数字")?;
            let user = value(&self.user);
            if user.is_empty() {
                return Err("请填写用户名".into());
            }
            let databases = self.selected_databases(cx);
            ConnectionTarget::Server {
                host,
                port,
                user,
                password: self.password.read(cx).value().to_string(),
                save_password: self.save_password,
                databases,
            }
        };

        Ok(ConnectionConfig {
            name,
            kind: self.kind,
            target,
        })
    }

    /// Picks a SQLite file with the system dialog and fills in its path, and the
    /// connection name from the file name if that is still empty.
    fn browse_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            _ = this.update_in(cx, |this, window, cx| {
                this.path.update(cx, |input, cx| {
                    input.set_value(path.display().to_string(), window, cx)
                });
                if this.name.read(cx).value().trim().is_empty()
                    && let Some(stem) = path.file_stem()
                {
                    let stem = stem.to_string_lossy().to_string();
                    this.name
                        .update(cx, |input, cx| input.set_value(stem, window, cx));
                }
                this.feedback = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn render_kind_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().gap_2().children(Dialect::ALL.map(|kind| {
            let button = Button::new(kind.label())
                .small()
                .label(kind.label())
                .on_click(cx.listener(move |this, _, window, cx| this.set_kind(kind, window, cx)));
            if kind == self.kind {
                button.primary()
            } else {
                button.outline()
            }
        }))
    }
}

impl Render for ConnectionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_file = self.kind == Dialect::Sqlite;

        v_form()
            .child(field().label("类型").child(self.render_kind_selector(cx)))
            .child(
                field()
                    .label("名称")
                    .required(true)
                    .child(Input::new(&self.name)),
            )
            .child(
                field()
                    .label("文件路径")
                    .required(true)
                    .visible(is_file)
                    .child(
                        Input::new(&self.path).suffix(
                            Button::new("browse-sqlite-file")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::FolderOpen))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.browse_file(window, cx)),
                                ),
                        ),
                    ),
            )
            .child(
                field()
                    .label("主机")
                    .required(true)
                    .visible(!is_file)
                    .child(Input::new(&self.host)),
            )
            .child(
                field()
                    .label("端口")
                    .required(true)
                    .visible(!is_file)
                    .child(Input::new(&self.port)),
            )
            .child(
                field()
                    .label("用户名")
                    .required(true)
                    .visible(!is_file)
                    .child(Input::new(&self.user)),
            )
            .child(
                field()
                    .label("密码")
                    .visible(!is_file)
                    .child(Input::new(&self.password).mask_toggle()),
            )
            .child(
                field().visible(!is_file).child(
                    Checkbox::new("save-password")
                        .label("保存密码")
                        .checked(self.save_password)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.save_password = *checked;
                            cx.notify();
                        })),
                ),
            )
            .child(
                field().label("数据库").visible(!is_file).child(
                    Combobox::new(&self.databases)
                        .placeholder("可选，测试连接后可多选；不选则显示全部")
                        .search_placeholder("搜索数据库")
                        .cleanable(true)
                        .menu_max_h(px(240.))
                        .empty(|_, cx| {
                            div()
                                .p_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    selectable_text(
                                        "databases-empty",
                                        "请先点击「测试连接」加载数据库列表",
                                    )
                                    .text_sm(),
                                )
                        }),
                ),
            )
    }
}
