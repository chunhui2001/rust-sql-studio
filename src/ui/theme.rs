use gpui_kit::*;

/// Line-number gutter background of the SQL editor.
pub fn gutter_background() -> Hsla {
    rgb(0xF2F2F2).into()
}

pub fn line_number() -> Hsla {
    rgb(0x7B7B7B).into()
}

/// Gutter rows of the statement under the caret.
pub fn active_statement_background() -> Hsla {
    rgb(0xDEE9F1).into()
}

/// Keyword matches in filtered table names.
pub fn filter_match_text() -> Hsla {
    rgb(0xC2410C).into()
}

pub fn filter_match_background() -> Hsla {
    rgb(0xFEF08A).into()
}

/// Vertical marker at the gutter edge of the statement under the caret.
pub fn active_statement_marker() -> Hsla {
    rgb(0x2985B0).into()
}
