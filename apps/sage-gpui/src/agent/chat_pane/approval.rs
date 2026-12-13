//! Approval decision dispatch, alternative instruction write-in, and resolved transcript pills.

use std::collections::HashMap;

use gpui::{AnyElement, App, Entity, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_acp_protocol::contract::{
    BoundedVec, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::intent::PermissionOptionKind;
use sage_acp_protocol::intent::user_input::{
    USER_INPUT_MAX_OPTIONS, USER_INPUT_TEXT_BYTES, UserInputAnswer, UserInputAnswers,
    UserInputQuestion, UserInputRequest,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{ItemContent, ItemProjection};

use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOptionSpec {
    pub num: &'static str,
    pub suffix: &'static str,
    pub label: &'static str,
    pub decision: PermissionDecision,
}

/// Builds the offered approval radio options strictly honoring `offered_option_kinds`.
/// `Deny` is always offered; `AllowOnce` and `AllowAlways` appear only when explicitly offered.
pub fn build_approval_options(offered: Option<&[PermissionOptionKind]>) -> Vec<ApprovalOptionSpec> {
    const NUMS: [&str; 3] = ["1", "2", "3"];
    let mut out = Vec::with_capacity(3);
    if offered.is_some_and(|k| k.contains(&PermissionOptionKind::AllowOnce)) {
        out.push(ApprovalOptionSpec {
            num: NUMS[out.len()],
            suffix: "allow",
            label: "Allow once",
            decision: PermissionDecision::AllowOnce,
        });
    }
    if offered.is_some_and(|k| k.contains(&PermissionOptionKind::AllowAlways)) {
        out.push(ApprovalOptionSpec {
            num: NUMS[out.len()],
            suffix: "always",
            label: "Allow similar actions",
            decision: PermissionDecision::ALLOW_ALWAYS,
        });
    }
    out.push(ApprovalOptionSpec {
        num: NUMS[out.len()],
        suffix: "deny",
        label: "Deny",
        decision: PermissionDecision::DENY,
    });
    out
}

#[derive(Clone)]
pub(super) struct PermissionTarget {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
}

impl PermissionTarget {
    pub(super) fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id, state, ..
        } = &item.content
        else {
            return None;
        };
        if !matches!(
            state,
            ServerRequestState::Received | ServerRequestState::Asked
        ) {
            return None;
        }
        Some(Self {
            project_id: item.project_id.clone(),
            chat_id: item.chat_id.clone(),
            session_id: item.session_id.clone(),
            turn_id: item.turn_id.clone(),
            runtime_epoch: item.runtime_epoch,
            request_id: request_id.clone(),
        })
    }
}

pub(super) fn resolve_permission(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    cx: &mut App,
) -> bool {
    let intent = PermissionDecisionIntent {
        project_id: target.project_id.clone(),
        chat_id: target.chat_id.clone(),
        session_id: target.session_id.clone(),
        turn_id: target.turn_id.clone(),
        runtime_epoch: target.runtime_epoch,
        request_id: target.request_id.clone(),
        decision,
    };
    state.update(cx, |s, cx| {
        let ok = match s.runtime.resolve_permission(intent) {
            Ok(()) => {
                s.reload_chat_page(target.project_id.as_str(), target.chat_id.as_str());
                true
            }
            Err(err) => {
                s.push_toast(format!("Permission failed: {err}"), true);
                false
            }
        };
        cx.notify();
        ok
    })
}

pub(super) fn deny_and_send_alternative(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    alt_input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let instruction = alt_input.read(cx).value().trim().to_owned();
    if instruction.is_empty() || !resolve_permission(state, target, PermissionDecision::DENY, cx) {
        return;
    }
    let chat_id = target.chat_id.as_str().to_owned();
    let accepted = state.update(cx, |s, cx| {
        let turn_active = s
            .chat_pages
            .get(&chat_id)
            .is_some_and(|loaded| loaded.view.cancellable_turn_id.is_some());
        if turn_active {
            s.queue_prompt(&chat_id, instruction, cx)
        } else {
            s.dispatch_prompt_to_chat(Some(chat_id), instruction, false, cx)
                .is_ok()
        }
    });
    if accepted {
        alt_input.update(cx, |inp, cx| inp.set_value("", window, cx));
    }
}

/// Renders a quiet single-line transcript pill for already-resolved permission requests.
pub(super) fn render_resolved_permission_pill(
    item: &ItemProjection,
    palette: &SagePalette,
) -> AnyElement {
    let ItemContent::PermissionRequest { state, label, .. } = &item.content else {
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
    h_flex()
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(7.0))
        .items_center()
        .child(div().size(px(6.0)).rounded_full().bg(dot))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(format!("{} · {title}", status_label(*state))),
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

pub(super) fn latest_pending_permission_item(loaded: &LoadedChat) -> Option<&ItemProjection> {
    // `page.turns` is ordered newest-first (`ORDER BY ordinal DESC`), so forward search finds newest first.
    loaded.page.turns.as_slice().iter().find_map(|t| {
        t.items
            .as_slice()
            .iter()
            .rev()
            .find(|item| PermissionTarget::from_item(item).is_some())
    })
}

pub(super) fn latest_pending_permission(loaded: &LoadedChat) -> Option<PermissionTarget> {
    latest_pending_permission_item(loaded).and_then(PermissionTarget::from_item)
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
                },
            )),
            _ => None,
        })
}

fn question_title(q: &UserInputQuestion) -> &str {
    if !q.header.as_str().trim().is_empty() {
        q.header.as_str()
    } else if !q.question.as_str().trim().is_empty() {
        q.question.as_str()
    } else {
        q.id.as_str()
    }
}

/// Builds validated `UserInputAnswers` from per-question option picks and per-question text inputs.
pub fn build_user_input_answers(
    req: &UserInputRequest,
    choices: &HashMap<String, Vec<String>>,
    texts: &HashMap<String, String>,
) -> Result<UserInputAnswers, String> {
    if req.questions.as_slice().is_empty() {
        return UserInputAnswers::new(Vec::new()).map_err(|e| e.to_string());
    }
    let mut answers = Vec::new();
    for q in req.questions.as_slice() {
        let qid = q.id.clone();
        let picked = choices.get(qid.as_str()).cloned().unwrap_or_default();
        let accepts_text = q.options.is_none() || q.allows_other || q.secret;
        let q_text = texts
            .get(qid.as_str())
            .map(|s| s.trim())
            .filter(|s| accepts_text && !s.is_empty());

        if q.multi_select {
            let labels: Vec<RequiredText<256>> = picked
                .iter()
                .filter_map(|l| RequiredText::new("selectedOption", l).ok())
                .collect();
            let text =
                q_text.and_then(|t| RequiredText::<USER_INPUT_TEXT_BYTES>::new("text", t).ok());
            if labels.is_empty() && text.is_none() {
                if q.optional {
                    continue;
                }
                return Err(format!("Please answer \"{}\".", question_title(q)));
            }
            let selected_options = (!labels.is_empty())
                .then(|| BoundedVec::<_, USER_INPUT_MAX_OPTIONS>::new("selectedOptions", labels))
                .transpose()
                .map_err(|e| e.to_string())?;
            answers.push(UserInputAnswer {
                question_id: qid,
                selected_option: None,
                selected_options,
                text,
            });
        } else {
            let selected_option = picked
                .first()
                .and_then(|l| RequiredText::new("selectedOption", l).ok());
            let text =
                q_text.and_then(|t| RequiredText::<USER_INPUT_TEXT_BYTES>::new("text", t).ok());
            if selected_option.is_none() && text.is_none() {
                if q.optional {
                    continue;
                }
                return Err(format!("Please answer \"{}\".", question_title(q)));
            }
            answers.push(UserInputAnswer {
                question_id: qid,
                selected_option: if text.is_some() && q.other_answer_id.is_none() {
                    None
                } else {
                    selected_option
                },
                selected_options: None,
                text,
            });
        }
    }
    let built = UserInputAnswers::new(answers).map_err(|e| e.to_string())?;
    req.admit(&built).map_err(|e| e.to_string())?;
    Ok(built)
}
