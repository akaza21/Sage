mod held_answers;
mod multi_host;
mod reply;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{SageServerRequestId, SageTurnId};
use sage_acp_protocol::intent::user_input::UserInputRequest;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{ItemContent, ItemProjection, OpenRequest};
use sage_host_protocol::id::HostId;
use sage_ui_model::RailAttention;

pub use self::held_answers::{ANSWER_HOLD, HeldAnswer};
use super::WorkbenchState;
use crate::requests::NumberKeys;
use crate::requests::is_file_change;

const MAX_ANSWERED: usize = 32;

#[derive(Default)]
pub struct OpenRequests {
    pub(super) list: Arc<[OpenRequest]>,
    answering: HashSet<String>,
    answered: VecDeque<String>,
    pub(super) held: Vec<HeldAnswer>,
    peeked_chats: Vec<String>,
    refresh_gen: u64,
    pub(crate) loaded: bool,
    pub(crate) numbers: NumberKeys,
}

impl OpenRequests {
    pub fn list(&self) -> &Arc<[OpenRequest]> {
        &self.list
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub(super) fn replace_list(&mut self, list: Arc<[OpenRequest]>) {
        self.list = list;
        self.loaded = true;
    }

    pub(super) fn take_requests(&mut self) -> Self {
        Self {
            list: std::mem::take(&mut self.list),
            loaded: std::mem::take(&mut self.loaded),
            ..Self::default()
        }
    }

    pub(super) fn show_requests(&mut self, requests: Self) {
        (self.list, self.loaded) = (requests.list, requests.loaded);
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
            user_input,
            ..
        } = &request.item.content
        else {
            return None;
        };
        let asked = user_input
            .as_deref()
            .filter(|input| !input.is_confirmation())
            .and_then(|input| input.questions.as_slice().first())
            .map(|question| question.question.as_str().trim())
            .filter(|question| !question.is_empty());
        if asked.is_some() {
            return asked;
        }
        if is_file_change(*category) {
            return summary.as_str().lines().next();
        }
        let mut texts = [summary.as_str(), label.as_str()].into_iter();
        texts.find(|text| !text.trim().is_empty())
    }

    pub fn is_answering(&self, request_id: &str) -> bool {
        self.answering.contains(request_id)
            || self.was_answered(request_id)
            || self.held.iter().any(|h| h.request_id() == request_id)
    }

    fn finish_answer(&mut self, request_id: String) {
        self.answering.remove(&request_id);
        self.answered.push_back(request_id);
        if self.answered.len() > MAX_ANSWERED {
            self.answered.pop_front();
        }
    }

    fn was_answered(&self, request_id: &str) -> bool {
        self.answered.iter().any(|id| id == request_id)
            && !(self.list.iter()).any(|open| open.request_id.as_str() == request_id)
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
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub request_id: SageServerRequestId,
    pub accepts_deny_reason: bool,
    pub is_plan_approval: bool,
    pub left_open: Option<Box<UserInputRequest>>,
}

impl PermissionTarget {
    pub fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            state: ServerRequestState::Received | ServerRequestState::Asked,
            ..
        } = &item.content
        else {
            return None;
        };
        Self::of_listed(item)
    }

    /// The target of a listed request, which can be a question left open by an ended turn.
    pub(crate) fn of_listed(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id,
            accepts_deny_reason,
            is_plan_approval,
            user_input,
            ..
        } = &item.content
        else {
            return None;
        };
        let left_open = user_input.clone().filter(|_| item.is_question_left_open());
        Some(Self {
            owner: item.owner(),
            turn_id: item.turn_id.clone(),
            request_id: request_id.clone(),
            accepts_deny_reason: *accepts_deny_reason,
            is_plan_approval: *is_plan_approval,
            left_open,
        })
    }

    pub(super) fn intent(&self, decision: PermissionDecision) -> PermissionDecisionIntent {
        PermissionDecisionIntent {
            owner: self.owner.clone(),
            turn_id: self.turn_id.clone(),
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
        for (_, request) in self.all_waiting_open_requests() {
            settled.remove(request.item.chat_id.as_str());
            settled.remove(request.thread_chat_id.as_str());
        }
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
                if !std::mem::replace(&mut state.open_requests.loaded, true) {
                    state.rail_revision = state.rail_revision.wrapping_add(1);
                    cx.notify();
                }
                match loaded {
                    Ok(list) => state.set_open_requests(list, cx),
                    Err(error) => tracing::warn!(%error, "open requests could not be loaded"),
                }
            });
        })
        .detach();
    }

    pub(super) fn set_open_requests(&mut self, list: Arc<[OpenRequest]>, cx: &mut Context<Self>) {
        if self.open_requests.list != list {
            self.open_requests.list = list;
            self.hosts.open_requests_revision = self.hosts.open_requests_revision.wrapping_add(1);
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
        let host_id = self
            .open_request_host(target.request_id.as_str())
            .unwrap_or_else(|| self.host_id_for_chat(target.owner.chat_id.as_str()));
        self.answer_request_on_host(host_id, target, decision, follow_up, cx)
    }

    pub fn answer_request_on_host(
        &mut self,
        host_id: HostId,
        target: &PermissionTarget,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        let request_id = target.request_id.as_str().to_owned();
        if self.open_requests.was_answered(&request_id)
            || !self.open_requests.answering.insert(request_id.clone())
        {
            return None;
        }
        self.open_requests.take_held(&request_id);
        self.runtime.check_connections();
        cx.notify();
        if let Some(answer) = target.answer_as_message(&decision) {
            let (accepted, sent) = tokio::sync::oneshot::channel();
            let _ = accepted.send(true);
            self.open_requests.finish_answer(request_id.clone());
            self.remove_resolved_open_request(host_id, &request_id, cx);
            let owner = &target.owner;
            self.reply_to_thread(
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                answer,
                cx,
            );
            return Some(sent);
        }
        let started_in = match &decision {
            PermissionDecision::AllowOnce => Some(SessionAccessMode::Ask),
            PermissionDecision::AllowAlways(_) => Some(SessionAccessMode::AcceptEdits),
            _ => None,
        }
        .filter(|_| target.is_plan_approval);
        let intent = target.intent(decision);
        let runtime = self.runtime.clone();
        let project_id = target.owner.project_id.as_str().to_owned();
        let chat_id = target.owner.chat_id.as_str().to_owned();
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
                    state.open_requests.finish_answer(request_id.clone());
                    if let Some(mode) = started_in
                        && state.active_host_id() == host_id
                    {
                        state.stop_planning(&chat_id, mode, cx);
                    }
                    state.remove_resolved_open_request(host_id, &request_id, cx);
                    if state.active_host_id() == host_id && state.chat_pages.contains_key(&chat_id)
                    {
                        state.reload_chat_page(&project_id, &chat_id, cx);
                    }
                    if let Some(prompt) = follow_up {
                        state.reply_to_thread(&project_id, &chat_id, prompt, cx);
                    }
                }
                state.refresh_open_requests_for_host(host_id, cx);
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

    pub(crate) fn open_targets(&self, chat_id: &str) -> impl Iterator<Item = PermissionTarget> {
        (self.chat_pages.get(chat_id).into_iter())
            .flat_map(|loaded| loaded.page.turns.as_slice())
            .flat_map(|turn| turn.items.as_slice())
            .filter_map(PermissionTarget::from_item)
    }

    pub(super) fn decline_open_requests(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Vec<tokio::sync::oneshot::Receiver<bool>> {
        let targets: Vec<_> = self.open_targets(chat_id).collect();
        targets
            .iter()
            .filter_map(|target| self.answer_request(target, PermissionDecision::DENY, None, cx))
            .collect()
    }
}
