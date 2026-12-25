use alacritty_terminal::term::cell::Flags as CellFlags;
use gpui::{
    BorderStyle, Bounds, Edges, FontStyle, FontWeight, IntoElement, SharedString,
    StrikethroughStyle, Styled as _, TextAlign, TextRun, UnderlineStyle, canvas, fill, font, point,
    px, quad, size, transparent_black,
};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::ansi::{CellSpan, TerminalGridSnapshot};
use super::cells::CellMetrics;

const DIMMED: f32 = 0.65;

pub(super) fn render_cell_grid_canvas(
    snapshot: TerminalGridSnapshot,
    palette: SagePalette,
    focused: bool,
    cell: CellMetrics,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let place = |span: CellSpan| {
                let corner = point(
                    px(span.col as f32 * cell.width),
                    px(span.row as f32 * cell.height),
                );
                let area = size(px(span.width as f32 * cell.width), px(cell.height));
                Bounds::new(bounds.origin + corner, area)
            };
            for (span, color) in &snapshot.fills {
                window.paint_quad(fill(place(*span), *color));
            }
            for run in &snapshot.texts {
                let has = |flag| run.flags.contains(flag);
                let mut font = font(MONO_FONT_FAMILY);
                if has(CellFlags::BOLD) {
                    font.weight = FontWeight::BOLD;
                }
                if has(CellFlags::ITALIC) {
                    font.style = FontStyle::Italic;
                }
                let color = if has(CellFlags::DIM) {
                    run.color.opacity(DIMMED)
                } else {
                    run.color
                };
                let style = TextRun {
                    len: run.text.len(),
                    font,
                    color,
                    background_color: None,
                    underline: has(CellFlags::UNDERLINE).then_some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: has(CellFlags::STRIKEOUT).then_some(StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(color),
                    }),
                };
                let cells = if has(CellFlags::WIDE_CHAR) { 2.0 } else { 1.0 };
                let shaped = window.text_system().shape_line(
                    SharedString::from(run.text.clone()),
                    px(cell.font_size),
                    &[style],
                    Some(px(cell.width * cells)),
                );
                let at = place(run.span).origin;
                _ = shaped.paint(at, px(cell.height), TextAlign::Left, None, window, cx);
            }
            if !focused && let Some(cursor) = snapshot.cursor {
                window.paint_quad(quad(
                    place(cursor),
                    px(1.0),
                    transparent_black(),
                    Edges::all(px(1.0)),
                    palette.accent,
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .size_full()
}
