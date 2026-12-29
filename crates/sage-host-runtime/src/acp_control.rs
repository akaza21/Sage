//! Turn cancellation, permission resolution, goal mutations, and continuous steering.

use sage_acp_core::GoalAction;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, RequiredText, SageAgentSessionId, SageChatId, SageProjectId,
    SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostCancelIntent, HostSteerIntent};
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::AcpChatPage;
use sage_acp_store::OpenRequest;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;

use crate::acp_ops::SteerTurnRequest;
use crate::acp_prompts::{build_goal_command_prompt, build_session_prompt, prompt_intent};
use crate::acp_session::{SaveFirst, invalid_request};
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
        let session = page.session(&turn.session_id)?;
        Some((
            session.id.as_str().to_owned(),
            turn.id.as_str().to_owned(),
            session.binding_id.as_str().to_owned(),
        ))
    }

    pub(crate) fn running_session(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
    ) -> AppResult<(AcpChatPage, RuntimeOwner)> {
        let project_id = SageProjectId::parse(project_id).map_err(invalid_request)?;
        let chat_id = SageChatId::parse(chat_id).map_err(invalid_request)?;
        let session_id = SageAgentSessionId::parse(session_id).map_err(invalid_request)?;
        let page = self.fresh_page(&project_id, &chat_id)?;
        let owner = page
            .session_owner(&session_id)
            .ok_or_else(|| invalid_request("Session not active."))?;
        Ok((page, owner))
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
        let (_, owner) = self.running_session(project_id, chat_id, session_id)?;
        let intent = HostCancelIntent {
            owner,
            turn_id: SageTurnId::parse(turn_id).map_err(invalid_request)?,
            client_intent_id: ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        let binding = BindingId::new("bindingId", binding_id).map_err(invalid_request)?;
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
            emit_engine.chat_changed(&project_id, &chat_id);
            emit_engine.subthreads_changed(project_id, chat_id);
            match res {
                Ok(Ok(())) => {}
                Ok(Err(err)) => tracing::warn!(%err, "cancel_turn_async returned error"),
                Err(err) => emit_engine.report_failure(format!("Could not stop the agent: {err}")),
            }
        });
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        if matches!(intent.decision, PermissionDecision::Deny(_))
            && self.skip_ended_question(&intent.request_id)?
        {
            return Ok(());
        }
        self.inner
            .acp
            .resolve_permission_decision(intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("permission failed: {e:?}")))
    }

    /// Closes a question that is still open after its turn. False for any other request.
    pub(crate) fn skip_ended_question(&self, request_id: &SageServerRequestId) -> AppResult<bool> {
        let open = self.open_requests()?;
        let mut ended = open.iter().filter(|request| request.outlives_its_turn());
        let is_ended = ended.any(|request| request.request_id == *request_id);
        if is_ended {
            self.settings().skip_question(request_id.as_str())?;
            self.emit(HostEvent::OpenRequestsChanged);
        }
        Ok(is_ended)
    }

    pub(crate) fn leave_out_skipped_questions(
        &self,
        requests: &mut Vec<OpenRequest>,
    ) -> AppResult<()> {
        if requests.iter().any(OpenRequest::outlives_its_turn) {
            let skipped = self.settings().skipped_questions()?;
            let is_skipped = |id: &str| skipped.iter().any(|skipped| skipped == id);
            requests.retain(|request| {
                !request.outlives_its_turn() || !is_skipped(request.request_id.as_str())
            });
        }
        Ok(())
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
                let (page, owner) = engine.running_session(&project_id, &chat_id, &session_id)?;
                let session = page
                    .session(&owner.session_id)
                    .ok_or_else(|| invalid_request("Session not found."))?;
                if let Some(goal_cmd) = engine
                    .inner
                    .acp
                    .mutate_goal(owner.clone(), action)
                    .map_err(|e| invalid_request(format!("Goal update failed: {e}")))?
                {
                    let prompt = build_goal_command_prompt(&goal_cmd)?;
                    let intent = prompt_intent(
                        owner,
                        page.projection_revision,
                        ClientIntentId::new(),
                        prompt,
                        SessionAccessMode::Ask,
                    )?;
                    engine
                        .inner
                        .acp
                        .dispatch_session_turn(&session.binding_id, intent)
                        .map_err(|e| {
                            AppError::InvalidRequest(format!("Goal command dispatch failed: {e:?}"))
                        })?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => engine.chat_changed(&project_id, &chat_id),
                Err(err) => engine.report_failure(err.to_string()),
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
                engine.chat_changed(&req.project_id, &req.chat_id);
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
            return Err(invalid_request("the running Turn is not planning"));
        }
        let turn_id = SageTurnId::parse(&req.turn_id).map_err(invalid_request)?;
        let (_, owner) = self.running_session(&req.project_id, &req.chat_id, &req.session_id)?;
        let prompt = build_session_prompt(
            &self.inner,
            &owner,
            &req.binding_id,
            &req.prompt_text,
            &req.images,
        )?;
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(invalid_request)?;
        let msg_id = explicit_message_id
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let client_message_id =
            RequiredText::new("clientMessageId", msg_id).map_err(invalid_request)?;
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
            .map_err(|_| invalid_request("steer unavailable"))
    }
}
