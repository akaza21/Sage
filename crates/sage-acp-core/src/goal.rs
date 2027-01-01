use serde::Serialize;

use sage_acp_protocol::{contract::RuntimeEpoch, scheduler::RuntimeOwner};

use crate::owner_channel::OwnerChannel;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalAction {
    Set { objective: String },
    PauseExisting,
    ClearExisting,
}

pub(crate) const MAX_GOAL_OBJECTIVE_CHARS: usize = 4_000;
pub fn valid_objective(text: &str) -> bool {
    !text.is_empty() && !text.contains('\0') && text.chars().count() <= MAX_GOAL_OBJECTIVE_CHARS
}

/// A binding resolves a goal action to a reported command; the ordinary command
/// path then owns admission, the durable turn, cancellation and delivery recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalCommand {
    pub revision: u64,
    pub name: sage_acp_protocol::contract::RequiredText<128>,
    pub input: sage_acp_protocol::contract::RequiredText<16384>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalProgress {
    pub iterations: u64,
    pub set_at: u64,
    pub tokens_at_start: u64,
    pub last_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeRpcIntent {
    pub owner: RuntimeOwner,
    pub request: NativeRpcRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRpcRequest {
    /// Coalesced session intent; the idle discovery pump owns the actual read.
    RefreshCommands,
    Goal(GoalAction),
    Read(NativeRead),
    /// Forks the runtime's own native session through its latest turn. Only
    /// an idle runtime whose negotiated capabilities admit
    /// `nativeSessionFork` accepts it.
    ForkSession,
    /// Releases a fork this runtime created once its fork Chat was committed
    /// or refused. Best effort: the fork Chat never depends on it.
    ReleaseFork {
        fork: sage_acp_protocol::intent::ExternalId,
        committed: bool,
    },
    UsageRead,
    /// Only a runtime whose negotiated capabilities admit `nativeBackgroundTerminals` accepts it.
    BackgroundTerminals(crate::background_terminals::TerminalAction),
    Control(sage_acp_protocol::session_control::SessionControl),
}

/// A paged native read. Each RPC reads one page; the caller follows the
/// cursor and bounds how many pages it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRead {
    /// Turns of a child thread this runtime spawned, oldest first.
    ChildTurns {
        child_thread_id: String,
        parent_thread_id: String,
        cursor: Option<String>,
    },
    /// Native sessions of the runtime's project started outside Sage, most
    /// recently active first, leaving out `excluded` (threads already
    /// imported). Requires `nativeSessionImport`.
    ImportableSessions {
        cursor: Option<String>,
        excluded: Vec<String>,
    },
    /// Turns of a session the runtime listed for import, newest first.
    ImportTurns {
        thread_id: String,
        cursor: Option<String>,
    },
}

impl NativeRead {
    pub fn cursor(&self) -> Option<&str> {
        match self {
            Self::ChildTurns { cursor, .. }
            | Self::ImportableSessions { cursor, .. }
            | Self::ImportTurns { cursor, .. } => cursor.as_deref(),
        }
    }

    fn bytes(&self) -> usize {
        self.cursor().map_or(0, str::len)
            + match self {
                Self::ChildTurns {
                    child_thread_id,
                    parent_thread_id,
                    ..
                } => child_thread_id.len() + parent_thread_id.len(),
                Self::ImportableSessions { excluded, .. } => excluded.iter().map(String::len).sum(),
                Self::ImportTurns { thread_id, .. } => thread_id.len(),
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRpcReply {
    GoalApplied,
    GoalCommand(GoalCommand),
    TurnsPage(NativeTurnsPage),
    SessionsPage(NativeSessionsPage),
    TooLarge,
    Rejected,
    Forked(sage_acp_protocol::intent::ExternalId),
    Released,
    /// The harness answered a usage read; the snapshot is in the usage cell.
    UsageRead,
    /// The terminals the harness still runs, at most
    /// `MAX_BACKGROUND_TERMINALS` of them.
    BackgroundTerminals(Vec<crate::background_terminals::BackgroundTerminal>),
    /// The harness took a stop request.
    TerminalsStopped,
    /// The harness carried out a session control; the text says what it did.
    Controlled(Option<sage_acp_protocol::contract::SafeText<512>>),
    /// The harness executed an in-place conversation rewind by forking into a
    /// truncated native session; the store rebinds the chat head to this id.
    RewoundTo(sage_acp_protocol::intent::ExternalId),
    /// The harness declined a session control, with its reason if it gave one.
    ControlRefused(Option<sage_acp_protocol::contract::SafeText<512>>),
    /// The native files a file rewind would restore, at most
    /// `MAX_REWIND_FILES` of them. Native-only: never crosses IPC.
    FileRewindPlan(Vec<std::path::PathBuf>),
    McpServers(crate::mcp::inventory::McpInventory),
    McpSignIn(crate::mcp::inventory::McpAuthUrl),
}

impl NativeRpcIntent {
    /// A request nothing waits on beyond its caller: missing its deadline
    /// abandons it instead of recovering the runtime.
    pub fn passive(&self) -> bool {
        match &self.request {
            NativeRpcRequest::UsageRead
            | NativeRpcRequest::RefreshCommands
            | NativeRpcRequest::Read(_) => true,
            NativeRpcRequest::BackgroundTerminals(
                crate::background_terminals::TerminalAction::List,
            ) => true,
            NativeRpcRequest::Control(control) => control.abandons_at_deadline(),
            _ => false,
        }
    }

    /// A passive request the harness answers at once, so it gets the short
    /// deadline rather than the ordinary one.
    pub fn answers_at_once(&self) -> bool {
        match &self.request {
            NativeRpcRequest::UsageRead | NativeRpcRequest::RefreshCommands => true,
            NativeRpcRequest::BackgroundTerminals(
                crate::background_terminals::TerminalAction::List,
            ) => true,
            NativeRpcRequest::Control(control) => control.answers_at_once(),
            _ => false,
        }
    }

    pub fn actual_bytes(&self) -> usize {
        self.owner.id_bytes()
            + std::mem::size_of::<RuntimeEpoch>()
            + match &self.request {
                NativeRpcRequest::Goal(GoalAction::Set { objective }) => objective.len() + 1,
                NativeRpcRequest::Goal(_) => 1,
                NativeRpcRequest::Read(read) => read.bytes() + 1,
                NativeRpcRequest::RefreshCommands
                | NativeRpcRequest::ForkSession
                | NativeRpcRequest::UsageRead => 1,
                NativeRpcRequest::ReleaseFork { fork, .. } => fork.as_str().len() + 1,
                NativeRpcRequest::BackgroundTerminals(action) => action.bytes(),
                NativeRpcRequest::Control(control) => control.actual_bytes() + 1,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GoalState {
    Unsupported,
    Offline,
    Loading,
    Unavailable,
    NoGoal,
    Goal { snapshot: GoalSnapshot },
}

impl GoalState {
    #[cfg(any(test, feature = "test-support"))]
    pub fn availability(&self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Offline => "offline",
            Self::Loading => "loading",
            Self::Unavailable => "unavailable",
            Self::NoGoal => "noGoal",
            Self::Goal { .. } => "goal",
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn objective(&self) -> Option<&str> {
        match self {
            Self::Goal { snapshot } => Some(&snapshot.objective),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSnapshot {
    pub objective: String,
    pub status: GoalStatus,
    pub token_budget: Option<u64>,
    pub tokens_used: u64,
    pub time_used_seconds: u64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<GoalProgress>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalStatus {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
}

pub struct ReportedGoal {
    live: bool,
    state: GoalState,
}

impl Default for ReportedGoal {
    fn default() -> Self {
        Self {
            live: false,
            state: GoalState::Loading,
        }
    }
}

#[derive(Default)]
pub struct GoalChannel(OwnerChannel<ReportedGoal>);

impl std::ops::Deref for GoalChannel {
    type Target = OwnerChannel<ReportedGoal>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl GoalChannel {
    pub fn publish(&self, owner: &RuntimeOwner) {
        self.change(owner, |goal| {
            goal.live = true;
            true
        });
    }

    /// A stream frame usually leaves its goal unchanged. Clone its bounded
    /// strings only when the observation changes, never for every token delta.
    pub fn update(&self, owner: &RuntimeOwner, state: &GoalState) {
        self.change(owner, |goal| {
            let changed = &goal.state != state;
            if changed {
                goal.state = state.clone();
            }
            changed && goal.live
        });
    }

    pub fn snapshot(&self, owner: &RuntimeOwner) -> Option<GoalState> {
        self.read(owner, |goal| goal.live.then(|| goal.state.clone()))
            .flatten()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTurnsPage {
    pub turns: Vec<sage_acp_protocol::codex_protocol::ChildTurn>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSessionSummary {
    pub thread_id: String,
    pub title: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSessionsPage {
    pub sessions: Vec<NativeSessionSummary>,
    pub next_cursor: Option<String>,
}
