use super::CodexRuntime;
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, OrAdapterError};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

mod delivery;
mod isolation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Config,
    Start,
    Turn,
    Interrupt,
    Unsubscribe,
}

#[derive(Default)]
pub(super) struct TitleRequest {
    input: String,
    settings: Value,
    effort: Option<String>,
    config: Option<Value>,
    thread: Option<String>,
    turn: Option<String>,
    next: Option<Step>,
    pending: Vec<(u64, Step)>,
    ids: Vec<u64>,
    retired_threads: Vec<String>,
    attempts: u8,
    response: Option<String>,
    response_bytes: usize,
    pub(super) result: Option<Option<String>>,
    pub(super) cancelled: bool,
    pub(super) preempted: bool,
    interrupted: bool,
    unsubscribed: bool,
    pub(super) finished: bool,
    pub(super) cleanup_deadline: Option<Instant>,
}

impl TitleRequest {
    fn settle_reply(&mut self, id: u64) -> Option<Step> {
        let index = self
            .pending
            .iter()
            .position(|(pending, _)| *pending == id)?;
        Some(self.pending.remove(index).1)
    }

    pub(super) fn cancel(&mut self) {
        self.cancelled = true;
        if self.thread.is_none() && !self.pending.iter().any(|(_, step)| *step == Step::Start) {
            self.finish();
            return;
        }
        self.cleanup_deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(15));
    }

    fn finish(&mut self) {
        self.finished = true;
        self.input = String::new();
        self.response = None;
        self.settings = Value::Null;
        self.effort = None;
        self.config = None;
        self.pending.clear();
    }
}

impl CodexRuntime {
    pub(super) fn begin_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        if input.len() > 4096
            || self
                .title
                .as_ref()
                .is_some_and(|t| !t.finished || t.attempts >= 3)
        {
            return Err(AdapterRuntimeError::Operation);
        }
        tracing::info!(
            settings_present = self.title_settings.is_some(),
            "Codex isolated title admission"
        );
        let mut settings = self.title_settings.clone().or_operation()?;
        let model = self
            .title_model_override
            .as_deref()
            .filter(|m| !m.trim().is_empty() && m.len() <= 128)
            .or_else(|| {
                (settings["modelProvider"] == "openai"
                    && self.models.find("gpt-5.6-luna").is_some())
                .then_some("gpt-5.6-luna")
            })
            .or_else(|| self.models.selected.as_ref().map(|m| m.as_str()))
            .or_else(|| settings["model"].as_str())
            .or_operation()?;
        let effort = self.models.find(model).and_then(|model| {
            (model.effort("low").or_else(|| model.offered_default()))
                .or_else(|| model.supported_efforts.first().map(|effort| &effort.id))
                .map(|effort| effort.as_str().to_owned())
        });
        settings["model"] = json!(model);
        let mut previous = self.title.take().unwrap_or_default();
        if let Some(thread) = previous.thread.take() {
            previous.retired_threads.push(thread);
        }
        self.title = Some(TitleRequest {
            input: input.to_owned(),
            settings,
            effort,
            next: Some(Step::Config),
            pending: Vec::with_capacity(4),
            ids: previous.ids,
            retired_threads: previous.retired_threads,
            attempts: previous.attempts + 1,
            ..TitleRequest::default()
        });
        Ok(())
    }

    pub(super) fn next_title_frame(&mut self) -> Option<AdapterEgress> {
        let request = self.title.as_mut()?;
        if request.finished {
            return None;
        }
        let step = if request.cancelled && request.thread.is_some() {
            request.input = String::new();
            if request.turn.is_some() && !request.interrupted {
                request.interrupted = true;
                Some(Step::Interrupt)
            } else if request.pending.iter().any(|(_, step)| *step == Step::Turn) {
                None
            } else if !request.unsubscribed {
                request.unsubscribed = true;
                request.cancel();
                Some(Step::Unsubscribe)
            } else {
                None
            }
        } else if request.cancelled && request.pending.is_empty() {
            request.finish();
            None
        } else {
            request.next.take()
        }?;
        if request.pending.len() == 4 {
            request.cancelled = true;
            return None;
        }
        let (method, params) = match step {
            Step::Config => (
                "config/read",
                json!({"includeLayers":false,"cwd":request.settings["cwd"]}),
            ),
            Step::Start => {
                let params = isolation::thread_params(&request.settings, request.config.take()?);
                request.settings = Value::Null;
                ("thread/start", params)
            }
            Step::Turn => {
                let input = std::mem::take(&mut request.input);
                let mut params = json!({"threadId":request.thread,"input":[{"type":"text","text":input,"text_elements":[]}],
                    "outputSchema":{"type":"object","properties":{"title":{"type":"string"}},
                        "required":["title"],"additionalProperties":false}});
                if let Some(effort) = &request.effort {
                    params["effort"] = json!(effort);
                }
                ("turn/start", params)
            }
            Step::Interrupt => (
                "turn/interrupt",
                json!({"threadId":request.thread,"turnId":request.turn}),
            ),
            Step::Unsubscribe => ("thread/unsubscribe", json!({"threadId":request.thread})),
        };
        let id = self.next_id().ok()?;
        tracing::info!(
            title_method = method,
            title_request_id = id,
            "Codex auxiliary title request"
        );
        let request = self.title.as_mut()?;
        request.pending.push((id, step));
        request.ids.push(id);
        let frame = json!({"id":id,"method":method,"params":params});
        self.continuation(id, frame.to_string().into_bytes()).ok()
    }

    pub(super) fn title_ingress(&mut self, value: &Value) -> bool {
        let Some(request) = &mut self.title else {
            return false;
        };
        let params = &value["params"];
        let thread = (params["threadId"].as_str()).or_else(|| text_at(params, "/thread/id"));
        if thread.is_some_and(|thread| request.retired_threads.iter().any(|old| old == thread)) {
            return true;
        }
        if value.get("method").is_none()
            && let Some(id) = value["id"].as_u64()
            && request.ids.contains(&id)
        {
            let Some(step) = request.settle_reply(id) else {
                return true;
            };
            if value.get("error").is_some() {
                let code = value.pointer("/error/code").and_then(Value::as_i64);
                tracing::info!(?step, code, "Codex auxiliary title declined");
                request.cancel();
                request.result = Some(None);
                if step == Step::Unsubscribe {
                    request.cleanup_deadline = Some(Instant::now());
                } else if step == Step::Config || (step == Step::Start && request.thread.is_none())
                {
                    request.finish();
                }
                return true;
            }
            match step {
                Step::Config => {
                    request.config =
                        isolation::disabled_config(value, self.mcp.codex_config().ok().flatten());
                    request.next = request.config.as_ref().map(|_| Step::Start);
                    tracing::info!(
                        admitted = request.config.is_some(),
                        "Codex title isolation configuration read"
                    );
                    if request.config.is_none() {
                        request.cancelled = true;
                    }
                }
                Step::Start => {
                    request.thread = bounded_id(value, "/result/thread/id");
                    let sandbox = text_at(value, "/result/sandbox/type");
                    tracing::info!(
                        title_thread_id = request.thread.as_deref(),
                        sandbox,
                        "Codex temporary title thread started"
                    );
                    if request.thread.is_some() && sandbox == Some("readOnly") {
                        request.next = Some(Step::Turn);
                    } else {
                        request.cancelled = true;
                    }
                }
                Step::Turn => {
                    request.turn = bounded_id(value, "/result/turn/id");
                    if request.turn.is_none() {
                        request.cancelled = true;
                    }
                }
                Step::Interrupt => {}
                Step::Unsubscribe => {
                    let status = text_at(value, "/result/status");
                    tracing::info!(status, "Codex temporary title unsubscribe answered");
                    if matches!(status, Some("notLoaded" | "notSubscribed" | "unsubscribed")) {
                        request.finish();
                    } else {
                        request.cancel();
                    }
                }
            }
            return true;
        }
        let method = value["method"].as_str().unwrap_or_default();
        if method == "thread/started" && params.pointer("/thread/ephemeral") == Some(&json!(true)) {
            if request.thread.is_none() {
                request.thread = bounded_text(params, "/thread/id", 512);
            }
            return true;
        }
        if thread.is_none() || thread != request.thread.as_deref() {
            return false;
        }
        if value.get("id").is_some() {
            request.cancelled = true;
        }
        match method {
            "item/completed" if text_at(params, "/item/type") == Some("agentMessage") => {
                request.response = bounded_text(params, "/item/text", 1024);
                if request.response.is_none() {
                    request.cancelled = true;
                }
            }
            "item/agentMessage/delta" => {
                request.response_bytes = request
                    .response_bytes
                    .saturating_add(params["delta"].as_str().map_or(0, str::len));
                if request.response_bytes > 1024 {
                    request.cancelled = true;
                }
            }
            "turn/completed" => {
                let status = text_at(params, "/turn/status");
                let superseded =
                    request.preempted && matches!(status, Some("interrupted" | "cancelled"));
                if superseded {
                    request.result = None;
                } else {
                    let usable = status == Some("completed")
                        && (!request.cancelled || request.preempted)
                        && request.response_bytes <= 1024;
                    let response = request.response.take().filter(|_| usable);
                    request.result = Some(response.and_then(|raw| {
                        let answer: Value = serde_json::from_str(&raw).ok()?;
                        answer["title"].as_str().map(str::to_owned)
                    }));
                }
                request.cancelled = true;
                request.interrupted = true;
            }
            "thread/closed" => {
                request.finish();
            }
            _ => {}
        }
        true
    }
}

fn text_at<'a>(value: &'a Value, path: &str) -> Option<&'a str> {
    value.pointer(path)?.as_str()
}

fn bounded_text(value: &Value, path: &str, max_bytes: usize) -> Option<String> {
    text_at(value, path)
        .filter(|text| text.len() <= max_bytes)
        .map(str::to_owned)
}

fn bounded_id(value: &Value, path: &str) -> Option<String> {
    bounded_text(value, path, 512).filter(|id| !id.is_empty())
}
