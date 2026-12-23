//! Shared Markdown plan card & approval summary body (`L-S1`, `L-S5`) used by both the docked
//! approval card (`approval_card.rs`) and persisted `ToolPresentation::SwitchMode` transcript rows.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextView;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::ToolCategory;
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState, TurnState};

use super::approval::extract_plan_markdown_body;
use super::format::is_mcp_tool_label;
use super::md_style::chat_text_view_style;
use super::turn_items::TurnRenderCtx;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

pub(super) fn approval_category_icon(category: ToolCategory, summary: &str) -> Icon {
    if category == ToolCategory::Mcp || is_mcp_tool_label(summary) {
        return Icon::new(AssetIcon::Plug);
    }
    match category {
        ToolCategory::Execute => Icon::new(IconName::SquareTerminal),
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete | ToolCategory::Move => {
            Icon::new(AssetIcon::Pencil)
        }
        ToolCategory::Read
        | ToolCategory::List
        | ToolCategory::Search
        | ToolCategory::ImageView => Icon::new(IconName::FileText),
        ToolCategory::WebSearch | ToolCategory::Fetch => Icon::new(IconName::Globe),
        _ => Icon::new(AssetIcon::ShieldCheck),
    }
}

/// Renders the docked approval card header row (icon, title, optional `1 of N` badge).
pub(super) fn render_approval_header(
    category: ToolCategory,
    summary: &str,
    heading: String,
    pending_count: usize,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .gap(px(8.0))
        .items_center()
        .child(
            approval_category_icon(category, summary)
                .size(px(15.0))
                .text_color(palette.accent_text),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(heading),
        )
        .when(pending_count > 1, |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .border_1()
                    .border_color(palette.hairline)
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .child(format!("1 of {pending_count}")),
            )
        })
        .into_any_element()
}

/// Renders either the scrollable Markdown plan preview (for `ExitPlanMode`) or the monospace
/// command summary box (with a Deny-by-default warning when the command is hidden).
pub(super) fn render_approval_summary_body(
    slot_tag: &str,
    item_id: &str,
    summary: &str,
    is_plan: bool,
    is_hidden_cmd: bool,
    palette: &SagePalette,
) -> AnyElement {
    if is_plan {
        let body = extract_plan_markdown_body(summary).to_owned();
        return div()
            .id(SharedString::from(format!(
                "perm-plan-{slot_tag}-{item_id}"
            )))
            .debug_selector(|| "perm-plan-markdown-card".into())
            .w_full()
            .min_w_0()
            .px(px(12.0))
            .py(px(10.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .rounded(px(8.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline)
            .text_size(px(12.5))
            .line_height(px(19.0))
            .text_color(palette.text_body)
            .child(
                TextView::markdown(
                    SharedString::from(format!("perm-plan-md-{slot_tag}-{item_id}")),
                    body,
                )
                .style(chat_text_view_style()),
            )
            .into_any_element();
    }
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .child(
            div()
                .id(SharedString::from(format!("perm-sum-{slot_tag}-{item_id}")))
                .w_full()
                .min_w_0()
                .px(px(10.0))
                .py(px(8.0))
                .max_h(px(140.0))
                .overflow_y_scroll()
                .rounded(px(8.0))
                .bg(palette.card)
                .border_1()
                .border_color(if is_hidden_cmd {
                    palette.warning.opacity(0.45)
                } else {
                    palette.hairline
                })
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(palette.text_body)
                .child(summary.to_owned()),
        )
        .when(is_hidden_cmd, |col| {
            col.child(
                div()
                    .debug_selector(|| "perm-hidden-deny-warning".into())
                    .text_size(px(11.5))
                    .text_color(palette.warning)
                    .child("Deny is selected by default because Sage could not safely display this command."),
            )
        })
        .into_any_element()
}

fn proposed_plan(item: &sage_acp_store::ItemProjection) -> Option<&str> {
    match &item.content {
        sage_acp_store::ItemContent::Plan {
            markdown: Some(plan),
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => None,
    }
}

pub(super) fn is_persistent_plan_card_item(item: &sage_acp_store::ItemProjection) -> bool {
    proposed_plan(item).is_some()
        || matches!(
            &item.content,
            sage_acp_store::ItemContent::ToolCall {
                presentation: sage_acp_store::ToolPresentation::SwitchMode {
                    plan_markdown: Some(md),
                    ..
                },
                ..
            } if !md.as_str().trim().is_empty()
        )
}

/// Returns true for Claude internal scratch plan file edits (`"Drafted plan"` / `"Updated plan"` /
/// `"Reviewed plan"`) that should be merged/suppressed when a turn already has a real plan card (`R6`).
pub(super) fn is_redundant_plan_draft_item(item: &sage_acp_store::ItemProjection) -> bool {
    matches!(
        &item.content,
        sage_acp_store::ItemContent::ToolCall {
            presentation: sage_acp_store::ToolPresentation::Think { label },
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

pub(super) fn render_proposed_plan(
    slot_tag: &str,
    turn: &sage_acp_store::TurnProjection,
    item: &sage_acp_store::ItemProjection,
    ctx: &TurnRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let plan = proposed_plan(item)?;
    let can_start = turn.state == TurnState::Completed
        && ctx.is_latest_turn
        && !ctx.chat_running
        && !ctx.read_only;
    let action = ctx.chat_id.filter(|_| can_start).map(|chat_id| {
        let id = format!("implement-plan-{slot_tag}-{}", item.id.as_str());
        let (state, chat_id) = (state.clone(), chat_id.to_owned());
        let (turn_id, plan) = (turn.id.as_str().to_owned(), plan.to_owned());
        Button::new(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .xsmall()
            .primary()
            .label("Implement plan")
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.implement_plan(chat_id.clone(), &turn_id, &plan, cx);
                });
            })
            .into_any_element()
    });
    Some(render_switch_mode_row(
        SwitchModeRowProps {
            id: format!("plan-{slot_tag}-{}", item.id.as_str()),
            label: "",
            mode_label: None,
            mode_id: None,
            plan_markdown: Some(plan),
            detail: None,
            tool_state: None,
            plan_decision: None,
            action,
        },
        palette,
    ))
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

/// Renders the user's persisted plan-approval refusal note directly beneath a resolved plan card
/// (`BB3`/`Z6`). Reads ONLY `user_deny_note` from the turn's own plan approval request, never
/// harness-authored `PermissionRequest.reason`.
pub(super) fn render_plan_user_feedback_note(
    turn: &sage_acp_store::TurnProjection,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let note = turn
        .items
        .as_slice()
        .iter()
        .rev()
        .find_map(|it| match &it.content {
            sage_acp_store::ItemContent::PermissionRequest {
                is_plan_approval: true,
                user_deny_note: Some(note),
                ..
            } if !note.as_str().trim().is_empty() => Some(note.as_str().trim()),
            _ => None,
        })?;
    let dbg = format!("plan-user-note-{}", turn.id.as_str());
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
