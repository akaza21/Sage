//! Auxiliary work runs on the existing connection's event loop, never inside
//! a turn, journal or session-control lock and never on a waiting queue.
use sage_db::database::Database;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::acp::{
    bindings::{
        adapter::{AdapterEgress, HarnessAdapter},
        registry::TitleCapability,
    },
    runtime::{ProjectionPublisher, PumpIntent},
    store::title_attempt::{self, TitleAttempt, TitleClaim},
};

mod admission;
use admission::Lease;
pub(crate) use admission::{ForegroundLease, TitleAdmission};

struct Active {
    attempt: Box<TitleAttempt>,
    deadline: Instant,
    foreground: u64,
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
    pub(crate) fn foreground_turn(&self) -> ForegroundLease {
        self.admission.turn()
    }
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

    pub(crate) fn completed(&mut self, intent: &PumpIntent, adapter: &mut dyn HarnessAdapter) {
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
        self.start(owner, intent.active_turn.turn_id.clone(), adapter);
    }

    fn start(
        &mut self,
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
        completed_turn: sage_acp_protocol::contract::SageTurnId,
        adapter: &mut dyn HarnessAdapter,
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
        let admission = if adapter.config_pending() || adapter.native_rpc_pending() {
            None
        } else {
            self.admission.acquire()
        };
        let Ok(mut connection) = self.database.write_connection() else {
            self.considered = true;
            return;
        };
        let attempt =
            match title_attempt::claim(&mut connection, owner, completed_turn, admission.is_some())
            {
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
        tracing::info!("Auxiliary chat title attempt claimed");
        let Some((lease, foreground)) = admission else {
            return;
        };
        adapter.set_title_model_override(
            preferences
                .model_for_binding(&self.binding_id)
                .map(str::to_owned),
        );
        self.launch(attempt, lease, foreground, adapter);
    }

    fn launch(
        &mut self,
        mut attempt: Box<TitleAttempt>,
        lease: Lease,
        foreground: u64,
        adapter: &mut dyn HarnessAdapter,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        if let Err(error) = adapter.start_title(&attempt.input) {
            tracing::info!(?error, "Auxiliary chat title unavailable");
            return;
        }
        attempt.input = String::new();
        self.active = Some(Active {
            attempt,
            deadline,
            foreground,
            _lease: lease,
            cancelled: false,
            retry: false,
        });
    }

    pub(crate) fn pending(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn cancel(&mut self, adapter: &mut dyn HarnessAdapter) {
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

    pub(crate) fn poll(&mut self, adapter: &mut dyn HarnessAdapter) -> Option<AdapterEgress> {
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
        if !active.cancelled && active.foreground != self.admission.generation() {
            active.cancelled = true;
            active.retry = !failed_result(self.capability, &prior_result);
            adapter.cancel_title();
        }
        let egress = adapter.poll_title();
        let result = prior_result.or_else(|| adapter.take_title_result());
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
            self.start(owner, turn, adapter);
        }
        egress
    }
}

#[cfg(all(test, feature = "acp-fixture"))]
pub(crate) mod tests;
