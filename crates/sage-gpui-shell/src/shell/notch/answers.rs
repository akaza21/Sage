use gpui::{App, Context, Focusable as _, KeyDownEvent, Window};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::OpenRequest;

use super::arrivals::Seen;
use super::{KeptReply, Mode, Notch, Sent};
use sage_gpui_chat::requests::{IGNORE_ANSWERS, answer_tick, lasts, typed_answer};

impl Notch {
    pub(super) fn open(
        &mut self,
        request: Option<OpenRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.contains_focused(window, cx) {
            self.return_focus = window.focused(cx);
        }
        window.focus(&self.focus, cx);
        self.show(Mode::Open, request, window, cx);
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.give_focus_back(window, cx);
        self.show(Mode::Rest, None, window, cx);
    }

    pub(in crate::shell) fn give_focus_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.return_focus.take();
        if self.focus.contains_focused(window, cx)
            && let Some(target) = target.or_else(|| self.state.read(cx).root_focus_handle.clone())
        {
            window.focus(&target, cx);
        }
    }

    pub(in crate::shell) fn toggle_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.seen.covered {
            return;
        }
        match self.layer.mode {
            Mode::Open => self.close(window, cx),
            Mode::Arrived => self.show_details(window, cx),
            Mode::Search => {}
            Mode::Rest | Mode::Answered => {
                let first = self.waiting.first().map(|(request, _)| request.clone());
                self.open(first, window, cx);
            }
        }
    }

    pub(in crate::shell) fn dismiss(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = self.layer.mode == Mode::Open;
        if open {
            self.close(window, cx);
        }
        open
    }

    pub(super) fn show_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.layer.request.as_ref().map(|(r, _)| r.clone());
        self.open(request, window, cx);
    }

    pub(super) fn open_waiting(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.find_waiting(id) {
            self.open(Some(request), window, cx);
        }
    }

    pub(super) fn open_in_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((request, card)) = &self.layer.request else {
            return;
        };
        let host = card.host_id;
        let project = request.item.project_id.as_str().to_owned();
        let chat = request.item.chat_id.as_str().to_owned();
        self.close(window, cx);
        self.state.update(cx, |state, cx| {
            state.open_chat_of_host(host, &project, chat, cx);
        });
    }

    pub(super) fn ignores_answers(&self, cx: &App) -> bool {
        self.picked.is_some() || cx.background_executor().now() - self.shown_at < IGNORE_ANSWERS
    }

    pub(super) fn choose(
        &mut self,
        seq: u64,
        index: usize,
        by_number: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = self.layer.request.as_ref();
        let Some(choice) = request.and_then(|(_, card)| self.layer.text.offered(card).nth(index))
        else {
            return;
        };
        if seq != self.layer.seq || self.ignores_answers(cx) {
            return;
        }
        let Some(choice) = choice.cloned() else {
            self.layer.text.show_all();
            self.shown_at = cx.background_executor().now();
            return cx.notify();
        };
        if by_number && lasts(&choice.decision) {
            self.selected = Some(index);
            window.focus(&self.focus, cx);
            return cx.notify();
        }
        (self.selected, self.picked) = (None, Some(index));
        let tick = answer_tick(by_number, cx);
        self.pick_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(tick).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if by_number && this.state.read(cx).open_requests.numbers.typed_over() {
                    this.picked = None;
                    return cx.notify();
                }
                this.hold(choice.decision, None, choice.label, window, cx);
            });
        }));
        cx.notify();
    }

    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        let Some((request, card)) = &self.layer.request else {
            return;
        };
        if text.is_empty() || !card.takes_reply || self.ignores_answers(cx) {
            return;
        }
        match typed_answer(request, &text) {
            Ok((decision, follow_up)) => {
                self.reply
                    .update(cx, |reply, cx| reply.set_value("", window, cx));
                if !self.hold(decision, follow_up, "Reply".to_owned(), window, cx) {
                    self.reply
                        .update(cx, |reply, cx| reply.set_value(text, window, cx));
                }
            }
            Err(error) => {
                self.reply_error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn hold(
        &mut self,
        decision: PermissionDecision,
        follow_up: Option<String>,
        answer: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((request, card)) = &self.layer.request else {
            return false;
        };
        let held = self.state.update(cx, |state, cx| {
            state.hold_answer(request, decision, follow_up, cx)
        });
        if !held {
            self.picked = None;
            return false;
        }
        self.sent = Some(Sent {
            request_id: request.request_id.as_str().to_owned(),
            answer,
            title: card.title.clone(),
            at: cx.background_executor().now(),
        });
        self.seen = Seen::capture(self.state.read(cx));
        self.refresh(cx);
        let next = self.waiting.first().map(|(request, _)| request.clone());
        if self.layer.mode == Mode::Open && next.is_some() {
            self.open(next, window, cx);
        } else {
            self.give_focus_back(window, cx);
            self.show(Mode::Answered, None, window, cx);
        }
        true
    }

    pub(super) fn can_undo(&self) -> bool {
        self.sent
            .as_ref()
            .is_some_and(|sent| self.seen.held.contains(&sent.request_id))
    }

    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sent) = self.sent.take() else {
            return;
        };
        let Some(held) = self
            .state
            .update(cx, |state, cx| state.undo_answer(&sent.request_id, cx))
        else {
            return;
        };
        if let Some(text) = held.typed_text() {
            let chat = held.request.item.chat_id.as_str().to_owned();
            let text = text.to_owned();
            self.kept_replies
                .insert(sent.request_id, KeptReply { chat, text });
        }
        self.open(Some(held.request), window, cx);
    }

    pub(super) fn keep_reply(&mut self, cx: &App) {
        let text = self.reply.read(cx).value();
        if self.layer.mode == Mode::Open
            && !text.trim().is_empty()
            && let Some((request, _)) = &self.layer.request
        {
            let id = request.request_id.as_str().to_owned();
            let chat = request.item.chat_id.as_str().to_owned();
            let text = text.to_string();
            self.kept_replies.insert(id, KeptReply { chat, text });
        }
    }

    pub(super) fn return_typed_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        let Some((request, _)) = &self.layer.request else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let chat = request.item.chat_id.as_str().to_owned();
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        self.state
            .update(cx, |state, cx| state.return_typed_text(chat, text, cx));
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = self.reply.read(cx).focus_handle(cx).is_focused(window);
        if event.is_held {
            return;
        }
        let selected = self.selected.take();
        if selected.is_some() {
            cx.notify();
        }
        if typing || event.keystroke.modifiers.modified() {
            return;
        }
        if let ("enter", Some(index)) = (event.keystroke.key.as_str(), selected) {
            cx.stop_propagation();
            self.choose(self.layer.seq, index, false, window, cx);
        } else if let Ok(number @ 1..=9) = event.keystroke.key.parse::<usize>() {
            cx.stop_propagation();
            if self.state.read(cx).open_requests.numbers.counts() {
                self.choose(self.layer.seq, number - 1, true, window, cx);
            }
        }
    }
}
