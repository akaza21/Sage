use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::ItemContent;

use crate::state::WorkbenchState;

pub(super) struct RunningTurn {
    pub(super) session_id: String,
    pub(super) turn_id: String,
    pub(super) binding_id: String,
}

impl WorkbenchState {
    pub(super) fn turn_that_reads(
        &self,
        chat_id: &str,
        plan_mode: bool,
        harness_id: Option<&str>,
        model_id: Option<&str>,
    ) -> Option<RunningTurn> {
        if !self.has_live_turn(chat_id) {
            return None;
        }
        let loaded = self.chat_pages.get(chat_id)?;
        let turn_id = loaded.view.cancellable_turn_id.as_ref()?.as_str();
        let session = loaded.page.current_session()?;
        let running_model = self.selection_from_page(&loaded.page, false)?.model_id;
        let binding_id = session.binding_id.as_str();
        let chosen_binding = harness_id
            .and_then(|id| self.harnesses.iter().find(|harness| harness.id == id))
            .and_then(|harness| harness.binding_id.as_deref());
        let is_same_agent =
            chosen_binding.is_none_or(|chosen| crate::runtime::same_binding(chosen, binding_id));
        let is_same_model = (model_id.zip(running_model.as_deref()))
            .is_none_or(|(chosen, running)| chosen == running);
        (session.capabilities.active_turn_steer
            && is_same_agent
            && is_same_model
            && !(plan_mode && self.started_coding(chat_id, turn_id)))
        .then(|| RunningTurn {
            session_id: session.id.as_str().to_owned(),
            turn_id: turn_id.to_owned(),
            binding_id: binding_id.to_owned(),
        })
    }

    pub(crate) fn edited_place(&self, chat_id: &str) -> Option<u64> {
        let edited = &self.async_refresh.unsent.edited_places;
        edited.get(chat_id).copied()
    }

    pub(crate) fn is_read_at_once(
        &self,
        chat_id: &str,
        text: &str,
        plan_mode: bool,
        place: Option<u64>,
    ) -> bool {
        let mut waiting = self.queued_prompts_for(chat_id).iter();
        let chosen = self.selection_for_chat(chat_id);
        !text.trim_start().starts_with('/')
            && !waiting.any(|other| !other.held && place.is_none_or(|place| other.id < place))
            && self
                .turn_that_reads(
                    chat_id,
                    plan_mode,
                    chosen.harness_id.as_deref(),
                    chosen.model_id.as_deref(),
                )
                .is_some()
    }

    fn started_coding(&self, chat_id: &str, turn_id: &str) -> bool {
        (self.chat_pages.get(chat_id).into_iter())
            .flat_map(|loaded| loaded.page.turns.as_slice())
            .filter(|turn| turn.id.as_str() == turn_id)
            .flat_map(|turn| turn.items.as_slice())
            .any(|item| {
                matches!(
                    item.content,
                    ItemContent::PermissionRequest {
                        is_plan_approval: true,
                        state: ServerRequestState::AllowPending
                            | ServerRequestState::AllowCommitted
                            | ServerRequestState::ResponseQueued
                            | ServerRequestState::ResolvedAllowed,
                        ..
                    }
                )
            })
    }
}
