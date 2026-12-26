mod held_answers;

use std::collections::HashSet;
use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{AcpChatPage, ItemContent, ItemProjection, OpenRequest};
use sage_ui_model::RailAttention;

pub use self::held_answers::{ANSWER_HOLD, HeldAnswer};
use super::WorkbenchState;
use crate::requests::NumberKeys;
use crate::requests::is_file_change;

#[derive(Default)]
pub struct OpenRequests {
    pub(super) list: Arc<[OpenRequest]>,
    answering: HashSet<String>,
    pub(super) held: Vec<HeldAnswer>,
    peeked_chats: Vec<String>,
    refresh_gen: u64,
    pub(crate) numbers: NumberKeys,
}

impl OpenRequests {
    pub fn list(&self) -> &Arc<[OpenRequest]> {
        &self.list
    }

    pub(super) fn replace_list(&mut self, list: Arc<[OpenRequest]>) {
        self.list = list;
    }

    pub(crate) fn question_in(&self, chat_ids: &[impl AsRef<str>]) -> Option<&str> {
        let request = self.list.iter().find(|request| {
            let (chat, thread) = (&request.item.chat_id, &request.thread_chat_id);
            let mut ids = chat_ids.iter().map(AsRef::as_ref);
            ids.any(|id| id == chat.as_str() || id == thread.as_str())
        })?;
        let ItemContent::PermissionRequest {
            label,
            summary,
            category,
            ..
        } = &request.item.content
        else {
            return None;
        };
        if is_file_change(*category) {
            return summary.as_str().lines().next();
        }
        let mut texts = [summary.as_str(), label.as_str()].into_iter();
        texts.find(|text| !text.trim().is_empty())
    }

    pub fn is_answering(&self, request_id: &str) -> bool {
        self.answering.contains(request_id)
            || self.held.iter().any(|h| h.request_id() == request_id)
    }

    pub fn waiting(&self) -> impl Iterator<Item = &OpenRequest> {
        self.list
            .iter()
            .filter(|open| !self.is_answering(open.request_id.as_str()))
    }

    pub fn held(&self) -> &[HeldAnswer] {
        &self.held
    }

    pub fn peeked_chats(&self) -> &[String] {
        &self.peeked_chats
    }

    pub(super) fn take_held(&mut self, request_id: &str) -> Option<HeldAnswer> {
        let index = self
            .held
            .iter()
            .position(|held| held.request_id() == request_id)?;
        Some(self.held.remove(index))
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
    pub is_plan_approval: bool,
}

impl PermissionTarget {
    pub fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id,
            state: ServerRequestState::Received | ServerRequestState::Asked,
            accepts_deny_reason,
            is_plan_approval,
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
            is_plan_approval: *is_plan_approval,
        })
    }

    pub(super) fn intent(&self, decision: PermissionDecision) -> PermissionDecisionIntent {
        PermissionDecisionIntent {
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            runtime_epoch: self.runtime_epoch,
            request_id: self.request_id.clone(),
            decision,
        }
    }
}

impl WorkbenchState {
    pub fn set_peeked_chats(&mut self, chat_ids: Vec<String>, cx: &mut Context<Self>) {
        if self.open_requests.peeked_chats != chat_ids {
            self.open_requests.peeked_chats = chat_ids;
            cx.notify();
        }
    }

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
        let host_id = self.active_host_id();
        cx.spawn(async move |this, cx| {
            let loaded = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        runtime
                            .open_requests_for_host(host_id)
                            .or_else(|_| runtime.open_requests_for_host(host_id))
                    })
                    .await
            } else {
                runtime.open_requests_on_host(host_id).await
            };
            let _ = this.update(cx, |state, cx| {
                if state.open_requests.refresh_gen != refresh_gen
                    || state.active_host_id() != host_id
                {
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
            self.drop_withdrawn_answers(cx);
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
        self.open_requests.take_held(&request_id);
        cx.notify();
        let started_in = match &decision {
            PermissionDecision::AllowOnce => Some(SessionAccessMode::Ask),
            PermissionDecision::AllowAlways(_) => Some(SessionAccessMode::AcceptEdits),
            _ => None,
        }
        .filter(|_| target.is_plan_approval);
        let intent = target.intent(decision);
        let runtime = self.runtime.clone();
        let host_id = self.host_id_for_chat(target.chat_id.as_str());
        let project_id = target.project_id.as_str().to_owned();
        let chat_id = target.chat_id.as_str().to_owned();
        let (accepted, answer) = tokio::sync::oneshot::channel();
        cx.spawn(async move |this, cx| {
            let result = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move { runtime.resolve_permission_for_host(host_id, intent) })
                    .await
            } else {
                runtime.resolve_permission_on_host(host_id, intent).await
            };
            let _ = accepted.send(result.is_ok());
            let _ = this.update(cx, |state, cx| {
                state.open_requests.answering.remove(&request_id);
                if let Err(error) = result {
                    tracing::warn!(%error, "an answer was refused");
                    state.push_toast("Your answer wasn't sent. Try again or open the chat.", true);
                } else {
                    if let Some(mode) = started_in {
                        state.stop_planning(&chat_id, mode, cx);
                    }
                    let open = state.open_requests.list.iter();
                    let open = open.filter(|open| open.request_id.as_str() != request_id);
                    state.set_open_requests(open.cloned().collect(), cx);
                    if state.chat_pages.contains_key(&chat_id) {
                        state.reload_chat_page(&project_id, &chat_id, cx);
                    }
                    if let Some(prompt) = follow_up {
                        state.reply_to_thread(&project_id, &chat_id, prompt, cx);
                    }
                }
                state.refresh_open_requests(cx);
                cx.notify();
            });
        })
        .detach();
        Some(answer)
    }

    fn stop_planning(
        &mut self,
        chat_id: &str,
        started_in: SessionAccessMode,
        cx: &mut Context<Self>,
    ) {
        self.set_plan_mode(chat_id, false);
        if self.effective_access_mode_for(chat_id, false) == SessionAccessMode::Plan {
            self.select_access_mode_for_chat(chat_id, Some(started_in), cx);
        }
    }

    pub(super) fn decline_open_requests(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Vec<tokio::sync::oneshot::Receiver<bool>> {
        let targets: Vec<_> = (self.chat_pages.get(chat_id).into_iter())
            .flat_map(|loaded| loaded.page.turns.as_slice())
            .flat_map(|turn| turn.items.as_slice())
            .filter_map(PermissionTarget::from_item)
            .collect();
        targets
            .iter()
            .filter_map(|target| self.answer_request(target, PermissionDecision::DENY, None, cx))
            .collect()
    }

    pub fn reply_to_thread(
        &mut self,
        project_id: &str,
        chat_id: &str,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let plan_mode = self.composer_plan_modes.get(chat_id) == Some(&true);
        let idle = self
            .chat_pages
            .get(chat_id)
            .map(|loaded| loaded.view.cancellable_turn_id.is_none());
        let sent = match idle {
            Some(true) => self
                .dispatch_prompt_to_chat(Some(chat_id.to_owned()), prompt.clone(), plan_mode, cx)
                .is_ok(),
            Some(false) => self
                .enqueue_prompt(chat_id, prompt.clone(), plan_mode, Vec::new(), cx)
                .map(|id| self.steer_when_declined(chat_id.to_owned(), id, Vec::new(), cx))
                .is_some(),
            None => {
                self.with_unloaded_page(
                    project_id,
                    chat_id,
                    cx,
                    move |state, project, chat, page, cx| {
                        let sent = page.is_some_and(|page| {
                            state.send_to_unloaded_chat(
                                project,
                                &chat,
                                &page,
                                prompt.clone(),
                                plan_mode,
                                cx,
                            )
                        });
                        if !sent {
                            state.keep_unsent_text(chat, prompt, cx);
                        }
                    },
                );
                return;
            }
        };
        if !sent {
            self.keep_unsent_text(chat_id.to_owned(), prompt, cx);
        }
    }

    pub(crate) fn return_typed_text(
        &mut self,
        chat_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.merge_restored_draft(chat_id, text);
        self.push_toast(
            "The reply you typed is waiting in the chat's text box.",
            false,
        );
        cx.notify();
    }

    fn send_to_unloaded_chat(
        &mut self,
        project_id: String,
        chat_id: &str,
        page: &AcpChatPage,
        prompt: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.chat_selections.contains_key(chat_id) {
            let selection = self.selection_from_page(page, true);
            let Some(selection) = selection.filter(|s| s.harness_id.is_some()) else {
                return false;
            };
            self.insert_chat_selection(chat_id.to_owned(), selection);
        }
        let latest = page.turns.as_slice().first();
        if latest.is_none_or(|turn| turn.state.is_terminal()) && !self.is_chat_busy(chat_id) {
            let queued = self.queued_prompt(chat_id, prompt, plan_mode, Vec::new());
            let sent = self
                .dispatch_queued_entry(Some(project_id), chat_id.to_owned(), &queued, cx)
                .is_ok();
            if let Some(snapshot) = self.pending_sends.get(chat_id).cloned().filter(|_| sent) {
                self.last_send_errors.remove(chat_id);
                let turn = self.build_pending_send_turn(chat_id, &queued.text, &snapshot);
                self.insert_pending_send(chat_id.to_owned(), snapshot, turn);
            }
            return sent;
        }
        let queued = self.queue_prompt_with_plan(chat_id, prompt, plan_mode, cx);
        self.drain_background_queued_chat(&project_id, chat_id, cx);
        queued
    }

    pub(crate) fn keep_unsent_text(
        &mut self,
        chat_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.merge_restored_draft(chat_id, text);
        self.push_toast(
            "Your message could not be sent. It is waiting in the chat's text box.",
            true,
        );
        cx.notify();
    }
}
