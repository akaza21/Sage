//! Claude Code's SDK protocol is stream-json over stdio: `user` messages in,
//! `assistant`/`user`/`stream_event`/`result` messages out, and
//! `control_request`/`control_response` pairs in both directions for
//! initialize, permissions, interrupts and settings.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Value, json};

use super::config::SessionSettings;
use sage_acp_protocol::intent::user_input::UserInputRequest;

mod commands;
pub(super) use commands::available_commands as catalog_commands;
mod controls;
pub(super) use controls::message_uuid;
mod elicitation;
mod goal;
mod inbound;
mod limits;
mod notices;
pub(in crate::acp::bindings::claude::sdk) use notices::clip as notices_clip;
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

pub(in crate::acp::bindings::claude::sdk) use outbound::BridgeCommand;
pub(super) use types::*;
pub(super) use usage::{UsageReply, parse_usage_snapshot, read_request as usage_read_request};

const MAX_PENDING: usize = 32;
/// Approval cards the session holds until the user's answer is written:
/// open, or answered but not yet delivered.
const OPEN_APPROVALS: usize = sage_core::limits::LIMITS.queues.server_requests_per_session as usize;
const MAX_TRACKED_TOOLS: usize = 1_024;
/// A message's final frames follow its stream directly, so only the most
/// recent streamed ids are ever looked up.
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
    /// A control answered by a request Sage only waits for.
    Barrier,
    /// A `rewind_files` that restores; its reply names the files restored.
    Restore,
    Passive(controls::PassiveRequest),
    /// A passive request whose caller gave up: its late reply is dropped.
    Abandoned,
    /// A fork, with Claude Code's profile to read the cut point from once
    /// its reply confirms the turn's transcript is written.
    Fork(Option<std::path::PathBuf>),
    ForkAt(
        Option<std::path::PathBuf>,
        sage_acp_protocol::contract::SageTurnId,
    ),
}

impl Pending {
    /// Whether a success reply's payload goes unread: Sage only waits for it.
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
    /// An `AskUserQuestion` card: its questions' texts, in order.
    questions: Option<Vec<String>>,
    /// An `ExitPlanMode` card: declining it ends the turn in plan mode.
    plan_exit: bool,
    /// The tool's row.
    tool: String,
    /// Claude Code's id for the subagent that asked, if one did.
    agent: Option<String>,
    /// An MCP elicitation card: the form or link it asks about.
    form: Option<Box<UserInputRequest>>,
}

/// What an answer's row shows once Claude Code has the answer.
#[derive(Debug)]
enum AfterAnswer {
    /// An allowed tool runs.
    Run(String),
    /// An answered elicitation is done.
    Finish(String),
}

#[derive(Debug)]
pub(super) struct SdkBridge {
    session_id: String,
    launch_model: Option<String>,
    settings: Option<SessionSettings>,
    commands: Vec<crate::acp::slash_commands::AvailableCommand>,
    goal: crate::acp::goal::GoalState,
    goals_enabled: bool,
    pending: BTreeMap<String, Pending>,
    next_request: u64,
    prompt: Option<String>,
    /// Sage has prompted this session. Until then Claude Code runs nothing
    /// on its own, so nothing it sends opens a turn.
    prompted: bool,
    /// The open turn was opened for an approval alone, with no run of
    /// Claude Code's in it.
    approval_turn: bool,
    /// Sage refused the run Claude Code started: its frames are dropped
    /// until its `result`.
    declining: bool,
    /// A run of Claude Code's has started and not yet reported its `result`.
    running: bool,
    requeue: bool,
    interrupted: bool,
    auth_error: Option<AuthFailureKind>,
    permissions: BTreeMap<String, Permission>,
    /// Claude Code request ids whose answer is not yet delivered.
    answering: BTreeSet<String>,
    /// What each undelivered answer changes on its row, by request id; one
    /// entry at most per `answering` id.
    after_answer: BTreeMap<String, AfterAnswer>,
    /// Row updates for answers delivered since the last call.
    delivered_updates: Vec<BridgeEvent>,
    /// Tools the open turn's approvals allowed, with the id of the subagent
    /// that asked, if one did.
    allowed_tools: BTreeMap<String, Option<String>>,
    next_permission: u64,
    tools: BTreeMap<String, String>,
    /// Open subagents, by their `Task` tool use id.
    subagents: BTreeMap<String, subagents::Subagent>,
    /// A subagent's own tool rows: subagent and tool name, by tool use id.
    child_tools: BTreeMap<String, (String, String)>,
    streaming_artifact_tools: BTreeMap<u64, String>,
    streamed: VecDeque<String>,
    retrying: bool,
    compacting: bool,
    tasks: tasks::Tasks,
    task_plan: task_plan::TaskPlan,
    /// Mid-turn messages Claude Code has not yet taken up.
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
            goal: crate::acp::goal::GoalState::Unsupported,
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
            answering: BTreeSet::new(),
            after_answer: BTreeMap::new(),
            delivered_updates: Vec::new(),
            allowed_tools: BTreeMap::new(),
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

    /// The error reply to a control request Sage could not read, so Claude
    /// Code does not wait on it.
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

    /// A frame reached Claude Code (or never will): an answered approval no
    /// longer holds the session's card, and the row it allowed runs.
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
                if let Some(name) = self.tools.remove(&tool) {
                    self.delivered_updates.push(BridgeEvent::ToolFinish {
                        id: tool,
                        name,
                        failed: false,
                        text: None,
                        exit_code: None,
                        original_file: None,
                        images: Vec::new(),
                    });
                }
            }
            None => {}
        }
    }

    /// The row updates of answers delivered since the last call.
    pub(super) fn take_delivered(&mut self) -> Option<Inbound> {
        (!self.delivered_updates.is_empty()).then(|| Inbound {
            events: std::mem::take(&mut self.delivered_updates),
            ..Inbound::default()
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod file_rewind_tests;

#[cfg(test)]
mod subagent_tests;

#[cfg(test)]
mod harness_turn_tests;
