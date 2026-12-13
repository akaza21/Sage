//! New-chat draft landing view matching Sage's previous layout (centered hero + bottom composer).

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

use super::super::composer::{ComposerView, render_hero_project_popover};
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, sage_mark_icon};

const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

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

pub(super) struct DraftViewProps<'a> {
    pub slot_tag: &'a str,
    pub project_label: String,
    pub harness_label: String,
}

pub(super) fn render_draft_view(
    props: &DraftViewProps<'_>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let hover_bg = palette.row_hover;
    let slot_tag = props.slot_tag;
    let mut pills = h_flex()
        .justify_center()
        .flex_wrap()
        .gap(px(8.0))
        .px(px(24.0))
        .pt(px(12.0));

    for (idx, (label, prompt)) in STARTER_PROMPTS.iter().enumerate() {
        let comp = composer.clone();
        let text = (*prompt).to_owned();
        pills = pills.child(
            div()
                .id(SharedString::from(format!("starter-{slot_tag}-{idx}")))
                .h(px(30.0))
                .px(px(14.0))
                .rounded_full()
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, win, cx| {
                    comp.update(cx, |c, cx| c.set_draft(&text, win, cx));
                })
                .text_size(px(12.5))
                .text_color(palette.text_secondary)
                .child(*label),
        );
    }

    let kbd = |keys: String| {
        div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(palette.composer)
            .border_1()
            .border_color(palette.hairline_strong)
            .text_size(px(11.0))
            .text_color(palette.text_secondary)
            .child(keys)
    };

    let picker_comp = composer.clone();
    let hero_project_pop = render_hero_project_popover(slot_tag, state, composer, palette, cx);
    let harness_subtitle = if props.harness_label.eq_ignore_ascii_case("no harness") {
        "No harness selected".to_owned()
    } else {
        format!("with {}", props.harness_label)
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .gap(px(8.0))
                .child(sage_mark_icon(28.0, palette.text_muted))
                .child(
                    div()
                        .pt(px(4.0))
                        .text_center()
                        .text_size(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("What should we work on?"),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id(SharedString::from(format!("draft-project-{slot_tag}")))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .border_b_1()
                                .border_color(palette.hairline_strong)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .on_click(move |_, win, cx| {
                                    picker_comp.update(cx, |c, cx| {
                                        c.toggle_project_popover_from_hero(win, cx);
                                    });
                                })
                                .child(props.project_label.clone()),
                        )
                        .when_some(hero_project_pop, |d, pop| d.child(pop)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(harness_subtitle),
                )
                .child(pills)
                .child(
                    h_flex()
                        .pt(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("Switch to Editor")
                        .child(kbd(format!("{MOD_KEY}+Shift+E")))
                        .child("·")
                        .child("Command Palette")
                        .child(kbd(format!("{MOD_KEY}+Shift+P"))),
                ),
        )
        .child(composer.clone())
        .into_any_element()
}
