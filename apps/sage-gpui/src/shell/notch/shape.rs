use gpui::{
    AnyElement, App, BoxShadow, Hsla, IntoElement as _, ParentElement as _, PathBuilder, Rgba,
    Stateful, Styled as _, Window, black, canvas, div, point, px,
};

use crate::theme::SagePalette;

pub(super) const REST_HEIGHT: f32 = 28.0;
const COMPACT_VIEWPORT: f32 = 900.0;
const FULL_VIEWPORT: f32 = 1200.0;
const NARROW_WIDTH: f32 = 560.0;
const GAP_TO_BUTTONS: f32 = 10.0;
const GAP_TO_TITLE: f32 = 14.0;
const EAR: f32 = 10.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Shape {
    pub center: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct NotchRoom {
    pub viewport: f32,
    pub left_floor: f32,
    pub buttons_left: f32,
}

impl NotchRoom {
    pub(super) fn shows_only_icon(self) -> bool {
        self.viewport < COMPACT_VIEWPORT || self.rest(0).width < 120.0
    }

    pub(super) fn shows_shortcut(self, waiting: usize) -> bool {
        let rest_w = self.rest(waiting).width;
        (self.viewport >= FULL_VIEWPORT && rest_w >= 220.0)
            || (!self.shows_only_icon() && waiting == 0 && rest_w >= 180.0)
    }

    pub(super) fn rest(self, waiting: usize) -> Shape {
        let min_width = waiting
            .checked_ilog10()
            .map_or(32.0, |tens| 72.0 + 7.0 * tens as f32);
        let preferred = match self.viewport {
            w if w >= FULL_VIEWPORT => 280.0,
            w if w >= COMPACT_VIEWPORT => 200.0,
            _ => min_width,
        };
        let min_center = self.left_floor + GAP_TO_TITLE + preferred / 2.0;
        let max_center = self.buttons_left - GAP_TO_BUTTONS - preferred / 2.0;
        let (width, center) = if max_center >= min_center {
            (
                preferred,
                (self.viewport / 2.0).clamp(min_center, max_center),
            )
        } else {
            let room = (self.buttons_left - GAP_TO_BUTTONS - self.left_floor - GAP_TO_TITLE)
                .max(min_width);
            let width = room.min(preferred);
            let right_max = self.buttons_left - GAP_TO_BUTTONS - width / 2.0;
            let left_min = self.left_floor + GAP_TO_TITLE + width / 2.0;
            (width, left_min.min(right_max))
        };
        Shape {
            center,
            width,
            height: REST_HEIGHT,
        }
    }

    pub(super) fn grown(self, widest: f32, height: f32) -> Shape {
        let beside_buttons = widest.min(self.viewport - 240.0);
        if beside_buttons < 360.0 {
            let width = self.viewport - 132.0;
            return Shape {
                center: 8.0 + width / 2.0,
                width,
                height,
            };
        }
        Shape {
            center: self.viewport / 2.0,
            width: beside_buttons,
            height,
        }
    }

    pub(crate) fn title_right(self, waiting: usize) -> f32 {
        let rest = self.rest(waiting);
        rest.center - rest.width / 2.0 - GAP_TO_TITLE
    }
}

pub(super) fn is_narrow(width: f32) -> bool {
    width < NARROW_WIDTH
}

pub(super) fn draw(
    frame: Stateful<gpui::Div>,
    shape: Shape,
    palette: &SagePalette,
    layers: Vec<AnyElement>,
) -> Stateful<gpui::Div> {
    let grown = ((shape.height - REST_HEIGHT) / 14.0).clamp(0.0, 1.0);
    let (top_radius, bottom_radius) = (px(8.0 - 8.0 * grown), px(8.0 + 14.0 * grown));
    let ear = EAR * grown;
    frame
        .left(px(shape.center - shape.width / 2.0))
        .top(px(4.0 - 5.0 * grown))
        .w(px(shape.width))
        .h(px(shape.height))
        .rounded_t(top_radius)
        .rounded_b(bottom_radius)
        .shadow(vec![
            BoxShadow::new(px(0.0), px(18.0), black().opacity(0.55 * grown)).blur_radius(px(44.0)),
        ])
        .children((ear > 0.5).then(|| draw_ear(ear, true, palette.notch)))
        .children((ear > 0.5).then(|| draw_ear(ear, false, palette.notch)))
        .child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .rounded_t(top_radius)
                .rounded_b(bottom_radius)
                .border_1()
                .border_color(palette.hairline_strong)
                .bg(mix(palette.row_hover, palette.notch, grown))
                .children(layers),
        )
}

fn draw_ear(size: f32, left: bool, color: Hsla) -> AnyElement {
    let ear = canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _: &mut App| {
            let (outer, inner) = if left {
                (bounds.left(), bounds.right())
            } else {
                (bounds.right(), bounds.left())
            };
            let mut path = PathBuilder::fill();
            path.move_to(point(outer, bounds.top()));
            path.line_to(point(inner, bounds.top()));
            path.line_to(point(inner, bounds.bottom()));
            path.arc_to(
                point(px(size), px(size)),
                px(0.0),
                false,
                !left,
                point(outer, bounds.top()),
            );
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .top(px(1.0))
    .size(px(size));
    if left {
        ear.left(px(1.0 - size)).into_any_element()
    } else {
        ear.right(px(1.0 - size)).into_any_element()
    }
}

fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let blend = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: blend(from.r, to.r),
        g: blend(from.g, to.g),
        b: blend(from.b, to.b),
        a: blend(from.a, to.a),
    }
    .into()
}
