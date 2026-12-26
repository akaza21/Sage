use std::sync::Arc;

use sage_acp_core::{McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    session_config::ConfigOption,
    usage::{UsageProbeOutcome, UsageSnapshot},
};
use sage_binding_codex::{
    AdmittedCodexBinding, CODEX_BINDING_ID, CodexBindingRegistration, CodexRuntimeFactory,
};
use sage_db::database::Database;
use sage_domain::harness::{
    HarnessUnavailableReason, ModelOption, OfferedAuthKind, OfferedAuthMethod,
};
use sage_project::ProjectRootAcquisitionError;

use super::{
    AdmittedAgent, AgentBinding, BindingIdentity, BindingProjectRoot, BoundBuild, agent::identity,
    roots,
};
use crate::service::{CodexAdmissionRefusal, project_roots::ProjectRoots};

impl AgentBinding for CodexBindingRegistration {
    fn harness_id(&self) -> &'static str {
        "codex"
    }

    fn binding_id(&self) -> &'static str {
        CODEX_BINDING_ID
    }

    fn unavailable_reason(&self) -> Option<HarnessUnavailableReason> {
        self.unavailable().map(|reason| match reason {
            CodexAdmissionRefusal::IndependentAdmission => {
                HarnessUnavailableReason::AdmissionIncomplete
            }
            CodexAdmissionRefusal::Drift => HarnessUnavailableReason::DriftDetected,
        })
    }

    fn bound_build(&self) -> Option<BoundBuild> {
        let binding = self.admitted()?;
        Some(BoundBuild {
            account_model_discovery: binding.model_discovery_available(),
            forbidden_modes: (self.model_catalog()).forbidden_modes(binding.binding_digest()),
            ..BoundBuild::new(binding.harness_version(), binding.characterisation())
        })
    }

    fn admit(self: Arc<Self>) -> Result<Box<dyn AdmittedAgent>, CodexAdmissionRefusal> {
        Ok(Box::new(self.refresh()?))
    }

    fn requires_project_root(&self) -> bool {
        true
    }

    fn lists_account_models(&self) -> bool {
        true
    }

    fn refuses_edits(&self) -> bool {
        self.admitted()
            .is_some_and(|binding| binding.refuses_edits())
    }

    fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        self.launch_models(probe)
    }

    fn launch_effort(&self, model: &ModelOption, effort: &str) -> Option<ConfigOption> {
        sage_binding_codex::launch_effort_option(model, effort)
    }

    fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        self.known_probed_usage()
    }

    fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        self.probe_usage_outcome()
    }

    fn recorded_sign_in(&self) -> (Option<String>, Vec<OfferedAuthMethod>) {
        let login = || OfferedAuthMethod {
            id: "codex-login".into(),
            name: "Sign in".into(),
            description: None,
            kind: OfferedAuthKind::Terminal,
            terminal_args: Vec::new(),
            env_var: None,
        };
        (None, self.signed_out().then(login).into_iter().collect())
    }

    fn tested_title(&self) -> TitleCapability {
        TitleCapability::GenerateIsolated
    }
}

impl AdmittedAgent for Arc<AdmittedCodexBinding> {
    fn identity(&self) -> BindingIdentity<'_> {
        identity!(self)
    }

    fn capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal> {
        self.capability_ceiling()
            .map_err(|_| CodexAdmissionRefusal::Drift)
    }

    fn into_factory(
        self: Box<Self>,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        _full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        Box::new(CodexRuntimeFactory::with_mcp(*self, root.primary, mcp))
    }

    fn project_root(
        &self,
        database: &Database,
        context: &dyn ProjectRoots,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        roots::codex(database, context)
    }

    fn discovers_models(&self) -> bool {
        self.model_discovery_available()
    }

    #[cfg(windows)]
    fn browser_mcp_version_notice(&self) -> Option<&'static str> {
        let supported = self.capability_ceiling().is_ok_and(|ceiling| {
            sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
                ceiling.protocol_version.as_str(),
            )
        });
        (!supported).then_some("Browser tools are unavailable for this Codex version. You can continue chatting without browser tools.")
    }
}
