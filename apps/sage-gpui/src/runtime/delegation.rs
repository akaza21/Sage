//! GPUI runtime wiring for `sage-agents` cross-harness delegation (`PR-16b`).
//!
//! Supplies `GpuiChildRunner` to `AcpService`, bridges `DelegationNotice` into
//! `BackendEvent::SubthreadsChanged`, and runs startup reconcile after projection bootstrap.

use std::collections::HashSet;
use std::sync::{Arc, Weak, atomic::AtomicBool};

use sage_acp_protocol::contract::ClientIntentId;
use sage_acp_protocol::intent::BindingId;
use sage_acp_service::{
    AdmittedHarness, AdmittedModel, ChatQueueStore as _, ChildOwnerRef, ChildRunner,
    ChildSteerRequest, ChildTurnRequest, DispatchMode, DispatchReceipt, DurableQueuedPrompt,
    QueuedPromptStatus, RunnerError, SubthreadView, summary_to_view,
};
use sage_domain::harness::HarnessDefinition;
use sage_workbench_store::list_delegated_subthreads;

use super::model_discovery::{SendPromptRequest, SteerTurnRequest};
use super::{BackendEvent, BackendRuntime, RuntimeInner};

struct GpuiChildRunner {
    runtime: Weak<RuntimeInner>,
}

impl GpuiChildRunner {
    fn upgrade(&self) -> Result<BackendRuntime, RunnerError> {
        self.runtime
            .upgrade()
            .map(|inner| BackendRuntime { inner })
            .ok_or_else(|| RunnerError::Unavailable("Sage runtime closed".into()))
    }

    fn resolve_binding_id(
        rt: &BackendRuntime,
        project_id: &str,
        chat_id: &str,
        explicit: Option<&str>,
    ) -> Result<String, RunnerError> {
        if let Some(binding) = explicit.filter(|s| !s.trim().is_empty()) {
            return Ok(binding.to_owned());
        }
        if let Ok(page) = rt.load_chat_page(project_id, chat_id)
            && let Some(sid) = page.current_session_id.as_ref()
            && let Some(sess) = page.sessions.as_slice().iter().find(|s| &s.id == sid)
        {
            return Ok(sess.binding_id.as_str().to_owned());
        }
        Err(RunnerError::Unavailable(
            "No harness binding attached to chat".into(),
        ))
    }
}

impl ChildRunner for GpuiChildRunner {
    fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let rt = self.upgrade()?;
        let binding_id = Self::resolve_binding_id(
            &rt,
            &req.project_id,
            &req.chat_id,
            req.binding_id.as_deref(),
        )?;
        let access_mode = rt.resolve_delegated_access_mode(
            &req.project_id,
            &req.chat_id,
            &binding_id,
            req.access_mode,
        );
        let send_req = SendPromptRequest {
            project_id: req.project_id.clone(),
            chat_id: req.chat_id.clone(),
            binding_id,
            model_id: req.model_id,
            effort: req.effort,
            access_mode,
            prompt_text: req.prompt,
            images: Vec::new(),
        };
        let intent_id = ClientIntentId::parse(req.client_intent_id.clone()).ok();
        let cancelled = AtomicBool::new(false);
        rt.inner
            .tokio
            .block_on(rt.send_prompt_with_intent(&send_req, intent_id, &cancelled))
            .map_err(|err| RunnerError::LaunchFailed(err.public_message().to_owned()))?;
        rt.emit(BackendEvent::ProjectionChanged {
            project_id: req.project_id,
            chat_id: req.chat_id,
        });
        Ok(DispatchReceipt {
            receipt_id: req.client_intent_id,
            mode: DispatchMode::StartedTurn,
            queue_position: None,
        })
    }

    fn steer(&self, req: ChildSteerRequest) -> Result<DispatchReceipt, RunnerError> {
        let rt = self.upgrade()?;
        let page = rt
            .load_chat_page(&req.project_id, &req.chat_id)
            .map_err(|_| RunnerError::SteerUnsupported)?;
        let session_id = page
            .current_session_id
            .as_ref()
            .ok_or(RunnerError::SteerUnsupported)?;
        let session = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| &s.id == session_id)
            .ok_or(RunnerError::SteerUnsupported)?;
        let active_turn = page
            .turns
            .as_slice()
            .iter()
            .find(|t| !t.state.is_terminal())
            .ok_or(RunnerError::SteerUnsupported)?;
        let steer_req = SteerTurnRequest {
            project_id: req.project_id.clone(),
            chat_id: req.chat_id.clone(),
            session_id: session_id.as_str().to_owned(),
            turn_id: active_turn.id.as_str().to_owned(),
            binding_id: session.binding_id.as_str().to_owned(),
            queue_id: 0,
            prompt_text: req.prompt,
            images: Vec::new(),
        };
        rt.steer_turn_with_id(&steer_req, Some(&req.client_message_id))
            .map_err(|_| RunnerError::SteerUnsupported)?;
        Ok(DispatchReceipt {
            receipt_id: req.client_message_id,
            mode: DispatchMode::Steered,
            queue_position: None,
        })
    }

    fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let rt = self.upgrade()?;
        let binding_id = Self::resolve_binding_id(
            &rt,
            &req.project_id,
            &req.chat_id,
            req.binding_id.as_deref(),
        )?;
        let queue_pos = rt
            .inner
            .database
            .append_chat_queued_prompt(
                &req.project_id,
                &req.chat_id,
                DurableQueuedPrompt {
                    id: req.client_intent_id.clone(),
                    text: req.prompt,
                    attached_context: Default::default(),
                    binding_id,
                    model_id: req.model_id,
                    status: QueuedPromptStatus::Queued,
                },
            )
            .map_err(|_| RunnerError::QueueFull)?;
        Ok(DispatchReceipt {
            receipt_id: req.client_intent_id,
            mode: DispatchMode::Queued,
            queue_position: Some(queue_pos),
        })
    }

    fn cancel(&self, owner: ChildOwnerRef) -> Result<(), RunnerError> {
        let rt = self.upgrade()?;
        let _ = rt.cancel_pending_send(&owner.chat_id);
        let Ok(page) = rt.load_chat_page(&owner.project_id, &owner.chat_id) else {
            return Ok(());
        };
        let Some(turn) = page
            .turns
            .as_slice()
            .iter()
            .find(|t| !t.state.is_terminal())
        else {
            return Ok(());
        };
        let Some(session) = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == turn.session_id)
        else {
            return Ok(());
        };
        let _ = rt.cancel_turn(
            &owner.project_id,
            &owner.chat_id,
            session.id.as_str(),
            turn.id.as_str(),
            session.binding_id.as_str(),
        );
        Ok(())
    }

    fn admitted_harnesses(&self) -> Vec<AdmittedHarness> {
        let Ok(rt) = self.upgrade() else {
            return Vec::new();
        };
        admitted_harnesses_for(&rt)
    }
}

fn admitted_harnesses_for(rt: &BackendRuntime) -> Vec<AdmittedHarness> {
    let defs = rt.harness_definitions();
    defs.into_iter()
        .filter(|h| h.install_state == "available" && h.binding_id.is_some())
        .map(|h| build_admitted_harness(rt, h))
        .collect()
}

fn build_admitted_harness(rt: &BackendRuntime, def: HarnessDefinition) -> AdmittedHarness {
    let binding_id = def.binding_id.unwrap_or_else(|| def.id.clone());
    let mut models = rt.known_models_for_harness(&def.id);
    if models.is_empty()
        && let Ok(remembered) = rt.inner.settings.remembered_harness_models(&def.id)
    {
        models = remembered;
    }
    let default_model_id = models
        .iter()
        .find(|m| m.is_default == Some(true))
        .or_else(|| models.first())
        .map(|m| m.id.clone());
    let (active_turn_steer, images) = BindingId::new("bindingId", &binding_id)
        .ok()
        .and_then(|bid| rt.inner.acp.resolve_session_binding(&bid).ok())
        .and_then(|admitted| admitted.supported_capabilities().ok())
        .map_or((false, false), |caps| {
            (caps.active_turn_steer, caps.prompt_images)
        });
    AdmittedHarness {
        harness_id: binding_id,
        brand: def.brand,
        display_name: def.name,
        default_model_id,
        models: models
            .into_iter()
            .map(|m| AdmittedModel {
                model_id: m.id,
                display_name: m.name,
                efforts: m.effort_levels.unwrap_or_default(),
                is_default: m.is_default == Some(true),
            })
            .collect(),
        active_turn_steer,
        images,
    }
}

/// Wires `sage-agents` MCP runner, UI change notifications, and startup reconcile.
/// Called after `acknowledge_projection_bootstrap()` in `BackendRuntime::open_in`.
pub(super) fn wire_agents_mcp(inner: &Arc<RuntimeInner>) {
    inner.acp.enable_agents_mcp();
    inner.acp.set_child_runner(Arc::new(GpuiChildRunner {
        runtime: Arc::downgrade(inner),
    }));
    let tx = inner.events.clone();
    inner.acp.set_delegation_notice_sink(Arc::new(move |ev| {
        let _ = tx.send(BackendEvent::SubthreadsChanged {
            project_id: ev.project_id,
            parent_chat_id: ev.parent_chat_id,
        });
    }));

    // Run crash-recovery reconcile immediately with empty missing-bindings; harness
    // discovery runs asynchronously and reconciles truly missing bindings once settled.
    let delegation = inner.acp.delegation().clone();
    inner.tokio.spawn(async move {
        let _ = delegation.reconcile_on_startup(HashSet::new()).await;
    });
}

impl BackendRuntime {
    /// Reconciles delegated subthreads whose parent binding is confirmed missing after
    /// CLI harness discovery settles (never runs while harnesses are still `"detecting"`).
    pub(super) fn reconcile_missing_delegation_bindings(&self) {
        let missing_bindings: HashSet<String> = self
            .inner
            .harnesses
            .onboarding_definitions()
            .into_iter()
            .filter(|h| h.install_state != "available" && h.install_state != "detecting")
            .filter_map(|h| h.binding_id)
            .collect();
        if missing_bindings.is_empty() {
            return;
        }
        let delegation = self.inner.acp.delegation().clone();
        self.inner.tokio.spawn(async move {
            let _ = delegation.reconcile_on_startup(missing_bindings).await;
        });
    }
    /// Lists delegated Sage-run subthreads owned by `parent_chat_id` (bounded at 64 in SQLite).
    /// Runs cheap SQLite + in-memory definition lookup only; full display identity is resolved
    /// in the UI catalog so this stays fast off the UI thread with zero binding resolution.
    pub fn list_delegated_subthreads(
        &self,
        project_id: &str,
        parent_chat_id: &str,
    ) -> Vec<SubthreadView> {
        let Ok(rows) = list_delegated_subthreads(
            &self.inner.database,
            project_id,
            Some(parent_chat_id),
            false,
        ) else {
            return Vec::new();
        };
        if rows.is_empty() {
            return Vec::new();
        }
        let defs = self.harness_definitions();
        rows.into_iter()
            .map(|summary| {
                let stalled = self
                    .inner
                    .acp
                    .delegation()
                    .is_stalled(&summary.child_chat_id);
                let brand = summary.binding_id.as_deref().and_then(|bid| {
                    defs.iter()
                        .find(|d| d.binding_id.as_deref() == Some(bid) || d.id == bid)
                        .and_then(|d| d.brand)
                });
                summary_to_view(summary, brand, None, stalled)
            })
            .collect()
    }

    /// F1: approves a queued `spawnApproval` sub-agent (optionally allowing future non-write
    /// spawns on the same parent chat) off the UI thread.
    pub fn approve_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            let res = rt
                .inner
                .acp
                .delegation()
                .approve_spawn(
                    project_id.clone(),
                    parent_chat_id.clone(),
                    child_chat_id,
                    allow_for_chat,
                )
                .await;
            if let Err(err) = res {
                rt.emit(BackendEvent::Toast {
                    message: format!("Approve sub-agent failed: {}", err.message),
                    is_error: true,
                });
            } else {
                rt.emit(BackendEvent::SubthreadsChanged {
                    project_id,
                    parent_chat_id,
                });
            }
        });
    }

    /// F1: declines a queued `spawnApproval` sub-agent (`cancelled` / `spawnDeclined`) off the UI thread.
    pub fn decline_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            let res = rt
                .inner
                .acp
                .delegation()
                .decline_spawn(project_id.clone(), parent_chat_id.clone(), child_chat_id)
                .await;
            if let Err(err) = res {
                rt.emit(BackendEvent::Toast {
                    message: format!("Decline sub-agent failed: {}", err.message),
                    is_error: true,
                });
            } else {
                rt.emit(BackendEvent::SubthreadsChanged {
                    project_id,
                    parent_chat_id,
                });
            }
        });
    }

    /// Cancels a delegated Sage-run child subthread (and descendants) off the UI thread.
    pub fn cancel_delegated_subthread_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            let res = rt
                .inner
                .acp
                .delegation()
                .cancel_subthread(
                    project_id.clone(),
                    parent_chat_id.clone(),
                    child_chat_id,
                    true,
                    "userStopped".into(),
                    true,
                )
                .await;
            if let Err(err) = res {
                rt.emit(BackendEvent::Toast {
                    message: format!("Stop sub-agent failed: {}", err.message),
                    is_error: true,
                });
            } else {
                rt.emit(BackendEvent::SubthreadsChanged {
                    project_id,
                    parent_chat_id,
                });
            }
        });
    }
}
