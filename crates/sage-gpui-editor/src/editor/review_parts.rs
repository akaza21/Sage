use gpui::{AnyElement, App, Entity, div, prelude::*, px};
use gpui_component::{IconName, h_flex};
use sage_ui_model::EditorChatPopoverMode;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::ghost_icon_button;

pub(super) fn render_pill(
    state: &Entity<WorkbenchState>,
    mark: AnyElement,
    title: String,
    palette: SagePalette,
) -> AnyElement {
    let (st_expand, st_close) = (state.clone(), state.clone());
    h_flex()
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
            ghost_icon_button("rev-pill-close", IconName::Close, "Hide chat").on_click(
                move |_, _, cx| {
                    set_popover_mode(&st_close, EditorChatPopoverMode::Closed, cx);
                },
            ),
        )
        .into_any_element()
}

pub(super) fn set_popover_mode(
    state: &Entity<WorkbenchState>,
    popover_mode: EditorChatPopoverMode,
    cx: &mut App,
) {
    state.update(cx, |st, cx| st.set_editor_chat_mode(popover_mode, cx));
}
