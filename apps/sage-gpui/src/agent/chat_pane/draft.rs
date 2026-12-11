//! New-chat draft landing view (`C01`) with starter prompt pills.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{h_flex, v_flex};

use super::super::composer::ComposerView;
use crate::theme::SagePalette;

const STARTER_PROMPTS: [(&str, &str); 3] = [
    (
        "Explain this codebase",
        "Explain the architecture and entry points of this workspace.",
    ),
    (
        "Review uncommitted changes",
        "Review my current uncommitted Git changes for bugs and edge cases.",
    ),
    (
        "Help debug an issue",
        "Help me debug an issue in this workspace: ask what symptom or failing test I'm seeing, then inspect the relevant code and propose a fix.",
    ),
];

pub(super) fn render_draft_view(
    slot_tag: &str,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let hover_bg = palette.row_hover;
    let mut pills = h_flex()
        .justify_center()
        .flex_wrap()
        .gap(px(8.0))
        .px(px(24.0))
        .pt(px(10.0));

    for (idx, (label, prompt)) in STARTER_PROMPTS.iter().enumerate() {
        let comp = composer.clone();
        let text = (*prompt).to_owned();
        pills = pills.child(
            div()
                .id(SharedString::from(format!("starter-{slot_tag}-{idx}")))
                .h(px(34.0))
                .px(px(16.0))
                .rounded_full()
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, win, cx| {
                    comp.update(cx, |c, cx| c.set_draft(&text, win, cx));
                })
                .text_size(px(13.0))
                .text_color(palette.text_secondary)
                .child(*label),
        );
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(div().flex_1())
        .child(
            div()
                .w_full()
                .max_w(px(640.0))
                .mx_auto()
                .px(px(24.0))
                .pb(px(20.0))
                .text_center()
                .text_size(px(28.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child("What are we building?"),
        )
        .child(composer.clone())
        .child(pills)
        .child(div().flex_1())
        .into_any_element()
}
