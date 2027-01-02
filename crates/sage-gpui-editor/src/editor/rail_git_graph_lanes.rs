use gpui::{
    AnyElement, BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, Window, canvas, point,
    prelude::*, px, quad, size,
};
use sage_git::commit_graph::GraphCommit;

use sage_gpui_core::theme::SagePalette;

use super::rail_rows::ROW_HEIGHT;

const LANE_WIDTH: f32 = 11.0;
const LAST_LANE: usize = 7;
const LINE_WIDTH: f32 = 1.5;
const DOT_RADIUS: f32 = 4.0;

#[derive(Clone, Default)]
pub(super) struct OpenLanes(Vec<Option<String>>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RowLanes {
    pub(super) dot: usize,
    pub(super) is_merge: bool,
    pub(super) has_child: bool,
    pub(super) has_parent: bool,
    pub(super) passing: Vec<usize>,
    pub(super) joining: Vec<usize>,
    pub(super) leaving: Vec<usize>,
}

impl OpenLanes {
    pub(super) fn place(&mut self, commit: &GraphCommit) -> RowLanes {
        let lanes = &mut self.0;
        let mut joining = Vec::new();
        let mut passing = Vec::new();
        for (lane, awaited) in lanes.iter_mut().enumerate() {
            if awaited.as_ref() == Some(&commit.oid) {
                *awaited = None;
                joining.push(lane);
            } else if awaited.is_some() {
                passing.push(lane);
            }
        }
        let has_child = !joining.is_empty();
        let dot = if has_child {
            joining.remove(0)
        } else {
            free_lane(lanes)
        };
        let mut parents = commit.parents.iter();
        let first = parents.next();
        lanes[dot] = first.cloned();
        let leaving = parents
            .map(|parent| {
                let open = lanes.iter().position(|it| it.as_ref() == Some(parent));
                open.unwrap_or_else(|| {
                    let lane = free_lane(lanes);
                    lanes[lane] = Some(parent.clone());
                    lane
                })
            })
            .collect();
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        RowLanes {
            dot,
            is_merge: commit.parents.len() > 1,
            has_child,
            has_parent: first.is_some(),
            passing,
            joining,
            leaving,
        }
        .kept_narrow()
    }
}

fn free_lane(lanes: &mut Vec<Option<String>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

impl RowLanes {
    fn kept_narrow(mut self) -> Self {
        self.dot = self.dot.min(LAST_LANE);
        for lanes in [&mut self.passing, &mut self.joining, &mut self.leaving] {
            lanes
                .iter_mut()
                .for_each(|lane| *lane = (*lane).min(LAST_LANE));
            lanes.sort_unstable();
            lanes.dedup();
        }
        self
    }

    pub(super) fn render(&self, palette: SagePalette) -> AnyElement {
        let row = self.clone();
        let all = [&row.passing, &row.joining, &row.leaving];
        let widest = all
            .into_iter()
            .flatten()
            .fold(row.dot.max(1), |a, b| a.max(*b));
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| row.paint(bounds.origin, palette, window),
        )
        .w(px((widest + 2) as f32 * LANE_WIDTH))
        .h(px(ROW_HEIGHT))
        .flex_shrink_0()
        .into_any_element()
    }

    fn paint(&self, origin: Point<Pixels>, palette: SagePalette, window: &mut Window) {
        let at = |lane: f32, y: f32| origin + point(px((lane + 1.0) * LANE_WIDTH), px(y));
        let middle = ROW_HEIGHT / 2.0;
        let dot = self.dot as f32;
        let mut line = |color: Hsla, from, to, bend: Option<[Point<Pixels>; 2]>| {
            let mut path = PathBuilder::stroke(px(LINE_WIDTH));
            path.move_to(from);
            match bend {
                Some([a, b]) => path.cubic_bezier_to(to, a, b),
                None => path.line_to(to),
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        };
        for lane in &self.passing {
            let x = *lane as f32;
            line(
                lane_color(*lane, palette),
                at(x, 0.0),
                at(x, ROW_HEIGHT),
                None,
            );
        }
        for (lanes, edge, near_edge) in [
            (&self.joining, 0.0, 8.0),
            (&self.leaving, ROW_HEIGHT, ROW_HEIGHT - 8.0),
        ] {
            for lane in lanes {
                let x = *lane as f32;
                let bend = [at(dot + (x - dot) * 0.64, middle), at(x, near_edge)];
                line(
                    lane_color(*lane, palette),
                    at(dot, middle),
                    at(x, edge),
                    Some(bend),
                );
            }
        }
        let color = lane_color(self.dot, palette);
        if self.has_child {
            line(color, at(dot, 0.0), at(dot, middle), None);
        }
        if self.has_parent {
            line(color, at(dot, middle), at(dot, ROW_HEIGHT), None);
        }
        let radius = DOT_RADIUS + LINE_WIDTH / 2.0;
        let corner = at(dot, middle) - point(px(radius), px(radius));
        window.paint_quad(quad(
            Bounds::new(corner, size(px(radius * 2.0), px(radius * 2.0))),
            px(radius),
            if self.is_merge { palette.card } else { color },
            px(LINE_WIDTH),
            color,
            BorderStyle::Solid,
        ));
    }
}

const fn lane_color(lane: usize, palette: SagePalette) -> Hsla {
    [
        palette.accent,
        palette.pr_merged,
        palette.success,
        palette.warning,
        palette.danger,
    ][lane % 5]
}
