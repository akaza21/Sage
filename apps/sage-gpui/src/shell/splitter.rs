//! Linear-style smooth-faded interactive pane resize & click-to-collapse handles.
//!
//! Quiet at rest; on hover or drag illuminates a `1.5px` neutral hairline that fades
//! smoothly to transparent at both ends, with `ResizeLeftRight` / `ResizeUpDown` cursor
//! and click-to-collapse support.

use gpui::{
    App, AppContext as _, ClickEvent, Context, Empty, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window,
    div, hsla, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};

use crate::theme::SagePalette;

pub(crate) const SPLITTER_WIDTH_PX: f32 = 8.0;
pub(crate) const HORIZONTAL_SPLITTER_HEIGHT_PX: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SplitterKind {
    AgentSidebar,
    AgentRightPane,
    AgentSplitChats,
    EditorToolRail,
    EditorPanel,
    DoneTray,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SplitterDrag {
    pub(crate) kind: SplitterKind,
}

struct EmptyDragGhost;

impl Render for EmptyDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn faded_hairline_colors(palette: SagePalette, active: bool) -> (gpui::Hsla, gpui::Hsla) {
    let alpha = if palette.is_dark {
        if active { 0.56 } else { 0.38 }
    } else if active {
        0.44
    } else {
        0.28
    };
    let peak = if palette.is_dark {
        hsla(0.0, 0.0, 1.0, alpha)
    } else {
        hsla(0.0, 0.0, 0.0, alpha)
    };
    let clear = hsla(0.0, 0.0, if palette.is_dark { 1.0 } else { 0.0 }, 0.0);
    (clear, peak)
}

/// Renders an `8px` vertical drag-resize seam with a Linear-style faded neutral hairline
/// on hover/drag.
pub(crate) fn render_vertical_splitter(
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
pub(crate) fn render_vertical_splitter_with_click(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
    on_click: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
) -> impl IntoElement {
    let (clear, peak_hover) = faded_hairline_colors(palette, false);
    let (_, peak_active) = faded_hairline_colors(palette, true);
    let grad_hover = linear_gradient(
        180.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_hover, 0.5),
    );
    let grad_active = linear_gradient(
        180.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_active, 0.5),
    );
    let grad_hover_b = linear_gradient(
        0.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_hover, 0.5),
    );
    let grad_active_b = linear_gradient(
        0.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_active, 0.5),
    );

    let base = div()
        .id(id)
        .group(id)
        .w(px(SPLITTER_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .cursor_col_resize()
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.prevent_default();
        })
        .on_drag(SplitterDrag { kind }, |_, _, _, cx| {
            cx.new(|_| EmptyDragGhost)
        })
        .when_some(on_click, |el, cb| el.on_click(cb));

    base.child(
        div()
            .w(px(1.5))
            .flex_1()
            .when(active, |b| b.bg(grad_active))
            .when(!active, |b| b.group_hover(id, |h| h.bg(grad_hover))),
    )
    .child(
        div()
            .w(px(1.5))
            .flex_1()
            .when(active, |b| b.bg(grad_active_b))
            .when(!active, |b| b.group_hover(id, |h| h.bg(grad_hover_b))),
    )
}

/// Renders an `8px` horizontal Linear-style smooth-faded drag-resize seam (e.g. Inbox <-> Done tray).
pub(crate) fn render_horizontal_splitter(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let (clear, peak_hover) = faded_hairline_colors(palette, false);
    let (_, peak_active) = faded_hairline_colors(palette, true);
    let grad_hover_l = linear_gradient(
        90.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_hover, 1.0),
    );
    let grad_hover_r = linear_gradient(
        270.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_hover, 1.0),
    );
    let grad_active_l = linear_gradient(
        90.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_active, 1.0),
    );
    let grad_active_r = linear_gradient(
        270.0,
        linear_color_stop(clear, 0.0),
        linear_color_stop(peak_active, 1.0),
    );

    div()
        .id(id)
        .group(id)
        .w_full()
        .h(px(HORIZONTAL_SPLITTER_HEIGHT_PX))
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .cursor_row_resize()
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.prevent_default();
        })
        .on_drag(SplitterDrag { kind }, |_, _, _, cx| {
            cx.new(|_| EmptyDragGhost)
        })
        .child(
            div()
                .h(px(1.5))
                .flex_1()
                .when(active, |b| b.bg(grad_active_l))
                .when(!active, |b| b.group_hover(id, |h| h.bg(grad_hover_l))),
        )
        .child(
            div()
                .h(px(1.5))
                .flex_1()
                .when(active, |b| b.bg(grad_active_r))
                .when(!active, |b| b.group_hover(id, |h| h.bg(grad_hover_r))),
        )
}
