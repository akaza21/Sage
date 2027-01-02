//! Unified calm T3 Code / Linear turn error presentation for Agent transcripts.
//!
//! - `TurnErrorSeverity::Interrupted`: quiet muted inline row (zero red fill, zero red border)
//!   with subtle horizontal divider, inline ghost `Retry`, and optional `Details` drawer.
//! - `AuthRequired` / `RateLimited` / `Failure`: calm elevated surface (`#1A1A1B` dark) with a
//!   subtle 1px semantic hairline (`danger.opacity(0.28)` / `warning.opacity(0.30)`), 14px soft
//!   icon, Sentence-case title, concise body, and expandable `Details` + `Copy` / `Retry` actions.

use gpui::{
    AnyElement, App, Div, Entity, IntoElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::chat_pane::ChatPane;
use super::chat_pane::error_format::{FormattedTurnError, TurnErrorSeverity};
use super::widgets::{BannerActionStyle, banner_button, calm_card, render_recovered_auth_row};
use sage_gpui_core::state::{DRAFT_CHAT_KEY, SentPrompt, SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Status, copy_and_toast, fold_icon, picks, tinted_icon, words};

pub(super) struct TurnErrorBannerProps<'a> {
    pub slot_tag: &'a str,
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub formatted: &'a FormattedTurnError,
    pub details_expanded: bool,
    pub retry_prompt: Option<(&'a str, &'a str)>,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
    pub auth_recovered: bool,
}

impl TurnErrorBannerProps<'_> {
    fn id(&self, name: &str) -> String {
        format!("err-{name}-{}-{}", self.slot_tag, self.turn_id)
    }
}

/// Renders either a quiet inline interrupted/recovered-auth row or a calm Linear semantic error card.
pub(super) fn render_turn_error_banner(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let severity = props.formatted.severity;
    if severity == TurnErrorSeverity::AuthRequired && props.auth_recovered {
        return render_recovered_auth_row(props.turn_id, palette);
    }
    let is_quiet = severity == TurnErrorSeverity::Interrupted;
    let details = props.formatted.details.as_deref();
    let well = details.filter(|_| props.details_expanded).map(|raw| {
        let fill = if is_quiet {
            palette.surface_elevated
        } else {
            palette.card
        };
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(7.0))
            .bg(fill)
            .border_1()
            .border_color(palette.hairline)
            .child(
                words(11.5, palette.text_muted, raw.to_owned())
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .line_height(ui_px(16.0)),
            )
            .children(is_quiet.then(|| copy_button(props, raw, state, palette)))
    });
    let banner = if is_quiet {
        render_interrupted_row(props, pane, state, palette)
    } else {
        render_semantic_card(props, pane, state, palette)
    };
    banner.children(well).into_any_element()
}

pub(super) fn render_sign_in_button(
    id: String,
    chat_key: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Stateful<Div> {
    render_turn_sign_in_button(id, chat_key, None, state, palette)
}

fn render_turn_sign_in_button(
    id: String,
    chat_key: &str,
    session_id: Option<&str>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let chat_key = chat_key.to_owned();
    let session_id = session_id.map(str::to_owned);
    let icon = tinted_icon(AssetIcon::Lock, 11.5, palette.text_secondary);
    banner_button(id, icon, "Sign in", BannerActionStyle::Pill, palette).on_click(picks(
        state,
        move |s, _, cx| {
            let from_session = session_id.as_deref().and_then(|sid| {
                let loaded = s.chat_pages.get(&chat_key)?;
                let session = loaded
                    .page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|session| session.id.as_str() == sid)?;
                sage_gpui_core::state::resolve_harness_id_for_binding(
                    &s.harnesses,
                    session.binding_id.as_str(),
                )
            });
            let harness_id = from_session.or_else(|| {
                s.harness_for_chat(&chat_key)
                    .or_else(|| s.selected_harness())
                    .map(|harness| harness.id.clone())
            });
            match harness_id {
                Some(harness_id) => s.sign_in_to_harness(harness_id, cx),
                None => s.open_settings_section(SettingsSection::Harnesses, cx),
            }
        },
    ))
}

fn render_interrupted_row(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Div {
    let line = div()
        .flex_1()
        .min_w(px(12.0))
        .h(px(1.0))
        .bg(palette.hairline);
    v_flex().w_full().min_w_0().gap(px(6.0)).child(
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .py(px(2.0))
            .child(Status::Interrupted.icon(palette))
            .child(words(
                12.5,
                palette.text_muted,
                props.formatted.title.clone(),
            ))
            .children(retry_button(props, state, palette))
            .child(line)
            .children(details_toggle(props, pane, palette)),
    )
}

fn render_semantic_card(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Div {
    let error = props.formatted;
    let warning = palette.warning.opacity(0.90);
    let icon = match error.severity {
        TurnErrorSeverity::AuthRequired => tinted_icon(AssetIcon::Lock, 14.0, warning),
        TurnErrorSeverity::RateLimited => tinted_icon(IconName::TriangleAlert, 14.0, warning),
        TurnErrorSeverity::Failure | TurnErrorSeverity::Interrupted => {
            tinted_icon(IconName::CircleAlert, 14.0, palette.danger.opacity(0.85))
        }
    };
    let asks_sign_in = error.severity == TurnErrorSeverity::AuthRequired;
    let border = if asks_sign_in || error.severity == TurnErrorSeverity::RateLimited {
        palette.warning.opacity(0.30)
    } else {
        palette.danger.opacity(0.28)
    };
    let sign_in = asks_sign_in.then(|| {
        let chat_key = props.chat_id.unwrap_or(DRAFT_CHAT_KEY);
        let sid = (!props.session_id.is_empty()).then_some(props.session_id);
        render_turn_sign_in_button(props.id("signin"), chat_key, sid, state, palette)
    });
    let settings = error.show_open_settings.then(|| {
        let style = if asks_sign_in {
            BannerActionStyle::GhostPrimary
        } else {
            BannerActionStyle::Pill
        };
        let icon = tinted_icon(IconName::Settings, 11.5, palette.text_secondary);
        banner_button(props.id("settings"), icon, "Open Settings", style, palette)
            .on_click(picks(state, |s, _, cx| {
                s.open_settings_section(SettingsSection::Harnesses, cx)
            }))
    });
    let copy = error.details.as_deref();
    let copy = copy.map(|raw| copy_button(props, raw, state, palette));
    let actions = sign_in.into_iter().chain(settings);
    let actions: Vec<_> = actions.chain(retry_button(props, state, palette)).collect();
    let details = details_toggle(props, pane, palette).into_iter().chain(copy);
    let details: Vec<_> = details.collect();
    let has_actions = !actions.is_empty() || !details.is_empty();
    let row = has_actions.then(|| {
        h_flex()
            .w_full()
            .min_w_0()
            .pl(px(23.0))
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(h_flex().items_center().gap(px(6.0)).children(actions))
            .child(h_flex().items_center().gap(px(4.0)).children(details))
    });
    calm_card(icon, &error.title, error.body.as_deref(), border, palette)
        .gap(px(8.0))
        .children(row)
}

fn retry_button(
    props: &TurnErrorBannerProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<Stateful<Div>> {
    let retry = props.retry_prompt.filter(|_| props.can_retry);
    let ((message, text), chat_id) = retry.zip(props.chat_id)?;
    let (prompt, chat_id) = (SentPrompt::new(message, text), chat_id.to_owned());
    let (session, turn) = (props.session_id.to_owned(), props.turn_id.to_owned());
    let icon = tinted_icon(AssetIcon::RefreshCw, 11.5, palette.text_muted);
    let style = BannerActionStyle::GhostPrimary;
    let button = banner_button(props.id("retry"), icon, "Retry", style, palette);
    Some(button.on_click(picks(state, move |s, _, cx| {
        let (chat_id, session, turn) = (chat_id.clone(), session.clone(), turn.clone());
        s.retry_turn(chat_id, session, turn, prompt.clone(), cx);
    })))
}

fn details_toggle(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> Option<Stateful<Div>> {
    props.formatted.details.as_ref()?;
    let key = format!("{}-err-{}", props.slot_tag, props.turn_id);
    let icon = tinted_icon(fold_icon(props.details_expanded), 11.0, palette.text_muted);
    let style = BannerActionStyle::GhostMuted;
    let button = banner_button(props.id("details"), icon, "Details", style, palette);
    let button = button.aria_expanded(props.details_expanded);
    Some(button.on_click(picks(pane, move |pane, _, cx| {
        if !pane.expanded_turns.remove(&key) {
            pane.expanded_turns.insert(key.clone());
        }
        cx.notify();
    })))
}

fn copy_button(
    props: &TurnErrorBannerProps<'_>,
    raw: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (text, state) = (raw.to_owned(), state.clone());
    let icon = tinted_icon(IconName::Copy, 11.5, palette.text_muted);
    let style = BannerActionStyle::GhostMuted;
    banner_button(props.id("copy"), icon, "Copy", style, palette).on_click(
        move |_, _, cx: &mut App| {
            copy_and_toast(&state, text.clone(), "Copied error details", cx);
        },
    )
}
