//! Session configuration mutations, mode guard validation, and command
//! catalog placement for `ClaudeSdkRuntime`.

use crate::acp::{
    bindings::{
        adapter::{
            AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken,
        },
        claude::{known_mode, manifest, mode_change_admitted, option_target_mode, wider_mode},
        release_version::ReleaseVersion,
        standard_acp::surface::panel,
    },
    command_placement::{NativeControl, place_commands},
    slash_commands::{AvailableCommand, CommandPanel, CommandSource},
};
use std::sync::Arc;

use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ExternalId,
        session_event::{SessionNotice, SessionNoticeLevel, SessionScopedEvent},
    },
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigValue, SessionConfig},
};

use super::super::{bridge::BridgeCommand, config::SessionSettings};
use super::{ClaudeSdkRuntime, SdkBridge, Sent, sdk_frame};
use crate::acp::slash_commands::CommandState;

pub(in crate::acp::bindings::claude::sdk) struct ActiveSdkSession {
    pub(super) external_id: ExternalId,
    pub(super) turn: Option<ActiveTurn>,
    pub(super) config: SessionConfig,
    pub(super) commands: Arc<CommandState>,
}

pub(in crate::acp::bindings::claude::sdk) struct ActiveTurn {
    pub(super) client_request_id: String,
    pub(super) external_turn_id: ExternalId,
    pub(super) client_message_id: RequiredText<512>,
    pub(super) cancel_written: bool,
    pub(super) native_mode: &'static str,
    pub(super) sanctioned_mode: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum DeliveryUnknown {
    Request(u64),
    Notification,
}

pub(in crate::acp::bindings::claude::sdk) enum InflightOutcome {
    Initialize,
    Session,
    Prompt { prev_mode: Option<&'static str> },
    Config { prev_mode: Option<&'static str> },
    Cancel,
    Other,
}

pub(in crate::acp::bindings::claude::sdk) struct InflightEgress {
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
            || self.delivery_unknown.is_some()
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Operation)?;
        if active.turn.is_some() && active.config.changes_mode(&intent.mutation) {
            return Err(AdapterRuntimeError::Operation);
        }
        let (cmd, prev_mode) = match &intent.mutation {
            ConfigMutation::Mode(mode) => {
                active
                    .config
                    .validate_mode(mode.as_str())
                    .map_err(|_| AdapterRuntimeError::Operation)?;
                let prev = self.selected_mode;
                self.selected_mode = known_mode(mode.as_str());
                (BridgeCommand::SetMode(mode.as_str()), prev)
            }
            ConfigMutation::Option { config_id, value } => {
                active
                    .config
                    .validate_value(config_id.as_str(), value)
                    .map_err(|_| AdapterRuntimeError::Operation)?;
                let ConfigValue::Select { value } = value else {
                    return Err(AdapterRuntimeError::Operation);
                };
                (
                    BridgeCommand::SetConfig {
                        config_id: config_id.as_str(),
                        value: value.as_str(),
                    },
                    None,
                )
            }
        };
        let sdk = match self.bridge()?.outbound(cmd) {
            Ok(sdk) => sdk,
            Err(_) => {
                if let Some(prev) = prev_mode {
                    self.selected_mode = Some(prev);
                }
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
        };
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                if let Some(prev) = prev_mode {
                    self.selected_mode = Some(prev);
                }
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        let id = self.reserve_request_id()?;
        self.pending_config = true;
        let token = EgressToken::request(id);
        self.push_inflight(token.clone(), sent, InflightOutcome::Config { prev_mode });
        Ok(Some(AdapterEgress::new(frame, token)))
    }

    pub(super) fn apply_mode_updated(
        &mut self,
        mode: String,
        batch: &mut AdapterBatchBuilder,
    ) -> Result<bool, AdapterRuntimeError> {
        let Some(active) = self.active.as_mut() else {
            return Ok(false);
        };
        let prev = active.config.current_mode().map(str::to_owned);
        let id = ConfigId::new("modeId", &mode).map_err(|_| AdapterRuntimeError::Frame)?;
        active
            .config
            .set_current_mode(id)
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let changed = prev.as_deref() != Some(mode.as_str());
        self.pending_config = false;
        self.recompute_command_placement()?;
        if changed && !self.mode_change_allowed(&mode) {
            self.push_mode_violation(&mode, batch)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn apply_config_updated(
        &mut self,
        settings: SessionSettings,
        batch: &mut AdapterBatchBuilder,
    ) -> Result<bool, AdapterRuntimeError> {
        self.pending_config = false;
        let Some(active) = self.active.as_mut() else {
            return Ok(false);
        };
        let before = active.config.current_mode().map(str::to_owned);
        let options = settings
            .config_options()
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let mut candidate = SessionConfig {
            modes: active.config.modes.clone(),
            config_options: options,
            confirmed_model: active.config.confirmed_model.clone(),
            confirmed_effort: active.config.confirmed_effort.clone(),
            unreported: Default::default(),
        };
        candidate
            .validate()
            .map_err(|_| AdapterRuntimeError::Frame)?;
        candidate.follow_mode_option();
        active.config = candidate;
        let after = active.config.current_mode().map(str::to_owned);
        self.recompute_command_placement()?;
        if let Some(next) = after.filter(|next| before.as_ref() != Some(next))
            && !self.mode_change_allowed(&next)
        {
            self.push_mode_violation(&next, batch)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn sanction_option(&mut self, option_id: &str) {
        if let Some(turn) = self.active.as_mut().and_then(|active| active.turn.as_mut()) {
            turn.sanctioned_mode = option_target_mode(option_id).or(turn.sanctioned_mode);
        }
    }

    pub(super) fn mode_change_allowed(&self, next: &str) -> bool {
        let Some(turn) = self.active.as_ref().and_then(|active| active.turn.as_ref()) else {
            return true;
        };
        mode_change_admitted(wider_mode(turn.native_mode, turn.sanctioned_mode), next)
    }

    pub(super) fn push_mode_violation(
        &mut self,
        next: &str,
        batch: &mut AdapterBatchBuilder,
    ) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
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
            identity: Some(
                RequiredText::new("noticeIdentity", "access-mode-guard")
                    .map_err(|_| AdapterRuntimeError::Frame)?,
            ),
            diagnostic: false,
            level: SessionNoticeLevel::Error,
            text: RequiredText::new("notice", text).map_err(|_| AdapterRuntimeError::Frame)?,
            source: None,
        };
        batch.push_event(AdapterEvent::Session {
            id: self.session_identity(external_id),
            event: SessionScopedEvent::Notice(notice),
        })?;
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::Cancel)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = sdk_frame(&sdk)?;
        let token = EgressToken::cancel_notification();
        self.push_inflight(token.clone(), sent, InflightOutcome::Cancel);
        batch.push_egress(AdapterEgress::new(frame, token))?;
        Ok(())
    }

    pub(super) fn apply_commands(
        &self,
        commands: Vec<AvailableCommand>,
    ) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        let first = panels();
        let routed: Vec<_> = first
            .iter()
            .map(|own| {
                let builtin = commands.iter().position(|harness| {
                    harness.name == own.name && harness.source == CommandSource::Builtin
                });
                match builtin {
                    Some(index) => AvailableCommand {
                        dispatch: own.dispatch.clone(),
                        input_hint: own.input_hint.clone(),
                        ..commands[index].clone()
                    },
                    None => own.clone(),
                }
            })
            .collect();
        let remaining: Vec<_> = commands
            .into_iter()
            .filter(|harness| {
                !(harness.source == CommandSource::Builtin
                    && first.iter().any(|own| own.name == harness.name))
            })
            .collect();
        let merged = routed.into_iter().chain(remaining).collect();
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
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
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
        match control {
            NativeControl::ReloadAddOns | NativeControl::McpPanel | NativeControl::UsagePanel => {
                true
            }
            NativeControl::Compact => self.capabilities.as_ref().is_some_and(|c| c.prompt),
            NativeControl::NewChat => self.capabilities.as_ref().is_some_and(|c| c.new_session),
            NativeControl::ModelPicker => active
                .config
                .config_options
                .as_slice()
                .iter()
                .any(|o| o.category.as_ref().is_some_and(|c| c.as_str() == "model")),
            NativeControl::EffortPicker => {
                active.config.config_options.as_slice().iter().any(|o| {
                    o.category
                        .as_ref()
                        .is_some_and(|c| matches!(c.as_str(), "effort" | "thought_level"))
                })
            }
            NativeControl::AccessMenu => {
                active.config.modes.is_some()
                    || active
                        .config
                        .config_options
                        .as_slice()
                        .iter()
                        .any(|o| o.category.as_ref().is_some_and(|c| c.as_str() == "mode"))
            }
            _ => false,
        }
    }
}

fn panels() -> Vec<AvailableCommand> {
    [
        panel(
            "status",
            "Show the session's model, access, context and usage",
            CommandPanel::Status,
        ),
        panel(
            "mcp",
            "Show MCP servers and reconnect them",
            CommandPanel::Mcp,
        ),
    ]
    .into_iter()
    .filter_map(Result::ok)
    .collect()
}
