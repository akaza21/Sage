//! Auxiliary work runs on the existing connection's event loop, never inside
//! a turn, journal or session-control lock and never on a waiting queue.
use sage_db::database::Database;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::acp::service::registry::TitleCapability;
use crate::acp::{
    bindings::adapter::{AdapterEgress, HarnessAdapter},
    runtime::{ProjectionPublisher, PumpIntent},
    store::title_attempt::{self, TitleAttempt, TitleClaim},
};

pub(crate) use crate::acp::core::title_admission::{ForegroundLease, TitleAdmission};
use crate::acp::core::{runtime::TitleLane, title_admission::Lease};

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
            TitleCapability::ReadExisting => crate::chat_lifecycle::harness_title(raw).is_none(),
            _ => crate::chat_lifecycle::generated_title(raw).is_none(),
        },
        Some(None) => true,
        None => false,
    }
}

pub(crate) struct TitleScheduler {
    database: Database,
    publisher: Arc<dyn ProjectionPublisher>,
    capability: TitleCapability,
    admission: Arc<TitleAdmission>,
    settings: Option<crate::settings_store::SettingsStore>,
    binding_id: String,
    active: Option<Active>,
    considered: bool,
}

impl TitleScheduler {
    pub(crate) fn new(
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
            considered: false,
        }
    }

    pub(crate) fn with_preferences(
        mut self,
        settings: Option<crate::settings_store::SettingsStore>,
        binding_id: String,
    ) -> Self {
        self.settings = settings;
        self.binding_id = binding_id;
        self
    }

    fn trigger(
        &mut self,
        intent: &PumpIntent,
        adapter: &mut dyn HarnessAdapter,
        timing: title_attempt::ClaimTiming,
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
        timing: title_attempt::ClaimTiming,
    ) {
        let preferences = self
            .settings
            .as_ref()
            .and_then(|store| store.title_preferences().ok())
            .unwrap_or_default();
        if !preferences.enabled {
            self.considered = true;
            return;
        }
        let parallel = timing == title_attempt::ClaimTiming::TurnStarted;
        let admission = if adapter.config_pending() || adapter.native_rpc_pending() {
            None
        } else if parallel {
            self.admission.acquire_parallel()
        } else {
            self.admission.acquire()
        };
        let Ok(mut connection) = self.database.write_connection() else {
            self.considered = true;
            return;
        };
        let claim = if parallel {
            title_attempt::claim_started(&mut connection, owner, turn_id, admission.is_some())
        } else {
            title_attempt::claim(&mut connection, owner, turn_id, admission.is_some())
        };
        let attempt = match claim {
            Ok(TitleClaim::Started(attempt)) => attempt,
            Ok(TitleClaim::Stopped) => {
                self.considered = true;
                return;
            }
            Ok(TitleClaim::Pending) => return,
            Err(error) => {
                tracing::info!(?error, "Auxiliary chat title claim failed");
                self.considered = true;
                return;
            }
        };
        self.considered = true;
        drop(connection);
        tracing::info!(parallel, "Auxiliary chat title attempt claimed");
        let Some((lease, foreground)) = admission else {
            return;
        };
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
        let deadline = Instant::now() + Duration::from_secs(15);
        if let Err(error) = adapter.start_title(&attempt.input) {
            tracing::info!(?error, "Auxiliary chat title unavailable");
            if !preempt_on_foreground
                && let Ok(mut connection) = self.database.write_connection()
                && title_attempt::preempt(&mut connection, &attempt).unwrap_or(false)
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
        self.trigger(intent, adapter, title_attempt::ClaimTiming::TurnStarted);
    }

    fn completed(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter) {
        self.trigger(intent, adapter, title_attempt::ClaimTiming::TurnCompleted);
    }

    fn pending(&self) -> bool {
        self.active.is_some()
    }

    fn cancel(&mut self, adapter: &mut dyn HarnessAdapter) {
        if let Some(active) = &mut self.active {
            if !active.cancelled {
                tracing::info!("Auxiliary chat title preempted by foreground work");
                // Deadline/invalidated claims are terminal even if foreground
                // work arrives before the next scheduler poll.
                active.retry = Instant::now() < active.deadline
                    && title_attempt::valid(&self.database.connection(), &active.attempt)
                        .unwrap_or(false)
                    && !failed_result(self.capability, &adapter.take_title_result());
            }
            active.cancelled = true;
            adapter.cancel_title();
        }
    }

    fn poll(&mut self, adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress> {
        let active = self.active.as_mut()?;
        // Observe a real failure before deciding whether foreground preemption
        // is retryable. Adapters may complete asynchronously between polls.
        let prior_result = adapter.take_title_result();
        if !active.cancelled
            && (Instant::now() >= active.deadline
                || !title_attempt::valid(&self.database.connection(), &active.attempt)
                    .unwrap_or(false))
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
            && let Ok(mut connection) = self.database.write_connection()
            && let Ok(Some(revision)) = match self.capability {
                TitleCapability::ReadExisting => {
                    title_attempt::apply_existing(&mut connection, &active.attempt, &title)
                }
                _ => title_attempt::apply(&mut connection, &active.attempt, &title),
            }
        {
            let _ = self
                .publisher
                .publish_committed(crate::acp::ipc::ProjectionChangedV1 {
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
                && let Ok(mut connection) = self.database.write_connection()
                && title_attempt::preempt(&mut connection, &active.attempt).unwrap_or(false)
            {
                self.considered = false;
                followup = title_attempt::next_completion(&connection, &active.attempt)
                    .ok()
                    .flatten()
                    .map(|turn| (active.attempt.owner.clone(), turn));
            }
            self.active = None;
        }
        if let Some((owner, turn)) = followup {
            self.start_with_timing(
                owner,
                turn,
                adapter,
                title_attempt::ClaimTiming::TurnCompleted,
            );
        }
        egress
    }
}

#[cfg(all(test, feature = "acp-fixture"))]
pub(crate) mod tests;
