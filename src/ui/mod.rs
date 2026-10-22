pub mod brand;
pub mod connection_dialog;
pub mod ddl_panel;
pub mod dialog_center;
pub mod history_panel;
pub mod object_tree;
pub mod resize_grip;
pub mod result_grid;
pub mod result_panel;
pub mod row_details;
pub mod row_editor;
pub mod saved_sql_panel;
pub mod sql_editor;
pub mod statement_gutter;
pub mod table_drag;
pub mod table_list;
pub mod table_structure;
pub mod terminal_panel;
pub mod theme;
pub mod tray;
pub mod workspace;

use gpui_kit::component::{
    ActiveTheme as _, Icon, StyledExt as _,
    text::{SelectionFormat, TextView, TextViewStyle},
    v_flex,
};
use gpui_kit::*;

use crate::ui::table_list::match_ranges;
use crate::ui::theme as ui_theme;

/// Same as kit `copy`, but stroke-width 1 (one px thinner).
const COPY_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>"#;
const PLUS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="M5 12h14"/></svg>"#;
const DELETE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="m19 6-1 14H6L5 6"/><path d="M10 11v5"/><path d="M14 11v5"/></svg>"#;
/// Delete icon with a diagonal slash: the delete button's appearance while
/// its (loaded) row is marked pending deletion.
const DELETE_SLASH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="m19 6-1 14H6L5 6"/><path d="M10 11v5"/><path d="M14 11v5"/><path d="m4.5 4.5 15 15"/></svg>"#;
const STAR_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#1a1a1a"><path d="m12 3 2.75 5.58 6.16.9-4.45 4.34 1.05 6.13L12 17.06l-5.51 2.89 1.05-6.13L3.09 9.48l6.16-.9L12 3z"/></svg>"##;
/// Lucide Maximize2 / Minimize2, stroke-width 1.
const MAXIMIZE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" x2="14" y1="3" y2="10"/><line x1="3" x2="10" y1="21" y2="14"/></svg>"#;
const MINIMIZE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" x2="21" y1="10" y2="3"/><line x1="3" x2="10" y1="21" y2="14"/></svg>"#;
/// A square frame whose sides break at their midpoints: "enlarge".
const ENLARGE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M4 4h5.5M14.5 4H20v5.5M20 14.5V20h-5.5M9.5 20H4v-5.5M4 9.5V4"/></svg>"#;
/// The enlarge frame's corners flipped to point inward: "shrink".
const SHRINK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9.5h5.5V4M14.5 4v5.5H20M20 14.5h-5.5V20M9.5 20v-5.5H4"/></svg>"#;
/// Primary-key marker: badge width = 2×letter(7) + side pads(5+5) = 24; viewBox 31×24 → ~15.5×12.
const KEY_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="31" height="24" viewBox="0 0 31 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="24" height="17" rx="4"/><path d="M8.5 8v9"/><path d="M8.5 8h4a2.5 2.5 0 0 1 0 5H8.5"/><path d="M15.5 8v9"/><path d="m15.5 12.5 7-4.5"/><path d="m15.5 12.5 7 4.5"/></svg>"#;
/// Unique-constraint marker: rounded badge with letter U (shape ≠ key).
const UNIQUE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M8.5 8v5.5a3.5 3.5 0 0 0 7 0V8"/></svg>"#;
/// Plain-index marker: rounded badge with letter I.
const INDEX_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M12 8v8"/><path d="M9.5 8h5"/><path d="M9.5 16h5"/></svg>"#;
/// Foreign-key marker: badge with letters F and K (same geometry as the PK badge).
const FK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="31" height="24" viewBox="0 0 31 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="24" height="17" rx="4"/><path d="M8.5 8v9"/><path d="M8.5 8h4.5"/><path d="M8.5 12.5h3.5"/><path d="M15.5 8v9"/><path d="m15.5 12.5 7-4.5"/><path d="m15.5 12.5 7 4.5"/></svg>"#;
/// Check-constraint marker: rounded badge with a check mark.
const CHECK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="m8.2 12.4 2.5 2.5 5.1-5.6"/></svg>"#;
/// New-row marker: rounded badge with a plus, shown next to a row's kind
/// badge while the row exists only in the panel (not yet saved).
const NEW_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M12 8.5v7"/><path d="M8.5 12h7"/></svg>"#;
/// Row drag handle: six-dot grip (Lucide grip-vertical).
const GRIP_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><circle cx="9" cy="5" r="1.6"/><circle cx="15" cy="5" r="1.6"/><circle cx="9" cy="12" r="1.6"/><circle cx="15" cy="12" r="1.6"/><circle cx="9" cy="19" r="1.6"/><circle cx="15" cy="19" r="1.6"/></svg>"#;
/// Order-changed markers: rounded badges with a single arrow, shown on a
/// loaded row that was dragged away from its original position.
const MOVED_UP_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M12 16.5v-9"/><path d="m9 10.5 3-3 3 3"/></svg>"#;
const MOVED_DOWN_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M12 7.5v9"/><path d="m9 13.5 3 3 3-3"/></svg>"#;
/// Content-modified marker: a bare pencil (Lucide pencil, no badge frame),
/// shown on a loaded row whose editable values differ from what was loaded.
const EDIT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/><path d="m15 5 4 4"/></svg>"#;

/// Copy-button glyph with a thinner stroke; color comes from the button (`muted` → `foreground` on hover).
pub fn copy_icon() -> Icon {
    Icon::default().data(COPY_ICON)
}

pub fn plus_icon(color: Hsla) -> Icon {
    thin_icon(PLUS_ICON, color)
}

pub fn delete_icon(color: Hsla) -> Icon {
    thin_icon(DELETE_ICON, color)
}

pub fn delete_slash_icon(color: Hsla) -> Icon {
    thin_icon(DELETE_SLASH_ICON, color)
}

/// Close (×) glyph for small dismiss buttons.
const CLOSE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>"#;

pub fn close_icon(color: Hsla) -> Icon {
    thin_icon(CLOSE_ICON, color)
}

pub fn star_icon() -> Icon {
    Icon::default().data(STAR_ICON)
}

/// Panel maximize/minimize glyphs with a thinner stroke.
pub fn thin_icon(svg: &'static [u8], color: Hsla) -> Icon {
    Icon::default().data(svg).text_color(color)
}

pub fn maximize_icon(color: Hsla) -> Icon {
    thin_icon(MAXIMIZE_ICON, color)
}

pub fn minimize_icon(color: Hsla) -> Icon {
    thin_icon(MINIMIZE_ICON, color)
}

pub fn enlarge_icon(color: Hsla) -> Icon {
    thin_icon(ENLARGE_ICON, color)
}

pub fn shrink_icon(color: Hsla) -> Icon {
    thin_icon(SHRINK_ICON, color)
}

pub fn key_icon(color: Hsla) -> Icon {
    // Same height as unique (12); width ∝ 2 letters + side padding (31/24 × 12).
    thin_icon(KEY_ICON, color).w(px(15.5)).h(px(12.))
}

pub fn unique_icon(color: Hsla) -> Icon {
    thin_icon(UNIQUE_ICON, color)
}

pub fn index_icon(color: Hsla) -> Icon {
    thin_icon(INDEX_ICON, color)
}

pub fn fk_icon(color: Hsla) -> Icon {
    // Same size as the PK badge (two letters).
    thin_icon(FK_ICON, color).w(px(15.5)).h(px(12.))
}

pub fn check_icon(color: Hsla) -> Icon {
    thin_icon(CHECK_ICON, color)
}

pub fn new_row_icon(color: Hsla) -> Icon {
    thin_icon(NEW_ICON, color)
}

pub fn grip_icon(color: Hsla) -> Icon {
    thin_icon(GRIP_ICON, color)
}

pub fn moved_up_icon(color: Hsla) -> Icon {
    thin_icon(MOVED_UP_ICON, color)
}

pub fn moved_down_icon(color: Hsla) -> Icon {
    thin_icon(MOVED_DOWN_ICON, color)
}

pub fn edit_icon(color: Hsla) -> Icon {
    thin_icon(EDIT_ICON, color)
}

/// Revert glyph (Lucide rotate-ccw): abandons a row's pending edits.
const REVERT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/></svg>"#;

pub fn revert_icon(color: Hsla) -> Icon {
    thin_icon(REVERT_ICON, color)
}

/// Rounded, bordered container used by every panel in the workspace.
pub fn card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .size_full()
        .overflow_hidden()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius_lg)
        .bg(theme.background)
}

pub fn card_title(title: impl Into<SharedString>) -> Div {
    let title = title.into();
    div().px_3().pt_3().pb_2().child(
        selectable_text("card-title-label", &title)
            .text_base()
            .font_semibold(),
    )
}

/// Dialog title bar: soft gray bg + bottom border, full-bleed under DialogTitle paddings.
/// Pair with `.pt_0().overflow_hidden()` on the dialog so the bar meets the top edge.
pub fn dialog_title(title: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let title = title.into();
    div()
        .ml(-px(16.))
        .mr(-px(16.))
        .pl(px(16.))
        .pr(px(40.))
        .py(px(12.))
        .bg(theme.muted)
        .border_b_1()
        .border_color(theme.border)
        .rounded_tl(theme.radius_lg)
        .rounded_tr(theme.radius_lg)
        .child(
            selectable_text("dialog-title-label", &title)
                .text_base()
                .font_semibold(),
        )
}

/// Plain text that can be selected and copied with the mouse.
pub fn selectable_text(id: impl Into<ElementId>, text: &str) -> TextView {
    TextView::markdown(id, plain_markdown(text))
        .selectable(true)
        .selection_format(SelectionFormat::Plain)
}

/// Selectable text; when `query` is non-empty, matches are highlighted (inline code style).
pub fn selectable_highlighted_text(id: impl Into<ElementId>, text: &str, query: &str) -> TextView {
    let view = TextView::markdown(id, highlighted_markdown(text, query))
        .selectable(true)
        .selection_format(SelectionFormat::Plain);
    if query.is_empty() {
        return view;
    }
    view.style(TextViewStyle::default().inline_code(HighlightStyle {
        color: Some(ui_theme::filter_match_text()),
        background_color: Some(ui_theme::filter_match_background()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    }))
}

/// Selectable text with a brief foreground-color flash (copy feedback).
/// Color only — same markdown/plain layout as [`selectable_text`], no bg or size change.
pub fn selectable_flash_text(id: impl Into<ElementId>, text: &str) -> TextView {
    TextView::markdown(id, plain_markdown(text))
        .selectable(true)
        .selection_format(SelectionFormat::Plain)
        .text_color(ui_theme::filter_match_text())
}

/// Markdown that renders `text` verbatim: punctuation escaped, line breaks kept.
fn plain_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("  \n"),
            c if c.is_ascii_punctuation() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// Escaped markdown with `query` matches wrapped in inline code for highlight styling.
fn highlighted_markdown(text: &str, query: &str) -> String {
    let ranges = match_ranges(text, query);
    if ranges.is_empty() {
        return plain_markdown(text);
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut last = 0;
    for range in ranges {
        if last < range.start {
            out.push_str(&plain_markdown(&text[last..range.start]));
        }
        // Inline code: strip backticks so the fence stays closed.
        let piece = text[range.clone()].replace('`', "");
        out.push('`');
        out.push_str(&piece);
        out.push('`');
        last = range.end;
    }
    if last < text.len() {
        out.push_str(&plain_markdown(&text[last..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{highlighted_markdown, plain_markdown};

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            plain_markdown("error *1045*: user_name 'root'@`x`\nnext"),
            "error \\*1045\\*\\: user\\_name \\'root\\'\\@\\`x\\`  \nnext"
        );
    }

    #[test]
    fn wraps_matches_in_inline_code() {
        assert_eq!(highlighted_markdown("order_no", "no"), "order\\_`no`");
        assert_eq!(highlighted_markdown("order_no", ""), "order\\_no");
    }
}

/// `sql` on one line, its runs of whitespace (newlines included) collapsed to a space.
pub fn one_line(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}
