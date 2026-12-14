//! Cell-grid GPU canvas renderer (`T6`): paints batched background quads, fixed-cell shaped
//! attribute runs (wide-char & box-drawing aligned), and focused/unfocused cursor in one pass.

use gpui::{
    Bounds, Edges, Font, FontStyle, FontWeight, IntoElement, Point, SharedString,
    StrikethroughStyle, Styled as _, TextAlign, TextRun, UnderlineStyle, canvas, fill, point, px,
    quad, size,
};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::ansi::TerminalGridSnapshot;

pub(super) fn render_cell_grid_canvas(
    snapshot: TerminalGridSnapshot,
    palette: SagePalette,
    focused: bool,
    font_size: f32,
    line_height: f32,
    cell_width: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let origin = bounds.origin;

            // 1. Batched background quads (cell fills, selection, find matches, focused cursor).
            for rect in &snapshot.bg_rects {
                let x = origin.x + px(rect.start_col as f32 * cell_width);
                let y = origin.y + px(rect.row as f32 * line_height);
                let w = px(rect.col_span as f32 * cell_width);
                let h = px(line_height);
                window.paint_quad(fill(Bounds::new(point(x, y), size(w, h)), rect.color));
            }

            // 2. Shaped attribute runs locked to exact cell columns via `force_width`.
            let base_font = Font {
                family: SharedString::from(MONO_FONT_FAMILY),
                ..Font::default()
            };
            let fs = px(font_size);
            let lh = px(line_height);
            for run in &snapshot.text_runs {
                let mut f = base_font.clone();
                if run.bold {
                    f.weight = FontWeight::BOLD;
                }
                if run.italic {
                    f.style = FontStyle::Italic;
                }
                let color = if run.dim {
                    run.fg.opacity(0.65)
                } else {
                    run.fg
                };
                let tr = TextRun {
                    len: run.text.len(),
                    font: f,
                    color,
                    background_color: None,
                    underline: run.underline.then_some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: run.strikeout.then_some(StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(color),
                    }),
                };
                let force_w = if run.wide {
                    Some(px(cell_width * 2.0))
                } else {
                    Some(px(cell_width))
                };
                let shaped = window.text_system().shape_line(
                    SharedString::from(run.text.clone()),
                    fs,
                    &[tr],
                    force_w,
                );
                let pt = Point::new(
                    origin.x + px(run.start_col as f32 * cell_width),
                    origin.y + px(run.row as f32 * line_height),
                );
                let _ = shaped.paint(pt, lh, TextAlign::Left, None, window, cx);
            }

            // 3. Unfocused outline cursor painted in the same pass.
            if !focused && let Some(cursor) = snapshot.cursor {
                let w = if cursor.wide {
                    cell_width * 2.0
                } else {
                    cell_width
                };
                let cb = Bounds::new(
                    point(
                        origin.x + px(cursor.col as f32 * cell_width),
                        origin.y + px(cursor.row as f32 * line_height),
                    ),
                    size(px(w), lh),
                );
                window.paint_quad(quad(
                    cb,
                    px(1.0),
                    gpui::transparent_black(),
                    Edges::all(px(1.0)),
                    palette.accent,
                    gpui::BorderStyle::Solid,
                ));
            }
        },
    )
    .size_full()
}
