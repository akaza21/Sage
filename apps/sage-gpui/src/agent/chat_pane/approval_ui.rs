//! Resolved permission/answer pills, pending approval counting, and question URL banner.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::user_input::{UserInputAnswers, UserInputRequest, UserInputUrl};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};

use super::approval::{PermissionTarget, latest_pending_permission_item};
use crate::state::{LoadedChat, WorkbenchState};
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
        .and_then(|item| match &item.content {
            ItemContent::PermissionRequest {
                request_id,
                accepts_deny_reason,
                user_input: Some(req),
                ..
            } if !req.is_confirmation() => Some((
                (**req).clone(),
                PermissionTarget {
                    project_id: item.project_id.clone(),
                    chat_id: item.chat_id.clone(),
                    session_id: item.session_id.clone(),
                    turn_id: item.turn_id.clone(),
                    runtime_epoch: item.runtime_epoch,
                    request_id: request_id.clone(),
                    accepts_deny_reason: *accepts_deny_reason,
                },
            )),
            _ => None,
        })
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
    let title = if label.as_str().trim().is_empty() {
        "Approval".to_owned()
    } else {
        label.as_str().to_owned()
    };
    let answer_summary = format_resolved_answers(answers.as_ref(), user_input.as_deref());
    let summary_text = if let Some(ans) = answer_summary {
        format!("Answered · {title}: {ans}")
    } else if let Some(r) = reason
        .as_ref()
        .map(|s| s.as_str().trim())
        .filter(|s| !s.is_empty())
    {
        format!("{} · {title}: {r}", status_label(*state))
    } else {
        format!("{} · {title}", status_label(*state))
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

pub(super) fn render_question_url_row(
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
