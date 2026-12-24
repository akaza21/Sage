//! Native mid-turn continuous steering (`steer_turn_async` / `steer_turn_with_id`)
//! extracted from `turn_ops.rs` so both modules stay below the 400-line production cap.

use sage_acp_protocol::contract::{
    RequiredText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostSteerIntent;
use sage_core::error::{AppError, AppResult};

use super::model_discovery::{SaveFirst, SteerTurnRequest};
use super::turn_ops::build_session_prompt;
use super::{BackendEvent, BackendRuntime};

fn bad_req(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

impl BackendRuntime {
    /// Dispatches a continuous mid-turn follow-up via native `dispatch_session_steer` when the
    /// active harness supports `active_turn_steer`; emits `SteerAccepted` (removing the
    /// `↳ Waiting to be read` badge) or `SteerFallback` (letting turn-end drain deliver it).
    pub fn steer_turn_async(&self, req: SteerTurnRequest, save_first: SaveFirst) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            let _ = tokio::task::spawn_blocking(save_first).await;
            if rt.steer_turn_with_id(&req, None).is_ok() {
                rt.emit(BackendEvent::SteerAccepted {
                    chat_id: req.chat_id.clone(),
                    queue_id: req.queue_id,
                });
                rt.emit(BackendEvent::ProjectionChanged {
                    project_id: req.project_id,
                    chat_id: req.chat_id,
                });
            } else {
                rt.emit(BackendEvent::SteerFallback {
                    chat_id: req.chat_id,
                    queue_id: req.queue_id,
                });
            }
        });
    }

    pub(super) fn steer_turn_with_id(
        &self,
        req: &SteerTurnRequest,
        explicit_message_id: Option<&str>,
    ) -> AppResult<()> {
        if req.plans_under.is_some()
            && self.turn_access(&req.session_id, &req.turn_id)? != req.plans_under
        {
            return Err(bad_req("the running Turn is not planning"));
        }
        let project_id = SageProjectId::parse(&req.project_id).map_err(bad_req)?;
        let chat_id = SageChatId::parse(&req.chat_id).map_err(bad_req)?;
        let session_id = SageAgentSessionId::parse(&req.session_id).map_err(bad_req)?;
        let turn_id = SageTurnId::parse(&req.turn_id).map_err(bad_req)?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(bad_req)?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| bad_req("No active epoch to steer."))?;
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
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(bad_req)?;
        let msg_id = explicit_message_id
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let client_message_id = RequiredText::new("clientMessageId", msg_id).map_err(bad_req)?;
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
