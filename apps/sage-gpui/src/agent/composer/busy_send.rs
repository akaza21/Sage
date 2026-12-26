use gpui::{App, Context};

use super::ComposerView;
use crate::agent::resolve_slot_chat_id;
use crate::state::WorkbenchState;

#[derive(Clone, Copy)]
pub(super) struct BusySend {
    pub word: &'static str,
    pub tip: &'static str,
}

impl ComposerView {
    pub(super) fn busy_send(
        &self,
        state: &WorkbenchState,
        chat: &str,
        draft: &str,
        composed: &str,
        cx: &App,
    ) -> BusySend {
        let pane = self.pane.upgrade().filter(|_| self.may_answer(draft, cx));
        if pane.is_some_and(|pane| pane.read(cx).answers_with(draft, cx).is_some()) {
            return BusySend {
                word: "Send",
                tip: "Answer the question",
            };
        }
        let declines = !composed.starts_with('/') && state.open_targets(chat).next().is_some();
        let is_read_at_once = state.is_read_at_once(chat, composed, self.plan_mode);
        let tip = match (is_read_at_once, declines) {
            (true, false) if self.plan_mode => "Send now if the agent plans, or after its answer",
            (true, false) => "Send now, while the agent works",
            (true, true) => "Decline the open request and send",
            (false, false) => "Send after the agent's answer",
            (false, true) => "Decline the open request, then send after the agent's answer",
        };
        BusySend {
            word: if is_read_at_once { "Send" } else { "Queue" },
            tip,
        }
    }

    fn may_answer(&self, raw: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        !raw.starts_with('/')
            && resolve_slot_chat_id(state, self.slot).is_some_and(|chat| {
                state.attachments_for(&chat).is_empty() && state.context_chips_for(&chat).is_empty()
            })
    }

    pub(super) fn answers_open_question(&self, raw: &str, cx: &mut Context<Self>) -> bool {
        self.may_answer(raw, cx)
            && (self.pane)
                .update(cx, |pane, cx| pane.answer_question_with(raw, cx))
                .unwrap_or(false)
    }
}
