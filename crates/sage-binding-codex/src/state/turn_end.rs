use sage_acp_protocol::{
    contract::BoundedVec,
    intent::{MAX_PLAN_ENTRIES, NormalizedPlanEntry},
    lifecycle::TurnState,
};

use super::CodexAdapter;

pub(crate) type PlanEntries = BoundedVec<NormalizedPlanEntry, MAX_PLAN_ENTRIES>;

impl CodexAdapter {
    pub(super) fn is_active_turn(&self, turn: &str) -> bool {
        self.active_turn_id
            .as_ref()
            .is_some_and(|active| active.as_str() == turn)
    }

    pub(crate) fn stopped_by_user(&self, turn: &str) -> bool {
        match &self.previous_turn {
            Some(previous) if previous.id.as_str() == turn => {
                previous.state == TurnState::Cancelled
            }
            _ => self.active_turn_user_stop,
        }
    }

    pub(crate) fn remember_turn_plan(&mut self, entries: PlanEntries) {
        self.active_turn_plan = Some(entries);
    }

    pub(crate) fn turn_plan(&self, turn: &str) -> Option<PlanEntries> {
        self.active_turn_id
            .as_ref()
            .filter(|active| active.as_str() == turn)?;
        self.active_turn_plan.clone()
    }
}
