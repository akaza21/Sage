//! Turn cancellation, permission resolution, goal mutations, and continuous steering.

use sage_acp_core::GoalAction;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RequiredText, SageAgentSessionId, SageChatId, SageProjectId,
    SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostCancelIntent, HostPromptIntent, HostSteerIntent};
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::PrepareTurnCommand;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;

use crate::acp_ops::SteerTurnRequest;
use crate::acp_prompts::{build_goal_command_prompt, build_session_prompt};
use crate::acp_session::{SaveFirst, invalid_request as invalid};
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub(crate) fn open_turn(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Option<(String, String, String)> {
        let page = self.load_chat_page(project_id, chat_id).ok()?;
        let turn = page
            .turns
            .as_slice()
            .iter()
            .find(|t| !t.state.is_terminal())?;
        let session = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == turn.session_id)?;
        Some((
            session.id.as_str().to_owned(),
            turn.id.as_str().to_owned(),
            session.binding_id.as_str().to_owned(),
        ))
    }

    pub fn cancel_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        binding_id: &str,
    ) -> AppResult<()> {
        let _held = self.hold_sends(chat_id);
        let project_id = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat_id = SageChatId::parse(chat_id).map_err(invalid)?;
        let session_id = SageAgentSessionId::parse(session_id).map_err(invalid)?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(invalid)?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| invalid("Session has no active runtime epoch to cancel."))?;
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        let intent = HostCancelIntent {
            owner,
            turn_id: SageTurnId::parse(turn_id).map_err(invalid)?,
            client_intent_id: ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        let binding = BindingId::new("bindingId", binding_id).map_err(invalid)?;
        self.inner
            .acp
            .dispatch_session_cancel(&binding, intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("cancel failed: {e:?}")))
    }

    pub fn cancel_turn_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        binding_id: String,
    ) {
        let engine = self.clone();
        let emit_engine = self.clone();
        let held = self.hold_sends(&chat_id);
        self.inner.tokio.spawn(async move {
            let pid = project_id.clone();
            let cid = chat_id.clone();
            let res = tokio::task::spawn_blocking(move || {
                engine.cancel_turn(&pid, &cid, &session_id, &turn_id, &binding_id)
            })
            .await;
            drop(held);
            let _ = emit_engine
                .inner
                .acp
                .delegation()
                .cancel_descendants(project_id.clone(), chat_id.clone(), "parentStopped".into())
                .await;
            emit_engine.emit(HostEvent::ProjectionChanged {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
            });
            emit_engine.emit(HostEvent::SubthreadsChanged {
                project_id,
                parent_chat_id: chat_id,
            });
            match res {
                Ok(Ok(())) => {}
                Ok(Err(err)) => tracing::warn!(%err, "cancel_turn_async returned error"),
                Err(err) => emit_engine.emit(HostEvent::Toast {
                    message: format!("Stop failed: {err}"),
                    is_error: true,
                }),
            }
        });
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        self.inner
            .acp
            .resolve_permission_decision(intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("permission failed: {e:?}")))
    }

    pub fn mutate_goal_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        action: GoalAction,
    ) {
        let engine = self.clone();
        self.inner.tokio.spawn(async move {
            let res: AppResult<()> = (|| {
                let pid = SageProjectId::parse(&project_id).map_err(invalid)?;
                let cid = SageChatId::parse(&chat_id).map_err(invalid)?;
                let sid = SageAgentSessionId::parse(&session_id).map_err(invalid)?;
                let page = engine
                    .inner
                    .acp
                    .load_chat_page(pid.clone(), cid.clone(), None)
                    .map_err(invalid)?;
                let session = page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| invalid("Session not found."))?;
                let epoch = session
                    .runtime_epoch
                    .ok_or_else(|| invalid("Session not active."))?;
                let binding = session.binding_id.clone();
                let owner = RuntimeOwner {
                    project_id: pid,
                    chat_id: cid,
                    session_id: sid,
                    runtime_epoch: epoch,
                };
                if let Some(goal_cmd) = engine
                    .inner
                    .acp
                    .mutate_goal(owner.clone(), action)
                    .map_err(|e| invalid(format!("Goal update failed: {e}")))?
                {
                    let prompt = build_goal_command_prompt(&goal_cmd)?;
                    let generation = ProjectGeneration::new(1).map_err(invalid)?;
                    let intent = HostPromptIntent {
                        command: PrepareTurnCommand {
                            project_id: owner.project_id,
                            project_generation: generation,
                            chat_id: owner.chat_id,
                            session_id: owner.session_id,
                            runtime_epoch: owner.runtime_epoch,
                            expected_projection_revision: page.projection_revision,
                            client_intent_id: ClientIntentId::new(),
                            prompt,
                            now_millis: sage_core::time::now_millis(),
                        },
                        access_mode: SessionAccessMode::Ask,
                    };
                    engine
                        .inner
                        .acp
                        .dispatch_session_turn(&binding, intent)
                        .map_err(|e| {
                            AppError::InvalidRequest(format!("Goal command dispatch failed: {e:?}"))
                        })?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => engine.emit(HostEvent::ProjectionChanged {
                    project_id,
                    chat_id,
                }),
                Err(err) => engine.emit(HostEvent::Toast {
                    message: err.to_string(),
                    is_error: true,
                }),
            }
        });
    }

    pub fn steer_turn_async(&self, req: SteerTurnRequest, save_first: SaveFirst) {
        let engine = self.clone();
        self.inner.tokio.spawn(async move {
            let _ = tokio::task::spawn_blocking(save_first).await;
            if engine.steer_turn_with_id(&req, None).is_ok() {
                engine.emit(HostEvent::SteerAccepted {
                    chat_id: req.chat_id.clone(),
                    queue_id: req.queue_id,
                });
                engine.emit(HostEvent::ProjectionChanged {
                    project_id: req.project_id,
                    chat_id: req.chat_id,
                });
            } else {
                engine.emit(HostEvent::SteerFallback {
                    chat_id: req.chat_id,
                    queue_id: req.queue_id,
                });
            }
        });
    }

    pub fn steer_turn_with_id(
        &self,
        req: &SteerTurnRequest,
        explicit_message_id: Option<&str>,
    ) -> AppResult<()> {
        if req.plans_under.is_some()
            && self.turn_access(&req.session_id, &req.turn_id)? != req.plans_under
        {
            return Err(invalid("the running Turn is not planning"));
        }
        let project_id = SageProjectId::parse(&req.project_id).map_err(invalid)?;
        let chat_id = SageChatId::parse(&req.chat_id).map_err(invalid)?;
        let session_id = SageAgentSessionId::parse(&req.session_id).map_err(invalid)?;
        let turn_id = SageTurnId::parse(&req.turn_id).map_err(invalid)?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(invalid)?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| invalid("No active epoch to steer."))?;
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        let prompt = build_session_prompt(
            &self.inner,
            &owner,
            &req.binding_id,
            &req.prompt_text,
            &req.images,
        )?;
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(invalid)?;
        let msg_id = explicit_message_id
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let client_message_id = RequiredText::new("clientMessageId", msg_id).map_err(invalid)?;
        self.inner
            .acp
            .dispatch_session_steer(
                &binding,
                HostSteerIntent {
                    owner,
                    turn_id,
                    prompt,
                    client_message_id,
                },
            )
            .map(|_| ())
            .map_err(|_| AppError::InvalidRequest("steer unavailable".into()))
    }
}
