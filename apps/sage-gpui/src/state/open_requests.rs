use std::collections::HashSet;
use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{ItemContent, ItemProjection, OpenRequest};
use sage_ui_model::RailAttention;

use super::WorkbenchState;

#[derive(Default)]
pub struct OpenRequests {
    list: Arc<[OpenRequest]>,
    answering: HashSet<String>,
    refresh_gen: u64,
}

impl OpenRequests {
    pub fn list(&self) -> &Arc<[OpenRequest]> {
        &self.list
    }

    pub fn is_answering(&self, request_id: &str) -> bool {
        self.answering.contains(request_id)
    }
}

pub fn open_request_attention(list: &[OpenRequest], chat_id: &str) -> Option<RailAttention> {
    list.iter()
        .find(|r| r.item.chat_id.as_str() == chat_id || r.thread_chat_id.as_str() == chat_id)
        .map(|request| match &request.item.content {
            ItemContent::PermissionRequest {
                user_input: Some(input),
                ..
            } if !input.is_confirmation() => RailAttention::Input,
            _ => RailAttention::Approval,
        })
}

#[derive(Clone)]
pub struct PermissionTarget {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
    pub accepts_deny_reason: bool,
}

impl PermissionTarget {
    pub fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id,
            state: ServerRequestState::Received | ServerRequestState::Asked,
            accepts_deny_reason,
            ..
        } = &item.content
        else {
            return None;
        };
        Some(Self {
            project_id: item.project_id.clone(),
            chat_id: item.chat_id.clone(),
            session_id: item.session_id.clone(),
            turn_id: item.turn_id.clone(),
            runtime_epoch: item.runtime_epoch,
            request_id: request_id.clone(),
            accepts_deny_reason: *accepts_deny_reason,
        })
    }
}

impl WorkbenchState {
    pub fn settled_chat_ids(&self) -> HashSet<String> {
        let mut settled = self.done_chat_ids.clone();
        for request in self.open_requests.list.iter() {
            settled.remove(request.item.chat_id.as_str());
            settled.remove(request.thread_chat_id.as_str());
        }
        settled
    }

    pub fn refresh_open_requests(&mut self, cx: &mut Context<Self>) {
        self.open_requests.refresh_gen = self.open_requests.refresh_gen.wrapping_add(1);
        let refresh_gen = self.open_requests.refresh_gen;
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { runtime.open_requests().or_else(|_| runtime.open_requests()) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.open_requests.refresh_gen != refresh_gen {
                    return;
                }
                match loaded {
                    Ok(list) => state.set_open_requests(list, cx),
                    Err(error) => tracing::warn!(%error, "open requests could not be loaded"),
                }
            });
        })
        .detach();
    }

    fn set_open_requests(&mut self, list: Arc<[OpenRequest]>, cx: &mut Context<Self>) {
        if self.open_requests.list != list {
            self.open_requests.list = list;
            self.rail_revision = self.rail_revision.wrapping_add(1);
            cx.notify();
        }
    }

    pub fn answer_request(
        &mut self,
        target: &PermissionTarget,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        let request_id = target.request_id.as_str().to_owned();
        if !self.open_requests.answering.insert(request_id.clone()) {
            return None;
        }
        cx.notify();
        let intent = PermissionDecisionIntent {
            project_id: target.project_id.clone(),
            chat_id: target.chat_id.clone(),
            session_id: target.session_id.clone(),
            turn_id: target.turn_id.clone(),
            runtime_epoch: target.runtime_epoch,
            request_id: target.request_id.clone(),
            decision,
        };
        let runtime = self.runtime.clone();
        let project_id = target.project_id.as_str().to_owned();
        let chat_id = target.chat_id.as_str().to_owned();
        let (accepted, answer) = tokio::sync::oneshot::channel();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { runtime.resolve_permission(intent) })
                .await;
            let _ = accepted.send(result.is_ok());
            let _ = this.update(cx, |state, cx| {
                state.open_requests.answering.remove(&request_id);
                if let Err(error) = result {
                    state.push_toast(format!("Permission failed: {error}"), true);
                } else {
                    if state.chat_pages.contains_key(&chat_id) {
                        state.reload_chat_page(&project_id, &chat_id, cx);
                    }
                    if let Some(prompt) = follow_up {
                        state.send_after_answer(&project_id, &chat_id, prompt, cx);
                    }
                }
                state.refresh_open_requests(cx);
                cx.notify();
            });
        })
        .detach();
        Some(answer)
    }

    fn send_after_answer(
        &mut self,
        project_id: &str,
        chat_id: &str,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let idle = self
            .chat_pages
            .get(chat_id)
            .map(|loaded| loaded.view.cancellable_turn_id.is_none());
        if idle == Some(true) {
            let _ = self.dispatch_prompt_to_chat(Some(chat_id.to_owned()), prompt, false, cx);
        } else if self.queue_prompt(chat_id, prompt, cx) && idle.is_none() {
            self.drain_background_queued_chat(project_id, chat_id, cx);
        }
    }
}
