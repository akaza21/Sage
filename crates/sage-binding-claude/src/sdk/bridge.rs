use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Value, json};

use super::config::SessionSettings;
use sage_acp_protocol::intent::{ToolCategory, user_input::UserInputRequest};

mod commands;
pub(super) use commands::available_commands as catalog_commands;
mod controls;
pub(super) use controls::message_uuid;
mod elicitation;
mod goal;
mod inbound;
mod limits;
mod notices;
pub(in crate::sdk) use notices::clip as notices_clip;
mod outbound;
mod permission;
mod permission_suggestions;
mod questions;
mod runs;
mod steer;
mod stream_artifact;
mod stream_tool;
mod subagents;
mod task_plan;
mod tasks;
mod types;
mod usage;

pub(in crate::sdk) use outbound::BridgeCommand;
pub(super) use types::*;
pub(super) use usage::{
    UsageReply, parse_usage_probe_outcome, parse_usage_snapshot, read_request as usage_read_request,
};

const MAX_PENDING: usize = 32;
const OPEN_APPROVALS: usize = sage_core::limits::LIMITS.queues.server_requests_per_session as usize;
const MAX_TRACKED_TOOLS: usize = 1_024;
const RECENT_STREAMED_MESSAGES: usize = 16;

#[derive(Debug)]
enum Pending {
    Initialize,
    Commands,
    Session,
    Mode(String),
    Option {
        config_id: String,
        value: String,
    },
    Interrupt,
    Withdraw(String),
    Control,
    Barrier,
    Restore,
    Passive(controls::PassiveRequest),
    Abandoned,
    Fork(Option<std::path::PathBuf>),
    ForkAt(
        Option<std::path::PathBuf>,
        sage_acp_protocol::contract::SageTurnId,
    ),
}

impl Pending {
    fn discards_reply(&self) -> bool {
        matches!(
            self,
            Self::Session | Self::Barrier | Self::Fork(_) | Self::ForkAt(..) | Self::Abandoned
        )
    }

    fn failed_kind(&self) -> Option<FailedPending> {
        match self {
            Self::Initialize => Some(FailedPending::Initialize),
            Self::Session => Some(FailedPending::Session),
            Self::Mode(_) => Some(FailedPending::Mode),
            Self::Option { .. } => Some(FailedPending::Option),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Permission {
    request_id: String,
    input: Value,
    suggestions: Option<Value>,
    questions: Option<Vec<String>>,
    plan_exit: bool,
    tool: String,
    agent: Option<String>,
    request: Value,
    form: Option<Box<UserInputRequest>>,
}

#[derive(Debug)]
enum AfterAnswer {
    Run(String),
    Finish(String),
}

#[derive(Debug)]
pub(super) struct SdkBridge {
    session_id: String,
    launch_model: Option<String>,
    settings: Option<SessionSettings>,
    commands: Vec<sage_acp_core::AvailableCommand>,
    goal: sage_acp_core::GoalState,
    goals_enabled: bool,
    pending: BTreeMap<String, Pending>,
    next_request: u64,
    prompt: Option<String>,
    prompted: bool,
    approval_turn: bool,
    declining: bool,
    running: bool,
    requeue: bool,
    interrupted: bool,
    auth_error: Option<AuthFailureKind>,
    permissions: BTreeMap<String, Permission>,
    outlived: Vec<(String, Value)>,
    answering: BTreeSet<String>,
    after_answer: BTreeMap<String, AfterAnswer>,
    delivered_updates: Vec<BridgeEvent>,
    allowed_tools: BTreeMap<String, Option<String>>,
    answered_elsewhere: BTreeMap<String, Option<String>>,
    next_permission: u64,
    tools: BTreeMap<String, (String, ToolCategory)>,
    subagents: BTreeMap<String, subagents::Subagent>,
    child_tools: BTreeMap<String, (String, String)>,
    streaming_artifact_tools: BTreeMap<u64, String>,
    streamed: VecDeque<String>,
    retrying: bool,
    compacting: bool,
    tasks: tasks::Tasks,
    task_plan: task_plan::TaskPlan,
    steers: Vec<String>,
    waiting_prompt: Option<String>,
    requeuable: Option<String>,
    lifecycles: bool,
    prompt_failure: Option<&'static str>,
    stop: steer::Stop,
    forgotten: VecDeque<String>,
    held: Option<Value>,
    context_tokens: Option<u64>,
    context_size: Option<u64>,
    spend_high_water: usage::SpendHighWater,
}

impl SdkBridge {
    pub(super) fn new(session_id: String, launch_model: Option<String>) -> Self {
        Self {
            session_id,
            launch_model,
            settings: None,
            commands: Vec::new(),
            goal: sage_acp_core::GoalState::Unsupported,
            goals_enabled: false,
            pending: BTreeMap::new(),
            next_request: 0,
            prompt: None,
            prompted: false,
            approval_turn: false,
            declining: false,
            running: false,
            requeue: false,
            interrupted: false,
            auth_error: None,
            permissions: BTreeMap::new(),
            outlived: Vec::new(),
            answering: BTreeSet::new(),
            after_answer: BTreeMap::new(),
            delivered_updates: Vec::new(),
            allowed_tools: BTreeMap::new(),
            answered_elsewhere: BTreeMap::new(),
            next_permission: 0,
            tools: BTreeMap::new(),
            subagents: BTreeMap::new(),
            child_tools: BTreeMap::new(),
            streaming_artifact_tools: BTreeMap::new(),
            streamed: VecDeque::new(),
            retrying: false,
            compacting: false,
            tasks: tasks::Tasks::default(),
            task_plan: task_plan::TaskPlan::default(),
            steers: Vec::new(),
            waiting_prompt: None,
            requeuable: None,
            lifecycles: false,
            prompt_failure: None,
            stop: steer::Stop::default(),
            forgotten: VecDeque::new(),
            held: None,
            context_tokens: None,
            context_size: None,
            spend_high_water: usage::SpendHighWater::default(),
        }
    }

    pub(super) fn pending_session(&self) -> bool {
        self.pending
            .values()
            .any(|pending| matches!(pending, Pending::Session))
    }

    pub(super) fn session_id_str(&self) -> &str {
        &self.session_id
    }

    pub(super) fn session_settings(&self) -> Option<&SessionSettings> {
        self.settings.as_ref()
    }

    fn control(&mut self, request: Value, pending: Pending) -> Result<Value, BridgeError> {
        if self.pending.len() >= MAX_PENDING {
            return Err(BridgeError::Capacity);
        }
        self.next_request += 1;
        let request_id = format!("sage-{}", self.next_request);
        self.pending.insert(request_id.clone(), pending);
        Ok(json!({"type": "control_request", "request_id": request_id, "request": request}))
    }

    pub(super) fn sent(sdk: &Value) -> Option<Sent> {
        match sdk.get("type").and_then(Value::as_str)? {
            "user" => Some(Sent::Prompt),
            "control_request" => Some(Sent::Control(sdk.get("request_id")?.as_str()?.to_owned())),
            "control_response" => Some(Sent::Answer(
                sdk.get("response")?.get("request_id")?.as_str()?.to_owned(),
            )),
            _ => None,
        }
    }

    pub(super) fn refusal(sdk: &Value) -> Option<Value> {
        (sdk.get("type")?.as_str()? == "control_request").then_some(())?;
        let request_id = sdk.get("request_id")?.as_str()?;
        Some(json!({
            "type": "control_response",
            "response": {"subtype": "error", "request_id": request_id, "error": "Sage could not read this request"},
        }))
    }

    pub(super) fn essentials(sdk: &Value) -> Option<Value> {
        match sdk.get("type")?.as_str()? {
            "result" => {
                let mut kept = json!({"type": "result", "usage": {}});
                for key in [
                    "subtype",
                    "is_error",
                    "stop_reason",
                    "terminal_reason",
                    "session_id",
                ] {
                    if let Some(value) = sdk.get(key).filter(|value| !value.is_object()) {
                        kept[key] = value.clone();
                    }
                }
                let usage = sdk.get("usage").and_then(Value::as_object);
                for (key, count) in usage.into_iter().flatten() {
                    if count.is_u64() {
                        kept["usage"][key] = count.clone();
                    }
                }
                Some(kept)
            }
            "control_response" => Some(json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": sdk.get("response")?.get("request_id")?.as_str()?,
                    "error": "Claude Code's reply was too large for Sage",
                },
            })),
            _ => None,
        }
    }

    pub(super) fn undo(&mut self, sent: &Sent) {
        match sent {
            Sent::Prompt => {
                self.prompt = None;
                self.waiting_prompt = None;
                self.requeuable = None;
                self.interrupted = false;
            }
            Sent::Control(request_id) => {
                if let Some(Pending::Interrupt | Pending::Withdraw(_)) =
                    self.pending.remove(request_id)
                {
                    self.interrupted = false;
                }
            }
            Sent::Answer(request_id) => {
                self.after_answer.remove(request_id);
                self.delivered(sent);
            }
            Sent::Steer(uuid) => self.unsteer(uuid),
        }
    }

    pub(super) fn delivered(&mut self, sent: &Sent) {
        let Sent::Answer(request_id) = sent else {
            return;
        };
        self.answering.remove(request_id);
        match self.after_answer.remove(request_id) {
            Some(AfterAnswer::Run(tool)) => {
                if self.tools.contains_key(&tool) {
                    self.delivered_updates
                        .push(BridgeEvent::ToolRunning { id: tool });
                }
            }
            Some(AfterAnswer::Finish(tool)) => {
                if let Some((name, _)) = self.tools.remove(&tool) {
                    self.delivered_updates
                        .push(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish::empty(
                            tool, name, false,
                        ))));
                }
            }
            None => {}
        }
    }

    pub(super) fn take_delivered(&mut self) -> Option<Inbound> {
        (!self.delivered_updates.is_empty()).then(|| Inbound {
            events: std::mem::take(&mut self.delivered_updates),
            ..Inbound::default()
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) mod fixture;

#[cfg(test)]
mod tests;
