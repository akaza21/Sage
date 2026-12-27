use gpui::{
    Hsla, IntoElement, ParentElement as _, PathBuilder, Pixels, Styled as _, Window, canvas, div,
    point, px,
};

use super::details::SubagentLine;
use crate::theme::{SagePalette, ui_px};
use crate::ui::Status;

const MIDDLE_Y: f32 = 21.0;
const NODE_RADIUS: f32 = 3.2;

fn node_color(status: Status, palette: &SagePalette) -> Hsla {
    match status {
        Status::NeedsInput => palette.warning,
        Status::Running => palette.accent,
        Status::Failed => palette.danger,
        Status::Waiting => palette.text_muted.opacity(0.7),
        Status::Review | Status::Interrupted | Status::Done => palette.text_muted,
    }
}

pub(super) fn subagent_graph(
    subagents: &[SubagentLine],
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let ys: &[f32] = match subagents.len() {
        0 => &[],
        1 => &[MIDDLE_Y],
        2 => &[12.0, 30.0],
        _ => &[7.0, MIDDLE_Y, 35.0],
    };
    let branches: Vec<_> = subagents
        .iter()
        .zip(ys)
        .map(|(agent, &y)| {
            let end = if agent.status == Status::Waiting {
                74.0
            } else {
                112.0
            };
            (y, end, node_color(agent.status, palette))
        })
        .collect();
    let (root, line) = (palette.text_muted, palette.text_muted.opacity(0.5));
    let hidden = subagents.len() - branches.len();
    div()
        .relative()
        .w(px(144.0))
        .h(px(42.0))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
                    paint(window, px(1.3), line, |path| {
                        path.move_to(at(8.0, MIDDLE_Y));
                        path.line_to(at(28.0, MIDDLE_Y));
                        for &(y, end, _) in &branches {
                            path.move_to(at(28.0, MIDDLE_Y));
                            path.cubic_bezier_to(at(56.0, y), at(42.0, MIDDLE_Y), at(37.0, y));
                            path.line_to(at(end, y));
                        }
                    });
                    let nodes = branches
                        .iter()
                        .map(|&(y, end, color)| (end + 3.0, y, color));
                    for (x, y, color) in nodes.chain([(5.0, MIDDLE_Y, root)]) {
                        paint(window, px(1.5), color, |path| {
                            let radii = point(px(NODE_RADIUS), px(NODE_RADIUS));
                            path.move_to(at(x - NODE_RADIUS, y));
                            path.arc_to(radii, px(0.0), false, true, at(x + NODE_RADIUS, y));
                            path.arc_to(radii, px(0.0), false, true, at(x - NODE_RADIUS, y));
                        });
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .children((hidden > 0).then(|| {
            div()
                .absolute()
                .right_0()
                .top(px(12.0))
                .text_size(ui_px(11.0))
                .text_color(palette.text_muted)
                .child(format!("+{hidden}"))
        }))
}

fn paint(window: &mut Window, width: Pixels, color: Hsla, draw: impl FnOnce(&mut PathBuilder)) {
    let mut path = PathBuilder::stroke(width);
    draw(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
