use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::models::CellValue;
use crate::ui::row_editor::original_text;
use crate::ui::{key_icon, selectable_text, unique_icon};
use crate::ui::theme::active_statement_background;

/// Save / validation failure shown in the dialog footer (connection-dialog style).
#[derive(Clone)]
pub struct SaveFeedback {
    pub message: SharedString,
}

/// Vertical field/value editor for one result row, with a search box.
pub struct RowDetails {
    columns: Vec<String>,
    /// Parallel to `columns`; used for dirty detection and PK read-only display.
    originals: Vec<CellValue>,
    /// Parallel to `columns`.
    primary_key: Vec<bool>,
    /// Parallel to `columns`; exclusive of primary-key columns.
    unique: Vec<bool>,
    /// `None` for primary-key columns (read-only); otherwise an editable input.
    inputs: Vec<Option<Entity<InputState>>>,
    filter: Entity<InputState>,
    feedback: Option<SaveFeedback>,
    /// When true, show the full error under the status tag.
    feedback_expanded: bool,
    _filter_subscription: Subscription,
    /// Refresh focus background when a value field focuses/blurs.
    _input_subscriptions: Vec<Subscription>,
}

impl RowDetails {
    pub fn new(
        columns: Vec<String>,
        values: Vec<CellValue>,
        primary_key: &[bool],
        unique: &[bool],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        debug_assert_eq!(columns.len(), values.len());
        let inputs: Vec<Option<Entity<InputState>>> = values
            .iter()
            .enumerate()
            .map(|(ix, value)| {
                if primary_key.get(ix).copied().unwrap_or(false) {
                    None
                } else {
                    let text = original_text(value).unwrap_or_default();
                    Some(cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder("NULL")
                            .default_value(text)
                    }))
                }
            })
            .collect();
        let input_subscriptions: Vec<Subscription> = inputs
            .iter()
            .flatten()
            .map(|input| {
                cx.subscribe(input, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                        cx.notify();
                    }
                })
            })
            .collect();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("搜索…"));
        let subscription = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        filter.update(cx, |input, cx| input.focus(window, cx));
        Self {
            columns,
            originals: values,
            primary_key: primary_key.to_vec(),
            unique: unique.to_vec(),
            inputs,
            filter,
            feedback: None,
            feedback_expanded: false,
            _filter_subscription: subscription,
            _input_subscriptions: input_subscriptions,
        }
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    pub fn feedback(&self) -> Option<&SaveFeedback> {
        self.feedback.as_ref()
    }

    pub fn feedback_expanded(&self) -> bool {
        self.feedback_expanded
    }

    pub fn toggle_feedback_expanded(&mut self, cx: &mut Context<Self>) {
        self.feedback_expanded = !self.feedback_expanded;
        cx.notify();
    }

    /// Shows an error under the dialog footer (keeps the dialog open).
    pub fn set_feedback(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.feedback = Some(SaveFeedback {
            message: message.into(),
        });
        self.feedback_expanded = true;
        cx.notify();
    }

    pub fn clear_feedback(&mut self, cx: &mut Context<Self>) {
        self.feedback = None;
        self.feedback_expanded = false;
        cx.notify();
    }

    /// Dirty non-PK fields as `(column, new value)`; empty input → `NULL`.
    pub fn changes(&self, cx: &App) -> Vec<(String, Option<String>)> {
        self.columns
            .iter()
            .zip(self.originals.iter())
            .zip(self.inputs.iter())
            .filter_map(|((name, original), input)| {
                let input = input.as_ref()?;
                let text = input.read(cx).value().to_string();
                let new = (!text.is_empty()).then_some(text);
                let old = original_text(original);
                (new != old).then(|| (name.clone(), new))
            })
            .collect()
    }
}

impl Render for RowDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let fg = theme.foreground;
        let border = theme.border;
        let name_bg = theme.secondary.opacity(0.45);
        let value_bg = theme.background;
        let focus_bg = active_statement_background();
        let query = self.filter.read(cx).value().trim().to_lowercase();

        let rows: Vec<AnyElement> = self
            .columns
            .iter()
            .zip(self.originals.iter())
            .zip(self.inputs.iter())
            .enumerate()
            .filter(|(_, ((name, value), input))| {
                if query.is_empty() {
                    return true;
                }
                if name.to_lowercase().contains(&query) {
                    return true;
                }
                let haystack = input
                    .as_ref()
                    .map(|i| i.read(cx).value().to_string())
                    .unwrap_or_else(|| value.display());
                haystack.to_lowercase().contains(&query)
            })
            .map(|(ix, ((name, value), input))| {
                let is_null = matches!(value, CellValue::Null);
                let is_pk = self.primary_key.get(ix).copied().unwrap_or(false);
                let is_unique = self.unique.get(ix).copied().unwrap_or(false);
                let focused = input
                    .as_ref()
                    .is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window));
                h_flex()
                    .id(("row-detail", ix))
                    .w_full()
                    .min_h(px(36.))
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        h_flex()
                            .w(px(180.))
                            .flex_none()
                            .self_stretch()
                            .gap_1()
                            .items_center()
                            .px_3()
                            .py_1()
                            .bg(name_bg)
                            .border_r_1()
                            .border_color(border)
                            .text_sm()
                            .text_color(muted)
                            .when(is_pk, |this| this.child(key_icon(muted).flex_none()))
                            .when(is_unique, |this| {
                                this.child(unique_icon(muted).with_size(px(12.)).flex_none())
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(selectable_text(("rd-name", ix), name).text_sm()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .px_0p5()
                            // .py_0()
                            .bg(value_bg)
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .when_some(input.clone(), |this, input| {
                                this.child(
                                    Input::new(&input)
                                        // .xsmall()
                                        .w_full()
                                        .rounded(px(0.))
                                        .p(px(6.))
                                        // .h(px(32.))
                                        .focus_bordered(false)
                                        .when(focused, |this| this.bg(focus_bg))
                                        .font_family(theme.mono_font_family.clone()),
                                )
                            })
                            .when(input.is_none(), |this| {
                                this.px_2()
                                    .when(is_null, |this| this.italic().text_color(muted))
                                    .when(!is_null, |this| this.text_color(fg))
                                    .child(
                                        selectable_text(("rd-val", ix), &value.display()).text_sm(),
                                    )
                            }),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();

        v_flex()
            .w_full()
            .gap_2()
            .child(
                Input::new(&self.filter)
                    .xsmall()
                    .w_full()
                    .py_3()
                    .px_1()
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).xsmall().text_color(muted)),
            )
            .child(
                v_flex()
                    .id("row-details-list")
                    .w_full()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(border)
                    .rounded(theme.radius)
                    .bg(value_bg)
                    .children(rows)
                    .when(empty, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_4()
                                .text_sm()
                                .text_color(muted)
                                .child("没有匹配的字段"),
                        )
                    }),
            )
    }
}
