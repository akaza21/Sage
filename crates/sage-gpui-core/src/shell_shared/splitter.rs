//! Linear-style smooth-faded interactive pane resize & click-to-collapse handles.
//!
//! Quiet at rest; on hover or drag illuminates a `1.5px` neutral hairline that fades
//! smoothly to transparent at both ends, with `ResizeLeftRight` / `ResizeUpDown` cursor
//! and click-to-collapse support.

use gpui::{
    App, AppContext as _, ClickEvent, Div, Empty, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, hsla, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};

use gpui_component::h_flex;

use crate::theme::SagePalette;

pub const SPLITTER_WIDTH_PX: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitterKind {
    SurfaceSidebar,
    AgentSidebar,
    AgentOverview,
    AgentRightPane,
    AgentSplitChats,
    EditorToolRail,
    EditorPanel,
    EditorSides,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitterDrag {
    pub kind: SplitterKind,
}

fn faded_hairline_colors(palette: SagePalette, active: bool) -> (gpui::Hsla, gpui::Hsla) {
    let (lightness, alpha) = match (palette.is_dark, active) {
        (true, true) => (1.0, 0.56),
        (true, false) => (1.0, 0.38),
        (false, true) => (0.0, 0.44),
        (false, false) => (0.0, 0.28),
    };
    let line = |alpha| hsla(0.0, 0.0, lightness, alpha);
    (line(0.0), line(alpha))
}

fn faded_half(
    id: &'static str,
    angle: f32,
    peak_at: f32,
    active: bool,
    palette: SagePalette,
) -> Div {
    let (clear, peak) = faded_hairline_colors(palette, active);
    let fade = linear_gradient(
        angle,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak, peak_at),
    );
    div().flex_1().map(|half| {
        if active {
            half.bg(fade)
        } else {
            half.group_hover(id, move |half| half.bg(fade))
        }
    })
}

fn seam(id: &'static str, kind: SplitterKind) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .group(id)
        .flex_shrink_0()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_drag(SplitterDrag { kind }, |_, _, _, cx| cx.new(|_| Empty))
}

/// Renders an `8px` vertical drag-resize seam with a Linear-style faded neutral hairline
/// on hover/drag.
pub fn render_vertical_splitter(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
) -> impl IntoElement {
    render_vertical_splitter_with_click(
        id,
        kind,
        active,
        palette,
        None::<fn(&ClickEvent, &mut Window, &mut App)>,
    )
}

/// Renders an `8px` vertical drag-resize seam that also supports click-to-collapse.
pub fn render_vertical_splitter_with_click(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
    on_click: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
) -> impl IntoElement {
    seam(id, kind)
        .w(px(SPLITTER_WIDTH_PX))
        .h_full()
        .flex_col()
        .justify_center()
        .cursor_col_resize()
        .when_some(on_click, |el, cb| el.on_click(cb))
        .child(faded_half(id, 180.0, 0.5, active, palette).w(px(1.5)))
        .child(faded_half(id, 0.0, 0.5, active, palette).w(px(1.5)))
}

pub fn render_horizontal_splitter(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    seam(id, kind)
        .w_full()
        .h(px(SPLITTER_WIDTH_PX))
        .cursor_row_resize()
        .child(faded_half(id, 90.0, 1.0, active, palette).h(px(1.5)))
        .child(faded_half(id, 270.0, 1.0, active, palette).h(px(1.5)))
}
