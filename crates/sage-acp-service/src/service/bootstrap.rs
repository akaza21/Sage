use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use crate::{
    runtime::{
        BoundedThread, JournalError, JournalHandle, JournalLane, ProjectionNotifier,
        ProjectionPublisher, SessionCoordinator,
    },
    store::{DatabaseAcpStore, StoreError, StoreMutation, StoreMutationResult},
};
use sage_acp_protocol::{contract::SageProjectId, scheduler::Scheduler};
use sage_db::database::Database;

use super::{AcpService, CodexAuthManager, CodexDiscoveryManager, ServiceConfiguration};

impl AcpService {
    pub fn set_title_settings(&self, settings: super::chat_title::TitleSettings) {
        *self
            .title_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(settings);
    }

    pub(super) fn title_settings(&self) -> Option<super::chat_title::TitleSettings> {
        self.title_settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(super) fn build(
        database: Database,
        publisher: Arc<dyn ProjectionPublisher>,
        notifier: Option<Arc<ProjectionNotifier>>,
        configuration: ServiceConfiguration,
    ) -> Result<Self, StoreError> {
        let store = DatabaseAcpStore::new(database.clone());
        let (journal, runner) = JournalHandle::new(store);
        let journal = journal.with_workspace_tracking(database.clone());
        let mut journal_thread =
            BoundedThread::spawn("sage-acp-journal", move || runner.run_blocking())
                .map_err(|_| StoreError::Corrupt("journal thread start"))?;
        let recovery = journal
            .enqueue_one(
                JournalLane::Control,
                StoreMutation::RecoverAfterRestart {
                    now_millis: sage_core::time::now_millis(),
                },
                u64::try_from(sage_core::time::now_millis())
                    .unwrap_or_default()
                    .saturating_add(30_000),
            )
            .and_then(|ticket| ticket.blocking_committed())
            .map_err(journal_store_error);
        if !matches!(
            recovery.as_ref().map(|commit| commit.results.as_slice()),
            Ok([StoreMutationResult::Recovery(_)])
        ) {
            journal.shutdown();
            let _ = journal_thread.wait(Duration::from_millis(
                sage_core::limits::LIMITS.deadlines_ms.explicit_close,
            ));
            return Err(recovery
                .err()
                .unwrap_or(StoreError::Corrupt("recovery journal result")));
        }
        {
            let mut connection = database
                .write_connection()
                .map_err(|_| StoreError::Corrupt("browser recovery storage"))?;
            crate::store::browser_operations::recover_started(
                &mut connection,
                sage_core::time::now_millis(),
            )?;
        }
        let session_starts =
            SessionCoordinator::new(journal.clone(), Scheduler::new(), Arc::clone(&publisher));
        let lanes = (0..super::LIVE_RUNTIME_LANES)
            .map(|_| super::live_lanes::LiveLane::new(&journal, &publisher))
            .collect();
        if let Some(notifier) = &notifier
            && let Ok(Some(project_id)) =
                super::project_roots::active_project_id(&database.read_connection())
            && let Ok(project_id) = SageProjectId::parse(project_id)
        {
            notifier.set_active_project(project_id);
        }
        let codex_gate = super::codex_operation::CodexOperationGate::new();
        let codex_discovery = CodexDiscoveryManager::with_gate(
            configuration.registry.codex_admission().clone(),
            Arc::clone(&codex_gate),
        );
        let codex_auth = CodexAuthManager::new(
            configuration.registry.codex_admission().clone(),
            Arc::clone(&codex_gate),
        );
        let service = Self {
            file_stages: Arc::new(std::sync::Mutex::new(Default::default())),
            file_stage_reader: Arc::new(tokio::sync::Mutex::new(())),
            browser_permissions: std::sync::Mutex::new(std::collections::HashMap::new()),
            browser_attachments: crate::browser::attachment::BrowserAttachments::default(),
            host: std::sync::OnceLock::new(),
            agents_mcp: AtomicBool::new(false),
            browser_enabled: AtomicBool::new(false),
            database,
            journal,
            journal_thread: std::sync::Mutex::new(Some(journal_thread)),
            session_starts,
            lanes,
            idle_release: Default::default(),
            publisher,
            notifier,
            page_reads: super::PageReadAdmission::default(),
            registry: configuration.registry,
            title_admission: Arc::default(),
            title_settings: std::sync::Mutex::new(None),
            codex_gate,
            codex_discovery,
            codex_auth,
            codex_shared_hosts: Arc::default(),
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            codex_runtime_identity: Arc::new(super::CodexRuntimeIdentityLedger::new()),
            #[cfg(test)]
            codex_runtime_release_fail_once: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            lane_busy_refusals: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            control_running_refusals: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            yield_lane_on_busy: Default::default(),
            #[cfg(test)]
            codex_runtime_release_fail_always: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(windows, feature = "fixture"))]
            characterization: configuration.characterization,
            #[cfg(all(test, windows))]
            last_shutdown_stage: std::sync::Mutex::new("none"),
            #[cfg(all(test, windows))]
            last_cancel_stage: std::sync::Mutex::new("none"),
            #[cfg(test)]
            runtime_port_finish_park_failure: std::sync::Mutex::new(false),
        };
        let recorder = service.session_config_recorder();
        let snapshot = service.session_config_snapshot_recorder();
        for lane in service.lanes() {
            lane.runtime.config.set_recorder(recorder.clone());
            lane.runtime.config.set_snapshot_recorder(snapshot.clone());
        }
        Ok(service)
    }
}

fn journal_store_error(error: JournalError) -> StoreError {
    match error {
        JournalError::Store(error) => error,
        JournalError::Capacity { .. } => StoreError::Capacity {
            resource: "recovery queue",
            limit: sage_core::limits::LIMITS
                .queues
                .journal_control_batches_inside_total,
        },
        JournalError::Deadline => StoreError::Corrupt("recovery journal deadline"),
        JournalError::BatchLimit | JournalError::Closed | JournalError::SequenceExhausted => {
            StoreError::Corrupt("recovery journal")
        }
    }
}
