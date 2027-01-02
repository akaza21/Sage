use gpui::{AnyElement, App, Entity, div, prelude::*, px};
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::EditorChatPopoverMode;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::ghost_icon_button;

/// Canonical return-to-Agent label shared across Editor's review bar, companion popover,
/// minimized pill, and tab-strip back button.
pub const BACK_TO_AGENT_LABEL: &str = "Back to Agent";

pub(super) fn render_pill(
    state: &Entity<WorkbenchState>,
    mark: AnyElement,
    title: String,
    palette: SagePalette,
    cx: &App,
) -> AnyElement {
    let (st_expand, st_back, st_close) = (state.clone(), state.clone(), state.clone());
    h_flex()
        .debug_selector(|| "editor-chat-pill".to_owned())
        .relative()
        .occlude()
        .px_3()
        .py_1p5()
        .gap_2()
        .rounded_full()
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .child(
            h_flex()
                .id("rev-pill-expand")
                .debug_selector(|| "rev-pill-expand".to_owned())
                .gap_1p5()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let last = st_expand.read(cx).editor_review.last_expanded_popover_mode;
                    set_popover_mode(&st_expand, last.into(), cx);
                })
                .child(mark)
                .child(
                    div()
                        .max_w(px(180.0))
                        .text_xs()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(title),
                ),
        )
        .child(
            ghost_icon_button(
                "rev-pill-back-to-agent",
                AssetIcon::ArrowUpRight,
                BACK_TO_AGENT_LABEL,
            )
            .debug_selector(|| "rev-pill-back-to-agent".to_owned())
            .on_click(move |_, _, cx| {
                st_back.update(cx, |st, cx| st.open_editor_chat_in_agent(cx));
            }),
        )
        .child(
            ghost_icon_button("rev-pill-close", IconName::Close, "Hide chat").on_click(
                move |_, _, cx| {
                    set_popover_mode(&st_close, EditorChatPopoverMode::Closed, cx);
                },
            ),
        )
        .children(sage_gpui_core::walkthrough::track_walkthrough_anchor(
            sage_gpui_core::walkthrough::WalkthroughAnchor::EditorReviewCompanion,
            cx,
        ))
        .into_any_element()
}

pub(super) fn set_popover_mode(
    state: &Entity<WorkbenchState>,
    popover_mode: EditorChatPopoverMode,
    cx: &mut App,
) {
    state.update(cx, |st, cx| st.set_editor_chat_mode(popover_mode, cx));
}
