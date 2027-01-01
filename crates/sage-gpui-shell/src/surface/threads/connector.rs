use gpui::{
    AnyElement, Hsla, IntoElement as _, PathBuilder, Pixels, Styled as _, Window, canvas, point, px,
};

use sage_gpui_core::theme::SagePalette;

pub(super) const GROUP_RADIUS_PX: f32 = 10.0;
pub(super) const INNER_RADIUS_PX: f32 = 9.0;
pub(super) const GROUP_PAD_PX: f32 = 4.0;
pub(super) const TRUNK_X_PX: f32 = 16.5;
pub(super) const ELBOW_R_PX: f32 = 8.0;
pub(super) const CONNECTOR_END_X_PX: f32 = 31.0;
const KAPPA: f32 = 0.552_284_8;

pub(super) fn parent_trunk_tail(trunk_x: f32, start_y: f32, palette: SagePalette) -> AnyElement {
    let color = connector_color(palette);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let bottom = f32::from(bounds.size.height);
            if bottom <= start_y {
                return;
            }
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            paint_stroke(window, px(1.25), color, |path| {
                path.move_to(at(trunk_x, start_y));
                path.line_to(at(trunk_x, bottom));
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(super) fn tree_connector(
    trunk_x: f32,
    mid_y: f32,
    elbow_r: f32,
    end_x: f32,
    last: bool,
    palette: SagePalette,
) -> AnyElement {
    let color = connector_color(palette);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let height = f32::from(bounds.size.height);
            let r = elbow_r.min(mid_y).min((end_x - trunk_x).max(0.0));
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            let draw_elbow = |path: &mut PathBuilder| {
                path.cubic_bezier_to(
                    at(trunk_x + r, mid_y),
                    at(trunk_x, mid_y - r + KAPPA * r),
                    at(trunk_x + r - KAPPA * r, mid_y),
                );
                path.line_to(at(end_x, mid_y));
            };
            paint_stroke(window, px(1.25), color, |path| {
                if last {
                    path.move_to(at(trunk_x, 0.0));
                    path.line_to(at(trunk_x, mid_y - r));
                    draw_elbow(path);
                } else {
                    path.move_to(at(trunk_x, 0.0));
                    path.line_to(at(trunk_x, height));
                    path.move_to(at(trunk_x, mid_y - r));
                    draw_elbow(path);
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn connector_color(palette: SagePalette) -> Hsla {
    palette
        .text_muted
        .opacity(if palette.is_dark { 0.48 } else { 0.42 })
}

fn paint_stroke(
    window: &mut Window,
    width: Pixels,
    color: Hsla,
    draw: impl FnOnce(&mut PathBuilder),
) {
    let mut path = PathBuilder::stroke(width);
    draw(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
