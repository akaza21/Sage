use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;

use super::AgentView;
use crate::overview::{OVERVIEW_HEADING_H, OVERVIEW_MIN_H};
use sage_gpui_core::shell_shared::splitter::{
    SPLITTER_WIDTH_PX, SplitterKind, render_horizontal_splitter,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::cached_unless_screen_reader;

impl AgentView {
    pub(super) fn render_sidebar(
        &self,
        width: f32,
        palette: SagePalette,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let open = state.overview_open;
        let percent = self
            .drag_overview_percent
            .unwrap_or(state.agent_overview_percent);
        let splitter = render_horizontal_splitter(
            "splitter-agent-overview",
            SplitterKind::AgentOverview,
            self.dragging == Some(SplitterKind::AgentOverview),
            palette,
        )
        .debug_selector(|| "splitter-agent-overview".to_owned())
        .role(Role::Splitter)
        .aria_label("Resize Overview")
        .tab_index(0)
        .focus_visible(|line| line.border_1().border_color(palette.accent))
        .on_key_down(cx.listener(Self::move_overview_line))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.set_overview_open(false, cx));
        }));
        let edge = div()
            .relative()
            .flex_shrink_0()
            .h(px(SPLITTER_WIDTH_PX))
            .child(
                div()
                    .absolute()
                    .top(px(3.5))
                    .left(px(21.0))
                    .right(px(13.0))
                    .h(px(1.0))
                    .bg(palette.hairline),
            )
            .when(open, |edge| edge.child(splitter));
        let overview = cached_unless_screen_reader(
            self.overview.clone(),
            StyleRefinement::default().size_full(),
            window,
        );
        v_flex()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .child(
                div()
                    .min_h_0()
                    .flex_basis(px(0.0))
                    .flex_grow(100.0 - percent)
                    .child(self.sidebar.clone()),
            )
            .child(edge)
            .child(div().child(overview).map(|half| {
                if open {
                    half.min_h(px(OVERVIEW_MIN_H))
                        .flex_basis(px(0.0))
                        .flex_grow(percent)
                } else {
                    half.h(px(OVERVIEW_HEADING_H)).flex_shrink_0()
                }
            }))
    }
}
