//! Linear `AI & agents` / `Local Agents` style Harnesses section for `SettingsView`:
//! top `Local Agents` summary card (ready count, wizard/refresh actions, default agent selector,
//! CLI update check) + unified grouped multi-row Linear cards (`Installed Agents`,
//! `Needs Setup or Sign-In`, `Not Installed`, `Custom Agents`).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
use super::harness_card::{brand_dot_color, render_harness_row};
use super::harness_readiness::{
    default_selector_harnesses, resolve_displayed_default_harness_id, summarize_harnesses,
    visible_harnesses_grouped,
};
use super::ui::{
    action_button, card_row, card_section, divider, icon_action_button, linear_card,
    section_header, setting_row, switch_control,
};
use crate::theme::{SagePalette, harness_mark_tinted};

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, selected_harness_id, provider_usage) = {
        let s = view.state.read(cx);
        (
            s.harnesses.clone(),
            s.selected_harness_id.clone(),
            s.provider_usage.clone(),
        )
    };
    let mono = cx.theme().mono_font_family.clone();
    let (ready, needs_attention, not_installed, not_supported) =
        visible_harnesses_grouped(&harnesses);
    let summary_sub =
        summarize_harnesses(&harnesses, &view.ui_appearance.disabled_harnesses).format_summary();
    let effective_default_id = resolve_displayed_default_harness_id(
        &harnesses,
        &view.ui_appearance.disabled_harnesses,
        view.configured_default_harness_id.as_deref(),
        selected_harness_id.as_deref(),
    )
    .map(str::to_owned);
    let update_check_on = view.harness_update_check;

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Harnesses",
            "Detected coding agents, default agent selection, and custom agents.",
            palette,
        ))
        .child(render_local_agents_summary_card(
            view,
            SummaryCardProps {
                harnesses: &harnesses,
                summary_sub,
                default_harness_id: effective_default_id.as_deref(),
                update_check_on,
            },
            palette,
            cx,
        ))
        .when(!ready.is_empty(), |el| {
            el.child(render_status_group(
                view,
                StatusGroupProps {
                    heading: "Installed Agents",
                    subtitle: "Ready locally for new Agent chats and background runs.",
                    items: &ready,
                    default_id: effective_default_id.as_deref(),
                    provider_usage: provider_usage.as_ref(),
                },
                palette,
                &mono,
                cx,
            ))
        })
        .when(!needs_attention.is_empty(), |el| {
            el.child(render_status_group(
                view,
                StatusGroupProps {
                    heading: "Needs Setup or Sign-In",
                    subtitle:
                        "Complete authentication or resolve binary issues to enable these agents.",
                    items: &needs_attention,
                    default_id: effective_default_id.as_deref(),
                    provider_usage: provider_usage.as_ref(),
                },
                palette,
                &mono,
                cx,
            ))
        })
        .when(!not_installed.is_empty(), |el| {
            el.child(render_status_group(
                view,
                StatusGroupProps {
                    heading: "Not Installed",
                    subtitle: "Install on your PATH or point Sage to a local executable.",
                    items: &not_installed,
                    default_id: None,
                    provider_usage: provider_usage.as_ref(),
                },
                palette,
                &mono,
                cx,
            ))
        })
        .when(!not_supported.is_empty(), |el| {
            el.child(render_status_group(
                view,
                StatusGroupProps {
                    heading: "Not Supported Yet",
                    subtitle: "Sage knows these agents, but can't start chats with them yet.",
                    items: &not_supported,
                    default_id: None,
                    provider_usage: provider_usage.as_ref(),
                },
                palette,
                &mono,
                cx,
            ))
        })
        .child(render_custom_acp_section(view, palette, &mono, cx))
        .into_any_element()
}

struct SummaryCardProps<'a> {
    harnesses: &'a [HarnessDefinition],
    summary_sub: String,
    default_harness_id: Option<&'a str>,
    update_check_on: bool,
}

fn render_local_agents_summary_card(
    view: &SettingsView,
    props: SummaryCardProps<'_>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let SummaryCardProps {
        harnesses,
        summary_sub,
        default_harness_id,
        update_check_on,
    } = props;
    let toolbar_harnesses =
        default_selector_harnesses(harnesses, &view.ui_appearance.disabled_harnesses);

    let summary_row = h_flex()
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .py(px(14.0))
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .child(
            h_flex()
                .flex_1()
                .min_w(px(200.0))
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .size(px(30.0))
                        .rounded(px(7.0))
                        .bg(palette.row_selected)
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            Icon::new(IconName::Bot)
                                .size(px(15.0))
                                .text_color(palette.text_primary),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child("Local Agents"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(summary_sub),
                        ),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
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
                .child(icon_action_button(
                    "rediscover-harnesses",
                    IconName::RefreshCw,
                    if view.rediscovering_harnesses {
                        "Checking installed harnesses…"
                    } else {
                        "Recheck installed harnesses"
                    },
                    view.rediscovering_harnesses,
                    palette,
                    cx.listener(|this, _, _, cx| this.rediscover_harnesses(cx)),
                )),
        );

    linear_card(palette)
        .child(summary_row)
        .when(!toolbar_harnesses.is_empty(), |card| {
            card.child(divider(palette)).child(
                card_row()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_medium()
                                    .text_color(palette.text_primary)
                                    .child("Default Agent"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(palette.text_muted)
                                    .child("Selected automatically when starting a new chat."),
                            ),
                    )
                    .child(h_flex().flex_wrap().gap(px(6.0)).children(
                        toolbar_harnesses.iter().map(|harness| {
                            let active = default_harness_id == Some(harness.id.as_str());
                            render_harness_pill(harness, active, palette, cx)
                        }),
                    )),
            )
        })
        .child(divider(palette))
        .child(setting_row(
            "Check for CLI updates",
            "Periodically check release feeds for newer harness CLI versions.",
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

struct StatusGroupProps<'a> {
    heading: &'static str,
    subtitle: &'static str,
    items: &'a [&'a HarnessDefinition],
    default_id: Option<&'a str>,
    provider_usage: Option<&'a ProviderUsageSummaryDto>,
}

fn render_status_group(
    view: &SettingsView,
    props: StatusGroupProps<'_>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let StatusGroupProps {
        heading,
        subtitle,
        items,
        default_id,
        provider_usage,
    } = props;
    let mut card = linear_card(palette);
    for (idx, harness) in items.iter().enumerate() {
        if idx > 0 {
            card = card.child(divider(palette));
        }
        let is_default = default_id == Some(harness.id.as_str());
        card = card.child(render_harness_row(
            view,
            harness,
            is_default,
            provider_usage,
            palette,
            mono,
            cx,
        ));
    }

    card_section(
        format!("{heading} ({})", items.len()),
        Some(subtitle),
        card,
        palette,
    )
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
    h_flex()
        .id(SharedString::from(format!(
            "default-harness-{}",
            harness.id
        )))
        .debug_selector(|| format!("default-harness-{}", harness.id))
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.bg(if palette.is_dark {
                palette.card
            } else {
                palette.window
            })
            .border_color(palette.hairline)
            .text_color(palette.text_secondary)
            .hover(move |s| {
                s.bg(palette.row_hover)
                    .border_color(palette.hairline_strong)
                    .text_color(palette.text_primary)
            })
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_default_harness(target_id.clone(), cx);
        }))
        .child(harness_mark_tinted(
            &sage_ui_model::HarnessMark::from_harness(
                harness.brand,
                &harness.name,
                harness.binding_id.as_deref().or(Some(harness.id.as_str())),
            ),
            14.0,
            dot,
            &palette,
        ))
        .child(div().text_size(px(12.0)).child(harness.name.clone()))
        .when(active, |el| {
            el.child(
                Icon::new(IconName::Check)
                    .size(px(11.5))
                    .text_color(palette.accent_text),
            )
        })
        .into_any_element()
}
