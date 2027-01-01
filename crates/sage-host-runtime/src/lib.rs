//! Headless Sage host engine and `HostBackend` implementation shared by local `sage-gpui`
//! and remote `sage-host`.

mod access_limits;
pub mod acp_ops;
pub mod artifact_ops;
pub mod backend;
pub mod delegation_ops;
pub mod edited_files;
pub mod git_ops;
pub mod harness_install;
pub mod harness_ops;
pub mod local_engine;
pub mod port_probe;
pub mod project_ops;
pub mod remote_host_host;
pub mod resync;
pub mod session_import;
pub mod terminal_ops;
pub mod workspace_ops;

mod acp_config;
mod acp_control;
mod acp_edits;
mod acp_fork;
mod acp_fork_lineage;
mod acp_permission;
mod acp_prompts;
mod acp_send;
mod acp_session;
mod acp_session_launch;
mod acp_turn_access;
mod dispatch;
mod dispatch_acp;
mod dispatch_aux;
mod dispatch_project;
mod dispatch_session;
mod dispatch_threads;
mod dispatch_trace;
mod dispatch_workspace;
mod editor_open_cache;
mod editor_transfer;
mod engine_dto_types;
mod engine_lifecycle;
mod engine_open;
mod engine_state_types;
mod event_sink;
mod external_url;
mod git_remotes;
mod git_wire;
mod git_wire_pull_requests;
mod git_wire_repository;
mod git_worktrees;
mod guests;
mod harness_catalog_ops;
mod harness_catalog_wire;
mod harness_discovery;
mod harness_login;
mod harness_login_ops;
mod harness_prewarm;
mod kept_reads;
mod list_dir;
mod live_config;
mod local_engine_helpers;
mod project_ops_extra;
mod pty_manager;
mod quota_ops;
mod read_changes;
mod remote_browser_bridge;
mod remote_browser_state;
mod remote_dirs;
mod staged_uploads;
mod terminal_io;
mod terminal_stream;
mod workspace_extra;
mod workspace_preview;
mod workspace_replace;
mod workspace_unsaved;

pub use acp_edits::git_shows;
pub use acp_ops::{ChatTurn, SendPromptRequest, SteerTurnRequest, diff_line};
pub use acp_prompts::{build_command_prompt, build_goal_command_prompt};
pub use acp_session::{
    DEFAULT_MODEL_UNKNOWN, EffortSelection, FORGETS_EARLIER_MESSAGES, ModelSelection, SaveFirst,
    SessionReusePlan, plan_session_reuse, same_binding, select_effort_option, select_model_option,
};
pub use backend::{HostBackend, HostRunMode, InProcessHostBackend, TerminalStreamEvent};
pub use dispatch_trace::{
    HostResourceStats, HostShutdownReport, advertised_host_capabilities, current_arch,
    current_os_kind,
};
pub use git_worktrees::{AGENT_IS_WORKING, ProjectWorktree, WorktreeUsers};
pub use harness_discovery::{HarnessSignInAction, VerifiedHarnessBinary};
pub use harness_login::{can_sign_in_from_another_computer, is_one_time_code, login_link};
pub use harness_ops::SlashCommandEntry;
pub use kept_reads::KeptReadsStats;
pub use list_dir::{DirListOutcome, dir_list_error};
pub use local_engine::{HostEngineError, LocalHostEngine, Picture};
pub use port_probe::{DEFAULT_DEV_PORT_CACHE_TTL, DevPortProbeCache, MAX_DEV_PORTS};
pub use pty_manager::{PtyAttachmentGuard, PtyFlowSnapshot};
pub use remote_host_host::{HeadlessAcpHost, validate_external_url};
pub use workspace_extra::{FileQuery, SearchHit, next_file_search};
pub use workspace_ops::{
    MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, validate_safe_svg_bytes,
};
pub use workspace_preview::WorkspacePreviewChunk;
pub use workspace_replace::{CHANGED_SINCE_READ, MAX_UNDO_BYTES, ReplaceReport, ReplacedFile};
