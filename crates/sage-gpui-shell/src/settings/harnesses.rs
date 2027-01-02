//! Harnesses settings page (`A · Rows` layout):
//! header with `Check for agents`, `Available on this device` unified card (with inline default
//! Model & Thinking level controls), `Needs attention` section with amber alert & expandable
//! `Review path`, collapsed `Other detected agents` disclosure, custom ACP agents, and bottom
//! action row (`+ Add custom agent` / `Try a new thread ->`).

use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, Styled, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::id::HostId;

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
use super::harness_card::render_harness_row;
use super::harness_readiness::visible_harnesses_grouped;
use super::rows::{note_row, rows_section};
use super::ui::{
    action_button, disclosure_bar, divider, linear_card, page_header_with_actions, section_heading,
    status_badge,
};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::state::SurfacePage;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{picks, tinted_icon};

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, provider_usage, active_host) = {
        let s = view.state.read(cx);
        let host = match s.active_host_id() {
            HostId::Local => "this device".to_owned(),
            remote => s.host_display_name(&remote),
        };
        (s.harnesses.clone(), s.provider_usage.clone(), host)
    };
    let mono = cx.theme().mono_font_family.clone();
    let (ready, needs_attention, not_installed, not_supported) =
        visible_harnesses_grouped(&harnesses);
    let default_id = view.default_harness_id(&harnesses);
    let available_ids: Vec<String> = ready.iter().map(|h| h.id.clone()).collect();
    let is_rechecking = view.state.read(cx).is_rechecking_harnesses();

    let check_btn = if is_rechecking {
        busy_button("rediscover-harnesses", "Checking…", palette).into_any_element()
    } else {
        action_button(
            "rediscover-harnesses",
            "Check for agents",
            IconName::RefreshCw,
            false,
            palette,
            picks(&view.state, |s, _, cx| s.recheck_harnesses(cx)),
        )
        .into_any_element()
    };

    let available_rows: Vec<AnyElement> = if ready.is_empty() {
        vec![
            note_row(
                "No ready coding agents detected yet. Check for agents or add a custom agent below.",
                palette,
            )
            .into_any_element(),
        ]
    } else {
        ready
            .iter()
            .map(|harness| {
                let is_default = default_id == Some(harness.id.as_str());
                render_harness_row(
                    view,
                    harness,
                    is_default,
                    &available_ids,
                    provider_usage.as_ref(),
                    palette,
                    &mono,
                    cx,
                )
            })
            .collect()
    };

    let needs_attention_section = (!needs_attention.is_empty()).then(|| {
        let heading = h_flex()
            .items_center()
            .gap(px(6.0))
            .child(tinted_icon(IconName::TriangleAlert, 15.0, palette.warning))
            .child(section_heading("Needs attention", &palette))
            .child(status_badge(
                needs_attention.len().to_string(),
                palette.warning.opacity(0.14),
                palette.warning,
            ));
        let rows = needs_attention.iter().map(|harness| {
            let is_default = default_id == Some(harness.id.as_str());
            render_harness_row(
                view,
                harness,
                is_default,
                &available_ids,
                provider_usage.as_ref(),
                palette,
                &mono,
                cx,
            )
        });
        rows_section(
            heading,
            "Resolve sign-in or executable path issues to enable these agents.",
            rows,
            palette,
        )
    });

    let other_agents: Vec<&HarnessDefinition> =
        not_installed.into_iter().chain(not_supported).collect();
    let other_section = (!other_agents.is_empty()).then(|| {
        let expanded = view.other_agents_expanded;
        let toggle = disclosure_bar(
            "harnesses-other-agents-toggle",
            "Other detected agents",
            Some(other_agents.len()),
            expanded,
            palette,
            cx.listener(|this, _, _, cx| {
                this.other_agents_expanded = !this.other_agents_expanded;
                cx.notify();
            }),
        );
        let mut card = linear_card(palette).child(toggle);
        if expanded {
            for harness in other_agents {
                card = card.child(divider(palette)).child(render_harness_row(
                    view,
                    harness,
                    false,
                    &available_ids,
                    provider_usage.as_ref(),
                    palette,
                    &mono,
                    cx,
                ));
            }
        }
        card
    });

    let show_custom = !view.custom_acp_agents.is_empty() || view.custom_acp_form_open;
    let update_check_on = view.harness_update_check;
    let updates_card = linear_card(palette).child(super::rows::switch_row(
        "harnesses-update-check",
        "Check for CLI updates",
        "Periodically check release feeds for newer harness CLI versions.",
        update_check_on,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.set_harness_update_check(!update_check_on, cx);
        }),
    ));
    let footer = render_bottom_action_row(view, palette, cx);

    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Harnesses",
            "New chats use your default agent, model and thinking level.",
            palette,
            check_btn,
        ))
        .child(rows_section(
            format!("Available on {active_host}"),
            None,
            available_rows,
            palette,
        ))
        .children(needs_attention_section)
        .children(other_section)
        .when(show_custom, |col| {
            col.child(render_custom_acp_section(view, palette, &mono, cx))
        })
        .child(updates_card)
        .child(footer)
        .into_any_element()
}

fn render_bottom_action_row(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let can_add = view.custom_acp_agents.len() < sage_acp_core::MAX_CUSTOM_ACP_AGENTS;
    let busy = view.custom_acp_busy || view.custom_acp_form_open;
    let add_btn = action_button(
        "custom-acp-open-form",
        "Add custom agent",
        IconName::Plus,
        busy || !can_add,
        palette,
        cx.listener(|this, _, window, cx| this.open_new_custom_acp_form(window, cx)),
    );
    let try_thread = action_button(
        "harnesses-try-new-thread",
        "Try a new thread",
        IconName::ArrowRight,
        false,
        palette,
        cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| {
                s.set_window_mode(WorkbenchWindowMode::Surface, cx);
                s.open_surface_page(SurfacePage::Now, cx);
            });
        }),
    );
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_2()
        .pt(px(2.0))
        .child(add_btn)
        .child(try_thread)
}
