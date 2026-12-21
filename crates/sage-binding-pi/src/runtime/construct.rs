use super::{PiRuntime, RequestKind, support};
use crate::{Operation, PiTranslator};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
use std::collections::{BTreeMap, VecDeque};

impl PiRuntime {
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub(crate) fn from_fixture_binding(
        binding: &super::super::fixture_admission::PiFixtureBinding,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<Self, AdapterRuntimeError> {
        binding.revalidate()?;
        Ok(Self::new(
            PiTranslator::fixture_admitted(runtime_epoch.get()),
            binding.binding_digest(),
            runtime_epoch,
            session_id,
        ))
    }

    pub fn from_native_binding(
        binding_digest: [u8; 32],
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        Self::new(
            PiTranslator::native_admitted(runtime_epoch.get()),
            binding_digest,
            runtime_epoch,
            session_id,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(runtime_epoch: RuntimeEpoch, session_id: SageAgentSessionId) -> Self {
        Self::new(
            PiTranslator::fixture_admitted(runtime_epoch.get()),
            [7; 32],
            runtime_epoch,
            session_id,
        )
    }

    fn new(
        translator: PiTranslator,
        binding_digest: [u8; 32],
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        Self {
            bridge: None,
            translator,
            binding_digest,
            runtime_epoch,
            session_id,
            external_session: None,
            session_dir: None,
            session_file: None,
            active_turn: None,
            steering: support::Steering::default(),
            deny: None,
            cancelled_dialogs: BTreeMap::new(),
            recent_cancelled_dialogs: VecDeque::new(),
            questions: support::Questions::default(),
            staged_initialize: None,
            reservations: BTreeMap::new(),
            next_egress: 0,
            next_item: 0,
            model_count: 0,
            current_model: None,
            available_models: Vec::new(),
            current_thinking: None,
            available_thinking: Vec::new(),
            auto_compaction: None,
            commands: std::sync::Arc::default(),
            commands_pending: false,
            commands_discovered: false,
            configuration_dirty: false,
            model_request: None,
            model_disagreed: false,
            configuration_models_pending: false,
            thinking_request_session: None,
            thinking_request_owner: None,
            thinking_request_command: None,
            refresh_thinking_after_model: false,
            thinking_hydration_failed: false,
            initialized: false,
            poisoned: false,
            native_pending: None,
            native_rpc_reply: None,
            usage: std::sync::Arc::default(),
            chrome: Default::default(),
            fork: None,
            forks: Vec::new(),
            launch: None,
            title_launch: None,
            title_request: None,
            title_result: None,
            title_model_override: None,
            artifact_capability: None,
            artifact_stream: Default::default(),
            agents_capability: None,
            pending_agents: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            remove_file_for_test: |path| std::fs::remove_file(path),
        }
    }

    pub(crate) fn set_artifact_capability(
        &mut self,
        capability: std::sync::Arc<dyn sage_acp_core::ArtifactCapability>,
    ) {
        self.artifact_capability = Some(capability);
    }

    pub(crate) fn set_agents_capability(
        &mut self,
        capability: std::sync::Arc<dyn sage_acp_core::AgentsCapability>,
    ) {
        self.agents_capability = Some(capability);
    }

    pub(super) fn discover_commands_inner(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.poisoned
            || self.external_session.is_none()
            || self.active_turn.is_some()
            || self.fork.is_some()
            || self.commands_pending
            || self.commands_discovered
        {
            return Ok(None);
        }
        let egress = self.begin_one(Operation::GetCommands, RequestKind::Commands)?;
        self.commands_pending = true;
        self.commands_discovered = true;
        Ok(Some(egress))
    }

    pub(super) fn refresh_commands_inner(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.commands_pending || self.active_turn.is_some() {
            return Ok(None);
        }
        self.commands_discovered = false;
        self.discover_commands_inner()
    }
}
