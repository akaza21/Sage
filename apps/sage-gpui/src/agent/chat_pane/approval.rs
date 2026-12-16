//! Approval decision dispatch, alternative instruction write-in, and resolved transcript pills.

use std::collections::HashMap;

use gpui::{App, Entity, Window};
use gpui_component::input::InputState;
use sage_acp_protocol::contract::{
    BoundedVec, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::intent::user_input::{
    USER_INPUT_MAX_OPTIONS, USER_INPUT_TEXT_BYTES, UserInputAnswer, UserInputAnswers,
    UserInputQuestion, UserInputRequest,
};
use sage_acp_protocol::intent::{AlwaysAllowScope, PermissionOptionKind};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::{DenyReason, PermissionDecision};
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{ItemContent, ItemProjection};

use crate::state::{LoadedChat, WorkbenchState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOptionSpec {
    pub num: &'static str,
    pub suffix: String,
    pub label: String,
    pub decision: PermissionDecision,
}

/// Returns true when a permission card's command summary was hidden/redacted by safety policy
/// so the UI must default to Deny (never Allow once) and warn the user.
pub(super) fn is_hidden_command_summary(summary: &str) -> bool {
    let trimmed = summary.trim();
    trimmed.starts_with("command hidden:")
        || trimmed == "command too long to display"
        || trimmed == "command cannot be displayed safely"
}

/// Returns true when a permission item carries the typed `is_plan_approval` marker
/// (or a legacy pre-Wave-40 `"Ready to code?\n"` plan prompt without the new field — `P3-6`).
pub(super) fn is_plan_approval_card(is_plan_approval: bool, summary: &str) -> bool {
    let trimmed = summary.trim();
    !trimmed.is_empty()
        && (is_plan_approval
            || trimmed.starts_with("Ready to code?\n")
            || trimmed.starts_with("Ready to code?\r\n"))
}

/// Strips a redundant `"Ready to code?\n\n"` header prefix from `ExitPlanMode` summaries.
pub(super) fn extract_plan_markdown_body(summary: &str) -> &str {
    let trimmed = summary.trim();
    for prefix in ["Ready to code?\n\n", "Ready to code?\n"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    trimmed
}

/// Default radio selection index for a pending `ItemProjection`: selects `Deny` whenever the
/// command summary was hidden by safety policy (`L-S1`).
pub(super) fn default_selection_for_item(item: &ItemProjection) -> usize {
    let ItemContent::PermissionRequest {
        summary,
        offered_option_kinds,
        always_allow_scopes,
        is_plan_approval,
        ..
    } = &item.content
    else {
        return 0;
    };
    let specs = build_approval_options_for_request(
        offered_option_kinds.as_ref().map(|k| k.as_slice()),
        always_allow_scopes.as_slice(),
        *is_plan_approval,
    );
    default_approval_selection_idx(&specs, summary.as_str())
}

/// Default radio selection index: always selects `Deny` when the command is hidden/unshown.
pub(super) fn default_approval_selection_idx(specs: &[ApprovalOptionSpec], summary: &str) -> usize {
    if is_hidden_command_summary(summary) {
        return specs
            .iter()
            .position(|opt| matches!(opt.decision, PermissionDecision::Deny { .. }))
            .unwrap_or_else(|| specs.len().saturating_sub(1));
    }
    0
}

/// Builds the offered approval radio options. When `offered_option_kinds` is `None` (e.g.
/// Browser / BrowserDeveloper permissions), offers Allow Once, Allow Always, and Deny.
pub fn build_approval_options(offered: Option<&[PermissionOptionKind]>) -> Vec<ApprovalOptionSpec> {
    build_approval_options_for_request(offered, &[], false)
}

/// Builds approval radio options honoring `offered_option_kinds`, harness-supplied
/// `always_allow_scopes`, and the typed `is_plan_approval` marker (`BB13`).
pub(super) fn build_approval_options_for_request(
    offered: Option<&[PermissionOptionKind]>,
    scopes: &[AlwaysAllowScope],
    is_plan_approval: bool,
) -> Vec<ApprovalOptionSpec> {
    const NUMS: [&str; 6] = ["1", "2", "3", "4", "5", "6"];
    let offer_once = offered.is_none_or(|k| k.contains(&PermissionOptionKind::AllowOnce));
    let offer_always = offered.is_none_or(|k| k.contains(&PermissionOptionKind::AllowAlways));
    let mut out = Vec::with_capacity(6);
    if is_plan_approval {
        if offer_always {
            for (idx, scope) in scopes.iter().take(4).enumerate() {
                let raw = scope.label.as_str().trim();
                let lbl = if raw.is_empty() {
                    "Start, auto-accept edits".to_owned()
                } else {
                    raw.to_owned()
                };
                out.push(ApprovalOptionSpec {
                    num: NUMS[out.len()],
                    suffix: format!("always-{idx}"),
                    label: lbl,
                    decision: PermissionDecision::AllowAlways(Some(scope.id.clone())),
                });
            }
        }
        if offer_once {
            out.push(ApprovalOptionSpec {
                num: NUMS[out.len()],
                suffix: "allow".to_owned(),
                label: "Start, ask before edits".to_owned(),
                decision: PermissionDecision::AllowOnce,
            });
        }
        out.push(ApprovalOptionSpec {
            num: NUMS[out.len()],
            suffix: "deny".to_owned(),
            label: "Keep planning".to_owned(),
            decision: PermissionDecision::DENY,
        });
        return out;
    }
    if offer_once {
        out.push(ApprovalOptionSpec {
            num: NUMS[out.len()],
            suffix: "allow".to_owned(),
            label: "Allow once".to_owned(),
            decision: PermissionDecision::AllowOnce,
        });
    }
    if offer_always {
        if scopes.is_empty() {
            out.push(ApprovalOptionSpec {
                num: NUMS[out.len()],
                suffix: "always".to_owned(),
                label: "Allow similar actions".to_owned(),
                decision: PermissionDecision::ALLOW_ALWAYS,
            });
        } else {
            for (idx, scope) in scopes.iter().take(4).enumerate() {
                let lbl = if scope.label.as_str().trim().is_empty() {
                    "Allow similar actions".to_owned()
                } else {
                    scope.label.as_str().to_owned()
                };
                out.push(ApprovalOptionSpec {
                    num: NUMS[out.len()],
                    suffix: format!("always-{idx}"),
                    label: lbl,
                    decision: PermissionDecision::AllowAlways(Some(scope.id.clone())),
                });
            }
        }
    }
    out.push(ApprovalOptionSpec {
        num: NUMS[out.len()],
        suffix: "deny".to_owned(),
        label: "Deny".to_owned(),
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
    pub accepts_deny_reason: bool,
}

impl PermissionTarget {
    pub(super) fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id,
            state,
            accepts_deny_reason,
            ..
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
            accepts_deny_reason: *accepts_deny_reason,
        })
    }
}

pub(super) fn resolve_permission(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    cx: &mut App,
) -> bool {
    resolve_permission_inner(state, target, decision, None, None, cx)
}

pub(super) fn resolve_permission_inner(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    follow_up_prompt: Option<String>,
    clear_on_ok: Option<(gpui::AnyWindowHandle, Vec<Entity<InputState>>)>,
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
    let req_key = target.request_id.as_str().to_owned();
    let runtime = state.update(cx, |s, cx| {
        if !s.permissions_in_flight.insert(req_key.clone()) {
            return None;
        }
        cx.notify();
        Some(s.runtime.clone())
    });
    let Some(runtime) = runtime else {
        return false;
    };
    let project_id = target.project_id.as_str().to_owned();
    let chat_id = target.chat_id.as_str().to_owned();
    let state_ent = state.clone();
    cx.spawn(async move |cx| {
        let res = cx
            .background_executor()
            .spawn(async move { runtime.resolve_permission(intent) })
            .await;
        cx.update(|cx| {
            state_ent.update(cx, |s, cx| {
                s.permissions_in_flight.remove(&req_key);
                match res {
                    Ok(()) => {
                        s.reload_chat_page(&project_id, &chat_id, cx);
                        if let Some((win, inputs)) = clear_on_ok {
                            let _ = win.update(cx, |_, window, cx| {
                                for inp in inputs {
                                    inp.update(cx, |i, cx| i.set_value("", window, cx));
                                }
                            });
                        }
                        if let Some(instruction) = follow_up_prompt {
                            let turn_active = s
                                .chat_pages
                                .get(&chat_id)
                                .is_some_and(|l| l.view.cancellable_turn_id.is_some());
                            if turn_active {
                                let _ = s.queue_prompt(&chat_id, instruction, cx);
                            } else {
                                let _ = s.dispatch_prompt_to_chat(
                                    Some(chat_id.clone()),
                                    instruction,
                                    false,
                                    cx,
                                );
                            }
                        }
                    }
                    Err(err) => {
                        s.push_toast(format!("Permission failed: {err}"), true);
                    }
                }
                cx.notify();
            });
        });
    })
    .detach();
    true
}

pub(super) fn deny_and_send_alternative(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    alt_input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let instruction = alt_input.read(cx).value().trim().to_owned();
    if instruction.is_empty() {
        return;
    }
    let (decision, follow_up) = if target.accepts_deny_reason
        && let Ok(Some(reason)) = DenyReason::parse(&instruction)
    {
        (PermissionDecision::Deny(Some(reason)), None)
    } else {
        (PermissionDecision::DENY, Some(instruction))
    };
    resolve_permission_inner(
        state,
        target,
        decision,
        follow_up,
        Some((window.window_handle(), vec![alt_input.clone()])),
        cx,
    );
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
