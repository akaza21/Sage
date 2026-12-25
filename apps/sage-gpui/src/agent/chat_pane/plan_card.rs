//! Shared Markdown plan card & approval summary body (`L-S1`, `L-S5`) used by both the docked
//! approval card (`approval_card.rs`) and persisted `ToolPresentation::SwitchMode` transcript rows.

use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, px,
};
use gpui_component::text::TextView;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};

use super::approval::is_plan_approval_card;
use super::md_style::chat_text_view_style;
use crate::theme::SagePalette;

pub(super) fn proposed_plan(item: &ItemProjection) -> Option<&str> {
    match &item.content {
        ItemContent::Plan {
            markdown: Some(plan),
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => None,
    }
}

pub(crate) fn plan_markdown(item: &ItemProjection) -> Option<&str> {
    match &item.content {
        ItemContent::ToolCall {
            presentation:
                ToolPresentation::SwitchMode {
                    plan_markdown: Some(plan),
                    ..
                },
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => proposed_plan(item),
    }
}

pub(super) fn is_persistent_plan_card_item(item: &ItemProjection) -> bool {
    plan_markdown(item).is_some()
}

/// Returns true for Claude internal scratch plan file edits (`"Drafted plan"` / `"Updated plan"` /
/// `"Reviewed plan"`) that should be merged/suppressed when a turn already has a real plan card (`R6`).
pub(super) fn is_redundant_plan_draft_item(item: &ItemProjection) -> bool {
    matches!(
        &item.content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Think { label },
            ..
        } if matches!(label.as_str(), "Drafted plan" | "Updated plan" | "Reviewed plan")
    )
}

pub(super) struct SwitchModeRowProps<'a> {
    pub id: String,
    pub label: &'a str,
    pub mode_label: Option<&'a str>,
    pub mode_id: Option<&'a str>,
    pub plan_markdown: Option<&'a str>,
    pub detail: Option<&'a str>,
    pub tool_state: Option<ToolState>,
    pub plan_decision: Option<ServerRequestState>,
    pub action: Option<AnyElement>,
}

/// Renders a persisted `ToolPresentation::SwitchMode` item as a Markdown plan card when
/// `plan_markdown` is present (so the plan remains readable after approve or decline), or as a
/// concise mode-switch row otherwise.
pub(super) fn render_switch_mode_row(
    props: SwitchModeRowProps<'_>,
    palette: &SagePalette,
) -> AnyElement {
    let SwitchModeRowProps {
        id,
        label,
        mode_label,
        mode_id,
        plan_markdown,
        detail,
        tool_state,
        plan_decision,
        action,
    } = props;
    let plan_body = plan_markdown.map(str::trim).filter(|s| !s.is_empty());
    if let Some(md) = plan_body {
        let (status, status_color) = match plan_decision {
            Some(
                ServerRequestState::ResolvedAllowed
                | ServerRequestState::AllowPending
                | ServerRequestState::AllowCommitted,
            ) => ("Approved", palette.success),
            Some(
                ServerRequestState::ResolvedDeclined
                | ServerRequestState::DeclinePending
                | ServerRequestState::DeclineCommitted,
            ) => ("Declined", palette.text_muted),
            Some(ServerRequestState::Cancelled) => ("Cancelled", palette.text_muted),
            Some(ServerRequestState::Received | ServerRequestState::Asked) => {
                ("Awaiting review", palette.accent_text)
            }
            _ => match tool_state {
                Some(ToolState::Completed) => ("Approved", palette.success),
                Some(ToolState::Failed | ToolState::Cancelled) => ("Declined", palette.text_muted),
                Some(ToolState::WaitingForApproval) => ("Awaiting review", palette.accent_text),
                _ => ("Proposed plan", palette.text_muted),
            },
        };
        let md_id = format!("plan-md-{id}");
        return v_flex()
            .debug_selector(move || format!("transcript-plan-card-{id}"))
            .w_full()
            .min_w_0()
            .rounded(px(10.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(12.0))
                    .py(px(7.0))
                    .gap(px(8.0))
                    .items_center()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        Icon::new(IconName::FileText)
                            .size(px(12.5))
                            .text_color(palette.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child("Plan"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(status_color)
                            .child(status),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_size(px(12.5))
                    .line_height(px(19.0))
                    .text_color(palette.text_body)
                    .child(
                        TextView::markdown(SharedString::from(md_id), md.to_owned())
                            .style(chat_text_view_style()),
                    ),
            )
            .children(action.map(|action| {
                h_flex()
                    .justify_end()
                    .px(px(12.0))
                    .pb(px(10.0))
                    .child(action)
            }))
            .into_any_element();
    }
    let mode = mode_label
        .or(mode_id)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let base = match mode {
        Some(m) if m.eq_ignore_ascii_case("ready to code?") => "Proposed plan".to_owned(),
        Some(m) => format!("Switched mode to {m}"),
        None if !label.trim().is_empty() => label.to_owned(),
        None => "Switched mode".to_owned(),
    };
    let text = match detail
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != base)
    {
        Some(extra) => format!("{base}: {}", extra.lines().next().unwrap_or(extra).trim()),
        None => base,
    };
    let tone = match tool_state {
        Some(ToolState::Failed) => palette.danger,
        _ => palette.text_muted,
    };
    h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(IconName::Settings)
                .size(px(12.0))
                .text_color(tone),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child(text),
        )
        .into_any_element()
}

pub(super) fn plan_request<'a>(
    turn_items: &'a [ItemProjection],
    plan: &ItemProjection,
) -> Option<(ServerRequestState, Option<&'a str>)> {
    let request = |item: &'a ItemProjection| match &item.content {
        ItemContent::PermissionRequest {
            is_plan_approval,
            summary,
            state,
            user_deny_note,
            ..
        } if is_plan_approval_card(*is_plan_approval, summary.as_str()) => {
            Some((*state, user_deny_note.as_ref().map(|note| note.as_str())))
        }
        _ => None,
    };
    let is_plan = |item: &ItemProjection| {
        matches!(
            item.content,
            ItemContent::ToolCall {
                presentation: ToolPresentation::SwitchMode { .. },
                ..
            }
        )
    };
    let at = turn_items.iter().position(|item| item.id == plan.id)?;
    let (before, after) = (&turn_items[..at], &turn_items[at + 1..]);
    after
        .iter()
        .take_while(|item| !is_plan(item))
        .find_map(request)
        .or_else(|| {
            let is_first_plan = !before.iter().any(is_plan);
            before
                .iter()
                .rev()
                .filter(|_| is_first_plan)
                .find_map(request)
        })
}

/// Renders the user's persisted plan-approval refusal note directly beneath its own plan card
/// (`BB3`/`Z6`), never the harness-authored `PermissionRequest.reason`.
pub(super) fn render_plan_user_feedback_note(
    turn: &sage_acp_store::TurnProjection,
    plan: &ItemProjection,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let (_, note) = plan_request(turn.items.as_slice(), plan)?;
    let note = note.map(str::trim).filter(|note| !note.is_empty())?;
    let dbg = format!("plan-user-note-{}", plan.id.as_str());
    Some(
        div()
            .debug_selector(move || dbg.clone())
            .pl(px(10.0))
            .border_l_2()
            .border_color(palette.accent.opacity(0.6))
            .text_size(px(12.5))
            .text_color(palette.text_secondary)
            .child(format!("You: {note}"))
            .into_any_element(),
    )
}
