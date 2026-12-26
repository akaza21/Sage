use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, ResourceMapper,
};
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::TurnState};
use sage_core::limits::LIMITS;

use super::PiRuntime;
use crate::{AdapterOutput, Request};

mod activity;
mod agents;
pub(super) use agents::PendingAgentCalls;
mod artifact_stream;
mod artifacts;
pub(super) use artifacts::PiArtifactStream;
mod authority;
mod bridge;
mod bridge_answer;
mod bridge_ready;
mod capabilities;
mod chrome;
mod commands;
mod config;
pub(crate) use config::{THINKING, thinking_select};
mod config_reply;
mod delivery;
mod dialog;
pub(crate) use dialog::ui_response;
mod errors;
mod fork;
pub(super) use fork::{Fork, ForkCopy};
mod identity;
mod image;
mod messages;
mod native;
mod permission;
mod questions;
pub(super) use questions::Questions;
mod replies;
pub(super) use replies::OpenReply;
mod requests;
mod session;
mod steer;
pub(super) use steer::Steering;
mod title;
mod tool_cache;
mod tool_output;
use capabilities::capabilities;
pub(super) use identity::unsupported;

type Step = (Option<AdapterEvent>, Option<AdapterEgress>);

impl PiRuntime {
    pub(super) fn translate_outputs(
        &mut self,
        outputs: Vec<AdapterOutput>,
        staged: Option<AdapterEgress>,
        request_digest: [u8; 32],
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if outputs.len() > LIMITS.queues.journal_facts_per_transaction as usize {
            return Err(AdapterRuntimeError::BatchCount);
        }

        if let Some(deny) = &self.deny
            && !deny.command_id.is_empty()
            && outputs.iter().any(|value| {
                matches!(
                    value,
                    AdapterOutput::Error { command_id, .. } if command_id == &deny.command_id
                )
            })
        {
            self.poison();
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let mut events = Vec::new();
        let mut egress = Vec::new();
        for output in outputs {
            let (event, reply) = self.translate_output(output, request_digest, resources)?;
            match event {
                Some(event @ AdapterEvent::Initialized { .. }) => events.insert(0, event),
                event => events.extend(event),
            }
            egress.extend(reply);
        }
        events.extend(self.chrome_snapshot());
        let staged_id = staged.as_ref().and_then(|value| value.token().request_id());
        egress.extend(staged);
        let mandatory = egress.iter().any(|value| value.token().is_mandatory());
        AdapterBatch::new(events, egress)
            .map_err(|error| self.batch_failure(error, mandatory, staged_id))
    }

    fn translate_output(
        &mut self,
        output: AdapterOutput,
        request_digest: [u8; 32],
        resources: &dyn ResourceMapper,
    ) -> Result<Step, AdapterRuntimeError> {
        let event = match output {
            AdapterOutput::Message(payload) => self.message_item(payload)?,
            AdapterOutput::ConfigurationChanged => {
                self.configuration_dirty = true;
                self.configuration_models_pending = false;
                AdapterEvent::IgnoredLate
            }
            AdapterOutput::Configuration(state) => return self.configuration_reply(state),
            AdapterOutput::Initialized => {
                self.initialized = true;
                AdapterEvent::Initialized {
                    capabilities: self.snapshot(),
                }
            }
            AdapterOutput::CommandAccepted { command } => {
                let refresh = if command == "prompt" && self.configuration_dirty {
                    self.refresh_configuration()
                } else if command == "prompt"
                    && (self.refresh_thinking_after_model || self.available_thinking.is_empty())
                    && self.thinking_request.is_none()
                {
                    self.refresh_thinking_after_model = true;
                    self.ask(Request::State).ok()
                } else {
                    None
                };
                return Ok((Some(AdapterEvent::Acknowledged), refresh));
            }
            AdapterOutput::Commands(value) => self.list_commands(value)?,
            AdapterOutput::SessionOpened(id) => self.open_session(id)?,

            AdapterOutput::State(state) => return self.state_reply(state),
            AdapterOutput::Models(models) => return self.models_reply(models),
            AdapterOutput::ModelSelected(model) => return self.model_reply(model),
            AdapterOutput::ThinkingLevels(levels) => self.thinking_levels(levels),
            AdapterOutput::ThinkingSelected(level) => self.thinking_selected(level)?,
            AdapterOutput::AutoCompactionSelected(enabled) => {
                self.auto_compaction = Some(enabled);
                AdapterEvent::IgnoredDuplicate
            }
            AdapterOutput::TurnRunning { turn_key } => {
                self.turn_event(&turn_key, TurnState::Running)?
            }
            AdapterOutput::TurnTerminal { turn_key, outcome } => {
                let event = self.turn_event(&turn_key, outcome)?;
                if let Some(bridge) = self.bridge.as_mut() {
                    bridge.pending = None;
                    bridge.used.clear();
                }
                self.finish_questions();
                self.artifact_stream.clear();
                self.active_turn = None;
                self.thinking_request = None;
                self.deny = None;
                return Ok((Some(event), self.finish_steering()));
            }
            AdapterOutput::FailureDetail { message } => self.failure_detail(message)?,
            AdapterOutput::AttemptFailed {
                attempt,
                max_attempts,
                message,
            } => self.attempt_failed(attempt, max_attempts, message)?,
            AdapterOutput::Retry {
                attempt,
                max_attempts,
                state,
            } => self.retry_activity(attempt, max_attempts, state)?,

            AdapterOutput::TextStarted { external_id } => self.start_text(external_id)?,
            AdapterOutput::TextDelta { text } => self.append_text(&text)?,
            AdapterOutput::TextCompleted {
                external_id,
                outcome,
            } => self.complete_text(external_id, outcome)?,
            AdapterOutput::ThoughtStarted => self.start_thought()?,
            AdapterOutput::ThoughtDelta { text } => self.append_thought(&text)?,
            AdapterOutput::ThoughtCompleted { outcome } => {
                return Ok((self.complete_thought(outcome)?, None));
            }
            AdapterOutput::CompactionStarted => self.start_compaction()?,
            AdapterOutput::CompactionEnded(outcome) => self.end_compaction(outcome)?,
            AdapterOutput::Compacted(progress) => self.compacted(progress)?,
            AdapterOutput::ToolStarted {
                external_id,
                name,
                path,
                input,
            } => self.tool_started(external_id, name, path, input, resources)?,
            AdapterOutput::ToolUpdated {
                external_id,
                output,
            } => self.tool_updated(external_id, output)?,
            AdapterOutput::ToolTerminal {
                external_id,
                outcome,
                output,
                exit_code,
            } => self.tool_terminal(external_id, outcome, output, exit_code)?,
            AdapterOutput::Usage {
                input_tokens,
                output_tokens,
            } => AdapterEvent::Usage {
                turn_id: self.turn_identity()?,
                payload: NormalizedPayload::Usage {
                    input_tokens,
                    output_tokens,
                    context_window: self.current_model().and_then(|model| model.context_window),
                },
            },
            AdapterOutput::Spend(spend) => AdapterEvent::TurnSpend {
                turn_id: self.turn_identity()?,
                input_tokens: spend.input_tokens,
                output_tokens: spend.output_tokens,
                cache_read_tokens: spend.cache_read_tokens,
                cache_write_tokens: spend.cache_write_tokens,
                cost_micros: spend.cost_micros,
                model_id: spend.model_id,
                provider_id: spend.provider_id,
            },
            AdapterOutput::SteerResolved {
                command_id,
                accepted,
            } => self.steer_resolved(&command_id, accepted),
            AdapterOutput::Chrome(update) => self.chrome_update(update)?,
            AdapterOutput::Notice {
                level,
                source,
                text,
                diagnostic,
            } => self.notice(level, source, &text, None, diagnostic)?,
            AdapterOutput::PermissionRequested { external_id } => {
                self.question_arrived(external_id, request_digest)?
            }
            AdapterOutput::AuthorityBlocked { external_id, tool } => {
                return self.block_authority(external_id, tool, resources);
            }
            AdapterOutput::DialogCancelled { external_id } => {
                return self.cancel_dialog(external_id);
            }
            AdapterOutput::DialogRefused { external_id } => return self.refuse_dialog(external_id),
            AdapterOutput::QuestionCancelled { external_id } => {
                let reply = self.cancel_waiting_question(external_id)?;
                return Ok((Some(AdapterEvent::Absorbed), Some(reply)));
            }
            AdapterOutput::Image { media_type, data } => self.image_event(media_type, data)?,
            AdapterOutput::Error { code, message, .. } => self.rpc_error_event(code, message)?,
            AdapterOutput::Unsupported { kind } => unsupported(kind, "Unsupported Pi RPC event"),
            AdapterOutput::UnknownEventsSuppressed => unsupported(
                "pi_unknown_event_limit",
                "Further unknown Pi RPC event notices are suppressed for this turn",
            ),
            AdapterOutput::NativeReply {
                command_id,
                command,
                data,
            } => return self.native_reply(&command_id, command, data),
            AdapterOutput::DuplicateIgnored => AdapterEvent::IgnoredDuplicate,
            AdapterOutput::LateIgnored => AdapterEvent::IgnoredLate,
            AdapterOutput::Absorbed => AdapterEvent::Absorbed,
        };
        Ok((Some(event), None))
    }
}
