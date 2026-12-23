//! Unified calm T3 Code / Linear turn error presentation for Agent transcripts.
//!
//! - `TurnErrorSeverity::Interrupted`: quiet muted inline row (zero red fill, zero red border)
//!   with subtle horizontal divider, inline ghost `Retry`, and optional `Details` drawer.
//! - `AuthRequired` / `RateLimited` / `Failure`: calm elevated surface (`#1A1A1B` dark) with a
//!   subtle 1px semantic hairline (`danger.opacity(0.28)` / `warning.opacity(0.30)`), 14px soft
//!   icon, Sentence-case title, concise body, and expandable `Details` + `Copy` / `Retry` actions.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, IntoElement as _, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::chat_pane::ChatPane;
use super::chat_pane::error_format::{FormattedTurnError, TurnErrorSeverity};
use super::widgets::{BannerActionStyle, render_banner_action_button, render_recovered_auth_row};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::copy_and_toast;

pub(super) struct TurnErrorBannerProps<'a> {
    pub slot_tag: &'a str,
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub formatted: &'a FormattedTurnError,
    pub details_expanded: bool,
    pub retry_prompt: Option<&'a str>,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
    pub auth_recovered: bool,
}

/// Renders either a quiet inline interrupted/recovered-auth row or a calm Linear semantic error card.
pub(super) fn render_turn_error_banner(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    if props.formatted.severity == TurnErrorSeverity::AuthRequired && props.auth_recovered {
        return render_recovered_auth_row(props.turn_id, palette);
    }
    if props.formatted.severity == TurnErrorSeverity::Interrupted {
        render_interrupted_row(props, pane, state, palette)
    } else {
        render_semantic_card(props, pane, state, palette)
    }
}

fn small_icon(icon: IconName, size: f32, color: Hsla) -> AnyElement {
    Icon::new(icon)
        .size(px(size))
        .text_color(color)
        .into_any_element()
}

fn render_interrupted_row(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let icon = if props.formatted.title == "Stopped" {
        IconName::Square
    } else {
        IconName::CircleAlert
    };
    let details = props.formatted.details.as_deref();
    let retry_el = build_retry_action(props, state, palette);
    let details_el = details.map(|_| build_details_toggle(props, pane, palette));

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .py(px(2.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .child(small_icon(icon, 12.5, palette.text_muted)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_muted)
                        .child(props.formatted.title.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(12.0))
                        .h(px(1.0))
                        .bg(palette.hairline),
                )
                .when(details_el.is_some() || retry_el.is_some(), |row| {
                    row.child(
                        h_flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .when_some(details_el, |r, el| r.child(el))
                            .when_some(retry_el, |r, el| r.child(el)),
                    )
                }),
        )
        .when(props.details_expanded, |col| {
            col.when_some(details, |c, raw| {
                c.child(render_details_well(props, raw, true, state, palette))
            })
        })
        .into_any_element()
}

fn render_semantic_card(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (border_color, icon_el) = match props.formatted.severity {
        TurnErrorSeverity::AuthRequired => (
            palette.warning.opacity(0.30),
            Icon::new(AssetIcon::Lock)
                .size(px(14.0))
                .text_color(palette.warning.opacity(0.90))
                .into_any_element(),
        ),
        TurnErrorSeverity::RateLimited => (
            palette.warning.opacity(0.30),
            small_icon(IconName::TriangleAlert, 14.0, palette.warning.opacity(0.90)),
        ),
        TurnErrorSeverity::Failure | TurnErrorSeverity::Interrupted => (
            palette.danger.opacity(0.28),
            small_icon(IconName::CircleAlert, 14.0, palette.danger.opacity(0.85)),
        ),
    };

    let details = props.formatted.details.as_deref();
    let sign_in_el = (props.formatted.severity == TurnErrorSeverity::AuthRequired).then(|| {
        let (st, cid) = (state.clone(), props.chat_id.map(str::to_owned));
        render_banner_action_button(
            format!("err-signin-{}-{}", props.slot_tag, props.turn_id),
            Icon::new(AssetIcon::Lock)
                .size(px(11.5))
                .text_color(palette.text_secondary)
                .into_any_element(),
            "Sign in",
            BannerActionStyle::Pill,
            palette,
            move |_, _, cx| {
                let target_cid = cid.clone();
                st.update(cx, |s, cx| {
                    let key = target_cid
                        .as_deref()
                        .unwrap_or(crate::state::DRAFT_CHAT_KEY);
                    if let Some(hid) = s
                        .harness_for_chat(key)
                        .or_else(|| s.selected_harness())
                        .map(|h| h.id.clone())
                    {
                        s.start_harness_sign_in_async(hid, cx);
                    } else {
                        s.open_settings_section(SettingsSection::Harnesses, cx);
                    }
                });
            },
        )
    });
    let settings_el = props.formatted.show_open_settings.then(|| {
        let st = state.clone();
        let style = if sign_in_el.is_some() {
            BannerActionStyle::GhostPrimary
        } else {
            BannerActionStyle::Pill
        };
        render_banner_action_button(
            format!("err-settings-{}-{}", props.slot_tag, props.turn_id),
            small_icon(IconName::Settings, 11.5, palette.text_secondary),
            "Open Settings",
            style,
            palette,
            move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Harnesses, cx)
                });
            },
        )
    });
    let retry_el = build_retry_action(props, state, palette);
    let details_el = details.map(|_| build_details_toggle(props, pane, palette));
    let copy_el = details.map(|raw| build_copy_action(props, raw, state, palette));
    let has_actions = sign_in_el.is_some()
        || settings_el.is_some()
        || retry_el.is_some()
        || details_el.is_some()
        || copy_el.is_some();

    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(8.0))
        .rounded(px(10.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(border_color)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(9.0))
                .child(div().pt(px(2.0)).flex_shrink_0().child(icon_el))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(props.formatted.title.clone()),
                        )
                        .when_some(props.formatted.body.as_ref(), |col, body| {
                            col.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .line_height(px(17.0))
                                    .text_color(palette.text_secondary)
                                    .child(body.clone()),
                            )
                        }),
                ),
        )
        .when(has_actions, |card| {
            card.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .pl(px(23.0))
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(sign_in_el, |r, el| r.child(el))
                            .when_some(settings_el, |r, el| r.child(el))
                            .when_some(retry_el, |r, el| r.child(el)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.0))
                            .when_some(details_el, |r, el| r.child(el))
                            .when_some(copy_el, |r, el| r.child(el)),
                    ),
            )
        })
        .when(props.details_expanded, |card| {
            card.when_some(details, |c, raw| {
                c.child(render_details_well(props, raw, false, state, palette))
            })
        })
        .into_any_element()
}

fn build_retry_action(
    props: &TurnErrorBannerProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    if !props.can_retry {
        return None;
    }
    let (prompt, cid) = props.retry_prompt.zip(props.chat_id)?;
    let (prompt_owned, cid_owned, st) = (prompt.to_owned(), cid.to_owned(), state.clone());
    let (session_owned, turn_owned) = (props.session_id.to_owned(), props.turn_id.to_owned());
    Some(render_banner_action_button(
        format!("err-retry-{}-{}", props.slot_tag, props.turn_id),
        Icon::new(AssetIcon::RefreshCw)
            .size(px(11.5))
            .text_color(palette.text_muted)
            .into_any_element(),
        "Retry",
        BannerActionStyle::GhostPrimary,
        palette,
        move |_, _, cx| {
            let (text, target) = (prompt_owned.clone(), cid_owned.clone());
            let (session, turn) = (session_owned.clone(), turn_owned.clone());
            st.update(cx, |s, cx| s.retry_turn(target, session, turn, text, cx));
        },
    ))
}

fn build_details_toggle(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let (key, pane_ent) = (
        format!("{}-err-{}", props.slot_tag, props.turn_id),
        pane.clone(),
    );
    let chevron = if props.details_expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    render_banner_action_button(
        format!("err-details-{}-{}", props.slot_tag, props.turn_id),
        small_icon(chevron, 11.0, palette.text_muted),
        "Details",
        BannerActionStyle::GhostMuted,
        palette,
        move |_, _, cx| {
            pane_ent.update(cx, |this, cx| {
                if !this.expanded_turns.remove(&key) {
                    this.expanded_turns.insert(key.clone());
                }
                cx.notify();
            });
        },
    )
}

fn build_copy_action(
    props: &TurnErrorBannerProps<'_>,
    raw: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (text, st) = (raw.to_owned(), state.clone());
    render_banner_action_button(
        format!("err-copy-{}-{}", props.slot_tag, props.turn_id),
        small_icon(IconName::Copy, 11.5, palette.text_muted),
        "Copy",
        BannerActionStyle::GhostMuted,
        palette,
        move |_, _, cx| {
            copy_and_toast(&st, text.clone(), "Copied error details", cx);
        },
    )
}

fn render_details_well(
    props: &TurnErrorBannerProps<'_>,
    raw: &str,
    include_copy: bool,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let bg = if include_copy {
        palette.surface_elevated
    } else {
        palette.card
    };
    let copy_el = include_copy.then(|| build_copy_action(props, raw, state, palette));
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(palette.hairline)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(11.5))
                .line_height(px(16.0))
                .text_color(palette.text_muted)
                .child(raw.to_owned()),
        )
        .when_some(copy_el, |row, el| row.child(el))
        .into_any_element()
}
