//! Pure choice and form extraction helpers for `InboxCard`.

use gpui::SharedString;
use sage_acp_protocol::intent::user_input::UserInputRequest;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::ItemContent;

use super::super::model::InboxItem;

#[derive(Clone)]
pub(super) enum Action {
    Decide(PermissionDecision),
    SubmitForm,
    ShowAll,
    Open,
    MarkDone,
}

pub(super) struct Choice {
    pub(super) label: SharedString,
    pub(super) detail: SharedString,
    pub(super) action: Action,
}

pub(super) fn question(item: &InboxItem) -> Option<&UserInputRequest> {
    let InboxItem::Request { request, .. } = item else {
        return None;
    };
    match &request.item.content {
        ItemContent::PermissionRequest {
            user_input: Some(input),
            ..
        } if !input.is_confirmation() => Some(input),
        _ => None,
    }
}

pub(super) fn form(item: &InboxItem) -> Option<&UserInputRequest> {
    question(item).filter(|_| matches!(item, InboxItem::Request { card, .. } if !card.takes_reply))
}

pub(super) fn choice(label: &str, detail: &str, action: Action) -> Choice {
    Choice {
        label: label.to_owned().into(),
        detail: detail.trim().to_owned().into(),
        action,
    }
}

pub(super) fn choices(item: &InboxItem) -> Vec<Choice> {
    if let Some(form) = form(item) {
        let label = if form.questions.as_slice().is_empty() {
            "Open link"
        } else {
            "Send answers"
        };
        return vec![choice(label, "", Action::SubmitForm)];
    }
    let InboxItem::Request { card, .. } = item else {
        return vec![
            choice("Review", "", Action::Open),
            choice("Mark as done", "", Action::MarkDone),
        ];
    };
    card.choices
        .iter()
        .map(|option| {
            let decision = Action::Decide(option.decision.clone());
            choice(&option.label, &option.detail, decision)
        })
        .collect()
}
