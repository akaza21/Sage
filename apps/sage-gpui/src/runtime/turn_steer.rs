//! Native mid-turn continuous steering (`steer_turn_async` / `steer_turn_with_id`)
//! extracted from `turn_ops.rs` so both modules stay below the 400-line production cap.

use sage_acp_protocol::contract::{RequiredText, SageTurnId};
use sage_acp_protocol::intent::BindingId;
use sage_acp_runtime::HostSteerIntent;
use sage_core::error::AppResult;

use super::model_discovery::{SaveFirst, SteerTurnRequest};
use super::turn_ops::build_session_prompt;
use super::{BackendEvent, BackendRuntime, invalid_request};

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
                rt.chat_changed(&req.project_id, &req.chat_id);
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
