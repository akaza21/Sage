use std::sync::Arc;

use super::{
    CodexRuntime, ItemSnapshots, RuntimeLaunchAuthority, authority::CodexProjectRootAuthority,
};
use crate::admission::AdmittedCodexBinding;
use sage_acp_core::adapter::{AdapterRuntimeError, HeldOutput};
use sage_acp_core::package_manifest::declared_test_commands_for_project;
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

impl CodexRuntime {
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture(platform: super::super::manifest::Platform) -> Self {
        Self::fixture_with_identity(
            platform,
            [9; 32],
            SageAgentSessionId::parse("session-codex-runtime").expect("fixture session"),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_with_identity(
        platform: super::super::manifest::Platform,
        binding_digest: [u8; 32],
        session_id: SageAgentSessionId,
    ) -> Self {
        assert_eq!(platform, super::super::manifest::Platform::WindowsX86_64);
        let runtime_epoch = RuntimeEpoch::new(1).expect("fixture epoch");
        Self {
            launch_authority: RuntimeLaunchAuthority::metadata_only(),
            mcp: Default::default(),
            artifact_stream: Default::default(),
            declared_test_commands: Default::default(),
            inner: super::super::state::CodexAdapter::for_test(
                binding_digest,
                runtime_epoch,
                session_id,
            ),
            next_request_id: 0,
            snapshots: ItemSnapshots::new(),
            held: HeldOutput::default(),
            poisoned: false,
            pending_browser_failure_details: Vec::new(),
            browser_failure_warning_logged: false,
            native_rpc_reply: None,
            usage: std::sync::Arc::default(),
            rate_limits: Default::default(),
            title: None,
            title_settings: None,
            title_model_override: None,
            refusal_detail: None,
            selected_model_id: None,
            reported_model_id: None,
            selected_model: None,
            selected_effort: None,
            launch_effort: Default::default(),
            model_catalog: Default::default(),
            model_list_requested: false,
            model_catalog_idle_only: false,
            model_catalog_entries: 0,
            model_catalog_bytes: 0,
            next_model_cursor: None,
            model_pages_seen: 0,
            session_config: None,
            last_rejection_note: None,
        }
    }

    pub fn from_admitted_binding(
        binding: Arc<AdmittedCodexBinding>,
        project_root: CodexProjectRootAuthority,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<Self, AdapterRuntimeError> {
        Self::from_admitted_binding_with_mcp(
            binding,
            project_root,
            runtime_epoch,
            session_id,
            Default::default(),
        )
    }

    pub fn from_admitted_binding_with_mcp(
        binding: Arc<AdmittedCodexBinding>,
        project_root: CodexProjectRootAuthority,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
        mcp: sage_acp_core::mcp::McpAdmission,
    ) -> Result<Self, AdapterRuntimeError> {
        let declared_test_commands = declared_test_commands_for_project(project_root.as_path());
        let mut runtime = Self {
            launch_authority: RuntimeLaunchAuthority::metadata_only(),
            mcp,
            artifact_stream: Default::default(),
            declared_test_commands,
            inner: super::super::state::CodexAdapter::from_admitted_binding(
                &binding,
                runtime_epoch,
                session_id,
            ),
            next_request_id: 0,
            snapshots: ItemSnapshots::new(),
            held: HeldOutput::default(),
            poisoned: false,
            pending_browser_failure_details: Vec::new(),
            browser_failure_warning_logged: false,
            native_rpc_reply: None,
            usage: std::sync::Arc::default(),
            rate_limits: Default::default(),
            title: None,
            title_settings: None,
            title_model_override: None,
            refusal_detail: None,
            selected_model_id: None,
            reported_model_id: None,
            selected_model: None,
            selected_effort: None,
            launch_effort: Default::default(),
            model_catalog: Default::default(),
            model_list_requested: false,
            model_catalog_idle_only: false,
            model_catalog_entries: 0,
            model_catalog_bytes: 0,
            next_model_cursor: None,
            model_pages_seen: 0,
            session_config: None,
            last_rejection_note: None,
        };
        runtime.launch_authority = RuntimeLaunchAuthority::admitted(binding, project_root)?;
        Ok(runtime)
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn launch_environment(&self) -> Result<&[(String, String)], AdapterRuntimeError> {
        self.launch_authority
            .binding()
            .map(|binding| binding.launch_environment())
    }
}
