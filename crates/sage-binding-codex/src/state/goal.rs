use serde_json::Value;

use super::{AdapterError, CodexAdapter, IngressError};
use crate::request::{OutgoingRequest, RequestError, RequestKind};
use sage_acp_core::{GoalSnapshot, GoalState, GoalStatus, MessageFields, valid_objective};
use sage_acp_protocol::{codex_compatibility, codex_protocol, intent::ExternalId};

const SAFE_INTEGER_MAX: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Goal {
    pub(super) state: GoalState,
    notifications: u64,
    get_fence: Option<(u64, u64)>,
    pub(super) mutation_fence: Option<(u64, u64)>,
}

impl Default for Goal {
    fn default() -> Self {
        Self {
            state: GoalState::Unsupported,
            notifications: 0,
            get_fence: None,
            mutation_fence: None,
        }
    }
}

fn holds(fence: Option<(u64, u64)>, id: u64) -> bool {
    fence.is_some_and(|(pending, _)| pending == id)
}

impl CodexAdapter {
    pub(crate) fn goal_unavailable(&mut self) {
        if self.goal_supported()
            && matches!(self.goal.state, GoalState::Unsupported | GoalState::Loading)
        {
            self.goal.state = GoalState::Unavailable;
        }
    }

    pub(crate) fn goal_supported(&self) -> bool {
        self.negotiated.is_some() && self.build_has_goals()
    }

    pub(super) fn build_has_goals(&self) -> bool {
        match self.observed_build_characterisation {
            Some(characterisation) => {
                characterisation.runs_tested_features()
                    && codex_compatibility::codex_build_policy(&self.runtime_version).goals
            }
            None => {
                self.capability_ceiling.protocol_identity
                    == codex_protocol::PINNED_PROTOCOL_IDENTITY
                    && self.runtime_version.split_ascii_whitespace().next_back()
                        == Some(codex_protocol::PINNED_CODEX_VERSION)
            }
        }
    }

    pub fn goal_state(&self) -> &GoalState {
        &self.goal.state
    }

    pub(crate) fn goal_mutation_pending(&self) -> bool {
        self.goal.mutation_fence.is_some()
    }

    pub(crate) fn active_observed_goal(&self) -> bool {
        self.goal_supported()
            && matches!(&self.goal.state, GoalState::Goal { snapshot } if snapshot.status == GoalStatus::Active)
    }

    pub fn goal_get(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        if !self.goal_supported() {
            return Err(AdapterError::CapabilityUnavailable);
        }
        let request = self.reserve(OutgoingRequest::goal_get(id, &self.thread()?)?)?;
        self.goal.get_fence = Some((id, self.goal.notifications));
        self.goal.state = GoalState::Loading;
        Ok(request)
    }

    pub(crate) fn goal_pause(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        self.goal_mutation(id, OutgoingRequest::goal_pause)
    }

    pub(crate) fn goal_clear(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        self.goal_mutation(id, OutgoingRequest::goal_clear)
    }

    fn goal_mutation(
        &mut self,
        id: u64,
        build: fn(u64, &ExternalId) -> Result<OutgoingRequest, RequestError>,
    ) -> Result<OutgoingRequest, AdapterError> {
        if !self.goal_supported() || !matches!(self.goal.state, GoalState::Goal { .. }) {
            return Err(AdapterError::CapabilityUnavailable);
        }
        if self.goal_mutation_pending() {
            return Err(AdapterError::TurnIntentConflict);
        }
        let request = self.reserve(build(id, &self.thread()?)?)?;
        self.goal.mutation_fence = Some((id, self.goal.notifications));
        Ok(request)
    }

    pub(crate) fn goal_mutation_failed(&mut self, id: u64) {
        if holds(self.goal.mutation_fence, id) {
            self.goal.mutation_fence = None;
        }
    }

    pub(crate) fn goal_mutation_delivery_unknown(&mut self, id: u64) {
        if holds(self.goal.mutation_fence, id) {
            self.goal.state = GoalState::Unavailable;
        }
    }

    pub(crate) fn goal_mutation_result(
        &mut self,
        id: u64,
        kind: RequestKind,
        result: Option<&Value>,
    ) -> bool {
        let fence = self.goal.mutation_fence.take();
        let Some((_, before)) = fence.filter(|(pending, _)| *pending == id) else {
            return false;
        };
        let next = result.and_then(|result| match kind {
            RequestKind::GoalPause => goal_snapshot(result.field("goal")?)
                .filter(|snapshot| snapshot.status == GoalStatus::Paused)
                .map(|snapshot| GoalState::Goal { snapshot }),
            RequestKind::GoalClear => (result.flag("cleared")?).then_some(GoalState::NoGoal),
            _ => None,
        });
        let applied = next.is_some();
        if let Some(next) = next.filter(|_| before == self.goal.notifications) {
            self.goal.state = next;
        }
        applied
    }

    pub(crate) fn goal_updated(&mut self, value: &Value) {
        self.goal_notified(shown_goal(value));
    }

    pub(crate) fn goal_cleared(&mut self) {
        self.goal_notified(GoalState::NoGoal);
    }

    fn goal_notified(&mut self, state: GoalState) {
        if self.goal_supported() {
            self.goal.notifications = self.goal.notifications.saturating_add(1);
            self.goal.state = state;
        }
    }

    pub(crate) fn goal_get_result(
        &mut self,
        id: u64,
        value: Option<&Value>,
    ) -> Result<(), IngressError> {
        let fence = self.goal.get_fence.take();
        let (_, before) =
            (fence.filter(|(pending, _)| *pending == id)).ok_or(IngressError::Malformed)?;
        if before == self.goal.notifications {
            self.goal.state = match value {
                None => GoalState::Unavailable,
                Some(Value::Null) => GoalState::NoGoal,
                Some(goal) => shown_goal(goal),
            };
        }
        Ok(())
    }

    pub(crate) fn goal_get_failed(&mut self, id: u64) {
        self.goal_get_delivery_unknown(id);
        if holds(self.goal.get_fence, id) {
            self.goal.get_fence = None;
        }
    }

    pub(crate) fn goal_get_delivery_unknown(&mut self, id: u64) {
        if holds(self.goal.get_fence, id) && self.goal.state == GoalState::Loading {
            self.goal.state = GoalState::Unavailable;
        }
    }
}

fn shown_goal(value: &Value) -> GoalState {
    goal_snapshot(value).map_or(GoalState::Unavailable, |snapshot| GoalState::Goal {
        snapshot,
    })
}

fn goal_snapshot(value: &Value) -> Option<GoalSnapshot> {
    let safe = |value: &Value| value.as_u64().filter(|value| *value <= SAFE_INTEGER_MAX);
    let timestamp = |key| Some(value.field(key)?.as_i64()?.to_string());
    Some(GoalSnapshot {
        objective: (value.text("objective"))
            .filter(|objective| valid_objective(objective))?
            .to_owned(),
        status: match value.text("status")? {
            "active" => GoalStatus::Active,
            "paused" => GoalStatus::Paused,
            "blocked" => GoalStatus::Blocked,
            "usageLimited" => GoalStatus::UsageLimited,
            "budgetLimited" => GoalStatus::BudgetLimited,
            "complete" => GoalStatus::Complete,
            _ => return None,
        },
        token_budget: match value.field("tokenBudget") {
            None | Some(Value::Null) => None,
            Some(budget) => Some(safe(budget)?),
        },
        tokens_used: safe(value.field("tokensUsed")?)?,
        time_used_seconds: safe(value.field("timeUsedSeconds")?)?,
        created_at: Some(timestamp("createdAt")?),
        updated_at: Some(timestamp("updatedAt")?),
        progress: None,
    })
}
