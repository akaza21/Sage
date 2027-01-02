//! The narrow lane right of the code that shows where the changes and the found text of the file are.

use gpui::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, Pixels, Window, canvas, div, fill, point,
    prelude::*, px, size,
};
use gpui_component::RopeExt as _;

use sage_gpui_core::theme::SagePalette;

use super::code_options::{BinnedMark, MarksCacheKey};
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
    let find_matches = &view.find.read(cx).matches;
    let key = MarksCacheKey {
        doc_revision: view.document.read(cx).content_revision,
        changes_revision: view.changes_revision,
        find_ptr: find_matches.as_ptr() as usize,
        find_len: find_matches.len(),
        find_first: find_matches.first().map(|r| r.start),
        find_last: find_matches.last().map(|r| r.end),
        show_changes: view.options.change_bars,
        folded_len: editor.display_map().folded_ranges().len(),
        content_height_bits: f32::from(content).to_bits(),
        lane_height_bits: f32::from(lane.size.height).to_bits(),
        warning_color: palette.warning,
    };

    let mut cache = view.marks_cache.cached.borrow_mut();
    let rebuild = !matches!(cache.as_ref(), Some((cached_key, _)) if *cached_key == key);
    if rebuild {
        let row_height = line_height * (lane.size.height / content);
        let mut marks = Vec::new();
        let mut push = |rows: std::ops::Range<usize>, color| {
            let height_px = f32::from((row_height * rows.len() as f32).max(px(SMALLEST_MARK_PX)));
            let top_offset_px = f32::from(row_height * rows.start as f32);
            marks.push(BinnedMark {
                top_offset_px,
                height_px,
                color,
            });
        };
        if view.options.change_bars {
            let bars = view.gutter_decorations.get_ranges(cx);
            for change in &view.changes {
                if let Some(rows) = view.change_rows(change, &bars, cx) {
                    push(rows, change.color);
                }
            }
        }
        let mut free_from = px(0.0);
        for found in find_matches {
            let line = editor.text().offset_to_position(found.start).line as usize;
            let row = editor.display_map().buffer_line_to_display_row(line);
            let top = row_height * row as f32;
            if top >= free_from {
                push(row..row + 1, palette.warning);
                free_from = top + px(1.0);
            }
        }
        *cache = Some((key, marks));
    }

    let left = lane.right() - px(MARK_RIGHT_PX + MARK_WIDTH_PX);
    if let Some((_, marks)) = cache.as_ref() {
        for mark in marks {
            let bounds = Bounds::new(
                point(left, lane.top() + px(mark.top_offset_px)),
                size(px(MARK_WIDTH_PX), px(mark.height_px)),
            );
            window.paint_quad(fill(bounds, mark.color).corner_radii(px(1.0)));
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
