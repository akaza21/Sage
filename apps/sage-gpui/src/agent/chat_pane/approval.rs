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

/// Returns true when `scopes` carry explicit `ExitPlanMode` scope IDs (`R2`/`P1-2`).
pub(super) fn is_exit_plan_scopes(scopes: &[AlwaysAllowScope]) -> bool {
    scopes
        .iter()
        .any(|s| s.id.as_str().starts_with("exit-plan-"))
}

/// Returns true ONLY when a permission item is an explicit `ExitPlanMode` plan approval (`R2`).
pub(super) fn is_plan_approval(scopes: &[AlwaysAllowScope], summary: &str) -> bool {
    is_exit_plan_scopes(scopes) && !summary.trim().is_empty()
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
        ..
    } = &item.content
    else {
        return 0;
    };
    let specs = build_approval_options_for_request(
        offered_option_kinds.as_ref().map(|k| k.as_slice()),
        always_allow_scopes.as_slice(),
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
    build_approval_options_for_request(offered, &[])
}

/// Builds approval radio options honoring `offered_option_kinds` and harness-supplied
/// `always_allow_scopes`; only explicit `ExitPlanMode` scope IDs use plan-review copy (`R2`).
pub(super) fn build_approval_options_for_request(
    offered: Option<&[PermissionOptionKind]>,
    scopes: &[AlwaysAllowScope],
) -> Vec<ApprovalOptionSpec> {
    const NUMS: [&str; 6] = ["1", "2", "3", "4", "5", "6"];
    let offer_once = offered.is_none_or(|k| k.contains(&PermissionOptionKind::AllowOnce));
    let offer_always = offered.is_none_or(|k| k.contains(&PermissionOptionKind::AllowAlways));
    let mut out = Vec::with_capacity(6);
    if is_exit_plan_scopes(scopes) {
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
    if instruction.is_empty() {
        return;
    }
    if target.accepts_deny_reason
        && let Ok(Some(reason)) = DenyReason::parse(&instruction)
    {
        if resolve_permission(state, target, PermissionDecision::Deny(Some(reason)), cx) {
            // Z6: retain the user's submitted write-in feedback so the transcript displays what
            // they told the agent directly beneath the resolved plan/approval card.
            state.update(cx, |s, cx| {
                if s.approval_notes.len() >= 64
                    && let Some(first) = s.approval_notes.keys().next().cloned()
                {
                    s.approval_notes.remove(&first);
                }
                s.approval_notes
                    .insert(target.turn_id.as_str().to_owned(), instruction.clone());
                cx.notify();
            });
            alt_input.update(cx, |inp, cx| inp.set_value("", window, cx));
        }
        return;
    }
    if !resolve_permission(state, target, PermissionDecision::DENY, cx) {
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
