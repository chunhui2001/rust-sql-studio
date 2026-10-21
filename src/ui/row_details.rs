use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::models::CellValue;
use crate::ui::row_editor::original_text;
use crate::ui::theme::active_statement_background;
use crate::ui::{key_icon, selectable_text, unique_icon};

/// Save / validation failure shown in the dialog footer (connection-dialog style).
#[derive(Clone)]
pub struct SaveFeedback {
    pub message: SharedString,
}

/// Vertical field/value editor for a row, optionally with a search box.
pub struct RowDetails {
    columns: Vec<String>,
    /// Parallel to `columns`; used for dirty detection and PK read-only display.
    originals: Vec<CellValue>,
    /// Parallel to `columns`.
    primary_key: Vec<bool>,
    /// Parallel to `columns`; exclusive of primary-key columns.
    unique: Vec<bool>,
    /// `None` for fields that must remain read-only; otherwise an editable input.
    inputs: Vec<Option<Entity<InputState>>>,
    /// Fields that must not be included in changes.
    read_only: Vec<bool>,
    show_filter: bool,
    /// Whether each editable value should be saved as SQL NULL.
    nulls: Vec<bool>,
    filter: Entity<InputState>,
    feedback: Option<SaveFeedback>,
    /// When true, show the full error under the status tag.
    feedback_expanded: bool,
    /// When true, the hosting dialog is enlarged to fill the window.
    fullscreen: bool,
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
        let read_only = primary_key.to_vec();
        Self::new_with_readonly(
            columns,
            values,
            primary_key,
            unique,
            &read_only,
            false,
            true,
            window,
            cx,
        )
    }

    pub fn new_for_insert(
        columns: Vec<String>,
        values: Vec<CellValue>,
        primary_key: &[bool],
        unique: &[bool],
        auto_increment: &[bool],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_readonly(
            columns,
            values,
            primary_key,
            unique,
            auto_increment,
            true,
            false,
            window,
            cx,
        )
    }

    fn new_with_readonly(
        columns: Vec<String>,
        values: Vec<CellValue>,
        primary_key: &[bool],
        unique: &[bool],
        read_only: &[bool],
        read_only_input: bool,
        show_filter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        debug_assert_eq!(columns.len(), values.len());
        let inputs: Vec<Option<Entity<InputState>>> = values
            .iter()
            .enumerate()
            .map(|(ix, value)| {
                let is_read_only = read_only.get(ix).copied().unwrap_or(false);
                if is_read_only && !read_only_input {
                    None
                } else {
                    let text = if is_read_only {
                        String::new()
                    } else if matches!(value, CellValue::Null) {
                        "NULL".to_string()
                    } else {
                        original_text(value).unwrap_or_default()
                    };
                    Some(cx.new(|cx| InputState::new(window, cx).default_value(text)))
                }
            })
            .collect();
        let nulls: Vec<bool> = values
            .iter()
            .enumerate()
            .map(|(ix, value)| {
                !primary_key.get(ix).copied().unwrap_or(false) && matches!(value, CellValue::Null)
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
        if show_filter {
            filter.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            columns,
            originals: values,
            primary_key: primary_key.to_vec(),
            unique: unique.to_vec(),
            inputs,
            read_only: read_only.to_vec(),
            show_filter,
            nulls,
            filter,
            feedback: None,
            feedback_expanded: false,
            fullscreen: false,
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

    pub fn fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn toggle_fullscreen(&mut self, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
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

    /// Dirty non-PK fields as `(column, new value)`; the NULL checkbox distinguishes
    /// SQL NULL from an empty string.
    pub fn changes(&self, cx: &App) -> Vec<(String, Option<String>)> {
        self.columns
            .iter()
            .zip(self.originals.iter())
            .zip(self.inputs.iter())
            .zip(self.nulls.iter())
            .zip(self.read_only.iter())
            .filter_map(|((((name, original), input), is_null), is_read_only)| {
                if *is_read_only {
                    return None;
                }
                let input = input.as_ref()?;
                let text = input.read(cx).value().to_string();
                let new = if *is_null { None } else { Some(text) };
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
        let query = if self.show_filter {
            self.filter.read(cx).value().trim().to_lowercase()
        } else {
            String::new()
        };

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
                let is_pk = self.primary_key.get(ix).copied().unwrap_or(false);
                let is_unique = self.unique.get(ix).copied().unwrap_or(false);
                let focused = input
                    .as_ref()
                    .is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window));
                let null_checked = self.nulls.get(ix).copied().unwrap_or(false);
                let is_read_only = self.read_only.get(ix).copied().unwrap_or(false);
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
                                        .disabled(null_checked || is_read_only)
                                        // .h(px(32.))
                                        .focus_bordered(false)
                                        .when(focused, |this| this.bg(focus_bg))
                                        .font_family(theme.mono_font_family.clone()),
                                )
                            })
                            .when(input.is_none(), |this| {
                                this.px_2()
                                    .when(matches!(value, CellValue::Null), |this| {
                                        this.italic().text_color(muted)
                                    })
                                    .when(!matches!(value, CellValue::Null), |this| {
                                        this.text_color(fg)
                                    })
                                    .child(
                                        selectable_text(("rd-val", ix), &value.display()).text_sm(),
                                    )
                            }),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(input.clone().filter(|_| !is_read_only), |this, _| {
                                this.child(
                                    Checkbox::new(format!("rd-null-{ix}"))
                                        .label("NULL")
                                        .checked(null_checked)
                                        .on_click(cx.listener(
                                            move |this, checked: &bool, window, cx| {
                                                this.nulls[ix] = *checked;
                                                if let Some(input) =
                                                    this.inputs[ix].as_ref().cloned()
                                                {
                                                    let value = if *checked {
                                                        "NULL".to_string()
                                                    } else {
                                                        original_text(&this.originals[ix])
                                                            .unwrap_or_default()
                                                    };
                                                    input.update(cx, |input, cx| {
                                                        input.set_value(value, window, cx)
                                                    });
                                                }
                                                cx.notify();
                                            },
                                        )),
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
            .when(self.show_filter, |this| {
                this.child(
                    Input::new(&self.filter)
                        .xsmall()
                        .w_full()
                        .py_3()
                        .px_1()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(muted)),
                )
            })
            .child(
                v_flex()
                    .id("row-details-list")
                    .w_full()
                    // Fullscreen dialogs let the list fill the window
                    // (the dialog itself caps the total height).
                    .max_h(if self.fullscreen {
                        px(100_000.)
                    } else {
                        px(420.)
                    })
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(border)
                    .rounded(theme.radius)
                    .bg(value_bg)
                    .child(
                        h_flex()
                            .w_full()
                            .min_h(px(36.))
                            .items_center()
                            .border_b_1()
                            .border_color(border)
                            .bg(name_bg)
                            .text_sm()
                            .text_color(muted)
                            .child(
                                div()
                                    .w(px(180.))
                                    .flex_none()
                                    .self_stretch()
                                    .flex()
                                    .items_center()
                                    .px_3()
                                    .border_r_1()
                                    .border_color(border)
                                    .child(selectable_text("rd-header-name", "字段名").text_sm()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .self_stretch()
                                    .flex()
                                    .items_center()
                                    .px_2()
                                    .child(selectable_text("rd-header-value", "字段值").text_sm()),
                            )
                            .child(div().w(px(76.)).flex_none()),
                    )
                    .children(rows)
                    .when(empty, |this| {
                        this.child(div().px_3().py_4().text_sm().text_color(muted).child(
                            selectable_text("rd-no-matching-fields", "没有匹配的字段").text_sm(),
                        ))
                    }),
            )
    }
}
