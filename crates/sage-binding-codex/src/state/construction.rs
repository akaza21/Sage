use super::{CodexAdapter, errors::observed_platform};
#[cfg(any(test, feature = "test-support"))]
use crate::manifest::Platform;
use crate::{admission::AdmittedCodexBinding, degrade::ObservedBuild};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

impl CodexAdapter {
    #[cfg(test)]
    pub(crate) fn refuse_edits_for_test(&mut self) {
        self.refuses_edits = true;
    }

    #[cfg(test)]
    pub(crate) fn observe_build_for_test(&mut self, build: ObservedBuild) {
        self.build = build;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(
        binding_digest: [u8; 32],
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        let build = ObservedBuild {
            version: sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION.into(),
            characterisation: sage_domain::harness::HarnessCharacterisation::Characterised,
        };
        let mut adapter = Self::new(binding_digest, build, runtime_epoch, session_id);
        adapter.platform = Platform::WindowsX86_64;
        adapter
    }

    fn new(
        binding_digest: [u8; 32],
        build: ObservedBuild,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        Self {
            binding_digest,
            runtime_epoch,
            session_id,
            platform: observed_platform(),
            build,
            pending: Vec::new(),
            negotiated: None,
            external_thread_id: None,
            browser_mcp_failure_reported: false,
            pending_browser_mcp_failure_threads: Vec::new(),
            pending_session_notices: Vec::new(),
            refuses_edits: false,
            said_edits_are_refused: false,
            files_awaiting_approval: Vec::new(),
            recent_warnings: Vec::new(),
            turn_starts: Default::default(),
            provisional_turn: None,
            action_handoff: None,
            native_turn: Default::default(),
            deferred_interrupt: false,
            active_turn: None,
            previous_turn: None,
            older_turns: Vec::new(),
            command_item_snapshots: Default::default(),
            running_mcp_tools: Vec::new(),
            running_hooks: Vec::new(),
            compactions: Default::default(),
            subagent_labels: Vec::new(),
            child_threads: Vec::new(),
            bound_child_threads: Vec::new(),
            unknown_child_notification_reported: false,
            permission_requests: Vec::new(),
            goal: Default::default(),
            pending_read: None,
            child_read_tombstone: None,
            abandoned: Vec::new(),
            rate_limits_blocked: false,
            native_root: None,
            listed_sessions: Vec::new(),
            mcp_refresh_queued: false,
            mcp_revision: 0,
            skills: Default::default(),
            pending_fork: None,
            forks: Default::default(),
            revert_target: None,
            reverted_turn: None,
            usage_high_water: Default::default(),
            turn_spend: Default::default(),
        }
    }

    pub fn from_admitted_binding(
        binding: &AdmittedCodexBinding,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        let mut adapter = Self::new(
            binding.binding_digest(),
            binding.build().clone(),
            runtime_epoch,
            session_id,
        );
        adapter.refuses_edits = binding.refuses_edits();
        adapter
    }
}
