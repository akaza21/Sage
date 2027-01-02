use gpui::{
    AnyElement, App, BoxShadow, Hsla, IntoElement as _, ParentElement as _, PathBuilder, Rgba,
    Stateful, Styled as _, Window, black, canvas, div, point, px,
};

use sage_gpui_core::theme::SagePalette;
pub(super) use sage_gpui_core::titlebar_slot::{NotchRoom, REST_HEIGHT, Shape};

const NARROW_WIDTH: f32 = 560.0;
const EAR: f32 = 10.0;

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
