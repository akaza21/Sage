mod view;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Entity, SharedString, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_acp_protocol::intent::user_input::{UserInputQuestion, UserInputRequest};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::ItemContent;

use super::model::InboxItem;
use super::thread_rows::open_thread;
use crate::agent::{
    build_approval_options_for_request, build_user_input_answers, deny_and_send_alternative,
};
use crate::state::{PermissionTarget, WorkbenchState};
use crate::ui::toast;

const IGNORE_ANSWERS: Duration = Duration::from_millis(350);
const SHOW_CHOSEN: Duration = Duration::from_millis(150);

#[derive(Clone)]
enum Action {
    Decide(PermissionDecision),
    Pick(String),
    SubmitForm,
    Open,
    MarkDone,
}

struct Choice {
    label: SharedString,
    detail: SharedString,
    action: Action,
}

pub(super) struct InboxCard {
    state: Entity<WorkbenchState>,
    item: InboxItem,
    choices: Vec<Choice>,
    picked: HashMap<String, Vec<String>>,
    inputs: HashMap<String, Entity<InputState>>,
    reply: Entity<InputState>,
    shown_at: Instant,
    turns_in_front: usize,
    chosen: Option<usize>,
    sending: Option<Task<()>>,
    _input_subs: Vec<Subscription>,
}

fn question(item: &InboxItem) -> Option<&UserInputRequest> {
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

fn single_choice(question: &UserInputRequest) -> Option<&UserInputQuestion> {
    match question.questions.as_slice() {
        [only]
            if question.url.is_none()
                && !only.multi_select
                && !only.secret
                && only.options.is_some() =>
        {
            Some(only)
        }
        _ => None,
    }
}

fn choices(item: &InboxItem) -> Vec<Choice> {
    let choice = |label: &str, detail: &str, action| Choice {
        label: label.to_owned().into(),
        detail: detail.to_owned().into(),
        action,
    };
    let InboxItem::Request { request, .. } = item else {
        return vec![
            choice("Review", "", Action::Open),
            choice("Mark as done", "", Action::MarkDone),
        ];
    };
    if let Some(question) = question(item) {
        if let Some(options) = single_choice(question).and_then(|only| only.options.as_ref()) {
            return options
                .as_slice()
                .iter()
                .map(|option| {
                    let label = option.label.as_str();
                    choice(
                        label,
                        option.description.as_str().trim(),
                        Action::Pick(label.to_owned()),
                    )
                })
                .collect();
        }
        let only_link = question.questions.as_slice().is_empty();
        let label = if only_link {
            "Open link"
        } else {
            "Send answers"
        };
        return vec![choice(label, "", Action::SubmitForm)];
    }
    let ItemContent::PermissionRequest {
        offered_option_kinds,
        always_allow_scopes,
        is_plan_approval,
        ..
    } = &request.item.content
    else {
        return Vec::new();
    };
    build_approval_options_for_request(
        offered_option_kinds.as_ref().map(|kinds| kinds.as_slice()),
        always_allow_scopes.as_slice(),
        *is_plan_approval,
    )
    .into_iter()
    .map(|option| choice(&option.label, "", Action::Decide(option.decision)))
    .collect()
}

impl InboxCard {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        item: InboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let single = question(&item).and_then(single_choice);
        let placeholder = if single.is_some_and(|only| only.allows_other) {
            "Or type another answer…".to_owned()
        } else {
            format!("Or reply to {}…", item.thread().title)
        };
        let reply = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let mut input_subs =
            vec![
                cx.subscribe_in(&reply, window, |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.send_reply(window, cx);
                    }
                }),
            ];
        let mut inputs = HashMap::new();
        let form = question(&item).filter(|_| single.is_none());
        for question in form.into_iter().flat_map(|form| form.questions.as_slice()) {
            if question.options.is_some() && !question.allows_other && !question.secret {
                continue;
            }
            let input = cx.new(|cx| {
                let mut input =
                    InputState::new(window, cx).placeholder(if question.options.is_some() {
                        "Other answer…"
                    } else {
                        "Type your answer…"
                    });
                if question.secret {
                    input.set_masked(true, window, cx);
                }
                if let Some(initial) = &question.initial_text {
                    input.set_value(initial.as_str().to_owned(), window, cx);
                }
                input
            });
            input_subs.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.choose(0, cx);
                    }
                },
            ));
            inputs.insert(question.id.as_str().to_owned(), input);
        }
        Self {
            choices: choices(&item),
            state,
            item,
            picked: HashMap::new(),
            inputs,
            reply,
            shown_at: cx.background_executor().now(),
            turns_in_front: 0,
            chosen: None,
            sending: None,
            _input_subs: input_subs,
        }
    }

    pub(super) fn update_item(&mut self, item: &InboxItem, cx: &mut Context<Self>) {
        if self.item != *item {
            self.choices = choices(item);
            self.item = item.clone();
            cx.notify();
        }
    }

    pub(super) fn came_to_front(&mut self, cx: &mut Context<Self>) {
        self.shown_at = cx.background_executor().now();
        self.turns_in_front = self.turns_in_front.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn answers_by_number(&self) -> bool {
        !matches!(
            self.choices.as_slice(),
            [Choice {
                action: Action::SubmitForm,
                ..
            }]
        )
    }

    pub(super) fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let shown_for = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.shown_at);
        if self.sending.is_some() || shown_for < IGNORE_ANSWERS {
            return;
        }
        let Some(action) = self.choices.get(index).map(|choice| choice.action.clone()) else {
            return;
        };
        let decision = match action {
            Action::Decide(decision) => Ok(decision),
            Action::Pick(label) => self.answers(Some(label), cx),
            Action::SubmitForm => self.answers(None, cx),
            Action::Open => return open_thread(&self.state, self.item.thread(), cx),
            Action::MarkDone => {
                let thread_id = self.item.thread().id.clone();
                return self
                    .state
                    .update(cx, |s, cx| s.set_done(&thread_id, true, cx));
            }
        };
        match decision {
            Ok(decision) => self.send(decision, Some(index), cx),
            Err(message) => toast(&self.state, message, true, cx),
        }
    }

    fn answers(
        &self,
        label: Option<String>,
        cx: &Context<Self>,
    ) -> Result<PermissionDecision, String> {
        let Some(request) = question(&self.item) else {
            return Err("This question is no longer open.".to_owned());
        };
        let mut picked = self.picked.clone();
        let mut texts: HashMap<String, String> = self
            .inputs
            .iter()
            .map(|(id, input)| (id.clone(), input.read(cx).value().to_string()))
            .collect();
        if let Some(only) = single_choice(request) {
            let id = only.id.as_str().to_owned();
            match label {
                Some(label) => {
                    picked.insert(id, vec![label]);
                }
                None => {
                    texts.insert(id, self.reply.read(cx).value().to_string());
                }
            }
        }
        build_user_input_answers(request, &picked, &texts).map(PermissionDecision::Answer)
    }

    fn send(
        &mut self,
        decision: PermissionDecision,
        chosen: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let InboxItem::Request { request, .. } = &self.item else {
            return;
        };
        let Some(target) = PermissionTarget::from_item(&request.item) else {
            return;
        };
        if let Some(url) = question(&self.item)
            .filter(|question| question.questions.as_slice().is_empty())
            .and_then(|question| question.url.as_ref())
            .filter(|_| matches!(decision, PermissionDecision::Answer(_)))
        {
            cx.open_url(url.url.as_str());
        }
        self.chosen = chosen;
        self.sending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOW_CHOSEN).await;
            let answer = this.update(cx, |this, cx| {
                this.state
                    .update(cx, |s, cx| s.answer_request(&target, decision, None, cx))
            });
            let accepted = match answer {
                Ok(Some(answer)) => answer.await == Ok(true),
                _ => false,
            };
            if !accepted {
                let _ = this.update(cx, |this, cx| {
                    this.chosen = None;
                    this.sending = None;
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn takes_other_answer(&self) -> bool {
        question(&self.item)
            .and_then(single_choice)
            .is_some_and(|only| only.allows_other)
    }

    fn takes_reply(&self, cx: &Context<Self>) -> bool {
        let InboxItem::Request { request, .. } = &self.item else {
            return true;
        };
        if !self.answers_by_number() {
            return false;
        }
        self.takes_other_answer()
            || PermissionTarget::from_item(&request.item).is_some_and(|target| {
                target.accepts_deny_reason
                    || self
                        .state
                        .read(cx)
                        .strict_project_id_for_chat(target.chat_id.as_str())
                        .is_some()
            })
    }

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        if text.is_empty() || self.sending.is_some() {
            return;
        }
        if self.takes_other_answer() {
            match self.answers(None, cx) {
                Ok(decision) => self.send(decision, None, cx),
                Err(message) => toast(&self.state, message, true, cx),
            }
            return;
        }
        match &self.item {
            InboxItem::Request { request, .. } => {
                if let Some(target) = PermissionTarget::from_item(&request.item) {
                    deny_and_send_alternative(&self.state, &target, &self.reply, window, cx);
                }
            }
            InboxItem::Result(thread) => {
                let thread_id = Some(thread.id.clone());
                let sent = self.state.update(cx, |s, cx| {
                    s.dispatch_prompt_to_chat(thread_id, text, false, cx)
                });
                if sent.is_ok() {
                    self.reply
                        .update(cx, |reply, cx| reply.set_value("", window, cx));
                }
            }
        }
    }

    fn toggle_option(&mut self, question: &str, label: &str, multi: bool, cx: &mut Context<Self>) {
        let picked = self.picked.entry(question.to_owned()).or_default();
        if let Some(at) = picked.iter().position(|picked| picked == label) {
            picked.remove(at);
        } else {
            if !multi {
                picked.clear();
            }
            picked.push(label.to_owned());
        }
        cx.notify();
    }
}
