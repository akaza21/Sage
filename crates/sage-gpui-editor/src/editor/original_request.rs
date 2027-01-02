use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::EditorCommand;
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::shell_shared::chat_search_text::clean_search_snippet_markdown;
use sage_gpui_core::state::{EditorSideAt, WorkbenchState};
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{ghost_icon_button, text_button, words};

pub(super) fn render_original_request(
    state: &Entity<WorkbenchState>,
    side: EditorSideAt,
    cx: &App,
) -> Option<AnyElement> {
    let s = state.read(cx);
    let (chat_id, _) = s.editor_chat().filter(|_| s.active_editor_side() == side)?;
    let request = s.pinned_request(chat_id)?;
    let title = format!("Original request · {}", s.shown_chat_title(chat_id));
    let question = s.open_requests.question_in(&[chat_id]);
    let question = question.map(clean_search_snippet_markdown);
    let palette = s.palette();
    let state = state.clone();
    let heading = h_flex()
        .h(px(24.0))
        .gap(px(8.0))
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(
            ghost_icon_button("original-request-close", IconName::Close, "Close")
                .debug_selector(|| "original-request-close".into())
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(EditorCommand::ToggleOriginalRequest), cx);
                }),
        );
    let answer = question.map(|question| {
        h_flex()
            .mt(px(10.0))
            .gap(px(7.0))
            .text_size(ui_px(12.0))
            .text_color(palette.warning)
            .child(Icon::new(AssetIcon::CircleQuestionMark).size(px(13.0)))
            .child(div().flex_1().min_w_0().truncate().child(question))
            .child(
                text_button("original-request-answer", "Answer", &palette)
                    .text_color(palette.accent_text)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |s, cx| s.open_editor_chat_in_agent(cx));
                    }),
            )
    });
    let card = popover_surface(&palette)
        .debug_selector(|| "original-request".into())
        .w(px(400.0))
        .max_w_full()
        .mt(px(12.0))
        .pt(px(10.0))
        .pb(px(13.0))
        .pl(px(14.0))
        .pr(px(10.0))
        .child(heading)
        .child(
            words(13.0, palette.text_body, request)
                .id("original-request-text")
                .mt(px(3.0))
                .pr(px(8.0))
                .max_h(px(160.0))
                .overflow_y_scroll()
                .line_height(ui_px(20.0)),
        )
        .when_some(answer, |card, answer| card.child(answer));
    Some(card.into_any_element())
}
