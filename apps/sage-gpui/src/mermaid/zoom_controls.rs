//! Compact floating zoom pill toolbar (`-` / `%` / `+` / `Fit`) shared by
//! `DiagramCanvas`, `Lightbox`, and `ImageViewer`.

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use super::zoom_pan::ZoomPanState;
use crate::theme::SagePalette;

/// Styling and viewport configuration for [`render_zoom_controls`] (`P3-11`).
pub(super) struct ZoomControlsSpec<'a> {
    pub id: &'a str,
    pub vp: ZoomPanState,
    pub effective_scale: Option<f32>,
    pub palette: SagePalette,
}

/// Renders a reusable compact zoom toolbar (`-` / `100%` / `+` / `Fit`) shared by
/// `DiagramCanvas`, `Lightbox`, and `ImageViewer`.
pub(super) fn render_zoom_controls(
    spec: ZoomControlsSpec<'_>,
    on_out: impl Fn(&mut App) + 'static,
    on_reset_100: impl Fn(&mut App) + 'static,
    on_in: impl Fn(&mut App) + 'static,
    on_fit: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let (id, vp, p) = (spec.id, spec.vp, spec.palette);
    let pct_label = format!("{}%", vp.display_zoom_percent(spec.effective_scale));
    let bar_dbg = format!("{id}-zcontrols");
    h_flex()
        .debug_selector(move || bar_dbg.clone())
        .p(px(2.0))
        .gap(px(2.0))
        .items_center()
        .rounded(px(7.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(zoom_pill(format!("{id}-zout"), "−", false, p, on_out))
        .child(zoom_pill(
            format!("{id}-zpct"),
            &pct_label,
            !vp.fit_mode && vp.zoom_percent() == 100,
            p,
            on_reset_100,
        ))
        .child(zoom_pill(format!("{id}-zin"), "+", false, p, on_in))
        .child(zoom_pill(
            format!("{id}-zfit"),
            "Fit",
            vp.fit_mode,
            p,
            on_fit,
        ))
        .into_any_element()
}

fn zoom_pill(
    id: String,
    label: &str,
    active: bool,
    p: SagePalette,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let dbg = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || dbg.clone())
        .h(px(22.0))
        .min_w(px(24.0))
        .px(px(6.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(if active {
            p.text_primary
        } else {
            p.text_secondary
        })
        .when(active, |d| {
            d.bg(p.row_selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_click(move |_, _, cx| on_click(cx))
        .child(label.to_owned())
        .into_any_element()
}
