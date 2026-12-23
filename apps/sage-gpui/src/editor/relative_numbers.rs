//! Line numbers that count up and down from the cursor, drawn over the hidden ones of the text field.

use gpui::{Entity, IntoElement, Styled as _, TextAlign, canvas, point, px, transparent_black};
use gpui_base::input::EditorLineNumberRenderer as _;
use gpui_component::RopeExt as _;
use gpui_component::input::{EditorState, GutterStyle};

const GAP_PX: f32 = 6.0;
const FOLD_ARROW_PX: f32 = 18.0;

pub(super) fn hidden_numbers() -> GutterStyle {
    GutterStyle::default()
        .with_gap(px(GAP_PX))
        .with_line_number_color(transparent_black())
        .with_active_line_number_color(transparent_black())
}

pub(super) fn relative_numbers(editor: &Entity<EditorState>, folding: bool) -> impl IntoElement {
    let editor = editor.clone();
    let before_text = px(GAP_PX + if folding { FOLD_ARROW_PX } else { 0.0 });
    let draw = move |_, (), window: &mut gpui::Window, cx: &mut gpui::App| {
        let shown = editor.read(cx);
        let cursor_line = shown.cursor_position().line as usize;
        let edge = shown.scroll_offset().x + before_text;
        let rows = shown.visible_row_range().unwrap_or_default();
        let rows = rows.filter(|line| !shown.display_map().is_buffer_line_hidden(*line));
        let line_starts = rows.map(|line| {
            let start = shown.text().line_start_offset(line);
            Some((line, shown.range_to_bounds(&(start..start))?.origin))
        });
        let lines: Vec<_> = line_starts.flatten().collect();
        let (style, numbers) = (window.text_style(), GutterStyle::default());
        let baseline = numbers.resolve_line_number_baseline_offset(&style, window);
        for (line, text_start) in lines {
            let is_cursor_line = line == cursor_line;
            let number = if is_cursor_line {
                line + 1
            } else {
                line.abs_diff(cursor_line)
            };
            let number = numbers.shape_line_number(number, is_cursor_line, &style, window, cx);
            let at = point(text_start.x - edge - number.width, text_start.y + baseline);
            let _ = number.paint(at, window.line_height(), TextAlign::Left, None, window, cx);
        }
    };
    canvas(|_, _, _| (), draw).absolute().size_full()
}
