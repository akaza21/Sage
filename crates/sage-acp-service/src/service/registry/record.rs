use std::sync::Arc;

use sage_acp_core::{McpAdmission, RuntimeFactory, TitleCapability};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    session_config::{ConfigId, ConfigMutation, ConfigOption, ConfigValue},
};
use sage_db::database::Database;
use sage_domain::harness::ModelOption;
use sage_project::ProjectRootAcquisitionError;

use super::{AdmittedAgent, AgentBinding, BindingIdentity, BindingProjectRoot};
use crate::service::{CodexAdmissionRefusal, project_roots::ProjectRoots};

pub struct AdmittedBindingRecord<'a> {
    record: &'a Arc<dyn AgentBinding>,
    pub(in crate::service) agent: Box<dyn AdmittedAgent>,
}

pub struct LaunchEffortChoice {
    pub choice: ConfigMutation,
    pub offered: ConfigOption,
}

impl<'a> AdmittedBindingRecord<'a> {
    pub(in crate::service) fn admit(
        record: &'a Arc<dyn AgentBinding>,
    ) -> Result<Self, CodexAdmissionRefusal> {
        let agent = Arc::clone(record).admit()?;
        Ok(Self { record, agent })
    }

    pub fn binding_id(&self) -> &str {
        self.agent
            .standard_acp()
            .map_or_else(|| self.record.binding_id(), |binding| binding.binding_id())
    }

    pub fn identity(&self) -> BindingIdentity<'_> {
        self.agent.identity()
    }

    pub(crate) fn has_full_access_launch_arg(&self) -> bool {
        self.agent
            .standard_acp()
            .is_some_and(|binding| binding.profile().full_access_arg.is_some())
    }

    pub fn project_root(
        &self,
        database: &Database,
        context: &dyn ProjectRoots,
    ) -> Result<BindingProjectRoot, ProjectRootAcquisitionError> {
        self.agent.project_root(database, context)
    }

    pub(crate) fn into_factory(
        self,
        root: BindingProjectRoot,
        mcp: McpAdmission,
        full_access: bool,
    ) -> Box<dyn RuntimeFactory> {
        self.agent.into_factory(root, mcp, full_access)
    }

    pub fn supported_capabilities(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionRefusal> {
        self.agent.capabilities()
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        self.record.launch_models(probe)
    }

    pub(crate) fn accepts_launch_model(&self, model: &str) -> bool {
        self.launch_models(false)
            .is_some_and(|models| ModelOption::launched(&models, Some(model)).is_some())
    }

    pub fn launch_effort_choice(
        &self,
        model: &ModelOption,
        effort: &str,
    ) -> Option<LaunchEffortChoice> {
        let offered = self.record.launch_effort(model, effort)?;
        let choice = ConfigMutation::Option {
            config_id: offered.id.clone(),
            value: ConfigValue::Select {
                value: ConfigId::new("value", effort).ok()?,
            },
        };
        Some(LaunchEffortChoice { choice, offered })
    }

    pub fn has_model_discovery(&self) -> bool {
        self.agent.discovers_models()
    }

    pub(crate) fn title_capability(&self) -> TitleCapability {
        let tested = (self.record.bound_build())
            .is_some_and(|build| build.characterisation.runs_tested_features());
        if tested {
            self.record.tested_title()
        } else {
            TitleCapability::Receive
        }
    }
}
