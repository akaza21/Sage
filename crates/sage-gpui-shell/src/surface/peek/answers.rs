use gpui::{Context, ScrollHandle};
use sage_acp_protocol::permissions::PermissionDecision;

use super::{Peek, PeekEvent};
use sage_gpui_chat::requests::{IGNORE_ANSWERS, RequestTextBox, answer_tick, lasts};

#[derive(Default)]
pub(super) struct Reading {
    pub(super) body: ScrollHandle,
    pub(super) question: RequestTextBox,
}

impl Peek {
    pub(in super::super) fn choose(
        &mut self,
        index: usize,
        by_number: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((_, card)) = self.shown.as_ref().and_then(|s| s.request.as_ref()) else {
            return;
        };
        let Some(choice) = self.reading.question.offered(card).nth(index) else {
            return;
        };
        if self.ignores_answers(cx) {
            return;
        }
        cx.emit(PeekEvent::Used);
        cx.notify();
        let Some(choice) = choice.cloned() else {
            self.reading.question.show_all();
            self.asked_at = cx.background_executor().now();
            return;
        };
        if by_number && lasts(&choice.decision) {
            self.selected = Some(index);
            return;
        }
        self.selected = None;
        self.picked = Some((index, choice, by_number));
        let tick = answer_tick(by_number, cx);
        self.pick_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(tick).await;
            let _ = this.update(cx, Self::hold_picked);
        }));
    }

    pub(in super::super) fn take_selected(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let selected = self.selected.take();
        if selected.is_some() {
            cx.notify();
        }
        selected
    }

    pub(super) fn hold_picked(&mut self, cx: &mut Context<Self>) {
        let Some((_, choice, by_number)) = self.picked.take() else {
            return;
        };
        if by_number && self.state.read(cx).open_requests.numbers.typed_over() {
            return cx.notify();
        }
        self.hold(choice.decision, None, cx);
    }

    pub(super) fn hold(
        &mut self,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        let Some((request, _)) = shown.request.as_ref() else {
            return false;
        };
        let host_id = shown.request_host.unwrap_or(shown.host_id);
        let held = self.state.update(cx, |state, cx| {
            state.hold_answer_on_host(host_id, request, decision, follow_up, cx)
        });
        self.picked = None;
        cx.notify();
        held
    }

    pub(super) fn ignores_answers(&self, cx: &Context<Self>) -> bool {
        self.thread.is_none()
            || self.picked.is_some()
            || cx.background_executor().now() - self.asked_at < IGNORE_ANSWERS
    }
}
