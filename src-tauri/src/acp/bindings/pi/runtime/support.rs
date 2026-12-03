use crate::acp::bindings::adapter::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_core::limits::LIMITS;

use super::PiRuntime;
use crate::acp::bindings::pi::{AdapterOutput, TerminalOutcome};

mod artifact_stream;
mod artifacts;
pub(super) use artifacts::PiArtifactStream;
mod authority;
mod bridge;
mod bridge_ready;
mod capabilities;
mod chrome;
mod commands;
mod compaction;
mod config;
mod config_reply;
mod delivery;
mod dialog;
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
mod requests;
mod retry;
mod session;
mod steer;
pub(super) use steer::Steering;
mod stream;
mod thought;
mod title;
mod tool_cache;
mod tool_output;
use capabilities::capabilities;
pub(super) use errors::map_pi;
use identity::text_payload;
pub(super) use identity::unsupported;

impl PiRuntime {
    pub(super) fn translate_outputs(
        &mut self,
        outputs: Vec<AdapterOutput>,
        staged: Option<AdapterEgress>,
        request_digest: [u8; 32],
        resources: &dyn crate::acp::bindings::adapter::ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if outputs.len() > LIMITS.queues.journal_facts_per_transaction as usize {
            return Err(AdapterRuntimeError::BatchCount);
        }
        // Poison only when a genuine mandatory abort fails; ordinary command
        // failures (or errors while a soft bridge/dialog denial settles) fail
        // cleanly without bricking the session.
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
        let staged_id = staged.as_ref().and_then(|value| value.token().request_id());
        let mut builder = AdapterBatchBuilder::new();
        let mut initialized = None;
        for output in outputs {
            let mut extra = None;
            let (event, egress) =
                self.translate_output(output, request_digest, resources, &mut extra)?;
            let mandatory = egress
                .as_ref()
                .is_some_and(|value| value.token().is_mandatory());
            for event in [event, extra].into_iter().flatten() {
                if matches!(event, AdapterEvent::Initialized { .. }) {
                    initialized = Some(event);
                } else {
                    builder
                        .push_event(event)
                        .map_err(|error| self.batch_failure(error, mandatory, staged_id))?;
                }
            }
            if let Some(egress) = egress {
                builder
                    .push_egress(egress)
                    .map_err(|error| self.batch_failure(error, mandatory, staged_id))?;
            }
        }
        if let Some(chrome) = self.chrome_snapshot() {
            builder
                .push_event(chrome)
                .map_err(|error| self.batch_failure(error, false, staged_id))?;
        }
        if let Some(staged) = staged {
            builder
                .push_egress(staged)
                .map_err(|error| self.batch_failure(error, false, staged_id))?;
        }
        let batch = builder.finish();
        if let Some(initialized) = initialized {
            let (events, egress) = batch.into_parts();
            AdapterBatch::new(std::iter::once(initialized).chain(events).collect(), egress)
        } else {
            Ok(batch)
        }
    }

    fn translate_output(
        &mut self,
        output: AdapterOutput,
        request_digest: [u8; 32],
        resources: &dyn crate::acp::bindings::adapter::ResourceMapper,
        extra: &mut Option<AdapterEvent>,
    ) -> Result<(Option<AdapterEvent>, Option<AdapterEgress>), AdapterRuntimeError> {
        let pair = match output {
            AdapterOutput::Message(payload) => (Some(self.message_item(payload)?), None),
            AdapterOutput::ConfigurationChanged => {
                self.configuration_dirty = true;
                self.configuration_models_pending = false;
                (Some(AdapterEvent::IgnoredLate), None)
            }
            AdapterOutput::Configuration(state) => self.configuration_reply(state)?,
            AdapterOutput::InitializationProgress => (None, None),
            AdapterOutput::Initialized => {
                self.initialized = true;
                (
                    Some(AdapterEvent::Initialized {
                        capabilities: self.snapshot(),
                    }),
                    None,
                )
            }
            AdapterOutput::CommandAccepted { command } => {
                let refresh = if command == "prompt" && self.configuration_dirty {
                    // State, then models and levels if they may have changed,
                    // inside the live turn; skipped when capacity is full.
                    self.refresh_configuration()
                } else if command == "prompt"
                    && (self.refresh_thinking_after_model || self.available_thinking.is_empty())
                    && self.thinking_request_command.is_none()
                {
                    self.refresh_thinking_after_model = true;
                    self.begin_one(
                        crate::acp::bindings::pi::Operation::GetState,
                        super::RequestKind::RefreshState,
                    )
                    .ok()
                } else {
                    None
                };
                (Some(AdapterEvent::Acknowledged), refresh)
            }
            AdapterOutput::Commands(value) => (Some(self.list_commands(value)?), None),
            AdapterOutput::SessionOpened(id) => self.open_session(id)?,

            AdapterOutput::State(state) => self.state_reply(state)?,
            AdapterOutput::Models(models) => self.models_reply(models)?,
            AdapterOutput::ModelSelected(model) => self.model_reply(model)?,
            AdapterOutput::ThinkingLevels(levels) => self.thinking_levels(levels),
            AdapterOutput::ThinkingSelected(level) => self.thinking_selected(level)?,
            AdapterOutput::AutoCompactionSelected(enabled) => {
                self.auto_compaction = Some(enabled);
                (Some(AdapterEvent::IgnoredDuplicate), None)
            }
            AdapterOutput::TurnRunning { turn_key } => {
                self.require_turn(&turn_key)?;
                (
                    Some(AdapterEvent::Turn {
                        id: self.turn_identity()?,
                        state: TurnState::Running,
                    }),
                    None,
                )
            }
            AdapterOutput::TurnTerminal { turn_key, outcome } => {
                self.require_turn(&turn_key)?;
                let state = match outcome {
                    TerminalOutcome::Completed => TurnState::Completed,
                    TerminalOutcome::Cancelled => TurnState::Cancelled,
                    TerminalOutcome::Interrupted => TurnState::Interrupted,
                    TerminalOutcome::Failed => TurnState::Failed,
                };
                let event = AdapterEvent::Turn {
                    id: self.turn_identity()?,
                    state,
                };
                if let Some(bridge) = self.bridge.as_mut() {
                    bridge.pending = None;
                    bridge.used.clear();
                }
                self.finish_questions();
                self.artifact_stream.clear();
                self.active_turn = None;
                self.clear_thinking_request();
                self.deny = None;
                (Some(event), self.finish_steering())
            }
            AdapterOutput::FailureDetail { message } => (Some(self.failure_detail(message)?), None),
            AdapterOutput::AttemptFailed {
                attempt,
                max_attempts,
                message,
            } => (
                Some(self.attempt_failed(attempt, max_attempts, message)?),
                None,
            ),
            AdapterOutput::Retry {
                attempt,
                max_attempts,
                state,
            } => (
                Some(self.retry_activity(attempt, max_attempts, state)?),
                None,
            ),
            // The answer's item opens with its first text, so thinking that
            // streams first keeps its place above the answer.
            AdapterOutput::TextStarted { external_id } => {
                self.start_text(external_id)?;
                (Some(AdapterEvent::Absorbed), None)
            }
            AdapterOutput::TextDelta { text } => {
                let (id, snapshot) = self.append_text(&text)?;
                let item = (!snapshot.is_empty())
                    .then(|| self.item(id, ItemLifecycle::Streaming, None, text_payload(snapshot)))
                    .transpose()?;
                (Some(item.unwrap_or(AdapterEvent::Absorbed)), None)
            }
            AdapterOutput::ThoughtDelta { text } => {
                let (id, snapshot) = self.append_thought(&text)?;
                (
                    Some(
                        self.item(
                            id,
                            ItemLifecycle::Streaming,
                            None,
                            NormalizedPayload::ThoughtSummary {
                                summary: SafeText::new("thoughtSummary", snapshot)
                                    .map_err(|_| AdapterRuntimeError::Frame)?,
                            },
                        )?,
                    ),
                    None,
                )
            }
            AdapterOutput::ThoughtStarted => (Some(self.start_thought()?), None),
            AdapterOutput::ThoughtCompleted { outcome } => (self.complete_thought(outcome)?, None),
            AdapterOutput::TextCompleted {
                external_id,
                outcome,
            } => {
                let (id, snapshot) = self.complete_text(external_id)?;
                if snapshot.is_empty() {
                    return Ok((Some(AdapterEvent::Absorbed), None));
                }
                let lifecycle = match outcome {
                    TerminalOutcome::Completed => ItemLifecycle::Completed,
                    TerminalOutcome::Failed => ItemLifecycle::Failed,
                    TerminalOutcome::Cancelled | TerminalOutcome::Interrupted => {
                        ItemLifecycle::Cancelled
                    }
                };
                (
                    Some(self.item(id, lifecycle, None, text_payload(snapshot))?),
                    None,
                )
            }
            AdapterOutput::CompactionStarted => (Some(self.start_compaction()?), None),
            AdapterOutput::CompactionCompleted(summary) => {
                let (item, detail) = self.finish_compaction(summary)?;
                *extra = detail;
                (Some(item), None)
            }
            AdapterOutput::CompactionInterrupted => (Some(self.interrupt_compaction()?), None),
            AdapterOutput::CompactionFailed => (Some(self.fail_compaction()?), None),
            AdapterOutput::ToolStarted {
                external_id,
                name,
                path,
                command,
            } => (
                Some(self.tool_started(external_id, name, path, command, resources)?),
                None,
            ),
            AdapterOutput::ToolUpdated {
                external_id,
                output,
            } => (Some(self.tool_updated(external_id, output)?), None),
            AdapterOutput::ToolTerminal {
                external_id,
                outcome,
                output,
                exit_code,
            } => (
                Some(self.tool_terminal(external_id, outcome, output, exit_code)?),
                None,
            ),
            AdapterOutput::Usage {
                input_tokens,
                output_tokens,
            } => (
                Some(AdapterEvent::Usage {
                    turn_id: self.turn_identity()?,
                    payload: NormalizedPayload::Usage {
                        input_tokens,
                        output_tokens,
                        context_window: self.current_context_window(),
                    },
                }),
                None,
            ),
            AdapterOutput::Spend(spend) => (
                Some(AdapterEvent::TurnSpend {
                    turn_id: self.turn_identity()?,
                    input_tokens: spend.input_tokens,
                    output_tokens: spend.output_tokens,
                    cache_read_tokens: spend.cache_read_tokens,
                    cache_write_tokens: spend.cache_write_tokens,
                    cost_micros: spend.cost_micros,
                    model_id: spend.model_id,
                    provider_id: spend.provider_id,
                }),
                None,
            ),
            AdapterOutput::SteerResolved {
                command_id,
                accepted,
            } => (Some(self.steer_resolved(&command_id, accepted)), None),
            AdapterOutput::Chrome(update) => (Some(self.chrome_update(update)?), None),
            AdapterOutput::Notice {
                level,
                source,
                text,
            } => (Some(self.notice(level, source, &text, None)?), None),
            AdapterOutput::DiagnosticNotice {
                level,
                source,
                text,
            } => (
                Some(self.diagnostic_notice(level, source, &text, None)?),
                None,
            ),
            AdapterOutput::Title(title) => (
                Some(
                    crate::acp::bindings::session_title::harness_title_event(&title)
                        .map_or(AdapterEvent::IgnoredLate, |event| self.session_event(event)),
                ),
                None,
            ),
            AdapterOutput::PermissionRequested { external_id } => (
                Some(self.question_arrived(external_id, request_digest)?),
                None,
            ),
            AdapterOutput::AuthorityBlocked { external_id, tool } => {
                self.block_authority(external_id, tool, resources)?
            }
            AdapterOutput::DialogCancelled { external_id } => self.cancel_dialog(external_id)?,
            AdapterOutput::DialogRefused { external_id } => self.refuse_dialog(external_id)?,
            AdapterOutput::QuestionCancelled { external_id } => (
                Some(AdapterEvent::Absorbed),
                Some(self.cancel_waiting_question(external_id)?),
            ),
            AdapterOutput::Image { media_type, data } => {
                (Some(self.image_event(media_type, data)?), None)
            }
            AdapterOutput::Error { code, message, .. } => {
                (Some(self.rpc_error_event(code, message)?), None)
            }
            AdapterOutput::Unsupported { kind } => {
                (Some(unsupported(kind, "Unsupported Pi RPC event")), None)
            }
            AdapterOutput::UnknownEventsSuppressed => (
                Some(unsupported(
                    "pi_unknown_event_limit",
                    "Further unknown Pi RPC event notices are suppressed for this turn",
                )),
                None,
            ),
            AdapterOutput::NativeReply {
                command_id,
                command,
                data,
            } => self.native_reply(&command_id, command, data)?,
            AdapterOutput::DuplicateIgnored => (Some(AdapterEvent::IgnoredDuplicate), None),
            AdapterOutput::LateIgnored => (Some(AdapterEvent::IgnoredLate), None),
            AdapterOutput::Absorbed => (Some(AdapterEvent::Absorbed), None),
        };
        Ok(pair)
    }
}
