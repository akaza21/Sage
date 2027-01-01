//! In-composer outdated-harness prompt (`H3`), driven strictly by `HarnessDefinition` metadata
//! (zero harness-name branching): headline `"<Harness> <installed> is older than Sage needs (<floor>)"`,
//! exact update command with Copy, `"Re-check"`, and `"Settings"` drawer link.

use gpui::{
    AnyElement, Div, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

use super::ComposerView;
use crate::agent::error_banner::render_sign_in_button;
use sage_gpui_core::settings_shared::harness_readiness::{
    HarnessCardState, classify_harness_readiness,
};
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette};
use sage_gpui_core::ui::{
    Named as _, copy_and_toast, ghost_icon_button, picks, tinted_icon, words,
};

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
    let id = format!("{slot_tag}-{}", prompt.harness_id);
    let button = |name: &str, icon: IconName, label: &'static str| {
        let selector = format!("outdated-harness-{name}-{id}");
        Button::new(SharedString::from(format!("outdated-{name}-{id}")))
            .debug_selector(move || selector.clone())
            .icon(icon)
            .label(label)
            .ghost()
            .xsmall()
            .compact()
    };
    let recheck = button("recheck", IconName::RefreshCw, "Re-check")
        .on_click(picks(state, |s, _, _| {
            s.runtime.spawn_refresh_harnesses_and_caches()
        }));
    let settings = button("settings", IconName::Settings, "Settings")
        .on_click(picks(state, |s, _, cx| {
            s.open_settings_section(SettingsSection::Harnesses, cx)
        }));
    let command = prompt.update_command.clone().map(|command| {
        let (state, copied) = (state.clone(), command.clone());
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
                words(11.0, palette.text_primary, command)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY),
            )
            .child(
                button("copy", IconName::Copy, "Copy").on_click(move |_, _, cx| {
                    copy_and_toast(&state, copied.clone(), "Copied update command", cx);
                }),
            )
    });
    v_flex()
        .named(format!("outdated-harness-banner-{id}"))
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
                .child(tinted_icon(IconName::TriangleAlert, 13.0, palette.warning).flex_shrink_0())
                .child(
                    words(12.0, palette.text_primary, prompt.headline.clone())
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .font_medium(),
                ),
        )
        .children(command)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(recheck)
                .child(settings),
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
    let dismissed = chat_key.to_owned();
    let banner = message_row(
        tinted_icon(IconName::CircleAlert, 13.0, palette.danger),
        words(11.5, palette.text_primary, error),
        palette.danger,
    )
    .named(format!("send-error-banner-{slot_tag}"))
    .py(px(6.0))
    .bg(palette.danger_surface)
    .children(sign_in)
    .child(
        ghost_icon_button(
            format!("comp-send-err-x-{slot_tag}"),
            IconName::Close,
            "Dismiss error",
        )
        .on_click(picks(state, move |s, _, cx| {
            s.last_send_errors.remove(&dismissed);
            cx.notify();
        })),
    );
    Some(banner.into_any_element())
}

fn message_row(icon: Icon, text: Div, border: Hsla) -> Div {
    h_flex()
        .mb(px(6.0))
        .px(px(10.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(border)
        .child(icon.flex_shrink_0())
        .child(text.flex_1().min_w_0().whitespace_normal())
}

pub(super) fn render_notice(msg: impl Into<SharedString>, palette: &SagePalette) -> Div {
    message_row(
        tinted_icon(IconName::Info, 12.5, palette.text_muted),
        words(11.5, palette.text_secondary, msg.into()),
        palette.hairline_strong,
    )
    .py(px(5.0))
    .bg(palette.surface_elevated)
}

pub(super) fn render_access_notice_banner(
    msg: String,
    slot_tag: &str,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> Div {
    render_notice(msg, palette).child(
        ghost_icon_button(
            format!("comp-acc-notice-x-{slot_tag}"),
            IconName::Close,
            "Dismiss notice",
        )
        .on_click(picks(composer, |c, _, cx| {
            c.dismiss_access_change_notice(cx)
        })),
    )
}
