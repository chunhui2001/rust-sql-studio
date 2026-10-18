use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::models::CellValue;
use crate::ui::selectable_text;

/// Vertical field/value view of one result row, with a search box.
pub struct RowDetails {
    columns: Vec<String>,
    /// Parallel to `columns`; `Null` stays distinguished for styling.
    values: Vec<CellValue>,
    filter: Entity<InputState>,
    _filter_subscription: Subscription,
}

impl RowDetails {
    pub fn new(
        columns: Vec<String>,
        values: Vec<CellValue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("搜索…"));
        let subscription = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        filter.update(cx, |input, cx| input.focus(window, cx));
        Self {
            columns,
            values,
            filter,
            _filter_subscription: subscription,
        }
    }
}

impl Render for RowDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let fg = theme.foreground;
        let border = theme.border;
        let name_bg = theme.secondary.opacity(0.45);
        let value_bg = theme.background;
        let query = self.filter.read(cx).value().trim().to_lowercase();

        let rows: Vec<AnyElement> = self
            .columns
            .iter()
            .zip(self.values.iter())
            .enumerate()
            .filter(|(_, (name, value))| {
                query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || value.display().to_lowercase().contains(&query)
            })
            .map(|(ix, (name, value))| {
                let is_null = matches!(value, CellValue::Null);
                let text = value.display();
                h_flex()
                    .id(("row-detail", ix))
                    .w_full()
                    .min_h(px(32.))
                    .items_stretch()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .w(px(180.))
                            .flex_none()
                            .px_3()
                            .py_1p5()
                            .bg(name_bg)
                            .border_r_1()
                            .border_color(border)
                            .text_sm()
                            .text_color(muted)
                            .truncate()
                            .child(selectable_text(("rd-name", ix), name).text_sm()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .py_1p5()
                            .bg(value_bg)
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .when(is_null, |this| this.italic().text_color(muted))
                            .when(!is_null, |this| this.text_color(fg))
                            .child(selectable_text(("rd-val", ix), &text).text_sm()),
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
                    // .h(px(24.))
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
