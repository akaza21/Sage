use std::time::Duration;

use gpui::{Context, Task};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::HostId;

use super::PermissionTarget;
use crate::state::WorkbenchState;

pub const ANSWER_HOLD: Duration = Duration::from_secs(4);

pub struct HeldAnswer {
    pub host_id: HostId,
    pub request: OpenRequest,
    pub decision: PermissionDecision,
    pub follow_up: Option<String>,
    _send: Task<()>,
}

impl HeldAnswer {
    pub fn request_id(&self) -> &str {
        self.request.request_id.as_str()
    }

    pub fn typed_text(&self) -> Option<&str> {
        self.follow_up.as_deref().or_else(|| match &self.decision {
            PermissionDecision::Answer(answers) => answers
                .as_slice()
                .iter()
                .find_map(|a| Some(a.text.as_ref()?.as_str())),
            decision => decision.deny_reason(),
        })
    }
}

impl WorkbenchState {
    pub fn hold_answer(
        &mut self,
        request: &OpenRequest,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let host_id = self
            .open_request_host(request.request_id.as_str())
            .unwrap_or_else(|| self.active_host_id());
        self.hold_answer_on_host(host_id, request, decision, follow_up, cx)
    }

    pub fn hold_answer_on_host(
        &mut self,
        host_id: HostId,
        request: &OpenRequest,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = request.request_id.as_str();
        if self.open_requests.is_answering(id)
            || !self.has_open_request(host_id, &request.request_id)
        {
            return false;
        }
        let held_id = id.to_owned();
        let send = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ANSWER_HOLD).await;
            let _ = this.update(cx, |state, cx| state.send_held_answer(&held_id, cx));
        });
        self.open_requests.held.push(HeldAnswer {
            host_id,
            request: request.clone(),
            decision,
            follow_up,
            _send: send,
        });
        cx.notify();
        true
    }

    pub fn undo_answer(&mut self, request_id: &str, cx: &mut Context<Self>) -> Option<HeldAnswer> {
        let held = self.open_requests.take_held(request_id)?;
        cx.notify();
        Some(held)
    }

    pub fn send_held_answers_of(&mut self, chat_ids: &[String], cx: &mut Context<Self>) {
        let held: Vec<_> = self
            .open_requests
            .held()
            .iter()
            .filter(|held| {
                chat_ids
                    .iter()
                    .any(|id| id == held.request.item.chat_id.as_str())
            })
            .map(|held| held.request_id().to_owned())
            .collect();
        for request_id in held {
            self.send_held_answer(&request_id, cx);
        }
    }

    /// The turn of the request can have ended since it was answered.
    fn target_now(&self, held: &HeldAnswer) -> Option<PermissionTarget> {
        let listed = self.open_requests_for_host(held.host_id)?.list().iter();
        let listed = listed.map(|open| (&open.request_id, &open.item));
        let answered = (&held.request.request_id, &held.request.item);
        let mut known = listed.chain([answered]);
        known
            .find(|(id, _)| **id == held.request.request_id)
            .and_then(|(_, item)| PermissionTarget::of_listed(item))
    }

    fn send_held_answer(&mut self, request_id: &str, cx: &mut Context<Self>) {
        let Some(held) = self.open_requests.take_held(request_id) else {
            return;
        };
        let Some(target) = self.target_now(&held) else {
            return;
        };
        let text = held.typed_text().map(str::to_owned);
        let chat_id = target.owner.chat_id.as_str().to_owned();
        let Some(answer) =
            self.answer_request_on_host(held.host_id, &target, held.decision, held.follow_up, cx)
        else {
            return;
        };
        let Some(text) = text else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(true) {
                let _ = this.update(cx, |state, cx| state.keep_unsent_text(chat_id, text, cx));
            }
        })
        .detach();
    }

    pub(in crate::state) fn drop_withdrawn_answers(&mut self, cx: &mut Context<Self>) {
        let live = self.live_open_request_keys();
        let is_gone = |held: &mut HeldAnswer| {
            !live.contains(&(held.host_id, held.request.request_id.as_str().to_owned()))
        };
        let withdrawn: Vec<_> = self.open_requests.held.extract_if(.., is_gone).collect();
        for held in withdrawn {
            self.push_toast("That request closed before your answer was sent.", false);
            if let Some(text) = held.typed_text() {
                self.keep_unsent_text(
                    held.request.item.chat_id.as_str().to_owned(),
                    text.to_owned(),
                    cx,
                );
            }
        }
    }

    pub fn send_held_answers_before_quit(&mut self) {
        for held in std::mem::take(&mut self.open_requests.held) {
            let Some(target) = self.target_now(&held) else {
                continue;
            };
            if let Some(answer) = target.answer_as_message(&held.decision) {
                self.merge_restored_draft(target.owner.chat_id.as_str().to_owned(), answer);
                continue;
            }
            let typed = held.typed_text().map(str::to_owned);
            let answer = target.intent(held.decision);
            let host_id = held.host_id;
            let unsent = if host_id.is_local() {
                match self.runtime.resolve_permission_for_host(host_id, answer) {
                    Ok(_) => held.follow_up,
                    Err(error) => {
                        tracing::warn!(%error, "an answer could not be sent before closing");
                        typed
                    }
                }
            } else {
                let rt = self.runtime.clone();
                let sent = self.runtime.finish_before_quit(async move {
                    rt.resolve_permission_on_host(host_id, answer).await
                });
                let unsent = typed.filter(|_| held.follow_up.is_none());
                let chat_id = target.owner.chat_id.as_str().to_owned();
                self.wait_before_quit(sent, unsent.map(|text| (chat_id, text)));
                held.follow_up
            };
            if let Some(text) = unsent {
                self.merge_restored_draft(target.owner.chat_id.as_str().to_owned(), text);
            }
        }
        self.save_unsent_work_now();
    }
}
