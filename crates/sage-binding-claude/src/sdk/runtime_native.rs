use serde_json::Value;

use super::{ClaudeSdkRuntime, InflightOutcome, SdkBridge, sdk_frame};
use crate::sdk::bridge::UsageReply;
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressToken, NativeRpcReply};
use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::{CapabilitySnapshotV1, GoalCapabilities},
};

impl ClaudeSdkRuntime {
    pub(super) fn log_init_tool_roster(&mut self, sdk: &Value) {
        if self.logged_init_tools
            || sdk.get("type").and_then(Value::as_str) != Some("system")
            || sdk.get("subtype").and_then(Value::as_str) != Some("init")
        {
            return;
        }
        self.logged_init_tools = true;
        let builtin_tool_count = sdk
            .get("tools")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|name| !name.starts_with("mcp__"))
                    .count()
            })
            .unwrap_or(0);
        tracing::info!(builtin_tool_count, "Claude SDK system/init tool roster");
    }

    pub(super) fn prepare_goal(
        &mut self,
        action: &sage_acp_core::GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        use sage_acp_core::{GoalAction, GoalCommand, valid_objective};
        let bridge = self.bridge.as_ref().ok_or(AdapterRuntimeError::Operation)?;
        let capabilities = bridge.goal_capabilities();
        let input = match action {
            GoalAction::Set { objective }
                if capabilities.set
                    && valid_objective(objective)
                    && objective.trim() != "clear" =>
            {
                objective.as_str()
            }
            GoalAction::ClearExisting if capabilities.clear => "clear",
            _ => return Err(AdapterRuntimeError::UnsupportedCommand),
        };
        let commands = self
            .active
            .as_ref()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?
            .commands
            .snapshot();
        let name = bridge.goal_command_name();
        if !commands.commands.iter().any(|command| {
            command.name == name && command.source == sage_acp_core::CommandSource::Builtin
        }) {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        self.native = Some(NativeRpcReply::GoalCommand(GoalCommand {
            revision: commands.revision,
            name: RequiredText::new("goalCommand", name)
                .map_err(|_| AdapterRuntimeError::Operation)?,
            input: RequiredText::new("goalInput", input)
                .map_err(|_| AdapterRuntimeError::Operation)?,
        }));
        Ok(true)
    }

    pub(super) fn control_egress(
        &mut self,
        sdk: &Value,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let sent = SdkBridge::sent(sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(sdk) {
            Ok(frame) => frame,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        let token = EgressToken::protocol_notification();
        self.push_inflight(token.clone(), sent, InflightOutcome::Other);
        Ok(AdapterEgress::new(frame, token))
    }

    pub(super) fn control_request(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let sage_acp_protocol::session_control::SessionControl::ForkAt { target } = control {
            let config = self.binding.config_directory();
            let sdk = self
                .bridge()?
                .fork_at(config, target.turn_id.clone())
                .map_err(|_| AdapterRuntimeError::Operation)?;
            return self.control_egress(&sdk);
        }
        let sdk = self
            .bridge()?
            .session_control(control)
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        self.control_egress(&sdk)
    }

    pub(super) fn answered(&mut self, reply: Option<NativeRpcReply>, usage: Option<UsageReply>) {
        if let Some(mut reply) = reply {
            if let (NativeRpcReply::FileRewindPlan(files), Some(cwd)) = (&mut reply, &self.cwd) {
                for file in files.iter_mut().filter(|file| file.is_relative()) {
                    *file = cwd.join(&*file);
                }
            }
            self.native = Some(reply);
        }
        match usage {
            Some(UsageReply::Limits(snapshot)) => self.usage.replace(snapshot),
            Some(UsageReply::Unsupported) => self.usage.mark_unsupported(),
            None => {}
        }
    }

    pub(super) fn usage_request(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        let sdk = self
            .bridge()?
            .usage_read()
            .map_err(|_| AdapterRuntimeError::Operation)?;
        self.control_egress(&sdk)
    }

    pub(super) fn abandon_passive_requests(&mut self) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.abandon_passive_requests();
        }
    }

    pub(super) fn fork_egress(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        let config = self.binding.config_directory();
        let sdk = self
            .bridge()?
            .fork(config)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        self.control_egress(&sdk)
    }
}

pub(in crate::sdk) fn sdk_capabilities(
    version: &str,
    characterised: bool,
    goal: GoalCapabilities,
) -> CapabilitySnapshotV1 {
    CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("protocolVersion", "1")
            .expect("static protocol version"),
        new_session: true,
        resume_session: characterised,
        load_session: false,
        close_session: false,
        prompt: true,
        cancel: true,
        rewind: rewind_capability(version),
        native_session_compact: true,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: true,
        goal,
        active_turn_steer: true,
        child_conversation_projection: characterised,
        child_transcript_read: true,
        permission_reject_reason: true,
        model_change_during_turn: true,
        collaboration_event_projection: characterised,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: true,
        prompt_images: true,
        config_count: 0,
    }
}

const FILE_REWIND_PREVIEW_MINIMUM: &str = "2.1.326";

pub fn rewind_capability(version: &str) -> sage_acp_protocol::intent::RewindCapability {
    use sage_acp_core::ReleaseVersion;
    use sage_acp_protocol::intent::{RewindCapability, RewindEffects, RewindTargets};
    let file_preview = ReleaseVersion::parse(version)
        .zip(ReleaseVersion::parse(FILE_REWIND_PREVIEW_MINIMUM))
        .is_some_and(|(found, minimum)| found >= minimum);
    RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: true,
            file_preview,
        },
        targets: RewindTargets::AnyUserMessage,
        fork_at: true,
        on_resume: true,
        runtime_checkpoint: false,
        fork_latest: false,
    }
}
