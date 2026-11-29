use crate::acp::{
    bindings::adapter::{
        AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
        EgressToken, HeldOutput,
    },
    transport::OutboundFrame,
};
use sage_acp_protocol::declared_test::DeclaredTestCommands;

use super::{
    incoming::{IncomingEvent, IngressDisposition},
    state::CodexAdapter,
};

mod support;
use support::*;

mod admission;

pub(crate) mod authority;
use authority::RuntimeLaunchAuthority;

mod launch;

mod snapshots;
use snapshots::ItemSnapshots;

mod harness;
mod ingress;
mod model_config;
pub(crate) use model_config::launch_effort_option;
mod title_request;
mod usage;

mod factory;
pub(crate) use factory::CodexRuntimeFactory;

pub(crate) struct CodexRuntime {
    launch_authority: RuntimeLaunchAuthority,
    mcp: crate::acp::mcp::McpAdmission,
    declared_test_commands: DeclaredTestCommands,
    inner: CodexAdapter,
    next_request_id: u64,
    snapshots: ItemSnapshots,
    /// What a turn's end could not fit in its batch, drained by the pump.
    held: HeldOutput,
    poisoned: bool,
    pending_browser_failure_details: Vec<(String, String, usize)>,
    browser_failure_warning_logged: bool,
    native_rpc_reply: Option<crate::acp::goal::NativeRpcReply>,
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
    refusal_detail: Option<crate::acp::bindings::adapter::RefusalDetail>,
    last_rejection_note: Option<&'static str>,
}

impl CodexRuntime {
    #[cfg(test)]
    pub(crate) fn enable_observed_goal_for_test(&mut self) {
        self.inner.enable_observed_goal_for_test();
        self.inner.goal_updated(&serde_json::json!({
            "objective":"Continue bounded work","status":"active",
            "tokensUsed":0,"timeUsedSeconds":0,"createdAt":1795300000,"updatedAt":1795300005
        }));
    }

    #[cfg(test)]
    pub(crate) fn learn_child_for_test(&mut self, child: &str) {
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
                    // A notice needs the Turn's durable scope, so emit it only
                    // after the first running Turn has been bound.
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
                self.native_rpc_reply = Some(crate::acp::goal::NativeRpcReply::GoalApplied);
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
                    Some(reply.unwrap_or(crate::acp::goal::NativeRpcReply::Rejected));
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::SettingsUpdated { model, effort } => {
                self.adopt_reported_settings(Some(model), effort);
                // Hydration belongs to the idle owner after handoff. Activation
                // must be able to drain this notification without new requests.
                one(AdapterEvent::IgnoredLate)
            }
            IngressDisposition::DuplicateTerminal => one(AdapterEvent::IgnoredDuplicate),
            IngressDisposition::DuplicateServerRequest { denial: None } => {
                one(AdapterEvent::IgnoredDuplicate)
            }
            IngressDisposition::DuplicateServerRequest {
                denial: Some(bytes),
            } => {
                let request_id = denial_request_id(&bytes)?;
                let frame = OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
                AdapterBatch::new(
                    vec![AdapterEvent::IgnoredDuplicate],
                    vec![AdapterEgress::new(
                        frame,
                        EgressToken::mandatory_deny(request_id, true),
                    )],
                )
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)
            }
        }
    }

    fn translate_event(
        &mut self,
        event: IncomingEvent,
        request_digest: [u8; 32],
    ) -> Result<(AdapterEvent, Option<AdapterEgress>), AdapterRuntimeError> {
        let (event, egress) = match event {
            IncomingEvent::Initialized { capabilities } => {
                let frame = OutboundFrame::new(self.inner.initialized().map_err(map_adapter)?)
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                (
                    AdapterEvent::Initialized { capabilities },
                    Some(AdapterEgress::new(
                        frame,
                        EgressToken::protocol_notification(),
                    )),
                )
            }
            IncomingEvent::SessionReady {
                id,
                current_model,
                current_effort,
            } => (
                {
                    self.snapshots.clear();
                    self.adopt_ready_settings(current_model, current_effort);
                    AdapterEvent::SessionReady {
                        id: identity(id),
                        loaded: false,
                    }
                },
                None,
            ),
            IncomingEvent::SessionLoaded { id } => (
                {
                    self.snapshots.clear();
                    AdapterEvent::SessionReady {
                        id: identity(id),
                        loaded: true,
                    }
                },
                None,
            ),
            IncomingEvent::Models {
                models,
                next_cursor,
            } => self.apply_model_page(models, next_cursor),
            IncomingEvent::Turn { id, state } => (
                {
                    if state.is_terminal() {
                        self.snapshots.clear();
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
            IncomingEvent::Unsupported(payload) => (AdapterEvent::Unsupported(payload), None),
            IncomingEvent::TerminalReason(failure) => (terminal_reason(failure), None),
            IncomingEvent::Error(payload) => (AdapterEvent::Error(payload), None),
        };
        Ok((event, egress))
    }
}

#[cfg(test)]
mod tests;
