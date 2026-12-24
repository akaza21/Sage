use std::{borrow::Cow, collections::VecDeque};

use sage_acp_core::Prompt;
use serde_json::{Value, json};

use super::outbound::image_blocks;
use super::{BridgeError, Inbound, MAX_PENDING, Pending, SdkBridge, SteerState};

#[derive(Debug)]
enum StopStep {
    Withdraw(String),
    Interrupt,
}

#[derive(Debug, Default)]
pub(super) struct Stop {
    plan: VecDeque<StopStep>,
    sent: Vec<String>,
    interrupt: Option<String>,
}

impl SdkBridge {
    pub(in crate::sdk) fn steer(
        &mut self,
        prompt: &Prompt,
    ) -> Result<(Value, String), BridgeError> {
        if self.prompt.is_none() || self.interrupted {
            return Err(BridgeError::Unsupported);
        }
        if self.steers.len() >= MAX_PENDING {
            return Err(BridgeError::Capacity);
        }
        let text = prompt.resources.inline(prompt.as_str());
        let mut content = vec![json!({"type": "text", "text": text})];
        content.extend(image_blocks(prompt));
        let uuid = uuid::Uuid::new_v4().to_string();
        self.steers.push(uuid.clone());
        let user = json!({
            "type": "user",
            "session_id": self.session_id,
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "uuid": uuid,
        });
        Ok((user, uuid))
    }

    pub(super) fn unsteer(&mut self, uuid: &str) {
        self.steers.retain(|steer| steer != uuid);
    }

    pub(super) fn stop(&mut self) -> Result<Value, BridgeError> {
        let stamped = self.requeuable.take().is_some();
        let prompt = (stamped || self.lifecycles)
            .then(|| self.waiting_prompt.clone())
            .flatten();
        self.stop.plan = prompt
            .into_iter()
            .chain(self.steers.iter().cloned())
            .map(StopStep::Withdraw)
            .chain([StopStep::Interrupt])
            .collect();
        self.next_stop_step()
    }

    pub(in crate::sdk) fn stop_unfinished(&self) -> bool {
        self.interrupted && !self.stop.plan.is_empty()
    }

    pub(super) fn next_stop_step(&mut self) -> Result<Value, BridgeError> {
        let (request, pending) = match self.stop.plan.front() {
            Some(StopStep::Withdraw(uuid)) => (
                json!({"subtype": "cancel_async_message", "message_uuid": uuid}),
                Pending::Withdraw(uuid.clone()),
            ),
            Some(StopStep::Interrupt) => (json!({"subtype": "interrupt"}), Pending::Interrupt),
            None => return Err(BridgeError::Unsupported),
        };
        let interrupt = matches!(pending, Pending::Interrupt);
        let sdk = self.control(request, pending)?;
        self.stop.plan.pop_front();
        let id = sdk["request_id"].as_str().unwrap_or_default().to_owned();
        if interrupt {
            self.stop.interrupt = Some(id.clone());
        }
        self.stop.sent.push(id);
        Ok(sdk)
    }

    pub(super) fn continue_stop(&mut self, inbound: &mut Inbound) {
        if !self.interrupted || self.prompt.is_none() || self.stop.plan.is_empty() {
            return;
        }
        let idle = !self.running || self.declining;
        if idle && matches!(self.stop.plan.front(), Some(StopStep::Interrupt)) {
            if self.withdrawing() {
                return;
            }
            if let Some(held) = self.release_held() {
                self.stop.plan.clear();
                self.result(&held, inbound);
                return;
            }
        }
        if let Ok(next) = self.next_stop_step() {
            inbound.replies.push(next);
        }
    }

    fn withdrawing(&self) -> bool {
        self.stop
            .sent
            .iter()
            .filter_map(|id| match self.pending.get(id) {
                Some(Pending::Withdraw(uuid)) => Some(uuid),
                _ => None,
            })
            .any(|uuid| self.steers.contains(uuid) || self.waiting_prompt.as_deref() == Some(uuid))
    }

    fn interrupt_started_run(&mut self, inbound: &mut Inbound) {
        let ahead = self
            .stop
            .plan
            .iter()
            .any(|step| matches!(step, StopStep::Interrupt));
        let unanswered = self
            .stop
            .interrupt
            .as_ref()
            .is_some_and(|id| self.pending.contains_key(id));
        if ahead || unanswered {
            return;
        }
        self.stop.plan = VecDeque::from([StopStep::Interrupt]);
        if let Ok(interrupt) = self.next_stop_step() {
            inbound.replies.push(interrupt);
        }
    }

    fn forget_stop(&mut self) {
        let stop = std::mem::take(&mut self.stop);
        for id in stop.sent {
            if self.pending.remove(&id).is_some() {
                if self.forgotten.len() >= MAX_PENDING {
                    self.forgotten.pop_front();
                }
                self.forgotten.push_back(id);
            }
        }
    }

    pub(super) fn answered_request(&mut self, request_id: &str) -> Result<Pending, BridgeError> {
        if let Some(pending) = self.pending.remove(request_id) {
            return Ok(pending);
        }
        let forgotten = self.forgotten.iter().position(|id| id == request_id);
        forgotten
            .and_then(|index| self.forgotten.remove(index))
            .map(|_| Pending::Abandoned)
            .ok_or(BridgeError::Frame)
    }

    pub(super) fn withdrawn(&mut self, uuid: &str, reply: Option<&Value>, inbound: &mut Inbound) {
        let cancelled = reply.and_then(|reply| reply.get("cancelled")) == Some(&Value::Bool(true));
        if self.steers.iter().any(|steer| steer == uuid) {
            self.steers.retain(|steer| steer != uuid);
            inbound.steers.push((uuid.to_owned(), SteerState::Dropped));
        }
        if !self.interrupted || self.prompt.is_none() {
            return;
        }
        if cancelled && self.waiting_prompt.as_deref() == Some(uuid) {
            self.waiting_prompt = None;
            self.prompt_ended("cancelled", inbound);
        } else if let Some(held) = self.release_held() {
            self.result(&held, inbound);
        }
    }

    pub(super) fn lifecycle(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(uuid) = sdk.get("command_uuid").and_then(Value::as_str) else {
            return;
        };
        self.lifecycles = true;
        let state = sdk.get("state").and_then(Value::as_str);
        if self.waiting_prompt.as_deref() == Some(uuid) {
            self.prompt_lifecycle(state, inbound);
            return;
        }
        if !self.steers.iter().any(|steer| steer == uuid) {
            return;
        }
        match state {
            Some("queued") => inbound.steers.push((uuid.to_owned(), SteerState::Waiting)),
            Some("started") => {
                inbound.steers.push((uuid.to_owned(), SteerState::Read));
                self.steers.retain(|steer| steer != uuid);
                if self.held.take().is_some() {
                    self.streamed.clear();
                }
            }
            Some("completed" | "cancelled" | "discarded" | "refused") => {
                inbound.steers.push((uuid.to_owned(), SteerState::Dropped));
                self.steers.retain(|steer| steer != uuid);
                if let Some(held) = self.release_held() {
                    self.result(&held, inbound);
                }
            }
            _ => {}
        }
    }

    fn prompt_lifecycle(&mut self, state: Option<&str>, inbound: &mut Inbound) {
        match state {
            Some("started") if self.declining && self.requeuable.is_some() => {}
            Some("started") => {
                self.waiting_prompt = None;
                self.declining = false;
                if self.held.take().is_some() {
                    self.streamed.clear();
                }
                if self.interrupted {
                    self.interrupt_started_run(inbound);
                }
            }
            Some(end @ ("completed" | "cancelled" | "discarded" | "refused")) => {
                self.waiting_prompt = None;
                self.prompt_ended(end, inbound);
            }
            _ => {}
        }
    }

    fn prompt_ended(&mut self, end: &str, inbound: &mut Inbound) {
        let failure = match end {
            "refused" => Some("Claude Code refused this message."),
            "discarded" => Some("Claude Code ended the session before running this message."),
            "cancelled" if !self.interrupted => {
                Some("Claude Code cancelled this message before answering it.")
            }
            _ => None,
        };
        if failure.is_some() {
            self.held = None;
            self.prompt_failure = failure;
        }
        if self.running && !self.declining {
            return;
        }
        if !self.steers.is_empty() {
            self.held.get_or_insert(Value::Null);
            return;
        }
        let end = self.held.take().unwrap_or(Value::Null);
        self.result(&end, inbound);
    }

    pub(super) fn turn_end<'a>(&mut self, sdk: &'a Value) -> Option<Cow<'a, Value>> {
        if self.prompt.is_none() || self.holds_result(sdk) {
            return None;
        }
        let Some(message) = self.prompt_failure.take() else {
            return Some(Cow::Borrowed(sdk));
        };
        let mut end = sdk.clone();
        end["is_error"] = true.into();
        end["result"] = message.into();
        Some(Cow::Owned(end))
    }

    fn holds_result(&mut self, sdk: &Value) -> bool {
        if !self.lifecycles || (self.steers.is_empty() && self.waiting_prompt.is_none()) {
            return false;
        }
        self.held = Some(sdk.clone());
        true
    }

    fn release_held(&mut self) -> Option<Value> {
        if self.steers.is_empty() && self.waiting_prompt.is_none() {
            self.held.take()
        } else {
            None
        }
    }

    pub(super) fn end_steers(&mut self, inbound: &mut Inbound) {
        self.held = None;
        self.waiting_prompt = None;
        self.requeuable = None;
        self.prompt_failure = None;
        self.forget_stop();
        for uuid in std::mem::take(&mut self.steers) {
            inbound.steers.push((uuid, SteerState::Dropped));
        }
    }
}
