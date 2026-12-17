use sage_db::database::Database;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use sage_acp_core::TitleLane;
use sage_acp_core::{AdapterEgress, HarnessAdapter};
use sage_acp_core::{ForegroundLease, Lease, TitleAdmission};
use sage_acp_store::{
    ClaimTiming, TitleAttempt, TitleClaim, apply_existing_title, apply_title_attempt,
    claim_started_title, claim_title_attempt, next_title_completion, preempt_title_attempt,
    valid_title_attempt,
};

use crate::ProjectionPublisher;
use sage_acp_core::PumpIntent;
use sage_acp_core::TitleCapability;

use sage_acp_core::TitleSettings;

/// A completed-turn title waiting for admission backs off to this interval.
/// It never claims in SQLite until [`TitleAdmission::admits`] reports release.
pub const DEFERRED_TITLE_POLL_CAP: Duration = Duration::from_secs(2);

struct Deferred {
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn: sage_acp_protocol::contract::SageTurnId,
    poll_after: Duration,
}

struct Active {
    attempt: Box<TitleAttempt>,
    deadline: Instant,
    foreground: u64,
    preempt_on_foreground: bool,
    _lease: Lease,
    cancelled: bool,
    retry: bool,
}

fn failed_result(capability: TitleCapability, result: &Option<Option<String>>) -> bool {
    match result {
        Some(Some(raw)) => match capability {
            TitleCapability::ReadExisting => sage_acp_core::harness_title(raw).is_none(),
            _ => sage_acp_core::generated_title(raw).is_none(),
        },
        Some(None) => true,
        None => false,
    }
}

pub struct TitleScheduler {
    database: Database,
    publisher: Arc<dyn ProjectionPublisher>,
    capability: TitleCapability,
    admission: Arc<TitleAdmission>,
    settings: Option<TitleSettings>,
    binding_id: String,
    active: Option<Active>,
    deferred_completion: Option<Deferred>,
    considered: bool,
}

impl TitleScheduler {
    pub fn new(
        database: Database,
        publisher: Arc<dyn ProjectionPublisher>,
        capability: TitleCapability,
        admission: Arc<TitleAdmission>,
    ) -> Self {
        Self {
            database,
            publisher,
            capability,
            admission,
            settings: None,
            binding_id: String::new(),
            active: None,
            deferred_completion: None,
            considered: false,
        }
    }

    pub fn with_preferences(mut self, settings: Option<TitleSettings>, binding_id: String) -> Self {
        self.settings = settings;
        self.binding_id = binding_id;
        self
    }

    fn trigger(
        &mut self,
        intent: &PumpIntent,
        adapter: &mut dyn HarnessAdapter,
        timing: ClaimTiming,
    ) {
        if self.considered
            || self.active.is_some()
            || !matches!(
                self.capability,
                TitleCapability::ReadExisting | TitleCapability::GenerateIsolated
            )
        {
            return;
        }
        let owner = sage_acp_protocol::scheduler::RuntimeOwner {
            project_id: intent.project_id.clone(),
            chat_id: intent.chat_id.clone(),
            session_id: intent.session_id.clone(),
            runtime_epoch: intent.runtime_epoch,
        };
        self.start_with_timing(owner, intent.active_turn.turn_id.clone(), adapter, timing);
    }

    fn start_with_timing(
        &mut self,
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
        adapter: &mut dyn HarnessAdapter,
        timing: ClaimTiming,
    ) {
        let preferences = self
            .settings
            .as_ref()
            .and_then(|settings| settings())
            .unwrap_or_default();
        if !preferences.enabled {
            self.considered = true;
            return;
        }
        let parallel = timing == ClaimTiming::TurnStarted;
        let admission = if adapter.config_pending() || adapter.native_rpc_pending() {
            None
        } else if parallel {
            self.admission.acquire_parallel()
        } else {
            self.admission.acquire()
        };
        let deferred_key = (!parallel).then(|| Deferred {
            owner: owner.clone(),
            turn: turn_id.clone(),
            poll_after: sage_acp_core::TITLE_POLL_INTERVAL,
        });
        let claim = if parallel {
            claim_started_title(&self.database, owner, turn_id, admission.is_some())
        } else {
            claim_title_attempt(&self.database, owner, turn_id, admission.is_some())
        };
        let attempt = match claim {
            Ok(TitleClaim::Started(attempt)) => attempt,
            Ok(TitleClaim::Stopped) => {
                self.considered = true;
                return;
            }
            Ok(TitleClaim::Pending) => {
                if let Some(key) = deferred_key {
                    self.deferred_completion = Some(key);
                }
                return;
            }
            Err(error) => {
                tracing::info!(?error, "Auxiliary chat title claim failed");
                self.considered = true;
                return;
            }
        };
        self.considered = true;
        tracing::info!(parallel, "Auxiliary chat title attempt claimed");
        let Some((lease, foreground)) = admission else {
            if let Some(key) = deferred_key {
                self.considered = false;
                self.deferred_completion = Some(key);
            }
            return;
        };
        self.deferred_completion = None;
        adapter.set_title_model_override(
            preferences
                .model_for_binding(&self.binding_id)
                .map(str::to_owned),
        );
        self.launch(attempt, lease, foreground, !parallel, adapter);
    }

    fn launch(
        &mut self,
        mut attempt: Box<TitleAttempt>,
        lease: Lease,
        foreground: u64,
        preempt_on_foreground: bool,
        adapter: &mut dyn HarnessAdapter,
    ) {
        let deadline = Instant::now() + sage_acp_core::TITLE_DEADLINE;
        if let Err(error) = adapter.start_title(&attempt.input) {
            tracing::info!(?error, "Auxiliary chat title unavailable");
            if !preempt_on_foreground
                && preempt_title_attempt(&self.database, &attempt).unwrap_or(false)
            {
                self.considered = false;
            }
            return;
        }
        attempt.input = String::new();
        self.active = Some(Active {
            attempt,
            deadline,
            foreground,
            preempt_on_foreground,
            _lease: lease,
            cancelled: false,
            retry: false,
        });
    }
}

impl TitleLane for TitleScheduler {
    fn foreground_turn(&self) -> ForegroundLease {
        self.admission.turn()
    }

    fn started(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter) {
        self.trigger(intent, adapter, ClaimTiming::TurnStarted);
    }

    fn completed(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter) {
        self.trigger(intent, adapter, ClaimTiming::TurnCompleted);
    }

    fn poll_after(&self) -> Option<Duration> {
        if self.active.is_some() {
            return Some(sage_acp_core::TITLE_POLL_INTERVAL);
        }
        self.deferred_completion.as_ref().map(|d| d.poll_after)
    }

    fn cancel(&mut self, adapter: &mut dyn HarnessAdapter) {
        if let Some(active) = &mut self.active {
            if !active.cancelled {
                tracing::info!("Auxiliary chat title preempted by foreground work");
                active.retry = Instant::now() < active.deadline
                    && valid_title_attempt(&self.database, &active.attempt).unwrap_or(false)
                    && !failed_result(self.capability, &adapter.take_title_result());
            }
            active.cancelled = true;
            adapter.cancel_title();
        }
    }

    fn poll(&mut self, adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress> {
        if self.active.is_none()
            && !adapter.config_pending()
            && !adapter.native_rpc_pending()
            && let Some(mut deferred) = self.deferred_completion.take()
        {
            // W57-P2-3: wait on admission release before reopening a SQLite
            // claim; while another chat's turn runs, back off instead.
            if self.admission.admits() {
                self.start_with_timing(
                    deferred.owner,
                    deferred.turn,
                    adapter,
                    ClaimTiming::TurnCompleted,
                );
            } else {
                deferred.poll_after = (deferred.poll_after * 2).min(DEFERRED_TITLE_POLL_CAP);
                self.deferred_completion = Some(deferred);
            }
        }
        let active = self.active.as_mut()?;
        let prior_result = adapter.take_title_result();
        if !active.cancelled
            && (Instant::now() >= active.deadline
                || !valid_title_attempt(&self.database, &active.attempt).unwrap_or(false))
        {
            active.cancelled = true;
            adapter.cancel_title();
        }
        if !active.cancelled
            && active.preempt_on_foreground
            && active.foreground != self.admission.generation()
        {
            active.cancelled = true;
            active.retry = !failed_result(self.capability, &prior_result);
            adapter.cancel_title();
        }
        let egress = adapter.poll_title();
        let result = prior_result.or_else(|| adapter.take_title_result());
        let had_result = result.is_some();
        if failed_result(self.capability, &result) {
            active.retry = false;
        }
        if let Some(Some(title)) = result
            && !active.cancelled
            && Instant::now() < active.deadline
            && let Some(revision) = (if self.capability == TitleCapability::ReadExisting {
                apply_existing_title(&self.database, &active.attempt, &title)
            } else {
                apply_title_attempt(&self.database, &active.attempt, &title)
            })
            .ok()
            .flatten()
        {
            let _ = self
                .publisher
                .publish_committed(sage_acp_core::ProjectionChangedV1 {
                    project_id: active.attempt.owner.project_id.clone(),
                    chat_id: active.attempt.owner.chat_id.clone(),
                    session_id: active.attempt.owner.session_id.clone(),
                    projection_revision: revision,
                    child_projection_epoch: 0,
                });
        }
        let mut followup = None;
        if !adapter.title_pending() {
            if !active.cancelled
                && !had_result
                && self.capability == TitleCapability::ReadExisting
                && !active.attempt.requires_completed()
            {
                active.retry = true;
            }
            if active.retry
                && !adapter.title_requires_teardown()
                && preempt_title_attempt(&self.database, &active.attempt).unwrap_or(false)
            {
                self.considered = false;
                let next_turn = next_title_completion(&self.database, &active.attempt)
                    .ok()
                    .flatten();
                followup = next_turn.map(|turn| (active.attempt.owner.clone(), turn));
            }
            self.active = None;
        }
        if let Some((owner, turn)) = followup {
            self.start_with_timing(owner, turn, adapter, ClaimTiming::TurnCompleted);
        }
        egress
    }
}
