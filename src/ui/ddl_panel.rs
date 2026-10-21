use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    v_flex,
};
use gpui_kit::*;

use crate::db;
use crate::models::ConnectionConfig;
use crate::ui::{card, copy_icon, selectable_text};

enum DdlState {
    Empty,
    Loading,
    Ready,
    Failed(SharedString),
}

pub enum DdlPanelEvent {
    Close,
}

/// Right-hand panel showing the CREATE statement of the last clicked table.
pub struct DdlPanel {
    editor: Entity<EditorState>,
    /// `database.table` being shown.
    target: Option<SharedString>,
    state: DdlState,
    task: Option<Task<()>>,
}

impl DdlPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(false)
                .soft_wrap(true)
                .folding(false)
        });
        Self {
            editor,
            target: None,
            state: DdlState::Empty,
            task: None,
        }
    }

    pub fn show(
        &mut self,
        config: ConnectionConfig,
        database: SharedString,
        table: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target: SharedString = format!("{database}.{table}").into();
        if self.target.as_ref() == Some(&target) && !matches!(self.state, DdlState::Failed(_)) {
            return;
        }
        self.target = Some(target);
        self.state = DdlState::Loading;
        let ddl = cx.background_spawn(db::table_ddl(
            config,
            database.to_string(),
            table.to_string(),
        ));
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let ddl = ddl.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                match ddl {
                    Ok(ddl) => {
                        this.editor
                            .update(cx, |editor, cx| editor.set_value(ddl, window, cx));
                        this.state = DdlState::Ready;
                    }
                    Err(error) => {
                        this.state = DdlState::Failed(format!("读取建表语句失败：{error}").into())
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let ddl = self.editor.read(cx).value().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(ddl));
    }
}

impl EventEmitter<DdlPanelEvent> for DdlPanel {}

impl Render for DdlPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let ready = matches!(self.state, DdlState::Ready);

        let header = h_flex()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_2()
            .border_b_1()
            .border_color(border)
            .child(
                selectable_text("ddl-heading", "DDL")
                    .text_base()
                    .font_semibold(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(muted)
                    .children(self.target.clone()),
            )
            .child(
                Button::new("copy-ddl")
                    .ghost()
                    .small()
                    .icon(copy_icon())
                    .text_color(muted)
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                Button::new("close-ddl")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Close))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DdlPanelEvent::Close))),
            );

        let message = |text: SharedString| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px_4()
                .text_sm()
                .text_color(muted)
                .child(selectable_text("ddl-message", &text).text_sm())
                .into_any_element()
        };
        let body = match &self.state {
            DdlState::Empty => message("右键左侧的表，选择「显示表详情」".into()),
            DdlState::Loading => message("正在读取建表语句…".into()),
            DdlState::Failed(error) => message(error.clone()),
            DdlState::Ready => div()
                .flex_1()
                .min_h_0()
                .pl_1()
                .child(
                    Editor::new(&self.editor)
                        .readonly(true)
                        .bordered(false)
                        .size_full(),
                )
                .into_any_element(),
        };

        card(cx).child(header).child(body)
    }
}
