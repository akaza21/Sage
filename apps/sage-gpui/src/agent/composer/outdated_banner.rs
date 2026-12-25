//! In-composer outdated-harness prompt (`H3`), driven strictly by `HarnessDefinition` metadata
//! (zero harness-name branching): headline `"<Harness> <installed> is older than Sage needs (<floor>)"`,
//! exact update command with Copy, `"Re-check"`, and `"Settings"` drawer link.

use gpui::{
    AnyElement, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

use crate::agent::error_banner::render_sign_in_button;
use crate::settings::{HarnessCardState, classify_harness_readiness};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::copy_and_toast;
use crate::ui::ghost_icon_button;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutdatedHarnessPrompt {
    pub harness_id: String,
    pub headline: String,
    pub update_command: Option<String>,
}

/// Derives the in-app outdated-harness prompt whenever the selected harness is below its
/// supported version floor (`VersionTooOld` or populated `minimum_version`).
pub fn outdated_harness_prompt_for(harness: &HarnessDefinition) -> Option<OutdatedHarnessPrompt> {
    let is_too_old = harness.unavailable_reason == Some(HarnessUnavailableReason::VersionTooOld)
        || harness.minimum_version.is_some();
    if !is_too_old {
        return None;
    }
    let floor = harness
        .minimum_version
        .as_deref()
        .or_else(|| sage_acp_core::minimum_harness_version(&harness.id))?;
    let installed = harness
        .version
        .as_deref()
        .or(harness.bound_version.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let headline = match installed {
        Some(ver) => format!("{} {ver} is older than Sage needs ({floor})", harness.name),
        None => format!("{} is older than Sage needs ({floor})", harness.name),
    };
    let update_command = harness
        .update
        .as_ref()
        .map(|u| u.command.clone())
        .or_else(|| harness.update_command.clone())
        .or_else(|| sage_acp_core::harness_update_command(&harness.id).map(str::to_owned));
    Some(OutdatedHarnessPrompt {
        harness_id: harness.id.clone(),
        headline,
        update_command,
    })
}

pub(super) fn render_outdated_harness_banner(
    prompt: &OutdatedHarnessPrompt,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hid = prompt.harness_id.clone();
    let dbg_root = format!("outdated-harness-banner-{slot_tag}-{hid}");
    let recheck_st = state.clone();
    let settings_st = state.clone();
    let copy_st = state.clone();
    let cmd_chip = prompt.update_command.as_ref().map(|cmd| {
        let cmd_text = cmd.clone();
        let copy_cmd = cmd.clone();
        let dbg_copy = format!("outdated-harness-copy-{slot_tag}-{hid}");
        h_flex()
            .gap(px(6.0))
            .items_center()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.0))
                    .text_color(palette.text_primary)
                    .child(cmd_text),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "outdated-copy-{slot_tag}-{hid}"
                )))
                .debug_selector(move || dbg_copy.clone())
                .icon(IconName::Copy)
                .label("Copy")
                .ghost()
                .xsmall()
                .compact()
                .on_click(move |_, _, cx| {
                    copy_and_toast(&copy_st, copy_cmd.clone(), "Copied update command", cx);
                }),
            )
    });
    let dbg_recheck = format!("outdated-harness-recheck-{slot_tag}-{hid}");
    let dbg_settings = format!("outdated-harness-settings-{slot_tag}-{hid}");
    v_flex()
        .id(SharedString::from(format!(
            "outdated-banner-{slot_tag}-{hid}"
        )))
        .debug_selector(move || dbg_root.clone())
        .mb(px(6.0))
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.warning.opacity(0.35))
        .child(
            h_flex()
                .gap(px(7.0))
                .items_center()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(palette.warning),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(prompt.headline.clone()),
                ),
        )
        .when_some(cmd_chip, |col, chip| col.child(chip))
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(
                    Button::new(SharedString::from(format!(
                        "outdated-recheck-{slot_tag}-{hid}"
                    )))
                    .debug_selector(move || dbg_recheck.clone())
                    .icon(IconName::RefreshCw)
                    .label("Re-check")
                    .ghost()
                    .xsmall()
                    .compact()
                    .on_click(move |_, _, cx| {
                        recheck_st.update(cx, |s, _| {
                            s.runtime.spawn_refresh_harnesses_and_caches();
                        });
                    }),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "outdated-settings-{slot_tag}-{hid}"
                    )))
                    .debug_selector(move || dbg_settings.clone())
                    .icon(IconName::Settings)
                    .label("Settings")
                    .ghost()
                    .xsmall()
                    .compact()
                    .on_click(move |_, _, cx| {
                        settings_st.update(cx, |s, cx| {
                            s.open_settings_section(SettingsSection::Harnesses, cx);
                        });
                    }),
                ),
        )
        .into_any_element()
}

/// Dismissible inline error banner above the composer when an async send fails (`FF1`).
pub(super) fn render_send_error_banner(
    s: &WorkbenchState,
    harness: Option<&HarnessDefinition>,
    chat_key: &str,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let error = s.last_send_errors.get(chat_key)?.clone();
    let needs_sign_in =
        harness.map(classify_harness_readiness) == Some(HarnessCardState::NeedsSignIn);
    let sign_in = needs_sign_in.then(|| {
        render_sign_in_button(
            format!("comp-send-err-signin-{slot_tag}"),
            chat_key,
            state,
            palette,
        )
    });
    let dismiss_st = state.clone();
    let dismiss_key = chat_key.to_owned();
    let dbg_root = format!("send-error-banner-{slot_tag}");
    let banner = h_flex()
        .id(SharedString::from(format!("comp-send-err-{slot_tag}")))
        .debug_selector(move || dbg_root.clone())
        .mb(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.danger_surface)
        .border_1()
        .border_color(palette.danger)
        .child(
            Icon::new(IconName::CircleAlert)
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(palette.danger),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(11.5))
                .text_color(palette.text_primary)
                .child(error),
        )
        .children(sign_in)
        .child(
            ghost_icon_button(
                format!("comp-send-err-x-{slot_tag}"),
                IconName::Close,
                "Dismiss error",
            )
            .on_click(move |_, _, cx| {
                let key = dismiss_key.clone();
                dismiss_st.update(cx, |s, cx| {
                    s.last_send_errors.remove(&key);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    Some(banner)
}

pub(super) fn render_notice(msg: impl Into<SharedString>, palette: &SagePalette) -> Div {
    h_flex()
        .mb(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            Icon::new(IconName::Info)
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(11.5))
                .text_color(palette.text_secondary)
                .child(msg.into()),
        )
}

pub(super) fn render_access_notice_banner(
    msg: String,
    slot_tag: &str,
    composer: &Entity<super::ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let dismiss_c = composer.clone();
    render_notice(msg, palette)
        .child(
            ghost_icon_button(
                format!("comp-acc-notice-x-{slot_tag}"),
                IconName::Close,
                "Dismiss notice",
            )
            .on_click(move |_, _, cx| {
                dismiss_c.update(cx, |c, cx| c.dismiss_access_change_notice(cx));
            }),
        )
        .into_any_element()
}
