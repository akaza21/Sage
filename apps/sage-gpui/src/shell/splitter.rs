//! Interactive `8px` vertical drag-resize seams matching Sage's `col-resize`
//! splitters: invisible at rest, centered `1.5px` accent bar on hover/drag.

use gpui::{
    AppContext as _, Context, Empty, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::SagePalette;

pub(crate) const SPLITTER_WIDTH_PX: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SplitterKind {
    AgentSidebar,
    AgentRightPane,
    AgentSplitChats,
    EditorToolRail,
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

/// Renders an `8px` hit-target vertical splitter with a centered `1.5px`
/// accent indicator shown on hover or while actively dragged.
pub(crate) fn render_vertical_splitter(
    id: &'static str,
    kind: SplitterKind,
    active: bool,
    palette: SagePalette,
) -> impl IntoElement {
    div()
        .id(id)
        .group(id)
        .w(px(SPLITTER_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_col_resize()
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.prevent_default();
        })
        .on_drag(SplitterDrag { kind }, |_, _, _, cx| {
            cx.new(|_| EmptyDragGhost)
        })
        .child(
            div()
                .w(px(1.5))
                .h_full()
                .rounded_full()
                .when(active, |bar| bar.bg(palette.accent))
                .when(!active, |bar| {
                    bar.group_hover(id, |hover| hover.bg(palette.accent))
                }),
        )
}
