use std::rc::Rc;

use gpui_kit::base::{ResizeHandleContext, ResizeHandleRenderer, ResizeHandleState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

const DOT_SIZE: Pixels = px(3.);
const DOT_GAP: Pixels = px(3.);

/// Resize handle appearance: three dots centred on the divider, no line.
pub fn three_dots() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| Some(render_dots(handle, cx)))
}

/// A 1px divider line that darkens on hover (COLUMNS panel).
pub fn border_line() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| Some(render_line(handle, cx)))
}

/// Divider line with three dots centred on it (table-structure split).
pub fn line_with_dots() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| Some(render_line_with_dots(handle, cx)))
}

fn render_dots(handle: &ResizeHandleContext, cx: &App) -> AnyElement {
    let opacity = match handle.state() {
        ResizeHandleState::Idle => 0.45,
        ResizeHandleState::Hovered => 0.8,
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => 1.,
    };
    let color = cx.theme().muted_foreground.opacity(opacity);
    let dot = || div().flex_none().size(DOT_SIZE).rounded_full().bg(color);
    // The handle's content box is a 1px line; the dots overhang it, so they
    // are pulled back by half the overhang to straddle it evenly.
    let overhang = (DOT_SIZE - px(1.)) * -0.5;

    match handle.axis() {
        Axis::Horizontal => {
            div()
                .flex_none()
                .flex()
                .w(px(1.))
                .h_full()
                .items_center()
                .child(v_flex().flex_none().gap(DOT_GAP).ml(overhang).children([
                    dot(),
                    dot(),
                    dot(),
                ]))
                .into_any_element()
        }
        Axis::Vertical => {
            div()
                .flex_none()
                .flex()
                .h(px(1.))
                .w_full()
                .items_start()
                .justify_center()
                .child(h_flex().flex_none().gap(DOT_GAP).mt(overhang).children([
                    dot(),
                    dot(),
                    dot(),
                ]))
                .into_any_element()
        }
    }
}

fn render_line_with_dots(handle: &ResizeHandleContext, cx: &App) -> AnyElement {
    let line_color = match handle.state() {
        ResizeHandleState::Idle => cx.theme().border,
        ResizeHandleState::Hovered | ResizeHandleState::Pressed | ResizeHandleState::Dragging => {
            cx.theme().muted_foreground.opacity(0.7)
        }
    };
    let dot_opacity = match handle.state() {
        ResizeHandleState::Idle => 0.45,
        ResizeHandleState::Hovered => 0.8,
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => 1.,
    };
    let dot_color = cx.theme().muted_foreground.opacity(dot_opacity);
    let dot = || {
        div()
            .flex_none()
            .size(DOT_SIZE)
            .rounded_full()
            .bg(dot_color)
    };
    // Same straddle as the plain dots: pulled back by half the overhang.
    let overhang = (DOT_SIZE - px(1.)) * -0.5;
    match handle.axis() {
        Axis::Horizontal => {
            div()
                .flex_none()
                .flex()
                .w(px(1.))
                .h_full()
                .bg(line_color)
                .items_center()
                .child(v_flex().flex_none().gap(DOT_GAP).ml(overhang).children([
                    dot(),
                    dot(),
                    dot(),
                ]))
                .into_any_element()
        }
        Axis::Vertical => {
            div()
                .flex_none()
                .flex()
                .h(px(1.))
                .w_full()
                .bg(line_color)
                .items_start()
                .justify_center()
                .child(h_flex().flex_none().gap(DOT_GAP).mt(overhang).children([
                    dot(),
                    dot(),
                    dot(),
                ]))
                .into_any_element()
        }
    }
}

fn render_line(handle: &ResizeHandleContext, cx: &App) -> AnyElement {
    let color = match handle.state() {
        ResizeHandleState::Idle => cx.theme().border,
        ResizeHandleState::Hovered | ResizeHandleState::Pressed | ResizeHandleState::Dragging => {
            cx.theme().muted_foreground.opacity(0.7)
        }
    };
    match handle.axis() {
        Axis::Horizontal => div()
            .flex_none()
            .w(px(1.))
            .h_full()
            .bg(color)
            .into_any_element(),
        Axis::Vertical => div()
            .flex_none()
            .h(px(1.))
            .w_full()
            .bg(color)
            .into_any_element(),
    }
}
