use sage_acp_core::{
    AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressToken, HeldOutput, OutboundFrame,
};
use sage_acp_protocol::declared_test::DeclaredTestCommands;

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
    native_rpc_reply: Option<sage_acp_core::NativeRpcReply>,
    selected_model_id: Option<sage_acp_protocol::intent::ModelId>,
    reported_model_id: Option<sage_acp_protocol::intent::ModelId>,
    selected_model: Option<super::incoming::ModelDescriptor>,
    selected_effort: Option<sage_acp_protocol::contract::RequiredText<512>>,
    launch_effort: model_config::LaunchEffort,
    model_catalog: model_config::ModelCatalog,
    model_list_requested: bool,
    model_catalog_idle_only: bool,
    model_catalog_entries: usize,
    model_catalog_bytes: usize,
    next_model_cursor: Option<sage_acp_protocol::intent::PageCursor>,
    model_pages_seen: u64,
    session_config: Option<sage_acp_protocol::session_config::SessionConfig>,
    usage: std::sync::Arc<sage_acp_protocol::usage::UsageCell>,
    rate_limits: super::incoming::rate_limits::RateLimits,
    title: Option<title_request::TitleRequest>,
    title_settings: Option<serde_json::Value>,
    title_model_override: Option<String>,
    refusal_detail: Option<sage_acp_core::RefusalDetail>,
    last_rejection_note: Option<&'static str>,
}

impl CodexRuntime {
    #[cfg(any(test, feature = "test-support"))]
    pub fn enable_observed_goal_for_test(&mut self) {
        self.inner.enable_observed_goal_for_test();
        self.inner.goal_updated(&serde_json::json!({
            "objective":"Continue bounded work","status":"active",
            "tokensUsed":0,"timeUsedSeconds":0,"createdAt":1795300000,"updatedAt":1795300005
        }));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn learn_child_for_test(&mut self, child: &str) {
        self.inner.learn_child_for_test(child);
    }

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
                    let browser_notice = if matches!(
                        &event,
                        IncomingEvent::Turn {
                            state: sage_acp_protocol::lifecycle::TurnState::Running,
                            ..
                        }
                    ) {
                        self.mcp.take_browser_unavailable_notice()
                    } else {
                        None
                    };
                    if let IncomingEvent::HostToolReply { bytes } = event {
                        let frame =
                            OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
                        self.held
                            .push_egress(
                                &mut batch,
                                AdapterEgress::new(frame, EgressToken::protocol_notification()),
                            )
                            .map_err(|_| AdapterRuntimeError::BatchCount)?;
                        continue;
                    }
                    if matches!(&event, IncomingEvent::Turn { state, .. } if state.is_terminal()) {
                        for item in self.snapshots.finish()? {
                            self.held.push_event(&mut batch, item)?;
                        }
                    }
                    let (event, egress) = self.translate_event(event, request_digest)?;
                    let mandatory = egress
                        .as_ref()
                        .is_some_and(|value| value.token().is_mandatory());
                    self.held.push_event(&mut batch, event).map_err(|error| {
                        if mandatory {
                            AdapterRuntimeError::MandatoryDenyTeardown
                        } else {
                            error
                        }
                    })?;
                    if let Some(message) = browser_notice {
                        self.held
                            .push_event(&mut batch, browser_unavailable_notice(message)?)?;
                    }
                    if let Some(egress) = egress {
                        self.held.push_egress(&mut batch, egress).map_err(|error| {
                            if mandatory {
                                AdapterRuntimeError::MandatoryDenyTeardown
                            } else {
                                error
                            }
                        })?;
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
            IngressDisposition::Controlled(reply) => {
                self.native_rpc_reply = Some(reply);
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::GoalMutationApplied => {
                self.native_rpc_reply = Some(sage_acp_core::NativeRpcReply::GoalApplied);
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::UsageUpdated(bucket) => self.usage_pushed(bucket, request_digest),
            usage @ (IngressDisposition::UsageRead(_)
            | IngressDisposition::UsageRefused
            | IngressDisposition::UsageReset) => {
                self.apply_usage(usage);
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::Terminals(reply) => {
                self.native_rpc_reply =
                    Some(reply.unwrap_or(sage_acp_core::NativeRpcReply::Rejected));
                one(AdapterEvent::IgnoredLate)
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
                let frame = OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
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
        request_digest: [u8; 32],
    ) -> Result<(AdapterEvent, Option<AdapterEgress>), AdapterRuntimeError> {
        let (event, egress) = match event {
            IncomingEvent::Initialized { capabilities } => self.initialized_event(capabilities)?,
            IncomingEvent::SessionReady {
                id,
                current_model,
                current_effort,
            } => (
                self.session_ready_event(id, current_model, current_effort),
                self.queued_mcp_refresh_egress()?,
            ),
            IncomingEvent::SessionLoaded { id } => (
                self.session_loaded_event(id),
                self.queued_mcp_refresh_egress()?,
            ),
            IncomingEvent::Models {
                models,
                next_cursor,
            } => self.apply_model_page(models, next_cursor),
            IncomingEvent::Turn { id, state } => (
                {
                    if state.is_terminal() {
                        self.snapshots.clear();
                        self.artifact_stream.clear();
                    }
                    AdapterEvent::Turn {
                        id: identity(id),
                        state,
                    }
                },
                None,
            ),
            IncomingEvent::Item {
                id,
                lifecycle,
                tool_state,
                payload,
                update_mode,
            } => (
                AdapterEvent::Item {
                    id: identity(id.clone()),
                    lifecycle,
                    tool_state,
                    payload: match self.snapshots.apply(&id, lifecycle, update_mode, payload) {
                        Ok(payload) => payload,
                        Err(error) => {
                            self.poisoned = true;
                            self.snapshots.clear();
                            self.artifact_stream.clear();
                            return Err(error);
                        }
                    },
                },
                None,
            ),
            IncomingEvent::FilePair {
                id,
                old_text,
                new_text,
            } => (
                AdapterEvent::FilePair {
                    external_item_id: id.external_id.clone(),
                    id: identity(id),
                    old_text,
                    new_text,
                },
                None,
            ),
            IncomingEvent::ChildThreadItem {
                id,
                lifecycle,
                payload,
                child_thread_id,
            } => (
                AdapterEvent::ChildThreadItem {
                    id: identity(id),
                    lifecycle,
                    payload,
                    child_thread_id,
                },
                None,
            ),
            IncomingEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
            } => (
                AdapterEvent::ChildLiveItem {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                },
                None,
            ),
            IncomingEvent::ChildTurnStatus {
                child_thread_id,
                child_turn_id,
                status,
            } => (
                AdapterEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                },
                None,
            ),
            IncomingEvent::Permission {
                turn_id,
                item_id,
                payload,
                denial,
            } => (
                AdapterEvent::PermissionRequest {
                    turn_id: identity(turn_id),
                    item_id: identity(item_id),
                    external_request_id: denial.external_request.external_id,
                    payload,
                    request_payload_digest: request_digest,
                },
                None,
            ),
            IncomingEvent::Usage { turn_id, payload } => (
                AdapterEvent::Usage {
                    turn_id: identity(turn_id),
                    payload,
                },
                None,
            ),
            IncomingEvent::TurnSpend { turn_id, spend } => (
                AdapterEvent::TurnSpend {
                    turn_id: identity(turn_id),
                    input_tokens: spend.input_tokens,
                    output_tokens: spend.output_tokens,
                    cache_read_tokens: spend.cache_read_tokens,
                    cache_write_tokens: spend.cache_write_tokens,
                    cost_micros: spend.cost_micros,
                    model_id: (self.reported_model_id.as_ref())
                        .map(|model| model.as_str().to_owned()),
                    provider_id: spend.provider_id,
                },
                None,
            ),
            IncomingEvent::Session { id, event } => (
                AdapterEvent::Session {
                    id: identity(id),
                    event,
                },
                None,
            ),
            IncomingEvent::HostToolReply { .. } => unreachable!("handled before translation"),
            IncomingEvent::PermissionResolved {
                turn_id,
                external_request,
                state,
            } => (
                AdapterEvent::PermissionResolved {
                    turn_id: identity(turn_id),
                    external_request_id: external_request.external_id,
                    state,
                },
                None,
            ),
            IncomingEvent::Acknowledged { closes_session } => {
                if closes_session {
                    self.snapshots.clear();
                    self.artifact_stream.clear();
                }
                (AdapterEvent::Acknowledged, None)
            }
            IncomingEvent::SteerResponse {
                request_id,
                accepted,
            } => (
                AdapterEvent::SteerResponse {
                    request_id,
                    accepted,
                },
                None,
            ),
            IncomingEvent::McpOauthCompleted => {
                (AdapterEvent::Absorbed, self.trigger_mcp_refresh_egress()?)
            }
            IncomingEvent::McpListRefreshed { updated } => (
                AdapterEvent::Absorbed,
                self.finish_mcp_refresh_egress(updated)?,
            ),
            IncomingEvent::TerminalReason(failure) => (terminal_reason(failure), None),
            IncomingEvent::Error(payload) => (AdapterEvent::Error(payload), None),
        };
        Ok((event, egress))
    }
}

#[cfg(test)]
mod tests;
