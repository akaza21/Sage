//! Unified calm T3 Code / Linear turn error presentation for Agent transcripts.
//!
//! - `TurnErrorSeverity::Interrupted`: quiet muted inline row (zero red fill, zero red border)
//!   with subtle horizontal divider, inline ghost `Retry`, and optional `Details` drawer.
//! - `AuthRequired` / `RateLimited` / `Failure`: calm elevated surface (`#1A1A1B` dark) with a
//!   subtle 1px semantic hairline (`danger.opacity(0.28)` / `warning.opacity(0.30)`), 14px soft
//!   icon, Sentence-case title, concise body, and expandable `Details` + `Copy` / `Retry` actions.

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::chat_pane::ChatPane;
use super::chat_pane::error_format::{FormattedTurnError, TurnErrorSeverity};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct TurnErrorBannerProps<'a> {
    pub slot_tag: &'a str,
    pub turn_id: &'a str,
    pub formatted: &'a FormattedTurnError,
    pub details_expanded: bool,
    pub retry_prompt: Option<&'a str>,
    pub chat_id: Option<&'a str>,
    pub can_retry: bool,
}

#[derive(Clone, Copy)]
enum ActionStyle {
    Pill,
    GhostPrimary,
    GhostMuted,
}

/// Renders either a quiet inline interrupted row or a calm Linear semantic error card.
pub(super) fn render_turn_error_banner(
    props: &TurnErrorBannerProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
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
    let settings_el = props.formatted.show_open_settings.then(|| {
        let st = state.clone();
        action_button(
            format!("err-settings-{}-{}", props.slot_tag, props.turn_id),
            small_icon(IconName::Settings, 11.5, palette.text_secondary),
            "Open Settings",
            ActionStyle::Pill,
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
    let has_actions =
        settings_el.is_some() || retry_el.is_some() || details_el.is_some() || copy_el.is_some();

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

fn action_button(
    id: String,
    icon: AnyElement,
    label: &'static str,
    style: ActionStyle,
    palette: &SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fg, hover_fg, hover_bg, weight, is_pill) = match style {
        ActionStyle::Pill => (
            palette.text_primary,
            palette.text_primary,
            palette.fill_active,
            FontWeight::MEDIUM,
            true,
        ),
        ActionStyle::GhostPrimary => (
            palette.text_secondary,
            palette.text_primary,
            palette.row_hover,
            FontWeight::MEDIUM,
            false,
        ),
        ActionStyle::GhostMuted => (
            palette.text_muted,
            palette.text_secondary,
            palette.row_hover,
            FontWeight::NORMAL,
            false,
        ),
    };
    h_flex()
        .id(SharedString::from(id))
        .h(px(24.0))
        .px(px(if is_pill { 8.0 } else { 6.5 }))
        .gap(px(4.0))
        .items_center()
        .rounded(px(6.0))
        .when(is_pill, |b| {
            b.bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
        })
        .cursor_pointer()
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .on_click(on_click)
        .child(icon)
        .child(div().text_size(px(11.5)).font_weight(weight).child(label))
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
    Some(action_button(
        format!("err-retry-{}-{}", props.slot_tag, props.turn_id),
        Icon::new(AssetIcon::RefreshCw)
            .size(px(11.5))
            .text_color(palette.text_muted)
            .into_any_element(),
        "Retry",
        ActionStyle::GhostPrimary,
        palette,
        move |_, _, cx| {
            let (text, target) = (prompt_owned.clone(), cid_owned.clone());
            st.update(cx, |s, cx| {
                let _ = s.dispatch_prompt_to_chat(Some(target), text, false, cx);
            });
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
    action_button(
        format!("err-details-{}-{}", props.slot_tag, props.turn_id),
        small_icon(chevron, 11.0, palette.text_muted),
        "Details",
        ActionStyle::GhostMuted,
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
    action_button(
        format!("err-copy-{}-{}", props.slot_tag, props.turn_id),
        small_icon(IconName::Copy, 11.5, palette.text_muted),
        "Copy",
        ActionStyle::GhostMuted,
        palette,
        move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            st.update(cx, |s, cx| {
                s.push_toast("Copied error details", false);
                cx.notify();
            });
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
