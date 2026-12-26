mod choice_row;
mod view;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, ScrollHandle, SharedString, Subscription,
    Task, Window,
};
use gpui_component::input::{InputEvent, InputState};
use sage_acp_protocol::intent::user_input::UserInputRequest;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::ItemContent;

use super::model::InboxItem;
use super::thread_rows::open_thread;
use crate::agent::{SummaryBox, build_user_input_answers};
use crate::requests::{IGNORE_ANSWERS, allows, answer_tick, lasts, typed_answer};
use crate::state::WorkbenchState;
use crate::ui::toast;

#[derive(Clone)]
enum Action {
    Decide(PermissionDecision),
    SubmitForm,
    ShowAll,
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
    show_all: Choice,
    summary: SummaryBox,
    page_scroll: ScrollHandle,
    show_end: Rc<Cell<bool>>,
    focus: FocusHandle,
    picked: HashMap<String, Vec<String>>,
    inputs: HashMap<String, Entity<InputState>>,
    reply: Entity<InputState>,
    typed_for: Option<String>,
    shown_at: Instant,
    turns_in_front: usize,
    pub(super) selected: Option<usize>,
    chosen: Option<usize>,
    handled: bool,
    pub(super) shows_numbers: bool,
    sending: Option<Task<()>>,
    pub(super) hovered: bool,
    _input_subs: Vec<Subscription>,
}

fn reply_placeholder(state: &WorkbenchState, item: &InboxItem, goes_to: &str) -> String {
    let thread = item.thread();
    let side = (goes_to != thread.id).then(|| state.shown_chat_title(goes_to));
    format!("Or reply to {}…", side.as_ref().unwrap_or(&thread.title))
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

fn form(item: &InboxItem) -> Option<&UserInputRequest> {
    question(item).filter(|_| matches!(item, InboxItem::Request { card, .. } if !card.takes_reply))
}

fn choice(label: &str, detail: &str, action: Action) -> Choice {
    Choice {
        label: label.to_owned().into(),
        detail: detail.trim().to_owned().into(),
        action,
    }
}

fn choices(item: &InboxItem) -> Vec<Choice> {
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
    let options = card.choices.iter();
    options
        .map(|option| {
            let decision = Action::Decide(option.decision.clone());
            choice(&option.label, &option.detail, decision)
        })
        .collect()
}

impl InboxCard {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        item: InboxItem,
        page_scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = reply_placeholder(state.read(cx), &item, &item.thread().opens);
        let reply = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let mut input_subs =
            vec![
                cx.subscribe_in(&reply, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.send_reply(window, cx),
                        InputEvent::Change => this.keep_reply_target(cx),
                        _ => {}
                    }
                }),
            ];
        let mut inputs = HashMap::new();
        for question in form(&item)
            .into_iter()
            .flat_map(|form| form.questions.as_slice())
        {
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
                        this.choose(0, false, cx);
                    }
                },
            ));
            inputs.insert(question.id.as_str().to_owned(), input);
        }
        Self {
            choices: choices(&item),
            show_all: choice("Show all", "", Action::ShowAll),
            summary: SummaryBox::default(),
            page_scroll,
            show_end: Rc::default(),
            focus: cx.focus_handle(),
            state,
            item,
            picked: HashMap::new(),
            inputs,
            reply,
            typed_for: None,
            shown_at: cx.background_executor().now(),
            turns_in_front: 0,
            selected: None,
            chosen: None,
            handled: false,
            shows_numbers: true,
            sending: None,
            hovered: false,
            _input_subs: input_subs,
        }
    }

    pub(super) fn update_item(
        &mut self,
        item: &InboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.item != *item {
            let placeholder = reply_placeholder(self.state.read(cx), item, &item.thread().opens);
            self.reply.update(cx, |reply, cx| {
                reply.set_placeholder(placeholder, window, cx);
            });
            self.choices = choices(item);
            self.selected = None;
            self.summary = SummaryBox::default();
            self.item = item.clone();
            cx.notify();
        }
    }

    pub(super) fn came_to_front(&mut self, shows_numbers: bool, cx: &mut Context<Self>) {
        self.shown_at = cx.background_executor().now();
        self.turns_in_front = self.turns_in_front.wrapping_add(1);
        self.handled = false;
        self.selected = None;
        self.summary = SummaryBox::default();
        self.shows_numbers = shows_numbers;
        cx.notify();
    }

    pub(super) fn answers_by_number(&self) -> bool {
        form(&self.item).is_none()
    }

    fn offered(&self) -> impl Iterator<Item = &Choice> {
        let hides_text = self.summary.hides_text();
        let seen = move |choice: &&Choice| {
            !hides_text || !matches!(&choice.action, Action::Decide(decision) if allows(decision))
        };
        let show_all = hides_text.then_some(&self.show_all);
        show_all.into_iter().chain(self.choices.iter().filter(seen))
    }

    pub(super) fn is_handled(&self) -> bool {
        self.handled
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(super) fn is_in_use(&self, window: &Window, cx: &App) -> bool {
        self.hovered
            || self.selected.is_some()
            || self.has_focus(window, cx)
            || self.unsent_reply(cx).is_some()
    }

    pub(super) fn unsent_reply(&self, cx: &App) -> Option<(String, String)> {
        let (chat, sent) = match &self.item {
            InboxItem::Request { request, .. } => (request.item.chat_id.as_str(), self.handled),
            InboxItem::Result(_) => (self.reply_goes_to(), false),
        };
        let text = self.reply.read(cx).value();
        (!sent && !text.trim().is_empty()).then(|| (chat.to_owned(), text.to_string()))
    }

    fn reply_goes_to(&self) -> &str {
        let shown = &self.item.thread().opens;
        self.typed_for.as_ref().unwrap_or(shown)
    }

    fn keep_reply_target(&mut self, cx: &mut Context<Self>) {
        let is_typed = !self.reply.read(cx).value().trim().is_empty();
        self.typed_for = is_typed.then(|| self.reply_goes_to().to_owned());
        cx.notify();
    }

    fn takes_answers(&self, cx: &App) -> bool {
        let now = cx.background_executor().now();
        self.sending.is_none() && now.saturating_duration_since(self.shown_at) >= IGNORE_ANSWERS
    }

    pub(super) fn is_opened(&self) -> bool {
        self.summary.shown_all
    }

    fn show_all(&mut self, cx: &mut Context<Self>) {
        self.summary.show_all();
        self.show_end.set(true);
        self.shown_at = cx.background_executor().now();
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.takes_answers(cx) {
            self.send(PermissionDecision::DENY, None, None, false, cx);
        }
    }

    pub(super) fn take_selected(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let selected = self.selected.take();
        if selected.is_some() {
            cx.notify();
        }
        selected
    }

    pub(super) fn choose(&mut self, index: usize, by_number: bool, cx: &mut Context<Self>) {
        if !self.takes_answers(cx) {
            return;
        }
        let Some(action) = self
            .offered()
            .nth(index)
            .map(|choice| choice.action.clone())
        else {
            return;
        };
        if by_number && matches!(&action, Action::Decide(decision) if lasts(decision)) {
            self.selected = Some(index);
            return cx.notify();
        }
        self.selected = None;
        let decision = match action {
            Action::Decide(decision) => Ok(decision),
            Action::SubmitForm => self.form_answers(cx),
            Action::ShowAll => return self.show_all(cx),
            Action::Open => {
                self.handled = true;
                return open_thread(&self.state, self.item.thread(), cx);
            }
            Action::MarkDone => {
                self.handled = true;
                let thread_id = self.item.thread().id.clone();
                return self
                    .state
                    .update(cx, |s, cx| s.set_done(&thread_id, true, cx));
            }
        };
        match decision {
            Ok(decision) => self.send(decision, None, Some(index), by_number, cx),
            Err(message) => toast(&self.state, message, true, cx),
        }
    }

    fn form_answers(&self, cx: &Context<Self>) -> Result<PermissionDecision, String> {
        let Some(form) = form(&self.item) else {
            return Err("This question is no longer open.".to_owned());
        };
        let texts = self.inputs.iter();
        let texts = texts.map(|(id, input)| (id.clone(), input.read(cx).value().to_string()));
        build_user_input_answers(form, &self.picked, &texts.collect())
            .map(PermissionDecision::Answer)
    }

    fn send(
        &mut self,
        decision: PermissionDecision,
        follow_up: Option<String>,
        chosen: Option<usize>,
        by_number: bool,
        cx: &mut Context<Self>,
    ) {
        let InboxItem::Request { request, .. } = &self.item else {
            return;
        };
        if let Some(url) = form(&self.item)
            .filter(|form| form.questions.as_slice().is_empty())
            .and_then(|form| form.url.as_ref())
            .filter(|_| matches!(decision, PermissionDecision::Answer(_)))
        {
            cx.open_url(url.url.as_str());
        }
        let request = request.clone();
        self.chosen = chosen;
        let tick = answer_tick(by_number, cx);
        self.sending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(tick).await;
            let _ = this.update(cx, |this, cx| {
                if !by_number || !this.state.read(cx).open_requests.numbers.typed_over() {
                    this.handled = this
                        .state
                        .update(cx, |s, cx| s.hold_answer(&request, decision, follow_up, cx));
                }
                this.chosen = None;
                this.sending = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn restore_reply(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reply.update(cx, |reply, cx| {
            reply.set_value(text.to_owned(), window, cx);
        });
    }

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        if text.is_empty() || self.sending.is_some() {
            return;
        }
        match &self.item {
            InboxItem::Request { request, .. } => match typed_answer(request, &text) {
                Ok((decision, follow_up)) => self.send(decision, follow_up, None, false, cx),
                Err(message) => toast(&self.state, message, true, cx),
            },
            InboxItem::Result(thread) => {
                let Some(project_id) = thread.project_id.clone() else {
                    return;
                };
                let chat_id = self.reply_goes_to().to_owned();
                (self.handled, self.typed_for) = (true, None);
                self.restore_reply("", window, cx);
                self.state.update(cx, |s, cx| {
                    s.reply_to_thread(&project_id, &chat_id, text, cx);
                });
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
