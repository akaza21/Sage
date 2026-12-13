//! Header (with clickable `1 · 2 · 3` step indicator) and footer navigation chrome
//! for the 3-step Welcome & Initial Setup wizard in calm Linear visual grammar.

use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};

use super::OnboardingStep;
use super::onboarding_ui::onboarding_pill_btn;
use super::ui::card_surface;
use crate::theme::{SagePalette, sage_mark_icon};

pub(crate) fn render_step_pill(
    step: OnboardingStep,
    current: OnboardingStep,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let active = step == current;
    let done = step.index() < current.index();
    h_flex()
        .id(SharedString::from(format!(
            "onboard-step-{}",
            step.number()
        )))
        .h(px(26.0))
        .px(px(9.0))
        .gap(px(6.0))
        .items_center()
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.bg(card_surface(palette))
                .border_color(palette.hairline)
                .text_color(if done {
                    palette.text_secondary
                } else {
                    palette.text_muted
                })
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(on_click)
        .child(
            div()
                .size(px(15.0))
                .rounded_full()
                .bg(if done {
                    palette.success
                } else if active {
                    palette.accent
                } else {
                    palette.row_selected
                })
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .font_semibold()
                .text_color(if active || done {
                    palette.text_inverse
                } else {
                    palette.text_muted
                })
                .child(if done {
                    Icon::new(IconName::Check)
                        .size(px(10.0))
                        .text_color(palette.text_inverse)
                        .into_any_element()
                } else {
                    div().child(step.number().to_string()).into_any_element()
                }),
        )
        .child(div().text_size(px(12.0)).child(step.short_label()))
        .into_any_element()
}

pub(crate) fn render_onboarding_header(
    current: OnboardingStep,
    palette: SagePalette,
    on_select: impl Fn(OnboardingStep, &mut Window, &mut App) + Clone + 'static,
    on_skip: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .min_h(px(54.0))
        .px(px(20.0))
        .py(px(10.0))
        .items_center()
        .justify_between()
        .gap_2()
        .bg(palette.window)
        .rounded_t(px(13.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(sage_mark_icon(18.0, palette.accent))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Welcome to Sage"),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .children(OnboardingStep::ALL.into_iter().map(|s| {
                    let cb = on_select.clone();
                    render_step_pill(s, current, palette, move |_, win, cx| cb(s, win, cx))
                })),
        )
        .child(onboarding_pill_btn(
            "onboard-skip",
            "Skip",
            None,
            false,
            palette,
            on_skip,
        ))
        .into_any_element()
}

pub(crate) fn render_onboarding_footer(
    current: OnboardingStep,
    palette: SagePalette,
    on_left: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_right: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let left_btn = if current.prev().is_some() {
        onboarding_pill_btn(
            "onboard-back",
            "Back",
            Some(IconName::ArrowLeft),
            false,
            palette,
            on_left,
        )
    } else {
        onboarding_pill_btn(
            "onboard-open-settings",
            "Settings…",
            Some(IconName::Settings),
            false,
            palette,
            on_left,
        )
    };
    let right_btn = if current.next().is_some() {
        onboarding_pill_btn(
            "onboard-next",
            "Continue",
            Some(IconName::ArrowRight),
            true,
            palette,
            on_right,
        )
    } else {
        onboarding_pill_btn(
            "onboard-start",
            "Start using Sage",
            Some(IconName::Check),
            true,
            palette,
            on_right,
        )
    };
    h_flex()
        .px(px(20.0))
        .py(px(12.0))
        .items_center()
        .justify_between()
        .bg(palette.window)
        .rounded_b(px(13.0))
        .border_t_1()
        .border_color(palette.hairline)
        .child(left_btn)
        .child(right_btn)
        .into_any_element()
}
