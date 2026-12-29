use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use super::zoom_pan::{ZOOM_STEP, ZoomPanState};
use super::zoom_stage::ZoomStageState;
use crate::theme::{SagePalette, ui_px};
use crate::ui::picks;

pub fn render_stage_zoom_controls(
    id: &str,
    stage: &Entity<ZoomStageState>,
    shown_scale: f32,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let view = stage.read(cx).viewport;
    let percent = (view.scale(shown_scale) * 100.0).round().clamp(1.0, 400.0);
    let is_natural = !view.fit_mode && percent == 100.0;
    let pill = |name, label: SharedString, active, change: fn(&mut ZoomPanState, f32)| {
        let id = format!("{id}-{name}");
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(|| id)
            .h(px(22.0))
            .min_w(px(24.0))
            .px(px(6.0))
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(ui_px(11.0))
            .text_color(p.text_secondary)
            .map(|pill| {
                if active {
                    pill.bg(p.row_selected)
                        .text_color(p.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                } else {
                    pill.hover(|pill| pill.bg(p.row_hover))
                }
            })
            .on_click(picks(stage, move |stage, _, cx| {
                stage.step(|view| change(view, shown_scale), cx);
            }))
            .child(label)
    };
    h_flex()
        .debug_selector(|| format!("{id}-zcontrols"))
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(7.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(pill("zout", "−".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) - ZOOM_STEP);
        }))
        .child(pill(
            "zpct",
            format!("{percent}%").into(),
            is_natural,
            |view, _| *view = ZoomPanState::natural_100(),
        ))
        .child(pill("zin", "+".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) + ZOOM_STEP);
        }))
        .child(pill("zfit", "Fit".into(), view.fit_mode, |view, _| {
            *view = ZoomPanState::default();
        }))
        .into_any_element()
}
