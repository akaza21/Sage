//! Host-side wiring for `sage-agents` cross-harness delegation (`HostChildRunner`).

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};

use sage_acp_protocol::contract::ClientIntentId;
use sage_acp_service::{
    AdmittedHarness, ChatQueueStore as _, ChildOwnerRef, ChildRunner, ChildSteerRequest,
    ChildTurnRequest, DispatchMode, DispatchReceipt, DurableQueuedPrompt, QueuedPromptStatus,
    RunnerError, SubthreadView, summary_to_view,
};
use sage_core::error::AppResult;
use sage_host_protocol::event::HostEvent;
use sage_workbench_store::list_delegated_subthreads;

use crate::acp_ops::{SendPromptRequest, SteerTurnRequest};
use crate::local_engine::{EngineInner, LocalHostEngine};

struct HostChildRunner {
    engine: Weak<EngineInner>,
}

impl HostChildRunner {
    fn upgrade(&self) -> Result<LocalHostEngine, RunnerError> {
        self.engine
            .upgrade()
            .map(LocalHostEngine::from_inner)
            .ok_or_else(|| RunnerError::Unavailable("Sage host runtime closed".into()))
    }

    fn resolve_binding_id(
        engine: &LocalHostEngine,
        project_id: &str,
        chat_id: &str,
        explicit: Option<&str>,
    ) -> Result<String, RunnerError> {
        if let Some(binding) = explicit.filter(|s| !s.trim().is_empty()) {
            return Ok(binding.to_owned());
        }
        if let Ok(page) = engine.load_chat_page(project_id, chat_id)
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

impl ChildRunner for HostChildRunner {
    fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let engine = self.upgrade()?;
        let binding_id = Self::resolve_binding_id(
            &engine,
            &req.project_id,
            &req.chat_id,
            req.binding_id.as_deref(),
        )?;
        let access_mode = engine
            .resolve_delegated_access_mode(
                &req.project_id,
                &req.chat_id,
                &binding_id,
                req.access_mode,
            )
            .map_err(|err| RunnerError::LaunchFailed(err.public_message().to_owned()))?;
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
        engine
            .tokio_handle()
            .block_on(engine.send_prompt_with_intent(&send_req, intent_id, &cancelled))
            .map_err(|err| RunnerError::LaunchFailed(err.public_message().to_owned()))?;
        engine.emit(HostEvent::ProjectionChanged {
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
        let engine = self.upgrade()?;
        let page = engine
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
            plans_under: None,
        };
        engine
            .steer_turn_with_id(&steer_req, Some(&req.client_message_id))
            .map_err(|_| RunnerError::SteerUnsupported)?;
        Ok(DispatchReceipt {
            receipt_id: req.client_message_id,
            mode: DispatchMode::Steered,
            queue_position: None,
        })
    }

    fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let engine = self.upgrade()?;
        let binding_id = Self::resolve_binding_id(
            &engine,
            &req.project_id,
            &req.chat_id,
            req.binding_id.as_deref(),
        )?;
        let queue_pos = engine
            .database()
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
        let engine = self.upgrade()?;
        if engine.is_send_in_flight(&owner.chat_id) {
            engine.cancel_pending_send(&owner.chat_id);
        } else if let Some((session_id, turn_id, binding_id)) =
            engine.open_turn(&owner.project_id, &owner.chat_id)
        {
            let _ = engine.cancel_turn(
                &owner.project_id,
                &owner.chat_id,
                &session_id,
                &turn_id,
                &binding_id,
            );
        }
        Ok(())
    }

    fn admitted_harnesses(&self) -> Vec<AdmittedHarness> {
        let Ok(engine) = self.upgrade() else {
            return Vec::new();
        };
        crate::acp_turn_access::admitted_harnesses_for(&engine)
    }
}

pub(crate) fn wire_agents_mcp(
    inner: &Arc<EngineInner>,
    ready_tx: tokio::sync::watch::Sender<bool>,
) {
    inner.acp.enable_agents_mcp();
    inner.acp.set_child_runner(Arc::new(HostChildRunner {
        engine: Arc::downgrade(inner),
    }));
    let emit = Arc::clone(&inner.emit);
    inner.acp.set_delegation_notice_sink(Arc::new(move |ev| {
        emit(HostEvent::SubthreadsChanged {
            project_id: ev.project_id,
            parent_chat_id: ev.parent_chat_id,
        });
    }));

    let delegation = inner.acp.delegation().clone();
    inner.tokio.spawn(async move {
        let _ = delegation.reconcile_on_startup(HashSet::new()).await;
        let _ = ready_tx.send(true);
    });
}

impl LocalHostEngine {
    pub(crate) fn reconcile_missing_delegation_bindings(&self) {
        use std::sync::atomic::Ordering;
        if self
            .inner
            .startup_reconcile_done
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let missing_bindings: HashSet<String> = self
            .inner
            .harnesses
            .onboarding_definitions()
            .into_iter()
            .filter(|h| h.install_state == "notInstalled")
            .filter_map(|h| h.binding_id)
            .collect();
        if missing_bindings.is_empty() {
            return;
        }
        let delegation = self.inner.acp.delegation().clone();
        let mut ready_rx = self.inner.startup_reconcile_ready.clone();
        self.inner.tokio.spawn(async move {
            let _ = ready_rx.wait_for(|done| *done).await;
            let _ = delegation
                .reconcile_missing_bindings(missing_bindings)
                .await;
        });
    }

    pub fn list_delegated_subthreads(
        &self,
        project_id: &str,
        parent_chat_id: &str,
    ) -> Vec<SubthreadView> {
        self.load_delegated_subthreads(project_id, parent_chat_id)
            .unwrap_or_default()
    }

    pub fn load_delegated_subthreads(
        &self,
        project_id: &str,
        parent_chat_id: &str,
    ) -> AppResult<Vec<SubthreadView>> {
        let rows =
            list_delegated_subthreads(self.database(), project_id, Some(parent_chat_id), false)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let defs = self.harness_definitions();
        Ok(rows
            .into_iter()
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
            .collect())
    }

    fn spawn_delegation_action<F, Fut>(
        &self,
        project_id: String,
        parent_chat_id: String,
        err_prefix: &'static str,
        op: F,
    ) where
        F: FnOnce(sage_acp_service::DelegationHandle, String, String) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), sage_acp_service::DelegationError>>
            + Send
            + 'static,
    {
        let engine = self.clone();
        self.inner.tokio.spawn(async move {
            let delegation = engine.inner.acp.delegation().clone();
            match op(delegation, project_id.clone(), parent_chat_id.clone()).await {
                Err(err) => engine.emit(HostEvent::Toast {
                    message: format!("{err_prefix}: {}", err.message),
                    is_error: true,
                }),
                Ok(()) => engine.emit(HostEvent::SubthreadsChanged {
                    project_id,
                    parent_chat_id,
                }),
            }
        });
    }

    pub fn approve_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) {
        self.spawn_delegation_action(
            project_id,
            parent_chat_id,
            "Approve sub-agent failed",
            move |d, pid, parent| async move {
                d.approve_spawn(pid, parent, child_chat_id, allow_for_chat)
                    .await
                    .map(|_| ())
            },
        );
    }

    pub fn decline_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        self.spawn_delegation_action(
            project_id,
            parent_chat_id,
            "Decline sub-agent failed",
            move |d, pid, parent| async move {
                d.decline_spawn(pid, parent, child_chat_id)
                    .await
                    .map(|_| ())
            },
        );
    }

    pub fn cancel_delegated_subthread_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        self.spawn_delegation_action(
            project_id,
            parent_chat_id,
            "Stop sub-agent failed",
            move |d, pid, parent| async move {
                d.cancel_subthread(pid, parent, child_chat_id, true, "userStopped".into(), true)
                    .await
                    .map(|_| ())
            },
        );
    }
}
