use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, input::EditorState};
use gpui_kit::*;

use crate::sql::{executable_statement_ranges, statement_at};
use crate::ui::theme;

const MARKER_WIDTH: Pixels = px(2.);
/// Column at the gutter's left edge holding the run button of the highlighted statement.
const RUN_COLUMN_WIDTH: Pixels = px(20.);
const RUN_ICON_SIZE: Pixels = px(12.);
/// Space between the run column and the line numbers.
const NUMBER_PADDING_LEFT: Pixels = px(18.);
/// Space between the line numbers and the gutter's right edge (marker).
const NUMBER_PADDING_RIGHT: Pixels = px(6.);
const MIN_DIGITS: usize = 2;
/// Where the editor draws its first column when its own line numbers are
/// off: the code-editor left padding plus the reserved gutter margin (both
/// 6px in gpui-component).
pub const EDITOR_TEXT_INSET: Pixels = px(12.);
/// Space between the line-number gutter and the SQL text.
pub const EDITOR_GAP: Pixels = px(8.);

/// Statement ranges and line starts of the editor text, recomputed on edits.
#[derive(Default)]
pub struct SqlOutline {
    statements: Vec<Range<usize>>,
    line_starts: Vec<usize>,
}

impl SqlOutline {
    pub fn new(text: &str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            statements: executable_statement_ranges(text),
            line_starts,
        }
    }

    fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    fn line_of(&self, offset: usize) -> usize {
        self.line_starts
            .partition_point(|&s| s <= offset)
            .saturating_sub(1)
    }

    /// Byte range of the statement under `offset`.
    pub fn statement_range_at(&self, offset: usize) -> Option<Range<usize>> {
        Some(self.statements[statement_at(&self.statements, offset)?].clone())
    }

    /// The closest statement by line distance. Ties resolve to the later statement.
    pub fn nearest_statement_range(&self, offset: usize) -> Option<Range<usize>> {
        let line = self.line_of(offset);
        let mut nearest = None;
        for range in &self.statements {
            let first_line = self.line_of(range.start);
            let last_line = self.line_of(range.end.saturating_sub(1));
            let distance = if line < first_line {
                first_line - line
            } else {
                line.saturating_sub(last_line)
            };
            if nearest.is_none_or(|(_, best_distance)| distance <= best_distance) {
                nearest = Some((range, distance));
            }
        }
        nearest.map(|(range, _)| range.clone())
    }

    /// Combined byte range of all statements that overlap `selection`.
    pub fn statement_range_for_selection(&self, selection: Range<usize>) -> Option<Range<usize>> {
        let first = self
            .statements
            .iter()
            .position(|range| range.start < selection.end && selection.start < range.end)?;
        let last = self
            .statements
            .iter()
            .rposition(|range| range.start < selection.end && selection.start < range.end)?;
        Some(self.statements[first].start..self.statements[last].end)
    }

    /// First and last line of the block that runs from the gutter: the selected text
    /// (`selected`, at `selection`, trimmed) unless it is blank, otherwise the statement
    /// under `cursor`.
    fn active_lines(
        &self,
        selection: Range<usize>,
        selected: &str,
        cursor: usize,
    ) -> Option<(usize, usize)> {
        let trimmed = selected.trim_start();
        let range = if trimmed.trim_end().is_empty() {
            self.statement_range_at(cursor)?
        } else {
            let start = selection.start + selected.len() - trimmed.len();
            start..start + trimmed.trim_end().len()
        };
        Some((
            self.line_of(range.start),
            self.line_of(range.end.saturating_sub(1)),
        ))
    }
}

/// Line-number gutter drawn by the app instead of the editor, so its width,
/// colors and spacing are ours. It also highlights the rows of the statement
/// under the caret, with a marker on its right edge.
///
/// Rows are aligned with the editor through its line height and scroll
/// offset, which assumes soft wrap and folding are off.
pub struct Gutter {
    pub width: Pixels,
    font_size: Pixels,
    font: Font,
}

pub struct LineNumberGutter {
    pub width: Pixels,
    line_count: usize,
    font_size: Pixels,
    font: Font,
}

pub struct CurrentLineHighlight;

impl CurrentLineHighlight {
    pub fn render(editor: Entity<EditorState>) -> impl IntoElement {
        canvas(
            move |_, _, cx| {
                let state = editor.read(cx);
                let line_height = state.line_height()?;
                let top = state.input_bounds().origin.y + state.scroll_offset().y;
                let current_line = state
                    .value()
                    .get(..state.cursor())
                    .unwrap_or_default()
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count();
                Some((line_height, top + line_height * current_line as f32))
            },
            move |bounds, data, window, _| {
                let Some((line_height, line_top)) = data else {
                    return;
                };
                let row = Bounds::new(
                    point(bounds.left(), line_top),
                    size(bounds.size.width, line_height),
                );
                if row.intersects(&bounds) {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        window.paint_quad(fill(row, theme::active_statement_background()));
                    });
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl LineNumberGutter {
    pub fn measure(line_count: usize, window: &mut Window, cx: &App) -> Self {
        let font = font(cx.theme().mono_font_family.clone());
        let font_size = cx.theme().mono_font_size;
        let digits = line_count.max(1).to_string().len().max(MIN_DIGITS);
        let number_width = shape(
            &"0".repeat(digits),
            &font,
            font_size,
            gpui_kit::black(),
            window,
        )
        .width;
        Self {
            width: NUMBER_PADDING_LEFT + number_width + NUMBER_PADDING_RIGHT,
            line_count,
            font_size,
            font,
        }
    }

    pub fn render(self, editor: Entity<EditorState>) -> impl IntoElement {
        canvas(
            move |_, _, cx| {
                let state = editor.read(cx);
                let line_height = state.line_height()?;
                let top = state.input_bounds().origin.y + state.scroll_offset().y;
                let current_line = state
                    .value()
                    .get(..state.cursor())
                    .unwrap_or_default()
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count();
                Some((line_height, top, top + line_height * current_line as f32))
            },
            move |bounds, data, window, cx| {
                let Some((line_height, top, current_line_top)) = data else {
                    return;
                };
                let number_right = bounds.right() - NUMBER_PADDING_RIGHT;
                let first = (((bounds.top() - top) / line_height).floor().max(0.)) as usize;
                let last = (((bounds.bottom() - top) / line_height).ceil().max(0.) as usize)
                    .min(self.line_count.saturating_sub(1));
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    window.paint_quad(fill(bounds, theme::gutter_background()));
                    let current_row = Bounds::new(
                        point(bounds.left(), current_line_top),
                        size(bounds.size.width, line_height),
                    );
                    if current_row.intersects(&bounds) {
                        window.paint_quad(fill(current_row, theme::active_statement_background()));
                    }
                    if first > last {
                        return;
                    }
                    for line in first..=last {
                        let label = (line + 1).to_string();
                        let shaped = shape(
                            &label,
                            &self.font,
                            self.font_size,
                            theme::line_number(),
                            window,
                        );
                        shaped
                            .paint(
                                point(number_right - shaped.width, top + line_height * line as f32),
                                line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            )
                            .ok();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .h_full()
        .w(self.width)
    }
}

impl Gutter {
    pub fn measure(outline: &SqlOutline, window: &mut Window, cx: &App) -> Self {
        let font = font(cx.theme().mono_font_family.clone());
        let font_size = cx.theme().mono_font_size;
        let digits = outline.line_count().to_string().len().max(MIN_DIGITS);
        let number_width = shape(
            &"0".repeat(digits),
            &font,
            font_size,
            gpui_kit::black(),
            window,
        )
        .width;
        Self {
            width: RUN_COLUMN_WIDTH + NUMBER_PADDING_LEFT + number_width + NUMBER_PADDING_RIGHT,
            font_size,
            font,
        }
    }

    /// `on_run` is called when the run button of the highlighted statement is clicked.
    pub fn render(
        self,
        editor: Entity<EditorState>,
        outline: Rc<SqlOutline>,
        on_run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let width = self.width;
        let prepaint_editor = editor.clone();
        let prepaint_outline = outline.clone();
        let on_run = Rc::new(on_run);
        canvas(
            move |bounds, window, cx| {
                let button = run_button_bounds(bounds, &prepaint_editor, &prepaint_outline, cx)?;
                Some((button, window.insert_hitbox(button, HitboxBehavior::Normal)))
            },
            move |bounds, run_button, window, cx| {
                self.paint(bounds, &editor, &outline, window, cx);
                if let Some((button, hitbox)) = run_button {
                    paint_run_button(button, hitbox, on_run.clone(), bounds, window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .h_full()
        .w(width)
    }

    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        editor: &Entity<EditorState>,
        outline: &SqlOutline,
        window: &mut Window,
        cx: &mut App,
    ) {
        let state = editor.read(cx);
        let Some(line_height) = state.line_height() else {
            return;
        };
        let active = active_lines(state, outline);
        let top = state.input_bounds().origin.y + state.scroll_offset().y;
        let row_y = |line: usize| top + line_height * line as f32;
        let number_right = bounds.right() - NUMBER_PADDING_RIGHT;

        let line_count = outline.line_count();
        let first = (((bounds.top() - top) / line_height).floor().max(0.)) as usize;
        let last = (((bounds.bottom() - top) / line_height).ceil().max(0.) as usize)
            .min(line_count.saturating_sub(1));

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, theme::gutter_background()));

            if let Some((start, end)) = active {
                let (y0, y1) = (row_y(start), row_y(end + 1));
                window.paint_quad(fill(
                    Bounds::from_corners(point(bounds.left(), y0), point(bounds.right(), y1)),
                    theme::active_statement_background(),
                ));
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(bounds.right() - MARKER_WIDTH, y0),
                        point(bounds.right(), y1),
                    ),
                    theme::active_statement_marker(),
                ));
            }

            if first > last {
                return;
            }
            for line in first..=last {
                let label = (line + 1).to_string();
                let shaped = shape(
                    &label,
                    &self.font,
                    self.font_size,
                    theme::line_number(),
                    window,
                );
                let origin = point(number_right - shaped.width, row_y(line));
                shaped
                    .paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
        });
    }
}

fn active_lines(state: &EditorState, outline: &SqlOutline) -> Option<(usize, usize)> {
    let selection = state.selected_range();
    let selected = match selection.is_empty() {
        true => String::new(),
        false => state.selected_text().to_string(),
    };
    outline.active_lines(selection, &selected, state.cursor())
}

/// The run button sits on the first line of the selection or of the statement under the caret.
fn run_button_bounds(
    gutter: Bounds<Pixels>,
    editor: &Entity<EditorState>,
    outline: &SqlOutline,
    cx: &App,
) -> Option<Bounds<Pixels>> {
    let state = editor.read(cx);
    let line_height = state.line_height()?;
    let (start, _) = active_lines(state, outline)?;
    let top = state.input_bounds().origin.y + state.scroll_offset().y + line_height * start as f32;
    let bounds = Bounds::new(
        point(gutter.left(), top),
        size(RUN_COLUMN_WIDTH, line_height),
    );
    // Scrolled out of view: no button, so nothing invisible can be clicked.
    (bounds.bottom() > gutter.top() && bounds.top() < gutter.bottom()).then_some(bounds)
}

fn paint_run_button(
    button: Bounds<Pixels>,
    hitbox: Hitbox,
    on_run: Rc<dyn Fn(&mut Window, &mut App)>,
    gutter: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let hovered = hitbox.is_hovered(window);
    let color = if hovered {
        cx.theme().success_hover
    } else {
        cx.theme().success
    };
    let icon = Bounds::centered_at(button.center(), size(RUN_ICON_SIZE, RUN_ICON_SIZE));
    window.with_content_mask(Some(ContentMask { bounds: gutter }), |window| {
        if let Some(triangle) = run_triangle(icon) {
            window.paint_path(triangle, color);
        }
    });
    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && hitbox.is_hovered(window)
        {
            cx.stop_propagation();
            on_run(window, cx);
        }
    });
}

/// A solid play triangle pointing right, nudged right so it looks centred in `icon`.
fn run_triangle(icon: Bounds<Pixels>) -> Option<Path<Pixels>> {
    let (w, h) = (icon.size.width, icon.size.height);
    let left = icon.origin.x + w * 0.2;
    let mut path = PathBuilder::fill();
    path.move_to(point(left, icon.origin.y + h * 0.08));
    path.line_to(point(icon.origin.x + w * 0.95, icon.origin.y + h * 0.5));
    path.line_to(point(left, icon.origin.y + h * 0.92));
    path.close();
    path.build().ok()
}

fn shape(text: &str, font: &Font, size: Pixels, color: Hsla, window: &mut Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_string().into(), size, &[run], None)
}

#[cfg(test)]
mod tests {
    use super::SqlOutline;

    #[test]
    fn active_lines_cover_the_selection_or_the_statement_at_the_caret() {
        let text = "-- a\nSTART TRANSACTION;\n\nDELETE FROM t\n WHERE id = 1;\n\nCOMMIT;\n";
        let outline = SqlOutline::new(text);
        assert_eq!(outline.active_lines(0..0, "", 0), Some((0, 1)));
        assert_eq!(
            outline.active_lines(0..0, "", text.find("WHERE").unwrap()),
            Some((3, 4))
        );

        let selection = 0..text.len();
        assert_eq!(
            outline.active_lines(selection.clone(), &text[selection], 0),
            Some((0, 6))
        );

        let start = text.find("START").unwrap() - 1;
        let end = text.find("COMMIT").unwrap();
        assert_eq!(
            outline.active_lines(start..end, &text[start..end], end),
            Some((1, 4))
        );

        let blank = text.find("\n\n").unwrap()..text.find("DELETE").unwrap();
        let caret = text.find("DELETE").unwrap();
        assert_eq!(
            outline.active_lines(blank.clone(), &text[blank], caret),
            Some((3, 4))
        );
    }

    #[test]
    fn selection_expands_to_every_overlapping_complete_statement() {
        let text = "SELECT 1;\n\nSELECT * FROM t;\n\nSELECT 3;";
        let outline = SqlOutline::new(text);

        let partial = text.find("FROM").unwrap()..text.find("FROM").unwrap() + 2;
        let range = outline.statement_range_for_selection(partial).unwrap();
        assert_eq!(&text[range], "SELECT * FROM t;");

        let start = text.find("1;").unwrap();
        let end = text.find("3;").unwrap() + 1;
        let range = outline.statement_range_for_selection(start..end).unwrap();
        assert_eq!(&text[range], "SELECT 1;\n\nSELECT * FROM t;\n\nSELECT 3;");
    }

    #[test]
    fn nearest_statement_uses_line_distance_and_prefers_next_on_ties() {
        let text = "SELECT 1;\n\nSELECT 2;\n\nSELECT 3;";
        let outline = SqlOutline::new(text);

        let tie_line = text.find("\n\n").unwrap() + 1;
        let range = outline.nearest_statement_range(tie_line).unwrap();
        assert_eq!(&text[range], "SELECT 2;");

        let after_all = text.len();
        let range = outline.nearest_statement_range(after_all).unwrap();
        assert_eq!(&text[range], "SELECT 3;");
    }
}
