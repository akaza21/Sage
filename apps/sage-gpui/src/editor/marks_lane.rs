//! The narrow lane right of the code that shows where the changes and the found text of the file are.

use gpui::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, Pixels, Window, canvas, div, fill, point,
    prelude::*, px, size,
};
use gpui_component::RopeExt as _;

use crate::theme::SagePalette;

use super::code_tab::CodeTabView;

pub(super) const LANE_WIDTH_PX: f32 = 12.0;
const MARK_WIDTH_PX: f32 = 5.0;
const MARK_RIGHT_PX: f32 = 2.0;
const SMALLEST_MARK_PX: f32 = 4.0;

pub(super) fn marks_lane(palette: SagePalette, cx: &Context<CodeTabView>) -> impl IntoElement {
    let view = cx.entity();
    div()
        .id("marks-lane")
        .debug_selector(|| "marks-lane".into())
        .absolute()
        .top_0()
        .right_0()
        .h_full()
        .w(px(LANE_WIDTH_PX))
        .border_l_1()
        .border_color(palette.hairline)
        .on_mouse_down(MouseButton::Left, cx.listener(CodeTabView::scroll_to_lane))
        .child(
            canvas(
                |_, _, _| (),
                move |lane, (), window, cx| draw_marks(&view, lane, palette, window, cx),
            )
            .size_full(),
        )
}

fn draw_marks(
    view: &Entity<CodeTabView>,
    lane: Bounds<Pixels>,
    palette: SagePalette,
    window: &mut Window,
    cx: &gpui::App,
) {
    let view = view.read(cx);
    let editor = view.editor.read(cx);
    let Some(line_height) = editor.line_height() else {
        return;
    };
    let content = px(editor.content_height_f64() as f32).max(lane.size.height);
    let row_height = line_height * (lane.size.height / content);
    let mut draw = |rows: std::ops::Range<usize>, color| {
        let height = (row_height * rows.len() as f32).max(px(SMALLEST_MARK_PX));
        let left = lane.right() - px(MARK_RIGHT_PX + MARK_WIDTH_PX);
        let top = lane.top() + row_height * rows.start as f32;
        let mark = Bounds::new(point(left, top), size(px(MARK_WIDTH_PX), height));
        window.paint_quad(fill(mark, color).corner_radii(px(1.0)));
    };
    if view.options.change_bars {
        let bars = view.gutter_decorations.get_ranges(cx);
        for change in &view.changes {
            if let Some(rows) = view.change_rows(change, &bars, cx) {
                draw(rows, change.color);
            }
        }
    }
    let mut free_from = px(0.0);
    for found in &view.find.read(cx).matches {
        let line = editor.text().offset_to_position(found.start).line as usize;
        let row = editor.display_map().buffer_line_to_display_row(line);
        let top = row_height * row as f32;
        if top >= free_from {
            draw(row..row + 1, palette.warning);
            free_from = top + px(1.0);
        }
    }
}

impl CodeTabView {
    fn scroll_to_lane(&mut self, click: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let lane = self.body_bounds.get();
        let share = f64::from((click.position.y - lane.top()) / lane.size.height);
        let half_view = f64::from(f32::from(lane.size.height)) / 2.0;
        self.editor.update(cx, |editor, cx| {
            let middle = editor.content_height_f64() * share;
            editor.set_scroll_y_f64((half_view - middle).min(0.0), cx);
        });
    }
}
