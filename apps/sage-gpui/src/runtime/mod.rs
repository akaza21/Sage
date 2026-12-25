//! In-process backend runtime seam wrapping Sage's pure-Rust crates.
//!
//! Split cleanly into `mod.rs` (lifecycle, bootstrap, harnesses, resources, pinned apps),
//! `acp.rs` (projects, chats & ACP turn dispatch), `workspace.rs` (atomic `sage-editor`
//! & bounded walks), and `git.rs` (Git CLI facade).

mod acp;
mod agent_edits;
pub use agent_edits::ChatTurn;
pub(crate) use agent_edits::diff_line;
mod artifacts;
mod attachment_names;
mod chats;
mod delegation;
mod discovery;
mod event_batch;
mod fork_rewind;
mod harnesses;
pub use self::discovery::HarnessSignInAction;
pub use self::event_batch::coalesce_backend_events;
pub use self::harnesses::VerifiedHarnessBinary;
pub use self::model_discovery::{
    EffortSelection, SaveFirst, SendPromptRequest, SteerTurnRequest, select_effort_option,
};
pub use self::session_lifecycle::{
    ModelSelection, SessionReusePlan, plan_session_reuse, same_binding, select_model_option,
};
pub use self::turn_ops::build_command_prompt;
pub use self::worktrees::{AGENT_IS_WORKING, ProjectWorktree, WorktreeUsers};
mod external_vault;
mod git;
mod live_config;
mod model_discovery;
pub(crate) mod new_session;
mod open_requests;
mod passwords;
mod preferences;
mod quota_and_activity;
mod repo_state;
mod sent_pictures;
mod session_lifecycle;
mod slash_catalog;
mod turn_access;
mod turn_ops;
mod turn_steer;
mod voice;
mod workspace;
mod worktrees;

pub use self::attachment_names::{AttachmentNameStore, MAX_REMEMBERED_IMAGE_NAMES};
pub use self::preferences::default_os_sage_profile_dir;
pub use self::sent_pictures::Picture;
pub use self::slash_catalog::SlashCommandEntry;
pub use self::voice::VoiceProgressDto;
#[cfg(windows)]
pub(crate) use self::voice::shutdown_limit;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sage_acp_core::DisplayVersionCache;
use sage_acp_service::{AcpService, BindingRegistry, ServiceHostConfig};
use sage_acp_store::open_migrated_database;
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::BootstrapSnapshot;
use sage_harness_catalog::HarnessCatalog;
use sage_resource_monitor::{ResourceMonitor, ResourceSnapshot};
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::{ProjectRegistryStore, SettingsStore, SideChatStore, WorkbenchStore};
use sage_workspace::Workspace;
use tokio::sync::broadcast;

pub use passwords::{
    CredentialSource, ExternalCliStatus, ExternalVaultProvider, OriginCredential,
    exact_autofill_origin, probe_external_vault_clis,
};
use preferences::QuotaProbeQueue;
pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary,
    CreateAnnotationInput, CreateArtifactInput, UpdateArtifactInput,
};
pub use workspace::{
    FileQuery, MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, ReplaceReport,
    ReplacedFile, SearchHit, next_file_search, validate_safe_svg_bytes,
};

/// Live events pushed from Rust backend services to the GPUI UI layer.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    ProjectionChanged {
        project_id: String,
        chat_id: String,
    },
    ArtifactsChanged {
        project_id: String,
        chat_id: String,
    },
    SubthreadsChanged {
        project_id: String,
        parent_chat_id: String,
    },
    OpenRequestsChanged,
    HarnessesUpdated,
    HarnessRefreshFinished {
        error: Option<String>,
    },
    HarnessModelsReady {
        harness_id: String,
        models: Vec<ModelOption>,
    },
    CommandsChanged,
    PinnedAppsChanged,
    /// `sage-repo-state` changed: a project's Git snapshot, or pull requests (`None`).
    RepoStateChanged {
        project_id: Option<String>,
    },
    QuotaUpdated(sage_db::provider_usage::ProviderUsageSummary),
    QuotaProbeFinished {
        summary: Option<sage_db::provider_usage::ProviderUsageSummary>,
        error: Option<String>,
    },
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
    Resync,
}

use self::event_batch::GpuiProjectionSink;

fn invalid_request(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

/// Shared, thread-safe handle to all Sage backend engines.
#[derive(Clone)]
pub struct BackendRuntime {
    pub(super) inner: Arc<RuntimeInner>,
}

pub(super) struct BackgroundTokioRuntime(Option<tokio::runtime::Runtime>);

impl Drop for BackgroundTokioRuntime {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

pub(super) struct RuntimeInner {
    pub profile_dir: PathBuf,
    pub tokio: tokio::runtime::Handle,
    _tokio_rt: BackgroundTokioRuntime,
    attachment_names: attachment_names::ProfileAttachmentNames,
    sent_originals: sent_pictures::SentOriginals,
    pub database: Database,
    pub settings: SettingsStore,
    pub repo_state: sage_repo_state::RepoStateService,
    pub acp: AcpService,
    pub harnesses: HarnessCatalog,
    pub harness_version_cache: DisplayVersionCache,
    pub installed_programs: Mutex<Option<HashSet<sage_acp_core::BinaryFileIdentity>>>,
    pub harness_refresh_in_flight: std::sync::atomic::AtomicBool,
    pub startup_reconcile_done: std::sync::atomic::AtomicBool,
    pub startup_reconcile_ready: tokio::sync::watch::Receiver<bool>,
    quota_probe_queue: Mutex<QuotaProbeQueue>,
    pub terminals: TerminalSessionPort,
    pub passwords: sage_browser::PasswordsState,
    pub browsing_history: sage_browser::BrowsingHistory,
    pub vault_provider: Mutex<ExternalVaultProvider>,
    pub resource_monitor: Mutex<ResourceMonitor>,
    pub last_acp_project_id: Arc<Mutex<Option<String>>>,
    layout_lock: Mutex<()>,
    saves_and_moves: Mutex<()>,
    is_quitting: std::sync::atomic::AtomicBool,
    git_writers: Arc<()>,
    clones: worktrees::RunningClones,
    chats_holding_sends: tokio::sync::watch::Sender<Vec<String>>,
    open_request_watch: Arc<open_requests::OpenRequestWatch>,
    pub pending_active_chat: Arc<Mutex<Option<(String, String)>>>,
    pub active_chat_writer_busy: Arc<std::sync::atomic::AtomicBool>,
    pub(in crate::runtime) voice: Arc<voice::VoiceManager>,
    pub(crate) chat_page_load_delay_ms: std::sync::atomic::AtomicU64,
    pub events: broadcast::Sender<BackendEvent>,
}

impl BackendRuntime {
    pub fn open_in(profile_dir: PathBuf) -> AppResult<Self> {
        std::fs::create_dir_all(&profile_dir)?;
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("sage-backend")
            .build()
            .map_err(|err| AppError::InvalidRequest(format!("tokio runtime init failed: {err}")))?;

        let database = open_migrated_database(
            &profile_dir.join("sage.db"),
            DatabaseOptions {
                reader_busy_timeout: sage_workbench_store::READER_BUSY_TIMEOUT,
                storage_limits: StorageLimits::production(),
            },
        )?;
        let _ = database.purge_side_chats();
        sage_workbench_store::cleanup_empty_private_chats(&database);

        let settings = SettingsStore::open(&profile_dir.join("settings.db"))?;
        if sage_acp_core::CODEX_ASK_NATIVE_APPROVAL_PROVEN {
            let kept =
                settings.keep_saved_codex_chats_read_only(&database, sage_core::time::now_millis());
            sage_acp_core::hold_back_codex_asking(kept.is_err());
            if let Err(error) = kept {
                tracing::warn!(?error, "saved Codex chats were not set to Read-only");
            }
        }
        sage_acp_service::use_pi_bridge_profile_copy(
            sage_acp_service::pi_bridge_checkout_root(),
            profile_dir.join("pi-bridge"),
        );
        let (events, _) = broadcast::channel(256);
        let registry = Arc::new(BindingRegistry::default());
        if let Ok(custom) = settings.custom_acp_agents() {
            registry.apply_custom_acp_agents(&custom);
        }
        let title_settings = settings.clone();
        let last_acp_project_id = Arc::new(Mutex::new(None));
        let open_request_watch = Arc::default();
        let acp = AcpService::new_with_notification_sink_and_registry(
            database.clone(),
            Arc::new(GpuiProjectionSink {
                tx: events.clone(),
                active_project_id: Arc::clone(&last_acp_project_id),
                open_request_watch: Arc::clone(&open_request_watch),
            }),
            registry.clone(),
            ServiceHostConfig {
                host: None,
                title_settings: Some(Arc::new(move || title_settings.title_preferences().ok())),
            },
        )
        .map_err(|_| {
            AppError::InvalidRequest(
                "bounded ACP restart recovery failed; history preserved".into(),
            )
        })?;
        artifacts::wire_artifacts_mcp(&acp, &events);
        acp.acknowledge_projection_bootstrap();

        let harnesses = HarnessCatalog::with_registry(registry);
        let passwords = sage_browser::PasswordsState::new(&profile_dir.join("passwords"));
        let browsing_history = sage_browser::BrowsingHistory::open(
            profile_dir.join(sage_browser::BROWSING_HISTORY_FILE_NAME),
        );
        let vault_provider = Mutex::new(passwords::load_vault_provider(&profile_dir));

        let harness_version_cache =
            DisplayVersionCache::open_persisted(profile_dir.join("harness-versions.json"));
        sage_acp_service::configure_antigravity_models_cache_path(
            profile_dir.join("antigravity-models-cache.json"),
        );
        let voice = Arc::new(voice::VoiceManager::new(&profile_dir, events.clone()));
        let tokio_handle = tokio.handle().clone();
        let repo_state = repo_state::build(&database, &settings, &tokio_handle, &events);
        let (reconcile_ready_tx, reconcile_ready_rx) = tokio::sync::watch::channel(false);
        let inner = Arc::new(RuntimeInner {
            profile_dir,
            tokio: tokio_handle,
            _tokio_rt: BackgroundTokioRuntime(Some(tokio)),
            attachment_names: Default::default(),
            sent_originals: Default::default(),
            database,
            settings,
            repo_state,
            acp,
            harnesses,
            harness_version_cache,
            installed_programs: Default::default(),
            harness_refresh_in_flight: std::sync::atomic::AtomicBool::new(false),
            startup_reconcile_done: std::sync::atomic::AtomicBool::new(false),
            startup_reconcile_ready: reconcile_ready_rx,
            quota_probe_queue: Mutex::new(QuotaProbeQueue::default()),
            terminals: TerminalSessionPort::desktop(),
            passwords,
            browsing_history,
            vault_provider,
            resource_monitor: Mutex::new(ResourceMonitor::new()),
            last_acp_project_id,
            layout_lock: Mutex::default(),
            saves_and_moves: Mutex::default(),
            is_quitting: false.into(),
            git_writers: Arc::default(),
            clones: Default::default(),
            chats_holding_sends: tokio::sync::watch::Sender::default(),
            open_request_watch,
            pending_active_chat: Arc::new(Mutex::new(None)),
            active_chat_writer_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            voice,
            chat_page_load_delay_ms: std::sync::atomic::AtomicU64::new(0),
            events,
        });
        let weak = Arc::downgrade(&inner);
        inner.acp.set_quota_changed_listener(Arc::new(move || {
            if let Some(rt) = weak.upgrade()
                && let Ok(summary) = rt.acp.provider_usage()
            {
                let _ = rt.events.send(BackendEvent::QuotaUpdated(summary));
            }
        }));
        let goal_events = inner.events.clone();
        inner.acp.set_goal_notice_sink(Arc::new(move |ev| {
            let _ = goal_events.send(BackendEvent::ProjectionChanged {
                project_id: ev.sage_project_id.as_str().to_owned(),
                chat_id: ev.sage_chat_id.as_str().to_owned(),
            });
        }));
        let cmd_events = inner.events.clone();
        inner.acp.set_commands_notice_sink(Arc::new(move |_ev| {
            let _ = cmd_events.send(BackendEvent::CommandsChanged);
        }));
        turn_access::install_harness_turn_access(&inner);
        delegation::wire_agents_mcp(&inner, reconcile_ready_tx);
        let runtime = Self { inner };
        runtime.forget_old_unsaved_text();
        runtime.sync_active_project_to_acp();
        Ok(runtime)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.inner.events.subscribe()
    }

    pub fn browsing_history(&self) -> sage_browser::BrowsingHistory {
        self.inner.browsing_history.clone()
    }

    pub fn emit(&self, event: BackendEvent) {
        let _ = self.inner.events.send(event);
    }

    pub fn profile_dir(&self) -> &Path {
        &self.inner.profile_dir
    }

    /// Persistent Chromium user-data directory, stored inside this Sage profile's directory
    /// (`<profile_dir>/browser-profile`) so separate Sage profiles and test runs never collide
    /// or share cookies (`W1`/`P3-4`).
    pub fn browser_profile_dir(&self) -> PathBuf {
        self.inner.profile_dir.join("browser-profile")
    }

    pub fn database(&self) -> &Database {
        &self.inner.database
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.inner.settings
    }

    pub fn acp(&self) -> &AcpService {
        &self.inner.acp
    }

    pub fn harnesses(&self) -> &HarnessCatalog {
        &self.inner.harnesses
    }

    pub fn terminals(&self) -> &TerminalSessionPort {
        &self.inner.terminals
    }

    pub fn passwords(&self) -> &sage_browser::PasswordsState {
        &self.inner.passwords
    }

    pub fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.inner.tokio.clone()
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        let mut snapshot = self
            .inner
            .database
            .bootstrap_snapshot_with_catalog(&self.inner.harnesses)?;
        self.list_archived_threads(&mut snapshot)?;
        Ok(snapshot)
    }

    pub fn harness_definitions(&self) -> Vec<HarnessDefinition> {
        self.inner.harnesses.onboarding_definitions()
    }

    fn harness_of(&self, binding_id: &str) -> Option<HarnessDefinition> {
        self.harness_definitions()
            .into_iter()
            .find(|harness| harness.binding_id.as_deref() == Some(binding_id))
    }

    pub fn sample_resources(&self) -> ResourceSnapshot {
        let monitor = lock(&self.inner.resource_monitor);
        monitor.sample()
    }

    /// Opens a workspace root after verifying that `root_id` belongs to `project_id`.
    pub fn workspace_for_root(&self, project_id: &str, root_id: &str) -> AppResult<Workspace> {
        let roots = self.inner.database.root_records(project_id)?;
        let record = roots
            .into_iter()
            .find(|r| r.id == root_id)
            .ok_or_else(|| AppError::InvalidRequest("root does not belong to project".into()))?;
        Workspace::open(project_id, &record.id, Path::new(&record.absolute_path))
    }

    pub fn primary_workspace(&self, project_id: &str) -> AppResult<Workspace> {
        let roots = self.inner.database.root_records(project_id)?;
        let first = roots
            .first()
            .ok_or_else(|| AppError::InvalidRequest("project has no roots".into()))?;
        Workspace::open(project_id, &first.id, Path::new(&first.absolute_path))
    }
}
