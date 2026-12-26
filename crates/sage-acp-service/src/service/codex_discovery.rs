use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_acp_protocol::intent::ModelId;
use sage_binding_codex::{
    AdmittedCodexBinding, CodexBindingRegistration, CodexDiscoveryDeadline, CodexDiscoveryRunError,
    discover_admitted,
};
use sage_core::sync::lock;
use sage_domain::harness::ModelOption;
use sage_project::ProjectRootAuthority;

use super::CodexSessionError;
use super::codex_operation::{
    ActiveCodexOperation, CodexOperationGate, OperationClass, PreparedCodexOperation,
};
use crate::ipc::{CodexDiscoveryResponse, GetCodexDiscoveryRequest};

mod cache;
mod flight;
use cache::{CacheScope, DiscoveryCache, launchable_models, response_from};
use flight::DiscoveryFlight;

type Discovered = Result<CodexDiscoveryResponse, CodexDiscoveryRunError>;

struct Probe {
    request: GetCodexDiscoveryRequest,
    project_root: ProjectRootAuthority,
    deadline: CodexDiscoveryDeadline,
    invalidation_epoch: u64,
    catalog_generation: u64,
}

struct OwnedFlight(Arc<DiscoveryFlight>);

impl Drop for OwnedFlight {
    fn drop(&mut self) {
        self.0.complete(Err(CodexDiscoveryRunError::Cleanup));
    }
}

pub struct PreparedCodexDiscovery {
    probe: Probe,
    turn: Turn,
}

enum Turn {
    Owned(PreparedCodexOperation, OwnedFlight),
    Joined(Arc<DiscoveryFlight>),
}

impl PreparedCodexDiscovery {
    pub fn joins_another(&self) -> bool {
        matches!(self.turn, Turn::Joined(_))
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
            cache: DiscoveryCache::default(),
            flight: Mutex::new(None),
        })
    }

    pub fn prepare(
        &self,
        request: GetCodexDiscoveryRequest,
        project_root: ProjectRootAuthority,
        deadline: CodexDiscoveryDeadline,
    ) -> Result<PreparedCodexDiscovery, CodexDiscoveryRunError> {
        deadline.ensure_operation()?;
        let scope = CacheScope::of(&project_root);
        if scope.project_id != request.project_id
            || scope.project_generation != request.project_generation
        {
            return Err(CodexDiscoveryRunError::InvalidScope);
        }
        let probe = Probe {
            invalidation_epoch: self.gate.current_epoch(),
            catalog_generation: self.registration.model_catalog().generation(),
            deadline,
            project_root,
            request,
        };
        let wanted = DiscoveryFlight::new(
            probe.request.refresh,
            scope,
            probe.request.binding_id.clone(),
        );
        let mut flight = lock(&self.flight);
        let turn = match flight.as_ref().filter(|active| active.answers(&wanted)) {
            Some(active) => Turn::Joined(Arc::clone(active)),
            None => {
                let operation = self.gate.prepare(OperationClass::Ephemeral)?;
                *flight = Some(Arc::clone(&wanted));
                Turn::Owned(operation, OwnedFlight(wanted))
            }
        };
        Ok(PreparedCodexDiscovery { probe, turn })
    }

    pub fn discover(&self, prepared: PreparedCodexDiscovery) -> Discovered {
        let PreparedCodexDiscovery { probe, turn } = prepared;
        let (operation, OwnedFlight(flight)) = match &turn {
            Turn::Owned(operation, flight) => (operation, flight),
            Turn::Joined(flight) => {
                let joined = flight.wait_until(probe.deadline.cleanup_end())?;
                return self.revalidate_joined(&probe, &joined);
            }
        };
        let result = self.discover_owned(probe, operation);
        flight.complete(result.clone());
        lock(&self.flight).take_if(|active| Arc::ptr_eq(active, flight));
        result
    }

    fn discover_owned(&self, probe: Probe, operation: &PreparedCodexOperation) -> Discovered {
        self.gate.validate_admission(operation)?;
        probe.deadline.ensure_operation()?;
        let (binding, scope) = self.scope_for(&probe)?;
        let digest = binding.binding_digest();
        if !probe.request.refresh
            && let Some(response) = self.cache.response_for(&scope, digest)
        {
            self.gate.validate_admission(operation)?;
            return Ok(response);
        }
        let active = self.gate.begin(operation)?;
        let result = self.probe_admitted(probe, operation, &active, binding, scope);
        active.settle(match result {
            Err(CodexDiscoveryRunError::Cleanup) => Err(CodexDiscoveryRunError::Cleanup),
            _ => Ok(()),
        });
        result
    }

    fn revalidate_joined(&self, probe: &Probe, joined: &CodexDiscoveryResponse) -> Discovered {
        let current = || {
            probe.deadline.ensure_total()?;
            self.gate.validate_epoch(probe.invalidation_epoch)
        };
        current()?;
        let (binding, scope) = self.scope_for(probe)?;
        let response = self
            .cache
            .response_for(&scope, binding.binding_digest())
            .filter(|cached| {
                cached.binding_id == joined.binding_id
                    && cached.runtime_epoch == joined.runtime_epoch
            })
            .ok_or(CodexDiscoveryRunError::Drift)?;
        current()?;
        Ok(response)
    }

    fn scope_for(
        &self,
        probe: &Probe,
    ) -> Result<(Arc<AdmittedCodexBinding>, CacheScope), CodexDiscoveryRunError> {
        let binding = self
            .registration
            .refresh()
            .inspect_err(|_| self.cache.clear())?;
        if probe.request.binding_id.as_str() != binding.binding_id() {
            return Err(CodexDiscoveryRunError::InvalidScope);
        }
        probe.project_root.revalidate().map_err(|_| {
            self.cache.clear();
            CodexDiscoveryRunError::Drift
        })?;
        Ok((binding, CacheScope::of(&probe.project_root)))
    }

    fn probe_admitted(
        &self,
        probe: Probe,
        operation: &PreparedCodexOperation,
        active: &ActiveCodexOperation,
        binding: Arc<AdmittedCodexBinding>,
        scope: CacheScope,
    ) -> Discovered {
        let digest = binding.binding_digest();
        let account_read_started_at = sage_core::time::now_millis();
        let discovery = discover_admitted(
            binding,
            probe.project_root,
            self.gate.allocate_runtime_epoch()?,
            probe.deadline,
            |control| active.register_control(control.into()),
        )
        .inspect_err(|error| {
            if *error == CodexDiscoveryRunError::Drift {
                self.cache.clear();
                self.registration.invalidate_drift();
            }
        })?;
        probe.deadline.ensure_total()?;
        discovery.revalidate().inspect_err(|_| self.cache.clear())?;
        let response = response_from(
            &probe.request,
            &scope,
            discovery.runtime_epoch(),
            &discovery.content,
            account_read_started_at,
        );
        probe.deadline.ensure_total()?;
        let catalog = self.registration.model_catalog();
        let generation = probe.catalog_generation;
        self.cache.publish_if_current(
            scope,
            digest,
            &response,
            || {
                self.gate.current_epoch() == operation.invalidation_epoch
                    && catalog.generation() == generation
            },
            || {
                catalog.refresh(generation, digest, launchable_models(&response));
            },
        )?;
        Ok(response)
    }

    pub fn invalidate(&self) {
        self.gate.invalidate();
        self.forget_snapshot();
    }

    pub fn cancel_on_drop(
        &self,
        prepared: &PreparedCodexDiscovery,
    ) -> Option<impl Send + 'static + use<>> {
        match &prepared.turn {
            Turn::Owned(operation, _) => Some(self.gate.cancel_on_drop(operation)),
            Turn::Joined(_) => None,
        }
    }

    pub fn forget_snapshot(&self) {
        self.registration.model_catalog().forget();
        self.cache.clear();
    }

    pub(super) fn launch_model(
        &self,
        root: &ProjectRootAuthority,
        binding_id: &str,
        digest: [u8; 32],
        model: Option<&ModelId>,
    ) -> Option<ModelOption> {
        let response = self.cache.session_response(root, binding_id, digest, model);
        let offered = response.ok()?.models;
        let launched = offered.iter().find(|entry| match model {
            Some(model) => &entry.id == model,
            None => entry.is_default,
        })?;
        Some(launched.into())
    }

    pub(super) fn validate_session_model(
        &self,
        root: &ProjectRootAuthority,
        binding_id: &str,
        digest: [u8; 32],
        model: Option<&ModelId>,
    ) -> Result<(), CodexSessionError> {
        self.cache
            .session_response(root, binding_id, digest, model)
            .map(drop)
    }

    pub fn shutdown(&self, timeout: Duration) -> Result<(), CodexDiscoveryRunError> {
        self.cache.clear();
        self.gate.shutdown(timeout)
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub(super) fn seed_for_test(&self, root: &ProjectRootAuthority) {
        let scope = CacheScope::of(root);
        let response = CodexDiscoveryResponse {
            project_id: scope.project_id.clone(),
            project_generation: scope.project_generation,
            root_id: scope.root_id.clone(),
            binding_id: sage_acp_protocol::intent::BindingId::new(
                "bindingId",
                sage_binding_codex::CODEX_BINDING_ID,
            )
            .unwrap(),
            runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch::new(97).unwrap(),
            account: crate::ipc::CodexDiscoveryAccount::ManagedChatgpt,
            account_read_started_at: 1,
            models: Vec::new(),
            default_model_id: None,
        };
        let digest = self.registration.refresh().unwrap().binding_digest();
        self.cache
            .publish_if_current(scope, digest, &response, || true, || ())
            .unwrap();
    }
}
