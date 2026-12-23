//! Resolved permission/answer pills, pending approval counting, and question URL banner.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::user_input::{UserInputAnswers, UserInputRequest, UserInputUrl};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};

use super::approval::latest_pending_permission_item;
use crate::state::{LoadedChat, PermissionTarget, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn pending_permission_count(loaded: &LoadedChat) -> usize {
    loaded
        .page
        .turns
        .as_slice()
        .iter()
        .flat_map(|t| t.items.as_slice().iter())
        .filter(|item| PermissionTarget::from_item(item).is_some())
        .count()
}

pub(super) fn pending_question_for_chat(
    s: &WorkbenchState,
    chat_id: Option<&str>,
) -> Option<(UserInputRequest, PermissionTarget)> {
    chat_id
        .and_then(|id| s.chat_pages.get(id))
        .and_then(latest_pending_permission_item)
        .and_then(pending_question)
}

pub(super) fn pending_question(
    item: &ItemProjection,
) -> Option<(UserInputRequest, PermissionTarget)> {
    match &item.content {
        ItemContent::PermissionRequest {
            user_input: Some(req),
            ..
        } if !req.is_confirmation() => Some(((**req).clone(), PermissionTarget::from_item(item)?)),
        _ => None,
    }
}

pub(super) fn format_resolved_answers(
    answers: Option<&UserInputAnswers>,
    req: Option<&UserInputRequest>,
) -> Option<String> {
    let ans = answers?;
    let mut parts = Vec::new();
    for entry in ans.as_slice() {
        let is_secret = req.is_some_and(|r| {
            r.questions
                .as_slice()
                .iter()
                .any(|q| q.id == entry.question_id && q.secret)
        });
        let mut vals = Vec::new();
        if let Some(opt) = &entry.selected_option {
            vals.push(opt.as_str().to_owned());
        }
        if let Some(opts) = &entry.selected_options {
            for o in opts.as_slice() {
                vals.push(o.as_str().to_owned());
            }
        }
        if let Some(txt) = &entry.text {
            vals.push(if is_secret {
                "••••".to_owned()
            } else {
                txt.as_str().chars().take(60).collect()
            });
        }
        if !vals.is_empty() {
            parts.push(vals.join(", "));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" · ");
    let clipped: String = joined.chars().take(120).collect();
    Some(if joined.chars().count() > 120 {
        format!("{clipped}…")
    } else {
        clipped
    })
}

/// Renders a quiet single-line transcript pill for already-resolved permission requests.
pub(super) fn render_resolved_permission_pill(
    item: &ItemProjection,
    palette: &SagePalette,
) -> AnyElement {
    let ItemContent::PermissionRequest {
        state,
        label,
        reason,
        answers,
        user_input,
        is_plan_approval,
        ..
    } = &item.content
    else {
        return div().into_any_element();
    };
    let dot = match state {
        ServerRequestState::ResolvedAllowed
        | ServerRequestState::AllowCommitted
        | ServerRequestState::AllowPending
        | ServerRequestState::ResponseQueued => palette.success,
        _ => palette.text_muted,
    };
    let answer_summary = format_resolved_answers(answers.as_ref(), user_input.as_deref());
    let summary_text = if *is_plan_approval {
        match state {
            ServerRequestState::AllowPending
            | ServerRequestState::AllowCommitted
            | ServerRequestState::ResponseQueued
            | ServerRequestState::ResolvedAllowed => "Started coding".to_owned(),
            ServerRequestState::DeclinePending
            | ServerRequestState::DeclineCommitted
            | ServerRequestState::ResolvedDeclined => "You kept planning".to_owned(),
            ServerRequestState::Cancelled => "Plan review cancelled".to_owned(),
            _ => "Awaiting plan review".to_owned(),
        }
    } else {
        format_resolved_approval_summary(
            *state,
            label.as_str(),
            reason.as_ref().map(|s| s.as_str()),
            answer_summary.as_deref(),
        )
    };
    h_flex()
        .min_h(px(26.0))
        .px(px(8.0))
        .gap(px(7.0))
        .items_center()
        .child(div().size(px(6.0)).rounded_full().bg(dot).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(summary_text),
        )
        .into_any_element()
}

/// Formats a resolved approval/question history row in plain language without redundant
/// protocol boilerplate like `"Permission request: This command requires approval — ..."`.
pub fn format_resolved_approval_summary(
    state: ServerRequestState,
    label: &str,
    reason: Option<&str>,
    answer_summary: Option<&str>,
) -> String {
    let raw_title = label.trim();
    let generic_title = raw_title.is_empty()
        || matches!(
            raw_title.to_ascii_lowercase().as_str(),
            "permission request" | "approval" | "approval required" | "command approval"
        );
    let clean_reason = reason.map(clean_approval_reason).filter(|s| !s.is_empty());
    if let Some(ans) = answer_summary {
        return if generic_title {
            format!("Answered · {ans}")
        } else {
            format!("Answered · {raw_title}: {ans}")
        };
    }
    let status = status_label(state);
    match (generic_title, clean_reason) {
        (true, Some(r)) => format!("{status} · {r}"),
        (false, Some(r)) => format!("{status} · {raw_title}: {r}"),
        (false, None) => format!("{status} · {raw_title}"),
        (true, None) => format!("{status} · Action"),
    }
}

fn clean_approval_reason(raw: &str) -> &str {
    let mut s = raw.trim();
    for prefix in [
        "Permission request:",
        "This command requires approval —",
        "This command requires approval -",
        "This command requires approval:",
        "This action requires approval —",
        "This action requires approval -",
        "This action requires approval:",
        "Requires approval —",
        "Requires approval -",
        "Requires approval:",
    ] {
        if let Some(rest) = s
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .map(|_| &s[prefix.len()..])
        {
            s = rest.trim();
        }
    }
    s
}

fn status_label(state: ServerRequestState) -> &'static str {
    match state {
        ServerRequestState::Received | ServerRequestState::Asked => "Waiting for approval",
        ServerRequestState::AllowPending
        | ServerRequestState::AllowCommitted
        | ServerRequestState::ResponseQueued
        | ServerRequestState::ResolvedAllowed => "Allowed",
        ServerRequestState::DeclinePending
        | ServerRequestState::DeclineCommitted
        | ServerRequestState::ResolvedDeclined => "Declined",
        ServerRequestState::Cancelled => "Cancelled",
    }
}

pub(crate) fn render_question_url_row(
    slot_tag: &str,
    item_id: &str,
    url: &UserInputUrl,
    palette: &SagePalette,
) -> AnyElement {
    let url_open = url.url.as_str().to_owned();
    let hover_bg = palette.row_hover;
    h_flex()
        .id(SharedString::from(format!("q-url-{slot_tag}-{item_id}")))
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.open_url(&url_open);
        })
        .child(
            Icon::new(IconName::Globe)
                .size(px(13.0))
                .text_color(palette.accent_text),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(12.0))
                .text_color(palette.accent_text)
                .child(format!(
                    "External link ({}): {}",
                    url.host.as_str(),
                    url.url.as_str()
                )),
        )
        .into_any_element()
}
