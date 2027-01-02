use gpui::{App, Context};

use super::ComposerView;
use super::inline_popovers::parse_sage_builtin_slash;
use crate::agent::resolve_slot_chat_id;
use sage_gpui_core::state::WorkbenchState;

pub(super) const ACCESS_WAITS_FOR_THE_TURN: &str =
    "Wait for the current turn to finish before changing access mode.";

pub(super) enum MenuCommand {
    Model,
    Effort,
    Access,
}

impl MenuCommand {
    pub(super) fn parse(draft: &str) -> Option<Self> {
        match draft.to_ascii_lowercase().as_str() {
            "/model" | "/models" => Some(Self::Model),
            "/effort" => Some(Self::Effort),
            "/access" | "/permissions" => Some(Self::Access),
            _ => None,
        }
    }
}

impl ComposerView {
    pub(super) fn busy_send_name(
        &self,
        state: &WorkbenchState,
        chat: &str,
        draft: &str,
        composed: &str,
        cx: &App,
    ) -> &'static str {
        match MenuCommand::parse(draft) {
            Some(MenuCommand::Access) => return ACCESS_WAITS_FOR_THE_TURN,
            None if parse_sage_builtin_slash(draft).is_none() => {}
            _ => return "Run: a command of Sage, at once",
        }
        let pane = self.pane.upgrade().filter(|_| self.may_answer(draft, cx));
        if pane.is_some_and(|pane| pane.read(cx).answers_with(draft, cx).is_some()) {
            return "Send: answers the question";
        }
        let declines = !composed.starts_with('/') && state.open_targets(chat).next().is_some();
        let place = state.edited_place(chat);
        match state.is_read_at_once(chat, composed, self.plan_mode, place) {
            true if declines => "Send: declines the open request first",
            true if self.plan_mode => "Send: now if the agent plans, or after its answer",
            true => "Send: now, while the agent works",
            false if declines => {
                "Queue: declines the open request, then sends after the agent's answer"
            }
            false => "Queue: sends after the agent's answer",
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
