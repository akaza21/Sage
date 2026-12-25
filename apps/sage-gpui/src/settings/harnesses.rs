//! Linear `AI & agents` / `Local Agents` style Harnesses section for `SettingsView`:
//! top `Local Agents` summary card (ready count, wizard/refresh actions, default agent selector,
//! CLI update check) + unified grouped multi-row Linear cards (`Installed Agents`,
//! `Needs Setup or Sign-In`, `Not Installed`, `Custom Agents`).

use gpui::{AnyElement, Context, Div, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
use super::harness_card::{harness_pill, render_harness_row};
use super::harness_readiness::{
    default_selector_harnesses, summarize_harnesses, visible_harnesses_grouped,
};
use super::rows::{muted_text, page, row_title, rows_card, switch_row};
use super::ui::{action_button, card_row, card_section, icon_action_button};
use crate::theme::SagePalette;

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, provider_usage) = {
        let s = view.state.read(cx);
        (s.harnesses.clone(), s.provider_usage.clone())
    };
    let mono = cx.theme().mono_font_family.clone();
    let (ready, needs_attention, not_installed, not_supported) =
        visible_harnesses_grouped(&harnesses);
    let default_id = view.default_harness_id(&harnesses);
    let groups = [
        (
            "Installed Agents",
            "Ready locally for new Agent chats and background runs.",
            ready,
        ),
        (
            "Needs Setup or Sign-In",
            "Complete authentication or resolve binary issues to enable these agents.",
            needs_attention,
        ),
        (
            "Not Installed",
            "Install on your PATH or point Sage to a local executable.",
            not_installed,
        ),
        (
            "Not Supported Yet",
            "Sage knows these agents, but can't start chats with them yet.",
            not_supported,
        ),
    ];
    let groups = groups.into_iter().filter(|(_, _, items)| !items.is_empty());

    page(
        "Harnesses",
        "Detected coding agents, default agent selection, and custom agents.",
        palette,
    )
    .child(render_local_agents_card(
        view, &harnesses, default_id, palette, cx,
    ))
    .children(groups.map(|(heading, subtitle, items)| {
        let rows = items.iter().map(|harness| {
            let is_default = default_id == Some(harness.id.as_str());
            render_harness_row(
                view,
                harness,
                is_default,
                provider_usage.as_ref(),
                palette,
                &mono,
                cx,
            )
        });
        let heading = format!("{heading} ({})", items.len());
        card_section(heading, Some(subtitle), rows_card(rows, palette), palette)
    }))
    .child(render_custom_acp_section(view, palette, &mono, cx))
    .into_any_element()
}

fn render_local_agents_card(
    view: &SettingsView,
    harnesses: &[HarnessDefinition],
    default_id: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let disabled = &view.ui_appearance.disabled_harnesses;
    let summary = summarize_harnesses(harnesses, disabled).format_summary();
    let usable = default_selector_harnesses(harnesses, disabled);
    let update_check_on = view.harness_update_check;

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
                        .child(muted_text(px(12.0), summary, palette)),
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

    let default_row = (!usable.is_empty()).then(|| {
        let pills = usable.iter().map(|harness| {
            let active = default_id == Some(harness.id.as_str());
            harness_pill(
                "default-harness",
                harness,
                active,
                palette.hairline_strong,
                palette,
                cx,
            )
        });
        card_row()
            .gap(px(10.0))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(row_title("Default Agent", palette))
                    .child(muted_text(
                        px(12.0),
                        "Selected automatically when starting a new chat.",
                        palette,
                    )),
            )
            .child(h_flex().flex_wrap().gap(px(6.0)).children(pills))
    });
    let update_row = switch_row(
        "harnesses-update-check",
        "Check for CLI updates",
        "Periodically check release feeds for newer harness CLI versions.",
        update_check_on,
        palette,
        cx.listener(move |this, _, _, cx| this.set_harness_update_check(!update_check_on, cx)),
    );
    let rows = [Some(summary_row), default_row, Some(update_row)];
    rows_card(rows.into_iter().flatten(), palette)
}
