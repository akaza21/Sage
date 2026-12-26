use sage_acp_core::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressToken, HeldOutput, NativeRpcReply, OrAdapterError, OutboundFrame,
};
use sage_acp_protocol::{declared_test::DeclaredTestCommands, lifecycle::TurnState};

use super::{
    incoming::{IncomingEvent, IngressDisposition},
    state::CodexAdapter,
};

mod support;
use support::*;

mod admission;
mod artifact_stream;

pub(crate) mod authority;
use authority::RuntimeLaunchAuthority;

mod launch;

pub(crate) mod snapshots;
use snapshots::ItemSnapshots;

mod harness;
mod ingress;
mod mcp_refresh;
mod model_config;
pub use model_config::launch_effort_option;
mod title_request;
mod usage;

mod factory;
pub use factory::CodexRuntimeFactory;

pub struct CodexRuntime {
    launch_authority: RuntimeLaunchAuthority,
    mcp: sage_acp_core::McpAdmission,
    artifact_stream: sage_acp_core::ArtifactStreamTracker,
    declared_test_commands: DeclaredTestCommands,
    inner: CodexAdapter,
    next_request_id: u64,
    snapshots: ItemSnapshots,
    held: HeldOutput,
    poisoned: bool,
    pending_browser_failure_details: Vec<(String, String, usize)>,
    browser_failure_warning_logged: bool,
    native_rpc_reply: Option<NativeRpcReply>,
    launch_effort: Option<sage_acp_protocol::contract::RequiredText<512>>,
    models: model_config::ModelState,
    usage: std::sync::Arc<sage_acp_protocol::usage::UsageCell>,
    rate_limits: super::incoming::rate_limits::RateLimits,
    title: Option<title_request::TitleRequest>,
    title_settings: Option<serde_json::Value>,
    title_model_override: Option<String>,
    refusal_detail: Option<sage_acp_core::RefusalDetail>,
    last_rejection_note: Option<&'static str>,
}

impl CodexRuntime {
    fn translate(
        &mut self,
        disposition: IngressDisposition,
        request_digest: [u8; 32],
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        match disposition {
            IngressDisposition::Events(events) => {
                if events.len()
                    > sage_core::limits::LIMITS
                        .queues
                        .journal_facts_per_transaction as usize
                {
                    return Err(AdapterRuntimeError::BatchCount);
                }
                let mut batch = AdapterBatchBuilder::new();
                for event in events {
                    let mut browser_notice = None;
                    if let IncomingEvent::Turn { state, .. } = &event {
                        if *state == TurnState::Running {
                            browser_notice = self.mcp.take_browser_unavailable_notice();
                        }
                        if state.is_terminal() {
                            for item in self.snapshots.finish()? {
                                self.held.push_event(&mut batch, item)?;
                            }
                        }
                    }
                    if let IncomingEvent::HostToolReply { bytes } = event {
                        let frame = OutboundFrame::new(bytes).or_frame()?;
                        self.held
                            .push_egress(
                                &mut batch,
                                AdapterEgress::new(frame, EgressToken::protocol_notification()),
                            )
                            .map_err(|_| AdapterRuntimeError::BatchCount)?;
                        continue;
                    }
                    let (event, egress) = self.translate_event(event, request_digest)?;
                    self.held.push_event(&mut batch, event)?;
                    if let Some(message) = browser_notice {
                        self.held
                            .push_event(&mut batch, browser_unavailable_notice(message)?)?;
                    }
                    if let Some(egress) = egress {
                        self.held.push_egress(&mut batch, egress)?;
                    }
                }
                Ok(batch.finish())
            }
            IngressDisposition::IgnoredLate => one(AdapterEvent::IgnoredLate),
            IngressDisposition::HarnessTurnStarted(id) => {
                one(AdapterEvent::TurnStarted { id: identity(id) })
            }
            IngressDisposition::DroppedRawReasoning => one(AdapterEvent::Absorbed),
            IngressDisposition::GoalMutationRejected => {
                Err(AdapterRuntimeError::GoalMutationRejected)
            }
            IngressDisposition::Controlled(reply) => self.control_answered(reply),
            IngressDisposition::GoalMutationApplied => {
                self.control_answered(NativeRpcReply::GoalApplied)
            }
            IngressDisposition::UsageUpdated(bucket) => self.usage_pushed(bucket, request_digest),
            usage @ (IngressDisposition::UsageRead(_)
            | IngressDisposition::UsageRefused
            | IngressDisposition::UsageReset) => {
                self.apply_usage(usage);
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::Terminals(reply) => {
                self.control_answered(reply.unwrap_or(NativeRpcReply::Rejected))
            }
            IngressDisposition::SettingsUpdated { model, effort } => {
                self.adopt_reported_settings(Some(model), effort);
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::DuplicateTerminal => one(AdapterEvent::IgnoredDuplicate),
            IngressDisposition::DuplicateServerRequest { denial: None } => {
                one(AdapterEvent::IgnoredDuplicate)
            }
            IngressDisposition::DuplicateServerRequest {
                denial: Some(bytes),
            } => Self::duplicate_server_request_batch(bytes),
            IngressDisposition::AutoDeclineServerRequest { bytes } => {
                let frame = OutboundFrame::new(bytes).or_frame()?;
                AdapterBatch::new(
                    vec![AdapterEvent::IgnoredLate],
                    vec![AdapterEgress::new(
                        frame,
                        EgressToken::harness_reply(sage_acp_core::HarnessReplyKind::Rejected),
                    )],
                )
            }
        }
    }

    fn translate_event(
        &mut self,
        event: IncomingEvent,
        request_payload_digest: [u8; 32],
    ) -> Result<(AdapterEvent, Option<AdapterEgress>), AdapterRuntimeError> {
        let event = match event {
            IncomingEvent::Initialized { capabilities } => {
                return self.initialized_event(capabilities);
            }
            IncomingEvent::SessionReady {
                id,
                current_model,
                current_effort,
            } => {
                self.snapshots.clear();
                self.adopt_ready_settings(current_model, current_effort);
                return self.session_opened(id, false);
            }
            IncomingEvent::SessionLoaded { id } => {
                self.snapshots.clear();
                return self.session_opened(id, true);
            }
            IncomingEvent::Models {
                models,
                next_cursor,
            } => return Ok(self.apply_model_page(models, next_cursor)),
            IncomingEvent::McpOauthCompleted => {
                return Ok((AdapterEvent::Absorbed, self.start_or_queue_mcp_refresh()?));
            }
            IncomingEvent::McpListRefreshed { updated } => {
                return Ok((AdapterEvent::Absorbed, self.finish_mcp_refresh(updated)?));
            }
            IncomingEvent::Turn { id, state } => {
                if state.is_terminal() {
                    self.forget_streams();
                }
                AdapterEvent::Turn {
                    id: identity(id),
                    state,
                }
            }
            IncomingEvent::Item {
                id,
                lifecycle,
                tool_state,
                payload,
                update_mode,
            } => AdapterEvent::Item {
                payload: (self.snapshots.apply(&id, lifecycle, update_mode, payload)).inspect_err(
                    |_| {
                        self.poisoned = true;
                        self.forget_streams();
                    },
                )?,
                id: identity(id),
                lifecycle,
                tool_state,
            },
            IncomingEvent::FilePair {
                id,
                old_text,
                new_text,
            } => AdapterEvent::FilePair {
                external_item_id: id.external_id.clone(),
                id: identity(id),
                old_text,
                new_text,
            },
            IncomingEvent::ChildThreadItem {
                id,
                lifecycle,
                payload,
                child_thread_id,
            } => AdapterEvent::ChildThreadItem {
                id: identity(id),
                lifecycle,
                payload,
                child_thread_id,
            },
            IncomingEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
            } => AdapterEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
            },
            IncomingEvent::ChildTurnStatus {
                child_thread_id,
                child_turn_id,
                status,
            } => AdapterEvent::ChildTurnStatus {
                child_thread_id,
                child_turn_id,
                status,
            },
            IncomingEvent::Permission {
                turn_id,
                item_id,
                payload,
                denial,
            } => AdapterEvent::PermissionRequest {
                turn_id: identity(turn_id),
                item_id: identity(item_id),
                external_request_id: denial.external_request.external_id,
                payload,
                request_payload_digest,
            },
            IncomingEvent::Usage { turn_id, payload } => AdapterEvent::Usage {
                turn_id: identity(turn_id),
                payload,
            },
            IncomingEvent::TurnSpend { turn_id, spend } => AdapterEvent::TurnSpend {
                turn_id: identity(turn_id),
                input_tokens: spend.input_tokens,
                output_tokens: spend.output_tokens,
                cache_read_tokens: spend.cache_read_tokens,
                cache_write_tokens: spend.cache_write_tokens,
                cost_micros: spend.cost_micros,
                model_id: self.models.reported_name(),
                provider_id: spend.provider_id,
            },
            IncomingEvent::Session { id, event } => AdapterEvent::Session {
                id: identity(id),
                event,
            },
            IncomingEvent::HostToolReply { .. } => unreachable!("handled before translation"),
            IncomingEvent::PermissionResolved {
                turn_id,
                external_request,
                state,
            } => AdapterEvent::PermissionResolved {
                turn_id: identity(turn_id),
                external_request_id: external_request.external_id,
                state,
            },
            IncomingEvent::Acknowledged { closes_session } => {
                if closes_session {
                    self.forget_streams();
                }
                AdapterEvent::Acknowledged
            }
            IncomingEvent::SteerResponse {
                request_id,
                accepted,
            } => AdapterEvent::SteerResponse {
                request_id,
                accepted,
            },
            IncomingEvent::TerminalReason(failure) => terminal_reason(failure),
            IncomingEvent::Error(payload) => AdapterEvent::Error(payload),
        };
        Ok((event, None))
    }

    fn forget_streams(&mut self) {
        self.snapshots.clear();
        self.artifact_stream.clear();
    }

    fn control_answered(
        &mut self,
        reply: NativeRpcReply,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.native_rpc_reply = Some(reply);
        one(AdapterEvent::IgnoredLate)
    }
}

#[cfg(test)]
mod tests;
