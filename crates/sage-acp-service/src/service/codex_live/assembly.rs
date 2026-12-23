use std::{
    sync::{Arc, atomic::AtomicU64},
    time::Instant,
};

use crate::service::{CodexSessionError, live_lanes::Lane};
use sage_acp_core::NativeResourceMapper;
use sage_acp_runtime::{
    ActivationProcessDriver, ActivationPump, CoordinatorActivationJournal, DriverClock,
    DriverMailbox, FirstTurnWorkerContext, LiveRunnerHandle, LiveRuntimeEngine, ProcessLivePort,
    RuntimeHost, SendCoordinator, SystemDriverClock,
};
use sage_acp_store::{ActivateSessionCommand, ActivationAbortCategory};

use super::{
    helpers::{LAUNCH_ALLOWANCE, map_slot_error, observe_runner, recovery_required},
    shared::AcquiredCodexPipes,
    types::{ActivationAbortIntent, DatabaseAuthority, PendingCodexRecovery},
};

impl Lane<'_> {
    pub(crate) async fn activate_session_with_full_access(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
        deadlines: (Instant, Instant),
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
        let abort = ActivationAbortIntent::from_prepared(&prepared);
        let resources = NativeResourceMapper::new(roots).map_err(|_| CodexSessionError::Intent)?;
        let (operation_deadline, cleanup_deadline) = deadlines;
        self.reclaim_zero_process_capacity(cleanup_deadline)
            .map_err(|_| recovery_required("earlier runtime was not reclaimed"))?;
        self.park_idle_runtime_for_replacement(cleanup_deadline)?;
        self.runtime
            .reserve_start(prepared.owner.clone())
            .map_err(map_slot_error)?;
        self.runtime
            .set_launched_full_access(prepared.launched_full_access);
        if matches!(
            prepared.intent.mode,
            sage_acp_core::ActivationMode::New { .. }
        ) {
            self.runtime.config.mark_new_session(&prepared.owner);
            prepared
                .runtime
                .bind_launch_choices(&self.launch_choices(&prepared.owner.session_id));
        }
        prepared.runtime.bind_activation(&prepared.intent.mode);
        let mut spec = match prepared.runtime.launch_spec() {
            Ok(spec) => spec,
            Err(error) => {
                let _ = self.runtime.abandon_start(&prepared.owner);
                return Err(CodexSessionError::from_launch_preparation(error));
            }
        };
        if binding_id == sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID
            && let Some(config_dir) = self.binding_registry().config_dir("claude-code")
        {
            let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = spec
                .environment
                .as_slice()
                .iter()
                .filter(|(key, _)| key != "CLAUDE_CONFIG_DIR")
                .cloned()
                .collect();
            env.push((
                std::ffi::OsString::from("CLAUDE_CONFIG_DIR"),
                std::ffi::OsString::from(config_dir),
            ));
            spec.environment = match sage_acp_core::BoundedEnvironment::new(env) {
                Ok(environment) => environment,
                Err(_) => {
                    let _ = self.runtime.abandon_start(&prepared.owner);
                    return Err(CodexSessionError::from_launch_preparation(
                        sage_acp_core::AdapterRuntimeError::LaunchUnavailable,
                    ));
                }
            };
        }
        spec.absolute_cleanup_deadline = Some(cleanup_deadline + LAUNCH_ALLOWANCE);
        prepared.runtime.capture_title_environment(&spec);
        let AcquiredCodexPipes {
            session_lease,
            mut stdin,
            stdout,
            control,
            active,
            operation_deadline,
            cleanup_deadline,
        } = self
            .acquire_codex_pipes(
                &abort,
                command,
                &spec,
                (operation_deadline, cleanup_deadline),
            )
            .await?;
        let mailbox = match DriverMailbox::new() {
            Ok(mailbox) => Arc::new(mailbox),
            Err(_) => {
                return self
                    .abort_pre_runner(
                        &abort,
                        session_lease,
                        &mut stdin,
                        &control,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        super::super::CodexLaunchSetupError::Mailbox,
                        Some(active),
                    )
                    .await;
            }
        };
        prepared
            .runtime
            .attach_commands(abort.owner.clone(), Arc::clone(&self.runtime.commands));
        prepared
            .runtime
            .attach_mcp(abort.owner.clone(), Arc::clone(&self.runtime.mcp));
        prepared
            .runtime
            .attach_config(abort.owner.clone(), Arc::clone(&self.runtime.config));
        prepared
            .runtime
            .attach_goal(abort.owner.clone(), Arc::clone(&self.runtime.goal));
        prepared
            .runtime
            .attach_usage(abort.owner.clone(), Arc::clone(&self.runtime.usage));
        prepared
            .runtime
            .observe_usage(crate::service::usage::quota_observer(
                self.database.clone(),
                binding_id.clone(),
                std::sync::Arc::clone(&self.quota_changed),
            ));
        prepared.runtime.attach_catalog_capabilities(
            super::super::catalog_capabilities::CatalogCapabilities::new(
                abort.owner.clone(),
                (
                    prepared.intent.curated_ceiling.clone(),
                    prepared.intent.sage_policy.clone(),
                ),
                self.database.clone(),
                Arc::clone(&self.publisher),
            ),
        );
        let titles = sage_acp_runtime::chat_title::TitleScheduler::new(
            self.database.clone(),
            Arc::clone(&self.publisher),
            title_capability,
            Arc::clone(&self.title_admission),
        )
        .with_preferences(self.title_settings(), binding_id);
        prepared.runtime.attach_titles(titles);
        let pump = match ActivationPump::new_retained(
            prepared.runtime,
            CoordinatorActivationJournal::new(session_lease),
            resources,
            prepared.intent,
        ) {
            Ok(pump) => pump,
            Err(error) => {
                let (_, journal, _, _) = *error;
                let session_lease = journal
                    .into_pending_lease()
                    .map_err(|_| recovery_required("pump assembly kept the lease"))?;
                return self
                    .abort_pre_runner(
                        &abort,
                        session_lease,
                        &mut stdin,
                        &control,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        super::super::CodexLaunchSetupError::PumpAssembly,
                        Some(active),
                    )
                    .await;
            }
        };
        let clock = Arc::new(SystemDriverClock) as Arc<dyn DriverClock>;
        let activation = match ActivationProcessDriver::new_retained(
            pump,
            stdin,
            control.clone(),
            abort.owner.clone(),
            Arc::clone(&clock),
        ) {
            Ok(activation) => activation,
            Err(failure) => {
                let (mut pump, mut stdin, control, _, _, _) = *failure;
                pump.force_teardown();
                let teardown = match pump.try_into_teardown_parts() {
                    Ok(teardown) => teardown,
                    Err(_) => {
                        return Err(recovery_required("driver assembly kept its parts"));
                    }
                };
                let (_, journal, _) = teardown.into_parts();
                let session_lease = journal
                    .into_teardown_lease()
                    .map_err(|_| recovery_required("driver assembly kept the lease"))?;
                return self
                    .abort_pre_runner(
                        &abort,
                        session_lease,
                        &mut stdin,
                        &control,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        super::super::CodexLaunchSetupError::DriverAssembly,
                        Some(active),
                    )
                    .await;
            }
        };
        let runner = LiveRunnerHandle::new(Arc::clone(&mailbox), control);
        #[cfg(test)]
        let finish_park_failure = {
            let mut failure = self
                .runtime_port_finish_park_failure
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *failure)
        };
        #[cfg(test)]
        let port = if finish_park_failure {
            let mut port = ProcessLivePort::new_managed(abort.owner.clone(), Arc::clone(&runner));
            port.set_finish_park_failure();
            port
        } else {
            ProcessLivePort::new_managed(abort.owner.clone(), Arc::clone(&runner))
        };
        #[cfg(not(test))]
        let port = ProcessLivePort::new_managed(abort.owner.clone(), Arc::clone(&runner));
        let host = match RuntimeHost::start_with_shutdown_recovery(
            LiveRuntimeEngine::new(port),
            Arc::clone(&runner),
        ) {
            Ok(host) => Arc::new(host),
            Err(_) => {
                return self
                    .abort_driver_before_runner(
                        &abort,
                        activation,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        super::super::CodexLaunchSetupError::HostAssembly,
                        None,
                        Some(active),
                    )
                    .await;
            }
        };
        if host.activate(abort.owner.clone()).is_err() {
            return self
                .abort_driver_before_runner(
                    &abort,
                    activation,
                    cleanup_deadline,
                    ActivationAbortCategory::AssemblyFailure,
                    super::super::CodexLaunchSetupError::HostActivation,
                    Some((Arc::clone(&host), false)),
                    Some(active),
                )
                .await;
        }
        if self
            .runtime
            .finish_start(&abort.owner, Arc::clone(&host))
            .is_err()
        {
            return self
                .abort_driver_before_runner(
                    &abort,
                    activation,
                    cleanup_deadline,
                    ActivationAbortCategory::AssemblyFailure,
                    super::super::CodexLaunchSetupError::RuntimeSlot,
                    Some((Arc::clone(&host), false)),
                    Some(active),
                )
                .await;
        }
        let context = FirstTurnWorkerContext {
            owner: abort.owner.clone(),
            coordinator: SendCoordinator::new(
                Arc::new(DatabaseAuthority(
                    self.database.clone(),
                    self.runtime.harness_access.get(),
                )),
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
        let active = Arc::new(std::sync::Mutex::new(Some(active)));
        if let Err(failure) = runner.start_activation(
            activation,
            context,
            stdout,
            Arc::downgrade(&host),
            operation_deadline,
            cleanup_deadline,
        ) {
            let active = active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            return self
                .recover_runner_start(&abort, failure, host, runner, active)
                .await;
        }
        observe_runner(
            &self.runtime,
            &abort.owner,
            &runner,
            &self.codex_recovery,
            Arc::clone(&active),
            Arc::clone(&self.file_stages),
            self.app_host().cloned(),
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            Arc::clone(&self.codex_runtime_identity),
        );
        if self.runtime.publish_start(&abort.owner).is_err() {
            let _ = self.runtime.mark_recovery(&abort.owner);
            self.retain_codex_recovery(PendingCodexRecovery::Runner {
                owner: abort.owner.clone(),
                runner,
            });
            return Err(recovery_required("started runtime was not published"));
        }
        #[cfg(any(debug_assertions, feature = "diagnostics"))]
        if let Some(tree_control) = runner.control() {
            let _ = self.codex_runtime_identity.publish(
                &abort.owner,
                super::super::runtime_identity::AdmittedEntrypointInput {
                    path: &spec.artifact.canonical_absolute_path,
                    sha256: spec.artifact.sha256,
                    bytes: spec.artifact.byte_len,
                    kind: spec.artifact.entrypoint_kind,
                    version: &prepared.harness_version,
                    binding_digest: &abort.binding_digest,
                },
                &tree_control,
            );
        }
        #[cfg(windows)]
        if let Some(guard) = prepared.browser_mcp_guard.as_mut() {
            guard.commit();
        }
        if let Some(guard) = prepared.agents_mcp_guard.as_mut() {
            if let Some(handle) = guard.take_stop_handle() {
                self.runtime.install_agents_listener(handle);
            } else {
                guard.commit();
            }
        }
        if let Some(guard) = prepared.artifacts_mcp_guard.as_mut() {
            guard.commit();
        }
        Ok(())
    }
}
