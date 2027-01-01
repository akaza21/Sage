//! Linear `AI & agents` / `Local Agents` style Harnesses section for `SettingsView`:
//! top `Local Agents` summary card (ready count, wizard/refresh actions, default agent selector,
//! CLI update check) + unified grouped multi-row Linear cards (`Installed Agents`,
//! `Needs Setup or Sign-In`, `Not Installed`, `Custom Agents`).

use gpui::{AnyElement, Context, Div, IntoElement, ParentElement, Styled, px};
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::id::HostId;

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
use super::harness_card::{harness_pill, render_harness_row};
use super::harness_readiness::{
    default_selector_harnesses, summarize_harnesses, visible_harnesses_grouped,
};
use super::rows::{
    buttons, muted_text, page, row_title, rows_card, rows_section, split_row, switch_row,
    title_and_detail,
};
use super::ui::{action_button, card_row, icon_action_button};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::picks;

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
            "Ready for new Agent chats and background runs.",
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
        rows_section(heading, subtitle, rows, palette)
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
    let state = view.state.read(cx);
    let heading = match state.active_host_id() {
        HostId::Local => "Local Agents".to_owned(),
        remote => format!("Agents on {}", state.host_display_name(&remote)),
    };

    let wizard = action_button(
        "open-setup-wizard",
        "Run setup wizard",
        IconName::Bot,
        false,
        palette,
        cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| s.open_onboarding(cx));
        }),
    );
    let is_rechecking = view.state.read(cx).is_rechecking_harnesses();
    let recheck = icon_action_button(
        "rediscover-harnesses",
        IconName::RefreshCw,
        if is_rechecking {
            "Checking installed harnesses…"
        } else {
            "Recheck installed harnesses"
        },
        is_rechecking,
        palette,
        picks(&view.state, |s, _, cx| s.recheck_harnesses(cx)),
    );
    let icon = Icon::new(IconName::Bot).size(px(15.0));
    let icon = h_flex()
        .size(px(30.0))
        .rounded(px(7.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .justify_center()
        .flex_shrink_0()
        .child(icon.text_color(palette.text_primary));
    let title = h_flex()
        .flex_1()
        .min_w(px(200.0))
        .gap(px(12.0))
        .child(icon)
        .child(title_and_detail(
            heading,
            muted_text(px(12.0), summary, palette),
            palette,
        ));
    let summary_row = card_row().child(split_row(title, buttons([wizard, recheck])));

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
