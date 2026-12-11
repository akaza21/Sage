use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ipc::{CodexDiscoveryResponse, GetCodexDiscoveryRequest};
use sage_binding_codex::{
    AdmittedCodexBinding, AdmittedDiscovery, CodexBindingRegistration, CodexDiscoveryDeadline,
    CodexDiscoveryRunError, CodexProjectRootAuthority, discover_admitted,
};

use super::codex_boundary::{CodexDiscoveryWindow, CodexRunError};

use super::codex_operation::{ActiveCodexOperation, CodexOperationGate, PreparedCodexOperation};

mod cache;
mod probe;
use cache::{
    CacheKey, CacheScope, DiscoveryCache, launchable_models, response_from, validate_scope,
};
mod flight;
use flight::{DiscoveryFlight, DiscoveryFlightKey};

pub struct PreparedCodexDiscovery {
    request: GetCodexDiscoveryRequest,
    project_root: Option<CodexProjectRootAuthority>,
    operation: Option<PreparedCodexOperation>,
    deadline: CodexDiscoveryDeadline,
    invalidation_epoch: u64,
    catalog_generation: u64,
    flight: Arc<DiscoveryFlight>,
    owns_flight: bool,
    completed: bool,
}

impl Drop for PreparedCodexDiscovery {
    fn drop(&mut self) {
        if self.owns_flight && !self.completed {
            self.flight.complete(Err(CodexDiscoveryRunError::Cleanup));
        }
    }
}

pub struct CodexDiscoveryManager {
    registration: CodexBindingRegistration,
    gate: Arc<CodexOperationGate>,
    cache: DiscoveryCache,
    flight: Mutex<Option<Arc<DiscoveryFlight>>>,
}

impl CodexDiscoveryManager {
    pub(super) fn with_gate(
        registration: CodexBindingRegistration,
        gate: Arc<CodexOperationGate>,
    ) -> Arc<Self> {
        Arc::new(Self {
            registration,
            gate,
            cache: DiscoveryCache::new(),
            flight: Mutex::new(None),
        })
    }

    pub fn prepare(
        &self,
        request: GetCodexDiscoveryRequest,
        project_root: CodexProjectRootAuthority,
        deadline: CodexDiscoveryWindow,
    ) -> Result<PreparedCodexDiscovery, CodexRunError> {
        self.prepare_binding(request, project_root, deadline.binding())
            .map_err(CodexRunError::from)
    }

    fn prepare_binding(
        &self,
        request: GetCodexDiscoveryRequest,
        project_root: CodexProjectRootAuthority,
        deadline: CodexDiscoveryDeadline,
    ) -> Result<PreparedCodexDiscovery, CodexDiscoveryRunError> {
        deadline.ensure_operation()?;
        validate_scope(&request, &project_root)?;
        let invalidation_epoch = self.gate.current_epoch();
        let catalog_generation = self.registration.model_catalog().generation();
        let key = DiscoveryFlightKey {
            refresh: request.refresh,
            project_id: request.project_id.clone(),
            root_id: project_root.root_id().clone(),
            root_identity: project_root.identity_bytes(),
            binding_id: request.binding_id.clone(),
        };
        let mut flight = self
            .flight
            .lock()
            .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
        if let Some(existing) = flight
            .as_ref()
            .filter(|existing| existing.matches_active(&key))
        {
            return Ok(PreparedCodexDiscovery {
                request,
                project_root: Some(project_root),
                operation: None,
                deadline,
                invalidation_epoch,
                catalog_generation,
                flight: Arc::clone(existing),
                owns_flight: false,
                completed: false,
            });
        }
        let operation = self.gate.prepare()?;
        let active_flight = DiscoveryFlight::new(key);
        *flight = Some(Arc::clone(&active_flight));
        Ok(PreparedCodexDiscovery {
            request,
            project_root: Some(project_root),
            operation: Some(operation),
            deadline,
            invalidation_epoch,
            catalog_generation,
            flight: active_flight,
            owns_flight: true,
            completed: false,
        })
    }

    pub fn discover(
        &self,
        prepared: PreparedCodexDiscovery,
    ) -> Result<CodexDiscoveryResponse, CodexRunError> {
        self.discover_with(prepared, |binding, root, epoch, deadline, active| {
            discover_admitted(binding, root, epoch, deadline, |control| {
                active.register_control(control)
            })
        })
        .map_err(CodexRunError::from)
    }

    fn discover_with(
        &self,
        mut prepared: PreparedCodexDiscovery,
        probe: impl FnOnce(
            Arc<AdmittedCodexBinding>,
            CodexProjectRootAuthority,
            sage_acp_protocol::contract::RuntimeEpoch,
            CodexDiscoveryDeadline,
            &ActiveCodexOperation,
        ) -> Result<AdmittedDiscovery, CodexDiscoveryRunError>,
    ) -> Result<CodexDiscoveryResponse, CodexDiscoveryRunError> {
        if !prepared.owns_flight {
            let joined = prepared
                .flight
                .wait_until(prepared.deadline.cleanup_end())?;
            return self.revalidate_joined(&prepared, &joined);
        }
        let flight = Arc::clone(&prepared.flight);
        let result = self.discover_owned(&mut prepared, probe);
        flight.complete(result.clone());
        prepared.completed = true;
        self.clear_flight(&flight);
        result
    }

    fn discover_owned(
        &self,
        prepared: &mut PreparedCodexDiscovery,
        probe: impl FnOnce(
            Arc<AdmittedCodexBinding>,
            CodexProjectRootAuthority,
            sage_acp_protocol::contract::RuntimeEpoch,
            CodexDiscoveryDeadline,
            &ActiveCodexOperation,
        ) -> Result<AdmittedDiscovery, CodexDiscoveryRunError>,
    ) -> Result<CodexDiscoveryResponse, CodexDiscoveryRunError> {
        let operation = prepared
            .operation
            .as_ref()
            .ok_or(CodexDiscoveryRunError::Cleanup)?;
        self.gate.validate_admission(operation)?;
        let (binding, scope) = self.resolve_scope(prepared)?;
        if !prepared.request.refresh
            && let Some(response) = self.cache.response_for(&scope)?
        {
            self.gate.validate_admission(operation)?;
            return Ok(response);
        }
        let active = self.gate.begin(operation)?;
        let result = self.probe_admitted(prepared, &active, binding, scope, probe);
        let settlement = if result == Err(CodexDiscoveryRunError::Cleanup) {
            Err(CodexDiscoveryRunError::Cleanup)
        } else {
            Ok(())
        };
        active.settle(settlement);
        result
    }

    fn revalidate_joined(
        &self,
        prepared: &PreparedCodexDiscovery,
        joined: &CodexDiscoveryResponse,
    ) -> Result<CodexDiscoveryResponse, CodexDiscoveryRunError> {
        prepared.deadline.ensure_total()?;
        self.gate.validate_epoch(prepared.invalidation_epoch)?;
        let (_, scope) = self.scope_for(prepared)?;
        let response = self
            .cache
            .response_for(&scope)?
            .filter(|cached| {
                cached.binding_id == joined.binding_id
                    && cached.runtime_epoch == joined.runtime_epoch
            })
            .ok_or(CodexDiscoveryRunError::Drift)?;
        prepared.deadline.ensure_total()?;
        self.gate.validate_epoch(prepared.invalidation_epoch)?;
        Ok(response)
    }

    fn resolve_scope(
        &self,
        prepared: &PreparedCodexDiscovery,
    ) -> Result<(Arc<AdmittedCodexBinding>, CacheScope), CodexDiscoveryRunError> {
        prepared.deadline.ensure_operation()?;
        self.scope_for(prepared)
    }

    fn scope_for(
        &self,
        prepared: &PreparedCodexDiscovery,
    ) -> Result<(Arc<AdmittedCodexBinding>, CacheScope), CodexDiscoveryRunError> {
        let binding = self.registration.refresh().map_err(|error| {
            self.cache.clear();
            match error {
                sage_binding_codex::CodexAdmissionUnavailable::Drift => {
                    CodexDiscoveryRunError::Drift
                }
                sage_binding_codex::CodexAdmissionUnavailable::Projection(_) => {
                    CodexDiscoveryRunError::CapabilityProjectionUnavailable
                }
                sage_binding_codex::CodexAdmissionUnavailable::IndependentAdmission => {
                    CodexDiscoveryRunError::BindingUnavailable
                }
            }
        })?;
        if prepared.request.binding_id.as_str() != binding.binding_id() {
            return Err(CodexDiscoveryRunError::InvalidScope);
        }
        let project_root = prepared
            .project_root
            .as_ref()
            .ok_or(CodexDiscoveryRunError::Cleanup)?;
        project_root.revalidate().map_err(|_| {
            self.cache.clear();
            CodexDiscoveryRunError::Drift
        })?;
        let binding_digest = binding.binding_digest();
        let scope = CacheScope {
            project_id: prepared.request.project_id.clone(),
            project_generation: prepared.request.project_generation,
            root_id: project_root.root_id().clone(),
            root_identity: project_root.identity_bytes(),
            binding_digest,
        };
        Ok((binding, scope))
    }

    pub fn invalidate(&self) {
        self.gate.invalidate();
        self.forget_snapshot();
    }

    pub fn cancellation(
        self: &Arc<Self>,
        prepared: &PreparedCodexDiscovery,
    ) -> impl FnOnce() + Send + 'static + use<> {
        let cancel = prepared
            .operation
            .as_ref()
            .map(|operation| self.gate.cancellation(operation));
        move || {
            if let Some(cancel) = cancel {
                cancel();
            }
        }
    }

    pub fn forget_snapshot(&self) {
        self.registration.model_catalog().forget();
        self.cache.clear();
    }

    pub(super) fn launch_model(
        &self,
        project_root: &CodexProjectRootAuthority,
        binding_id: &sage_acp_protocol::intent::BindingId,
        binding_digest: [u8; 32],
        model_id: Option<&sage_acp_protocol::intent::ModelId>,
    ) -> Option<sage_domain::harness::ModelOption> {
        project_root.revalidate().ok()?;
        self.cache
            .launch_model(project_root, binding_id, binding_digest, model_id)
    }

    pub(super) fn validate_session_model(
        &self,
        project_root: &CodexProjectRootAuthority,
        binding_id: &sage_acp_protocol::intent::BindingId,
        binding_digest: [u8; 32],
        model_id: Option<&sage_acp_protocol::intent::ModelId>,
    ) -> Result<(), CodexDiscoveryRunError> {
        project_root
            .revalidate()
            .map_err(|_| CodexDiscoveryRunError::Drift)?;
        self.cache
            .validate_session_model(project_root, binding_id, binding_digest, model_id)
    }

    pub fn project_switched_until(&self, deadline: Instant) -> Result<(), CodexDiscoveryRunError> {
        self.cache.clear();
        self.gate.invalidate_ephemeral_and_wait_until(deadline)
    }

    pub fn shutdown(&self, timeout: Duration) -> Result<(), CodexDiscoveryRunError> {
        self.cache.clear();
        self.gate.shutdown(timeout)
    }

    fn publish(
        &self,
        expected_invalidation_epoch: u64,
        catalog_generation: u64,
        key: CacheKey,
        response: CodexDiscoveryResponse,
    ) -> Result<(), CodexDiscoveryRunError> {
        let binding_digest = key.scope.binding_digest;
        let catalog = self.registration.model_catalog();
        self.cache.publish_if_current(
            key,
            response,
            || {
                self.gate.is_current(expected_invalidation_epoch)
                    && catalog.generation() == catalog_generation
            },
            |published| {
                if let Some(models) = launchable_models(published) {
                    catalog.refresh(catalog_generation, binding_digest, models);
                }
            },
        )
    }

    fn clear_flight(&self, completed: &Arc<DiscoveryFlight>) {
        let mut flight = self
            .flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if flight
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, completed))
        {
            *flight = None;
        }
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn seed_session_validation_for_test(
        &self,
        project_root: &CodexProjectRootAuthority,
        binding_digest: [u8; 32],
        model: Option<sage_acp_protocol::intent::ModelId>,
    ) {
        self.seed_session_validation_for_binding_for_test(
            project_root,
            binding_digest,
            sage_binding_codex::CODEX_BINDING_ID,
            model,
        );
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn seed_session_validation_for_binding_for_test(
        &self,
        project_root: &CodexProjectRootAuthority,
        binding_digest: [u8; 32],
        binding_id: &str,
        model: Option<sage_acp_protocol::intent::ModelId>,
    ) {
        self.cache
            .seed_session_validation(project_root, binding_digest, binding_id, model, &[]);
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn seed_session_catalog_for_test(
        &self,
        project_root: &CodexProjectRootAuthority,
        binding_digest: [u8; 32],
        model: sage_acp_protocol::intent::ModelId,
        effort_levels: &[&str],
    ) {
        self.cache.seed_session_validation(
            project_root,
            binding_digest,
            sage_binding_codex::CODEX_BINDING_ID,
            Some(model),
            effort_levels,
        );
    }
}
