//! Harnesses section for `SettingsView`: 4-state readiness grouping (`Ready`,
//! `Needs sign-in or setup`, `Not installed`), compact default-harness toolbar,
//! update-check toggle, and custom stdio ACP agents.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
use super::harness_card::{brand_dot_color, render_harness_card};
use super::harness_readiness::{
    HarnessCardState, classify_harness_readiness, visible_harnesses_grouped,
};
use super::ui::{action_button, divider, section_header, setting_row, subcard, switch_control};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, selected_harness_id) = {
        let s = view.state.read(cx);
        (s.harnesses.clone(), s.selected_harness_id.clone())
    };
    let mono = cx.theme().mono_font_family.clone();
    let (ready, needs_attention, not_installed) = visible_harnesses_grouped(&harnesses);
    let update_check_on = view.harness_update_check;

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Harnesses",
                    "Sage auto-discovers out-of-process CLIs installed outside Sage. Refresh anytime or configure binary overrides below.",
                    palette,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(action_button(
                            "open-setup-wizard",
                            "Run setup wizard",
                            IconName::Bot,
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.open_onboarding(cx));
                            }),
                        ))
                        .child(action_button(
                            "rediscover-harnesses",
                            if view.rediscovering_harnesses {
                                "Refreshing…"
                            } else {
                                "Refresh discovery"
                            },
                            IconName::RefreshCw,
                            view.rediscovering_harnesses,
                            palette,
                            cx.listener(|this, _, _, cx| this.rediscover_harnesses(cx)),
                        )),
                ),
        )
        .child(render_harnesses_toolbar(
            &harnesses,
            selected_harness_id.as_deref(),
            update_check_on,
            palette,
            cx,
        ))
        .when(!ready.is_empty(), |el| {
            el.child(render_status_group(
                "Ready",
                &ready,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .when(!needs_attention.is_empty(), |el| {
            el.child(render_status_group(
                "Needs sign-in or setup",
                &needs_attention,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .when(!not_installed.is_empty(), |el| {
            el.child(render_status_group(
                "Not installed",
                &not_installed,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .child(render_custom_acp_section(view, palette, &mono, cx))
        .into_any_element()
}

fn render_harnesses_toolbar(
    harnesses: &[HarnessDefinition],
    selected_harness_id: Option<&str>,
    update_check_on: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (ready, needs_attention, _) = visible_harnesses_grouped(harnesses);
    let mut toolbar_harnesses = ready;
    toolbar_harnesses.extend(needs_attention);

    subcard(palette)
        .gap_3()
        .when(!toolbar_harnesses.is_empty(), |card| {
            card.child(
                v_flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text_secondary)
                            .child("Default Harness"),
                    )
                    .child(h_flex().flex_wrap().gap(px(6.0)).children(
                        toolbar_harnesses.iter().map(|harness| {
                            let active = selected_harness_id == Some(harness.id.as_str());
                            render_harness_pill(harness, active, palette, cx)
                        }),
                    )),
            )
            .child(divider(palette))
        })
        .child(setting_row(
            "Check for CLI updates",
            "Periodically check npm and release feeds for newer harness CLI versions.",
            palette,
            switch_control(
                "harnesses-update-check",
                update_check_on,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.set_harness_update_check(!update_check_on, cx);
                }),
            ),
        ))
        .into_any_element()
}

fn render_status_group(
    heading: &'static str,
    items: &[&HarnessDefinition],
    selected_id: Option<&str>,
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(palette.text_muted)
                .child(format!("{} ({})", heading.to_uppercase(), items.len())),
        )
        .children(items.iter().map(|harness| {
            let is_default = selected_id == Some(harness.id.as_str());
            render_harness_card(view, harness, is_default, palette, mono, cx)
        }))
        .into_any_element()
}

fn render_harness_pill(
    harness: &HarnessDefinition,
    active: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let target_id = harness.id.clone();
    let dot = brand_dot_color(harness.brand, palette);
    let state = classify_harness_readiness(harness);
    let unready = matches!(
        state,
        HarnessCardState::NotInstalled | HarnessCardState::NeedsSetup
    );
    h_flex()
        .id(SharedString::from(format!(
            "default-harness-{}",
            harness.id
        )))
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .cursor_pointer()
        .when(unready && !active, |el| el.opacity(0.55))
        .when(active, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.bg(palette.composer)
                .border_color(palette.hairline)
                .text_color(palette.text_secondary)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_default_harness(target_id.clone(), cx);
        }))
        .child(harness_brand_icon(harness.brand, 14.0, dot))
        .child(div().text_xs().child(harness.name.clone()))
        .into_any_element()
}
