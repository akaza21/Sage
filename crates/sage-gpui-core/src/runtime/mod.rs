//! Pure-Rust GPUI workbench runtime facade backed by `sage_host_runtime::LocalHostEngine`
//! and `InProcessHostBackend`, plus local-only UI/voice/password-vault state.

mod acp;
mod attachment_names;
mod chats;
pub mod diff_cache;
mod event_batch;
mod external_vault;
mod git;
mod git_extra;
mod host_router;
mod host_router_acp;
mod host_router_artifacts;
mod host_router_artifacts_query;
mod host_router_chats;
mod host_router_editor_chunks;
mod host_router_editor_transfer;
mod host_router_git;
mod host_router_media;
mod host_router_project;
mod host_router_pull_requests;
mod host_router_replace;
mod host_router_repo;
mod host_router_session;
mod host_router_storage;
mod host_router_threads;
mod host_router_threads_paged;
mod host_router_turns;
mod host_router_workspace;
mod host_router_workspace_search;
mod lsp;
mod passwords;
mod preferences;
mod project_switch;
mod remote_answers;
mod remote_hosts;
mod session_import;
mod sharing;
mod shutdown;
mod unsaved_copies;
mod voice;
mod workspace;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use sage_acp_service::AcpService;
use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::BootstrapSnapshot;
use sage_harness_catalog::HarnessCatalog;
use sage_host_protocol::event::{
    HostEvent, HostEventEnvelope, WireHarnessInstallProgress, WireSessionImportProgress,
};
use sage_host_protocol::id::HostId;
use sage_host_runtime::{HostRunMode, InProcessHostBackend, LocalHostEngine};
use sage_remote_transport::host_manager::HostManager;
use sage_repo_state::RepoStateService;
use sage_resource_monitor::ResourceSnapshot;
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::SettingsStore;
use sage_workspace::Workspace;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

pub use self::attachment_names::{AttachmentNameStore, MAX_REMEMBERED_IMAGE_NAMES};
pub use self::diff_cache::{
    DiffCacheKey, DiffCacheScope, DiffVersionStamp, MAX_DIFF_CACHE_BYTES, MAX_DIFF_CACHE_ENTRIES,
    SharedDiffCache,
};
pub(crate) use self::event_batch::wire_to_artifacts_notice;
pub use self::event_batch::{coalesce_backend_events, coalesce_runtime_events};
pub use self::git::ProjectWorktree;
pub use self::host_router_chats::{RewindChatArgs, RewindChatOutcome};
pub use self::host_router_editor_transfer::{
    EditorConditionalOpen, EditorSaveOutcome, EditorSaveSubmission, RangeSaveSubmission,
};
pub(crate) use self::host_router_threads::split_side_threads;
pub use self::host_router_threads::{
    CarriedSummaryInputs, ChatSelectionMeta, ThreadListPageResult, ThreadSummaryInputs,
    ThreadSummarySource, listed_threads_from_bootstrap,
};
pub use self::host_router_turns::clamp_access_mode_to_host_max;
pub use self::lsp::*;
pub use self::passwords::{
    CredentialSource, ExternalCliStatus, ExternalVaultProvider, OriginCredential,
    exact_autofill_origin, probe_external_vault_clis,
};
pub use self::preferences::default_os_sage_profile_dir;
pub(crate) use self::remote_hosts::transport::{NOT_CONNECTED, read_error};
pub use self::remote_hosts::{
    HostTestOutcome, SignInQuestion, friendly_connect_error, to_store_arch, to_store_os,
    to_wire_route,
};
pub use self::sharing::SharingStatus;
pub use self::shutdown::shutdown_limit;
pub use self::voice::VoiceProgressDto;
pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput,
};
pub use sage_host_runtime::{
    AGENT_IS_WORKING, CHANGED_SINCE_READ, ChatTurn, EffortSelection, FileQuery,
    HarnessSignInAction, MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, ModelSelection,
    Picture, ReplaceReport, ReplacedFile, SaveFirst, SearchHit, SendPromptRequest,
    SessionReusePlan, SlashCommandEntry, SteerTurnRequest, VerifiedHarnessBinary, WorktreeUsers,
    build_command_prompt, next_file_search, plan_session_reuse, same_binding, select_effort_option,
    select_model_option, validate_safe_svg_bytes,
};
pub use sage_host_runtime::{DEFAULT_MODEL_UNKNOWN, FORGETS_EARLIER_MESSAGES, diff_line};

const EVENT_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub enum BackendEvent {
    ProjectionChanged {
        project_id: String,
        chat_id: String,
    },
    ArtifactsChanged {
        project_id: String,
        chat_id: String,
        artifact_id: Option<String>,
    },
    ArtifactsNotice(sage_acp_service::ArtifactsNotice),
    SubthreadsChanged {
        project_id: String,
        parent_chat_id: String,
    },
    OpenRequestsChanged,
    Resync,
    HarnessesUpdated,
    HarnessRefreshFinished {
        error: Option<String>,
    },
    HarnessModelsReady {
        harness_id: String,
        models: Vec<ModelOption>,
    },
    CommandsChanged,
    McpServersChanged,
    PinnedAppsChanged,
    RepoStateChanged {
        project_id: Option<String>,
    },
    QuotaUpdated(sage_db::provider_usage::ProviderUsageSummary),
    QuotaProbeFinished {
        summary: Option<sage_db::provider_usage::ProviderUsageSummary>,
        error: Option<String>,
    },
    SessionImportProgress(WireSessionImportProgress),
    HarnessInstallProgress(WireHarnessInstallProgress),
    VoiceProgress(VoiceProgressDto),
    VoiceDownloadFinished(Result<(), String>),
    VoiceDictationEvent {
        session_id: String,
        target_chat_id: String,
        text: String,
        stable_text: String,
        unstable_tail: String,
        is_final: bool,
    },
    VoiceDictationEnded {
        session_id: String,
        error: Option<String>,
    },
    VoiceModelMissing {
        session_id: String,
    },
    SteerAccepted {
        chat_id: String,
        queue_id: u64,
    },
    SteerFallback {
        chat_id: String,
        queue_id: u64,
    },
    SendFailed {
        chat_id: String,
        prompt: String,
        error: String,
    },
    Toast {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    Host(HostEventEnvelope),
    ConnectionChanged,
    ConnectingStep,
    SignInQuestionsChanged,
    Local(BackendEvent),
}

#[derive(Clone)]
pub struct BackendRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    engine: Arc<LocalHostEngine>,
    backend: Arc<InProcessHostBackend>,
    pub(super) host_manager: Arc<HostManager>,
    pub(super) remote_hosts: remote_hosts::RemoteHostClientState,
    sharing: sharing::Sharing,
    remote_pull_requests: host_router_pull_requests::RemotePullRequests,
    remote_sends: Mutex<Vec<String>>,
    remote_send_tasks: Mutex<std::collections::HashMap<String, AbortHandle>>,
    attachment_names: attachment_names::ProfileAttachmentNames,
    passwords: OnceLock<sage_browser::PasswordsState>,
    browsing_history: OnceLock<sage_browser::BrowsingHistory>,
    vault_provider: Mutex<ExternalVaultProvider>,
    voice: Arc<voice::VoiceManager>,
    pub(in crate::runtime) lsp: Arc<lsp::LspRuntime>,
    diff_cache: SharedDiffCache,
    runtime_events: broadcast::Sender<RuntimeEvent>,
    bridge_abort: Mutex<Option<AbortHandle>>,
}

impl Drop for RuntimeInner {
    fn drop(&mut self) {
        self.remote_hosts.shutdown_all();
        if let Some(abort) = self
            .bridge_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            abort.abort();
        }
    }
}

impl BackendRuntime {
    pub fn open_in(profile_dir: PathBuf) -> AppResult<Self> {
        let engine = Arc::new(LocalHostEngine::open_in(
            profile_dir.clone(),
            HostRunMode::InProcess,
        )?);
        let backend = Arc::new(InProcessHostBackend::new(Arc::clone(&engine)));
        let (runtime_events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let vault_provider = Mutex::new(passwords::load_vault_provider(&profile_dir));
        let attachment_names = attachment_names::ProfileAttachmentNames::default();
        let voice = Arc::new(voice::VoiceManager::new(
            &profile_dir,
            runtime_events.clone(),
        ));
        let lsp = lsp::LspRuntime::new(
            &profile_dir,
            engine.settings(),
            &engine.tokio_handle(),
            &runtime_events,
            engine.repo_state().subscribe_files(),
        );

        let bridge = engine.tokio_handle().spawn({
            let rtx = runtime_events.clone();
            let mut rx = engine.subscribe();
            async move {
                loop {
                    match rx.recv().await {
                        Ok(seq_ev) => {
                            let _ = rtx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Local,
                                event: seq_ev.event,
                            }));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let _ = rtx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Local,
                                event: HostEvent::Resync,
                            }));
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        });

        let host_manager = Arc::new(HostManager::new());
        remote_hosts::hydrate_host_manager(engine.settings(), &host_manager);
        let remote_hosts = remote_hosts::RemoteHostClientState::new(runtime_events.clone());

        Ok(Self {
            inner: Arc::new(RuntimeInner {
                engine,
                backend,
                host_manager,
                remote_hosts,
                sharing: Default::default(),
                remote_pull_requests: Default::default(),
                remote_sends: Mutex::default(),
                remote_send_tasks: Mutex::default(),
                attachment_names,
                passwords: OnceLock::new(),
                browsing_history: OnceLock::new(),
                vault_provider,
                voice,
                lsp,
                diff_cache: SharedDiffCache::default(),
                runtime_events,
                bridge_abort: Mutex::new(Some(bridge.abort_handle())),
            }),
        })
    }

    pub fn engine(&self) -> &Arc<LocalHostEngine> {
        &self.inner.engine
    }

    pub fn backend(&self) -> &Arc<InProcessHostBackend> {
        &self.inner.backend
    }

    pub fn shared_diff_cache(&self) -> &SharedDiffCache {
        &self.inner.diff_cache
    }

    /// Runs optional launch maintenance off the critical first-frame path (`#1435`).
    pub fn spawn_deferred_startup_maintenance(&self) {
        self.inner.engine.spawn_deferred_startup_maintenance();
        let voice = Arc::clone(&self.inner.voice);
        self.tokio_handle().spawn_blocking(move || {
            voice.run_deferred_startup_maintenance();
        });
    }

    pub fn subscribe_runtime_events(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.inner.runtime_events.subscribe()
    }
    pub fn browsing_history(&self) -> sage_browser::BrowsingHistory {
        self.inner
            .browsing_history
            .get_or_init(|| {
                sage_browser::BrowsingHistory::open(
                    self.profile_dir()
                        .join(sage_browser::BROWSING_HISTORY_FILE_NAME),
                )
            })
            .clone()
    }
    pub fn emit(&self, event: BackendEvent) {
        let _ = self.inner.runtime_events.send(RuntimeEvent::Local(event));
    }
    pub fn emit_host_event(&self, envelope: HostEventEnvelope) {
        let _ = self.inner.runtime_events.send(RuntimeEvent::Host(envelope));
    }
    pub fn profile_dir(&self) -> &Path {
        self.inner.engine.profile_dir()
    }
    /// Persistent Chromium user-data directory (`<profile_dir>/browser-profile`).
    pub fn browser_profile_dir(&self) -> PathBuf {
        self.profile_dir().join("browser-profile")
    }
    pub fn database(&self) -> &Database {
        self.inner.engine.database()
    }
    pub fn settings(&self) -> &SettingsStore {
        self.inner.engine.settings()
    }
    pub fn repo_state(&self) -> &RepoStateService {
        self.inner.engine.repo_state()
    }
    pub fn acp(&self) -> &AcpService {
        self.inner.engine.acp()
    }
    pub fn harnesses(&self) -> &HarnessCatalog {
        self.inner.engine.harnesses()
    }
    pub fn terminals(&self) -> &TerminalSessionPort {
        self.inner.engine.terminals()
    }
    pub fn passwords(&self) -> &sage_browser::PasswordsState {
        self.inner.passwords.get_or_init(|| {
            sage_browser::PasswordsState::new(&self.profile_dir().join("passwords"))
        })
    }
    pub fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.inner.engine.tokio_handle()
    }
    pub fn is_under_memory_pressure(&self) -> bool {
        self.inner.engine.is_under_memory_pressure()
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        self.inner.engine.bootstrap()
    }

    pub fn harness_definitions(&self) -> Vec<HarnessDefinition> {
        self.inner.engine.harness_definitions()
    }

    pub fn sample_resources(&self) -> ResourceSnapshot {
        self.inner.engine.sample_resources()
    }

    pub fn workspace_for_root(&self, project_id: &str, root_id: &str) -> AppResult<Workspace> {
        self.inner.engine.workspace_for_root(project_id, root_id)
    }

    pub fn primary_workspace(&self, project_id: &str) -> AppResult<Workspace> {
        self.inner.engine.primary_workspace(project_id)
    }
}
