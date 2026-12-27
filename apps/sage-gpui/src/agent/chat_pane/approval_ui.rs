//! Resolved permission/answer pills, pending approval counting, and question URL banner.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{IconName, h_flex};
use sage_acp_protocol::intent::user_input::{UserInputAnswers, UserInputRequest, UserInputUrl};
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState, TurnState};
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection};

use super::approval::latest_pending_permission_item;
use crate::state::{LoadedChat, PermissionTarget, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Status, tinted_icon, words};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestOutcome {
    Waiting,
    Allowed,
    Declined,
    Cancelled,
}

impl RequestOutcome {
    pub(super) const fn of(state: ServerRequestState) -> Self {
        match state {
            ServerRequestState::Received | ServerRequestState::Asked => Self::Waiting,
            ServerRequestState::AllowPending
            | ServerRequestState::AllowCommitted
            | ServerRequestState::ResponseQueued
            | ServerRequestState::ResolvedAllowed => Self::Allowed,
            ServerRequestState::DeclinePending
            | ServerRequestState::DeclineCommitted
            | ServerRequestState::ResolvedDeclined => Self::Declined,
            ServerRequestState::Cancelled => Self::Cancelled,
        }
    }
}

pub(super) fn ended_after_denial(turn: &TurnProjection) -> bool {
    let is_quiet = |item: &&ItemProjection| {
        matches!(item.content, ItemContent::ThoughtSummary { .. })
            || item.tool_state == Some(ToolState::Declined)
                && !matches!(item.content, ItemContent::PermissionRequest { .. })
    };
    let items = turn.items.as_slice().iter();
    let last = items
        .filter(|item| !is_quiet(item))
        .max_by_key(|item| item.ordinal);
    turn.state == TurnState::Completed
        && matches!(
            last.map(|item| &item.content),
            Some(ItemContent::PermissionRequest {
                state: ServerRequestState::ResolvedDeclined,
                is_plan_approval: false,
                user_input: None,
                ..
            })
        )
}

pub(super) fn pending_permission_count(loaded: &LoadedChat) -> usize {
    let turns = loaded.page.turns.as_slice().iter();
    turns
        .flat_map(|turn| turn.items.as_slice())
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

const MAX_ANSWER_CHARS: usize = 60;
const MAX_ANSWERS_CHARS: usize = 120;

pub(super) fn format_resolved_answers(
    answers: Option<&UserInputAnswers>,
    req: Option<&UserInputRequest>,
) -> Option<String> {
    let questions = req.map_or(&[][..], |req| req.questions.as_slice());
    let answers = answers?.as_slice().iter().filter_map(|answer| {
        let mut asked = questions.iter().filter(|q| q.id == answer.question_id);
        let is_secret = asked.any(|question| question.secret);
        let several = answer.selected_options.iter().flat_map(|o| o.as_slice());
        let picked = answer.selected_option.iter().chain(several);
        let text = answer.text.as_ref().map(|text| {
            if is_secret {
                "••••".to_owned()
            } else {
                text.as_str().chars().take(MAX_ANSWER_CHARS).collect()
            }
        });
        let parts = picked.map(|option| option.as_str().to_owned()).chain(text);
        let parts: Vec<_> = parts.collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    });
    let mut joined = answers.collect::<Vec<_>>().join(" · ");
    if let Some((end, _)) = joined.char_indices().nth(MAX_ANSWERS_CHARS) {
        joined.truncate(end);
        joined.push('…');
    }
    (!joined.is_empty()).then_some(joined)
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
    let outcome = RequestOutcome::of(*state);
    let mark = match outcome {
        RequestOutcome::Allowed => tinted_icon(IconName::Check, 12.5, palette.success),
        RequestOutcome::Declined | RequestOutcome::Cancelled => {
            tinted_icon(IconName::Close, 12.5, palette.text_muted)
        }
        RequestOutcome::Waiting => Status::NeedsInput.icon(palette).size(px(12.5)),
    };
    let text = if *is_plan_approval {
        match outcome {
            RequestOutcome::Allowed => "Started coding",
            RequestOutcome::Declined => "You kept planning",
            RequestOutcome::Cancelled => "Plan review cancelled",
            RequestOutcome::Waiting => "Awaiting plan review",
        }
        .to_owned()
    } else {
        let answers = format_resolved_answers(answers.as_ref(), user_input.as_deref());
        let reason = reason.as_ref().map(|reason| reason.as_str());
        format_resolved_approval_summary(*state, label.as_str(), reason, answers.as_deref())
    };
    h_flex()
        .min_h(px(26.0))
        .px(px(8.0))
        .gap(px(7.0))
        .items_center()
        .child(mark.flex_shrink_0())
        .child(
            words(12.0, palette.text_muted, text)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .into_any_element()
}

const GENERIC_TITLES: [&str; 4] = [
    "permission request",
    "approval",
    "approval required",
    "command approval",
];

/// Formats a resolved approval/question history row in plain language without redundant
/// protocol boilerplate like `"Permission request: This command requires approval — ..."`.
pub fn format_resolved_approval_summary(
    state: ServerRequestState,
    label: &str,
    reason: Option<&str>,
    answer_summary: Option<&str>,
) -> String {
    let title = label.trim();
    let is_generic = GENERIC_TITLES.iter().any(|t| t.eq_ignore_ascii_case(title));
    let title = Some(title).filter(|title| !title.is_empty() && !is_generic);
    let (status, detail) = match answer_summary {
        Some(answers) => ("Answered", Some(answers)),
        None => {
            let status = match RequestOutcome::of(state) {
                RequestOutcome::Waiting => "Waiting for approval",
                RequestOutcome::Allowed => "Allowed",
                RequestOutcome::Declined => "Declined",
                RequestOutcome::Cancelled => "Cancelled",
            };
            let reason = reason.map(clean_approval_reason);
            (status, reason.filter(|reason| !reason.is_empty()))
        }
    };
    match (title, detail) {
        (Some(title), Some(detail)) => format!("{status} · {title}: {detail}"),
        (title, detail) => format!("{status} · {}", title.or(detail).unwrap_or("Action")),
    }
}

fn clean_approval_reason(raw: &str) -> &str {
    let mut text = raw.trim();
    for (start, ends) in [
        ("Permission request", &[":"][..]),
        ("This command requires approval", &[" —", " -", ":"]),
        ("This action requires approval", &[" —", " -", ":"]),
        ("Requires approval", &[" —", " -", ":"]),
    ] {
        let rest = text.split_at_checked(start.len());
        let rest = rest.filter(|(head, _)| head.eq_ignore_ascii_case(start));
        let rest = rest.and_then(|(_, rest)| ends.iter().find_map(|end| rest.strip_prefix(end)));
        text = rest.map_or(text, str::trim);
    }
    text
}

pub(crate) fn render_question_url_row(
    slot_tag: &str,
    item_id: &str,
    url: &UserInputUrl,
    palette: &SagePalette,
) -> AnyElement {
    let (target, hover) = (url.url.as_str().to_owned(), palette.row_hover);
    let text = format!("External link ({}): {target}", url.host.as_str());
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
        .hover(move |row| row.bg(hover))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.open_url(&target);
        })
        .child(tinted_icon(IconName::Globe, 13.0, palette.accent_text))
        .child(
            words(12.0, palette.accent_text, text)
                .flex_1()
                .min_w_0()
                .whitespace_normal(),
        )
        .into_any_element()
}
