use std::{
    sync::{Arc, atomic::AtomicU64},
    time::Instant,
};

use sage_acp_core::{ActivationMode, NativeResourceMapper};
use sage_acp_runtime::{
    ActivationPump, CoordinatorActivationJournal, DriverClock, DriverMailbox,
    FirstTurnWorkerContext, LiveRunnerHandle, ProcessLivePort, RuntimeHost, SendCoordinator,
    SystemDriverClock, chat_title::TitleScheduler,
};
use sage_acp_store::ActivateSessionCommand;
use sage_core::sync::lock;

use super::{
    helpers::{LAUNCH_ALLOWANCE, map_slot_error, recovery_required},
    shared::AcquiredCodexPipes,
    types::{
        ActivationAbortIntent, CodexActivationDriver, DatabaseAuthority, PendingCodexRecovery,
    },
};
use crate::service::{
    CodexLaunchSetupError, CodexSessionError,
    catalog_capabilities::CatalogCapabilities,
    live_lanes::Lane,
    registry::{AdmittedBindingRecord, BindingProjectRoot},
    usage::quota_observer,
};

impl Lane<'_> {
    pub(crate) async fn activate_session_with_full_access(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: BindingProjectRoot,
        (operation_deadline, cleanup_deadline): (Instant, Instant),
        full_access_override: Option<bool>,
    ) -> Result<(), CodexSessionError> {
        let title_capability = admitted.title_capability();
        let binding_id = admitted.binding_id().to_owned();
        let roots = project_root.configured_resource_roots();
        let (command, mut prepared) = self.prepare_session_activation_with_full_access(
            admitted,
            command,
            project_root,
            full_access_override,
        )?;
        let owner = prepared.owner.clone();
        let resources = NativeResourceMapper::new(roots).map_err(|_| CodexSessionError::Intent)?;
        self.reclaim_zero_process_capacity(cleanup_deadline)
            .map_err(|_| recovery_required("earlier runtime was not reclaimed"))?;
        if self.can_park_idle_runtime() {
            self.park_idle_runtime(cleanup_deadline)?;
        }
        let slot = &self.runtime;
        slot.reserve_start(owner.clone()).map_err(map_slot_error)?;
        slot.set_launched_full_access(prepared.launched_full_access);
        if matches!(prepared.intent.mode, ActivationMode::New { .. }) {
            slot.config.mark_new_session(&owner);
        }
        let runtime = &mut prepared.runtime;
        runtime.bind_launch_choices(&self.launch_choices(&owner.session_id));
        runtime.bind_activation(&prepared.intent.mode);
        let mut spec = runtime.launch_spec().map_err(|error| {
            let _ = slot.abandon_start(&owner);
            CodexSessionError::from_launch_preparation(error)
        })?;
        spec.absolute_cleanup_deadline = Some(cleanup_deadline + LAUNCH_ALLOWANCE);
        runtime.capture_title_environment(&spec);
        let abort = ActivationAbortIntent::from_prepared(&prepared);
        let deadlines = (operation_deadline, cleanup_deadline);
        let AcquiredCodexPipes {
            starting,
            session_lease,
            mut stdin,
            stdout,
            active,
            operation_deadline,
        } = self
            .acquire_codex_pipes(abort, command, &spec, deadlines)
            .await?;
        let Ok(mailbox) = DriverMailbox::new().map(Arc::new) else {
            let setup = CodexLaunchSetupError::Mailbox;
            return Err(self
                .abort_before_driver(&starting, session_lease, &mut stdin, setup)
                .await);
        };
        let runtime = &mut prepared.runtime;
        runtime.attach_commands(owner.clone(), Arc::clone(&slot.commands));
        runtime.attach_mcp(owner.clone(), Arc::clone(&slot.mcp));
        runtime.attach_config(owner.clone(), Arc::clone(&slot.config));
        runtime.attach_goal(owner.clone(), Arc::clone(&slot.goal));
        runtime.attach_usage(owner.clone(), Arc::clone(&slot.usage));
        runtime.observe_usage(quota_observer(
            self.database.clone(),
            binding_id.clone(),
            Arc::clone(&self.quota_changed),
        ));
        runtime.attach_catalog_capabilities(CatalogCapabilities::new(
            owner.clone(),
            (
                prepared.intent.curated_ceiling.clone(),
                prepared.intent.sage_policy.clone(),
            ),
            self.database.clone(),
            Arc::clone(&self.publisher),
        ));
        let titles = TitleScheduler::new(
            self.database.clone(),
            Arc::clone(&self.publisher),
            title_capability,
            Arc::clone(&self.title_admission),
        );
        runtime.attach_titles(titles.with_preferences(self.title_settings(), binding_id));
        let journal = CoordinatorActivationJournal::new(session_lease);
        let pump =
            ActivationPump::new_retained(prepared.runtime, journal, resources, prepared.intent);
        let pump = match pump {
            Ok(pump) => pump,
            Err(journal) => {
                let setup = CodexLaunchSetupError::PumpAssembly;
                let session_lease = journal
                    .into_pending_lease()
                    .map_err(|_| recovery_required("pump assembly kept the lease"))?;
                return Err(self
                    .abort_before_driver(&starting, session_lease, &mut stdin, setup)
                    .await);
            }
        };
        let clock = Arc::new(SystemDriverClock) as Arc<dyn DriverClock>;
        let activation = CodexActivationDriver::new_retained(
            pump,
            stdin,
            starting.control.clone(),
            owner.clone(),
            Arc::clone(&clock),
        );
        let activation = match activation {
            Ok(activation) => activation,
            Err(failure) => {
                let (mut pump, mut stdin, _) = *failure;
                let setup = CodexLaunchSetupError::DriverAssembly;
                pump.force_teardown();
                let Ok(stopped) = pump.try_into_stopped_parts() else {
                    return Err(recovery_required("driver assembly kept its parts"));
                };
                let session_lease = stopped
                    .journal
                    .into_teardown_lease()
                    .map_err(|_| recovery_required("driver assembly kept the lease"))?;
                return Err(self
                    .abort_before_driver(&starting, session_lease, &mut stdin, setup)
                    .await);
            }
        };
        let runner = LiveRunnerHandle::new(Arc::clone(&mailbox), starting.control.clone());
        let port = ProcessLivePort::new_managed(owner.clone(), Arc::clone(&runner));
        let Ok(host) = RuntimeHost::start_with_shutdown_recovery(port, Arc::clone(&runner)) else {
            let setup = CodexLaunchSetupError::HostAssembly;
            return Err(self.abort_driver(&starting, activation, setup, None).await);
        };
        let host = Arc::new(host);
        let refused = if host.activate(owner.clone()).is_err() {
            Some(CodexLaunchSetupError::HostActivation)
        } else {
            let claimed = slot.finish_start(&owner, Arc::clone(&host));
            claimed.err().map(|_| CodexLaunchSetupError::RuntimeSlot)
        };
        if let Some(setup) = refused {
            return Err(self
                .abort_driver(&starting, activation, setup, Some(host))
                .await);
        }
        let authority =
            DatabaseAuthority(self.database.clone(), lock(&self.harness_access).clone());
        let context = FirstTurnWorkerContext {
            owner: owner.clone(),
            coordinator: SendCoordinator::new(
                Arc::new(authority),
                self.journal.clone(),
                Arc::clone(&self.publisher),
            ),
            journal: self.journal.clone(),
            publisher: Arc::clone(&self.publisher),
            clock,
            mailbox,
            session_recovery: Some(self.sessions.clone()),
            zero_sequence: AtomicU64::new(0),
        };
        if let Err(failure) = runner.start_activation(
            activation,
            context,
            stdout,
            Arc::downgrade(&host),
            operation_deadline,
            starting.cleanup_deadline,
        ) {
            return Err(self
                .recover_runner_start(&starting, failure, host, runner)
                .await);
        }
        self.observe_runner(&owner, &runner, active);
        if slot.publish_start(&owner).is_err() {
            let recovery = PendingCodexRecovery::Runner(owner, runner);
            return Err(self.needs_recovery(recovery, "started runtime was not published"));
        }
        #[cfg(windows)]
        if let Some(guard) = prepared.browser_mcp_guard.as_mut() {
            guard.commit();
        }
        if let Some(guard) = prepared.agents_mcp_guard.as_mut()
            && let Some(stop) = guard.commit()
        {
            slot.install_agents_listener(stop);
        }
        if let Some(guard) = prepared.artifacts_mcp_guard.as_mut() {
            guard.commit();
        }
        Ok(())
    }
}
