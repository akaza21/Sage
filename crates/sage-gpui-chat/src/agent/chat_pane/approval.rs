//! Approval decision dispatch, alternative instruction write-in, and resolved transcript pills.

use std::collections::HashMap;

use gpui::{App, Entity, Window};
use gpui_component::input::InputState;
use sage_acp_protocol::contract::{BoundedVec, RequiredText};
use sage_acp_protocol::intent::user_input::{
    USER_INPUT_MAX_OPTIONS, USER_INPUT_TEXT_BYTES, UserInputAnswer, UserInputAnswers,
    UserInputQuestion, UserInputRequest,
};
use sage_acp_protocol::intent::{AlwaysAllowScope, PermissionOptionKind, ToolCategory};
use sage_acp_protocol::permissions::{DenyReason, PermissionDecision};
use sage_acp_store::ItemProjection;

use crate::requests::{is_file_change, line_sign};
use sage_gpui_core::state::{LoadedChat, PermissionTarget, WorkbenchState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOptionSpec {
    pub suffix: String,
    pub label: String,
    pub decision: PermissionDecision,
}

/// Returns true when any part of a permission card's summary was hidden/redacted by safety policy
/// so the UI must default to Deny (never Allow once) and warn the user.
pub(crate) fn hides_part(summary: &str, category: ToolCategory) -> bool {
    if is_file_change(category) {
        let mut asked = summary.lines().filter(|line| line_sign(line).is_none());
        return asked.any(is_hidden_command_summary);
    }
    is_hidden_command_summary(summary)
}

fn is_hidden_command_summary(summary: &str) -> bool {
    let trimmed = summary.trim();
    trimmed.starts_with("command hidden:")
        || trimmed == "command too long to display"
        || trimmed == "command cannot be displayed safely"
        || trimmed.contains("[redacted]")
        || trimmed.contains("[secret limit]")
}

/// Returns true when a permission item carries the typed `is_plan_approval` marker
/// (or a legacy pre-Wave-40 `"Ready to code?\n"` plan prompt without the new field — `P3-6`).
pub(crate) fn is_plan_approval_card(is_plan_approval: bool, summary: &str) -> bool {
    let trimmed = summary.trim();
    !trimmed.is_empty()
        && (is_plan_approval
            || trimmed.starts_with("Ready to code?\n")
            || trimmed.starts_with("Ready to code?\r\n"))
}

/// Strips a redundant `"Ready to code?\n\n"` header prefix from `ExitPlanMode` summaries.
pub(crate) fn extract_plan_markdown_body(summary: &str) -> &str {
    let trimmed = summary.trim();
    for prefix in ["Ready to code?\n\n", "Ready to code?\n"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    trimmed
}

/// Builds the offered approval radio options. When `offered_option_kinds` is `None` (e.g.
/// Browser / BrowserDeveloper permissions), offers Allow Once, Allow Always, and Deny.
pub fn build_approval_options(offered: Option<&[PermissionOptionKind]>) -> Vec<ApprovalOptionSpec> {
    build_approval_options_for_request(offered, &[], false)
}

/// Builds approval radio options honoring `offered_option_kinds`, harness-supplied
/// `always_allow_scopes`, and the typed `is_plan_approval` marker (`BB13`).
pub(crate) fn build_approval_options_for_request(
    offered: Option<&[PermissionOptionKind]>,
    scopes: &[AlwaysAllowScope],
    is_plan_approval: bool,
) -> Vec<ApprovalOptionSpec> {
    let offers = |kind| offered.is_none_or(|kinds| kinds.contains(&kind));
    let option = |suffix: &str, label: &str, decision| ApprovalOptionSpec {
        suffix: suffix.to_owned(),
        label: label.to_owned(),
        decision,
    };
    let (allow_always, allow_once, deny) = if is_plan_approval {
        (
            "Start, auto-accept edits",
            "Start, ask before edits",
            "Keep planning",
        )
    } else {
        ("Allow similar actions", "Allow once", "Deny")
    };
    let once = offers(PermissionOptionKind::AllowOnce)
        .then(|| option("allow", allow_once, PermissionDecision::AllowOnce));
    let mut always = Vec::new();
    if offers(PermissionOptionKind::AllowAlways) {
        always.extend(scopes.iter().take(4).enumerate().map(|(index, scope)| {
            let label = match scope.label.as_str().trim() {
                "" => allow_always,
                label => label,
            };
            let decision = PermissionDecision::AllowAlways(Some(scope.id.clone()));
            option(&format!("always-{index}"), label, decision)
        }));
        if scopes.is_empty() && !is_plan_approval {
            let decision = PermissionDecision::ALLOW_ALWAYS;
            always.push(option("always", allow_always, decision));
        }
    }
    let deny = option("deny", deny, PermissionDecision::DENY);
    if is_plan_approval {
        always.into_iter().chain(once).chain([deny]).collect()
    } else {
        once.into_iter().chain(always).chain([deny]).collect()
    }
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
    let clear = window.spawn(cx, async move |cx| {
        if answer.await == Ok(true) {
            let _ = cx.update(|window, cx| {
                for input in inputs {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            });
        }
    });
    clear.detach();
}

pub(crate) fn deny_with_instruction(
    accepts_deny_reason: bool,
    instruction: String,
) -> (PermissionDecision, Option<String>) {
    if accepts_deny_reason && let Ok(Some(reason)) = DenyReason::parse(&instruction) {
        (PermissionDecision::Deny(Some(reason)), None)
    } else {
        (PermissionDecision::DENY, Some(instruction))
    }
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
    let (decision, follow_up) = deny_with_instruction(target.accepts_deny_reason, instruction);
    let inputs = vec![alt_input.clone()];
    resolve_permission_clearing(state, target, decision, follow_up, inputs, window, cx);
}

pub(super) fn latest_pending_permission_item(loaded: &LoadedChat) -> Option<&ItemProjection> {
    // `page.turns` is ordered newest-first (`ORDER BY ordinal DESC`), so forward search finds newest first.
    let turns = loaded.page.turns.as_slice().iter();
    turns
        .flat_map(|turn| turn.items.as_slice().iter().rev())
        .find(|item| PermissionTarget::from_item(item).is_some())
}

/// The request that the card of `chat_id` shows: an open one, or a question that the last turn
/// left open.
pub(super) fn shown_request<'a>(
    state: &'a WorkbenchState,
    chat_id: &str,
) -> Option<&'a ItemProjection> {
    let loaded = state.chat_pages.get(chat_id)?;
    latest_pending_permission_item(loaded).or_else(|| {
        let turn = loaded.page.turns.as_slice().first()?;
        let mut items = turn.items.as_slice().iter().rev();
        let left_open = items.find(|item| item.is_question_left_open())?;
        let host = state.open_requests_for_host(state.host_id_for_chat(chat_id))?;
        let is_listed = host.waiting().any(|open| open.item.id == left_open.id);
        let sends = state.pending_send_turns.contains_key(chat_id);
        (is_listed && !sends).then_some(left_open)
    })
}

fn question_title(question: &UserInputQuestion) -> &str {
    [question.header.as_str(), question.question.as_str()]
        .into_iter()
        .find(|title| !title.trim().is_empty())
        .unwrap_or(question.id.as_str())
}

pub const fn text_replaces_choice(question: &UserInputQuestion) -> bool {
    !question.multi_select && question.other_answer_id.is_none()
}

/// Whether the text typed for `question` waits unsent, because a choice was picked after it.
pub fn choice_replaces_text(
    question: &UserInputQuestion,
    choices: &HashMap<String, Vec<String>>,
) -> bool {
    let picked = choices.get(question.id.as_str());
    text_replaces_choice(question) && picked.is_some_and(|picked| !picked.is_empty())
}

pub fn texts_to_send(
    request: &UserInputRequest,
    choices: &HashMap<String, Vec<String>>,
    mut texts: HashMap<String, String>,
) -> HashMap<String, String> {
    for question in request.questions.as_slice() {
        if choice_replaces_text(question, choices) {
            texts.remove(question.id.as_str());
        }
    }
    texts
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestAnswerError {
    MissingAnswer(String),
    InvalidAnswer(String),
    UnsupportedRequest,
}

impl std::fmt::Display for RequestAnswerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingAnswer(question) => write!(f, "Please answer \"{question}\"."),
            Self::InvalidAnswer(msg) => f.write_str(msg),
            Self::UnsupportedRequest => f.write_str("This request can't be answered here."),
        }
    }
}

impl std::error::Error for RequestAnswerError {}

/// Builds validated `UserInputAnswers` from per-question option picks and per-question text inputs.
pub fn build_user_input_answers(
    req: &UserInputRequest,
    choices: &HashMap<String, Vec<String>>,
    texts: &HashMap<String, String>,
) -> Result<UserInputAnswers, RequestAnswerError> {
    let mut answers = Vec::new();
    for question in req.questions.as_slice() {
        let id = question.id.as_str();
        let text = texts.get(id).filter(|_| question.admits_text());
        let text = text
            .and_then(|text| RequiredText::<USER_INPUT_TEXT_BYTES>::new("text", text.trim()).ok());
        let picked = choices.get(id).map_or(&[][..], Vec::as_slice);
        let most = if question.multi_select {
            picked.len()
        } else {
            1
        };
        let picked = picked.iter().take(most);
        let mut picked: Vec<RequiredText<256>> = picked
            .filter_map(|label| RequiredText::new("selectedOption", label).ok())
            .collect();
        if picked.is_empty() && text.is_none() {
            if question.optional {
                continue;
            }
            return Err(RequestAnswerError::MissingAnswer(
                question_title(question).to_owned(),
            ));
        }
        let (selected_option, selected_options) = if question.multi_select {
            let options = (!picked.is_empty())
                .then(|| BoundedVec::<_, USER_INPUT_MAX_OPTIONS>::new("selectedOptions", picked));
            (
                None,
                options
                    .transpose()
                    .map_err(|error| RequestAnswerError::InvalidAnswer(error.to_string()))?,
            )
        } else {
            let text_replaces_it = text.is_some() && text_replaces_choice(question);
            (picked.pop().filter(|_| !text_replaces_it), None)
        };
        answers.push(UserInputAnswer {
            question_id: question.id.clone(),
            selected_option,
            selected_options,
            text,
        });
    }
    let built = UserInputAnswers::new(answers)
        .map_err(|error| RequestAnswerError::InvalidAnswer(error.to_string()))?;
    if !req.questions.as_slice().is_empty() {
        req.admit(&built)
            .map_err(|error| RequestAnswerError::InvalidAnswer(error.to_string()))?;
    }
    Ok(built)
}
