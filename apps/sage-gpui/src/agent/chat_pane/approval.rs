//! Approval decision dispatch, alternative instruction write-in, and resolved transcript pills.

use std::collections::HashMap;

use gpui::{App, Context, Entity, Window};
use gpui_component::input::InputState;
use gpui_component::{Root, WindowExt as _};
use sage_acp_protocol::contract::{BoundedVec, RequiredText};
use sage_acp_protocol::intent::user_input::{
    USER_INPUT_MAX_OPTIONS, USER_INPUT_TEXT_BYTES, UserInputAnswer, UserInputAnswers,
    UserInputQuestion, UserInputRequest,
};
use sage_acp_protocol::intent::{AlwaysAllowScope, PermissionOptionKind};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::{DenyReason, PermissionDecision};
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use crate::state::{LoadedChat, PermissionTarget, WorkbenchState};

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

pub(super) fn resolve_permission(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    cx: &mut App,
) {
    let _ = state.update(cx, |s, cx| s.answer_request(target, decision, None, cx));
}

pub(super) fn resolve_permission_clearing(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    follow_up: Option<String>,
    inputs: Vec<Entity<InputState>>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(answer) = state.update(cx, |s, cx| {
        s.answer_request(target, decision, follow_up, cx)
    }) else {
        return;
    };
    window
        .spawn(cx, async move |cx| {
            if answer.await == Ok(true) {
                let _ = cx.update(|window, cx| {
                    for input in inputs {
                        input.update(cx, |i, cx| i.set_value("", window, cx));
                    }
                });
            }
        })
        .detach();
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
    resolve_permission_clearing(
        state,
        target,
        decision,
        follow_up,
        vec![alt_input.clone()],
        window,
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

impl ChatPane {
    pub(super) fn sync_pending_approval_state(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_info = {
            let s = self.state.read(cx);
            chat_id
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission_item)
                .map(|item| {
                    (
                        item.id.as_str().to_owned(),
                        default_selection_for_item(item),
                    )
                })
        };
        let pending_approval_id = pending_info.as_ref().map(|(id, _)| id.clone());
        if self.last_approval_request_id != pending_approval_id {
            let has_new = pending_approval_id.is_some();
            let still_unanswered = chat_id
                .and_then(|id| self.state.read(cx).chat_pages.get(id))
                .zip(self.last_approval_request_id.as_deref())
                .is_some_and(|(loaded, last)| request_still_unanswered(loaded, last));
            if still_unanswered {
                self.last_approval_request_id =
                    pending_approval_id.or(self.last_approval_request_id.take());
                return;
            }
            let typing = is_typing(window, cx);
            self.last_approval_request_id = pending_approval_id;
            self.selected_approval_idx = pending_info.map_or(0, |(_, idx)| idx);
            self.question_choices.clear();
            self.approval_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.sync_question_inputs(chat_id, window, cx);
            if has_new
                && !typing
                && self.state.read(cx).overlay.is_none()
                && self.question_inputs.is_empty()
            {
                window.focus(&self.approval_focus, cx);
            }
        }
    }
}

fn request_still_unanswered(loaded: &LoadedChat, item_id: &str) -> bool {
    let turns = loaded.page.turns.as_slice().iter();
    let Some(last) = turns
        .flat_map(|turn| turn.items.as_slice())
        .find(|item| item.id.as_str() == item_id)
    else {
        return false;
    };
    let ItemContent::PermissionRequest { state, .. } = &last.content else {
        return false;
    };
    !matches!(
        state,
        ServerRequestState::ResolvedAllowed | ServerRequestState::ResolvedDeclined
    ) && latest_pending_permission_item(loaded).is_none_or(|open| asked(last) == asked(open))
}

fn asked(item: &ItemProjection) -> Option<impl PartialEq + '_> {
    let ItemContent::PermissionRequest {
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        category,
        user_input,
        ..
    } = &item.content
    else {
        return None;
    };
    Some((
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        category,
        user_input,
    ))
}

fn is_typing(window: &mut Window, cx: &mut App) -> bool {
    window.root::<Root>().flatten().is_some()
        && window
            .focused_input(cx)
            .is_some_and(|input| !input.value(cx).is_empty())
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
