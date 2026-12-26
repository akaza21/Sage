use crate::{known_mode, manifest, mode_change_admitted, wider_mode};
use sage_acp_core::panel;
use sage_acp_core::{
    AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError, AvailableCommand,
    CommandPanel, CommandSource, EgressToken, NativeControl, OrAdapterError, ReleaseVersion,
    place_commands,
};
use std::sync::Arc;

use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        CapabilitySnapshotV1, ExternalId,
        session_event::{SessionNotice, SessionNoticeLevel, SessionScopedEvent},
    },
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigValue, SessionConfig},
};

use super::super::{bridge::BridgeCommand, config::SessionSettings};
use super::{ClaudeSdkRuntime, Sent};
use sage_acp_core::CommandState;

pub(in crate::sdk) struct ActiveSdkSession {
    pub(super) external_id: ExternalId,
    pub(super) turn: Option<ActiveTurn>,
    pub(super) config: SessionConfig,
    pub(super) commands: Arc<CommandState>,
}

pub(in crate::sdk) struct ActiveTurn {
    pub(super) client_request_id: String,
    pub(super) external_turn_id: ExternalId,
    pub(super) client_message_id: RequiredText<512>,
    pub(super) native_mode: &'static str,
}

pub(in crate::sdk) enum InflightOutcome {
    Initialize,
    Session,
    Prompt { prev_mode: Option<&'static str> },
    Config { prev_mode: Option<&'static str> },
    Other,
}

pub(in crate::sdk) struct InflightEgress {
    pub(super) token: EgressToken,
    pub(super) sent: Sent,
    pub(super) outcome: InflightOutcome,
}

impl ClaudeSdkRuntime {
    pub(super) fn configure_inner(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if intent.owner.session_id != self.session_id
            || intent.owner.runtime_epoch != self.epoch
            || self.pending_config
            || self.delivery_unknown
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let active = self.active.as_ref().or_operation()?;
        if active.turn.is_some() && active.config.changes_mode(&intent.mutation) {
            return Err(AdapterRuntimeError::Operation);
        }
        let (command, mode) = match &intent.mutation {
            ConfigMutation::Mode(mode) => {
                active.config.validate_mode(mode.as_str()).or_operation()?;
                self.sanctioned_mode = None;
                let mode = mode.as_str();
                (BridgeCommand::SetMode(mode), Some(known_mode(mode)))
            }
            ConfigMutation::Option { config_id, value } => {
                let id = config_id.as_str();
                active.config.validate_value(id, value).or_operation()?;
                let ConfigValue::Select { value } = value else {
                    return Err(AdapterRuntimeError::Operation);
                };
                let command = BridgeCommand::SetConfig {
                    config_id: id,
                    value: value.as_str(),
                };
                (command, None)
            }
        };
        let sdk = self
            .bridge()?
            .outbound(command)
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        let prev_mode = mode.and(self.selected_mode);
        let egress = self.request(&sdk, InflightOutcome::Config { prev_mode })?;
        self.pending_config = true;
        self.selected_mode = mode.unwrap_or(self.selected_mode);
        Ok(Some(egress))
    }

    pub(super) fn apply_mode_updated(
        &mut self,
        mode: &str,
    ) -> Result<Option<String>, AdapterRuntimeError> {
        self.config_changed(|config| {
            let id = ConfigId::new("modeId", mode).or_frame()?;
            config.set_current_mode(id).or_frame()
        })
    }

    pub(super) fn apply_config_updated(
        &mut self,
        settings: &SessionSettings,
    ) -> Result<Option<String>, AdapterRuntimeError> {
        self.config_changed(|config| {
            let mut candidate = SessionConfig {
                config_options: settings.config_options().or_frame()?,
                unreported: Default::default(),
                ..config.clone()
            };
            candidate.validate().or_frame()?;
            candidate.follow_mode_option();
            *config = candidate;
            Ok(())
        })
    }

    fn config_changed(
        &mut self,
        change: impl FnOnce(&mut SessionConfig) -> Result<(), AdapterRuntimeError>,
    ) -> Result<Option<String>, AdapterRuntimeError> {
        self.pending_config = false;
        let Some(active) = self.active.as_mut() else {
            return Ok(None);
        };
        let before = active.config.current_mode().map(str::to_owned);
        change(&mut active.config)?;
        let now = active.config.current_mode().map(str::to_owned);
        self.recompute_command_placement()?;
        Ok(now.filter(|now| before.as_ref() != Some(now) && !self.mode_change_allowed(now)))
    }

    pub(super) fn admitted_current_mode(&self) -> Option<&'static str> {
        let config = &self.active.as_ref()?.config;
        let current = known_mode(config.current_mode()?)?;
        let widest = wider_mode(self.selected_mode?, self.sanctioned_mode);
        (config.in_mode(current) && mode_change_admitted(widest, current)).then_some(current)
    }

    fn mode_change_allowed(&self, next: &str) -> bool {
        let Some(turn) = self.active.as_ref().and_then(|active| active.turn.as_ref()) else {
            return true;
        };
        mode_change_admitted(wider_mode(turn.native_mode, self.sanctioned_mode), next)
    }

    pub(super) fn push_mode_violation(
        &mut self,
        next: &str,
        batch: &mut AdapterBatchBuilder,
    ) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        let selected = active
            .turn
            .as_ref()
            .map_or("default", |turn| turn.native_mode);
        let external_id = active.external_id.clone();
        tracing::warn!(
            session_id = self.session_id.as_str(),
            selected_mode = selected,
            reported_mode = next,
            "Claude left the turn's permission mode; cancelling the turn"
        );
        let text = format!(
            "Claude switched this chat to its \"{next}\" permission mode, which the chat's access \
             doesn't allow. Sage stopped the turn. Your next message runs in the chat's own access mode."
        );
        let notice = SessionNotice {
            usage_limit: None,
            identity: Some(RequiredText::new("noticeIdentity", "access-mode-guard").or_frame()?),
            diagnostic: false,
            level: SessionNoticeLevel::Error,
            text: RequiredText::new("notice", text).or_frame()?,
            source: None,
        };
        batch.push_event(AdapterEvent::Session {
            id: self.session_identity(external_id),
            event: SessionScopedEvent::Notice(notice),
        })?;
        let cancel = self.cancel_egress()?;
        batch.push_egress(cancel)
    }

    pub(super) fn apply_commands(
        &self,
        commands: Vec<AvailableCommand>,
    ) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        let own = panels();
        let (replaced, others): (Vec<_>, Vec<_>) = commands.into_iter().partition(|harness| {
            harness.source == CommandSource::Builtin
                && own.iter().any(|own| own.name == harness.name)
        });
        let own = own.into_iter().map(|own| {
            let harness = replaced.iter().find(|harness| harness.name == own.name);
            match harness {
                Some(harness) => AvailableCommand {
                    dispatch: own.dispatch,
                    input_hint: own.input_hint,
                    ..harness.clone()
                },
                None => own,
            }
        });
        let merged = own.chain(others).collect();
        let version = ReleaseVersion::parse(self.binding.harness_version());
        active.commands.replace(Ok(place_commands(
            merged,
            manifest::known_commands(),
            version.as_ref(),
            &|control| self.supports_command_control(control),
        )))
    }

    pub(super) fn project_terminal_handoff(&self) {
        if let Some(active) = &self.active {
            active.commands.update_terminal_handoff(
                manifest::terminal_metadata(),
                Some(active.external_id.as_str()),
            );
        }
    }

    pub(super) fn recompute_command_placement(&self) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_ref().or_frame()?;
        let version = ReleaseVersion::parse(self.binding.harness_version());
        active.commands.recompute_placement(
            manifest::known_commands(),
            version.as_ref(),
            &|control| self.supports_command_control(control),
        )
    }

    fn supports_command_control(&self, control: NativeControl) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        let offers = |names: &[&str]| {
            let mut options = active.config.config_options.as_slice().iter();
            options.any(|option| {
                let category = option.category.as_ref();
                category.is_some_and(|category| names.contains(&category.as_str()))
            })
        };
        let can = |ability: fn(&CapabilitySnapshotV1) -> bool| {
            self.capabilities.as_ref().is_some_and(ability)
        };
        match control {
            NativeControl::ReloadAddOns | NativeControl::McpPanel | NativeControl::UsagePanel => {
                true
            }
            NativeControl::Compact => can(|abilities| abilities.prompt),
            NativeControl::NewChat => can(|abilities| abilities.new_session),
            NativeControl::ModelPicker => offers(&["model"]),
            NativeControl::EffortPicker => offers(&["effort", "thought_level"]),
            NativeControl::AccessMenu => active.config.modes.is_some() || offers(&["mode"]),
            _ => false,
        }
    }
}

fn panels() -> Vec<AvailableCommand> {
    let status = "Show the session's model, access, context and usage";
    let mcp = "Show MCP servers and reconnect them";
    [
        panel("status", status, CommandPanel::Status),
        panel("mcp", mcp, CommandPanel::Mcp),
    ]
    .into_iter()
    .flatten()
    .collect()
}
