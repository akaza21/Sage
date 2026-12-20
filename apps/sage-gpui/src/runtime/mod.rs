//! In-process backend runtime seam wrapping Sage's pure-Rust crates.
//!
//! Split cleanly into `mod.rs` (lifecycle, bootstrap, harnesses, resources, pinned apps),
//! `acp.rs` (projects, chats & ACP turn dispatch), `workspace.rs` (atomic `sage-editor`
//! & bounded walks), and `git.rs` (Git CLI facade).

mod acp;
mod artifacts;
mod chats;
mod discovery;
mod event_batch;
mod fork_rewind;
mod harnesses;
pub use self::discovery::HarnessSignInAction;
pub use self::event_batch::coalesce_backend_events;
pub use self::harnesses::VerifiedHarnessBinary;
pub use self::model_discovery::{
    EffortSelection, SendPromptRequest, SteerTurnRequest, select_effort_option,
};
pub use self::session_lifecycle::{
    ModelSelection, SessionReusePlan, plan_session_reuse, same_binding, select_model_option,
};
pub use self::turn_ops::build_command_prompt;
mod external_vault;
mod git;
mod model_discovery;
mod passwords;
mod preferences;
mod quota_and_activity;
mod repo_state;
mod session_lifecycle;
mod slash_catalog;
mod turn_access;
mod turn_ops;
mod voice;
mod workspace;

pub use self::quota_and_activity::ChildTranscriptRequest;
pub use self::slash_catalog::SlashCommandEntry;
pub use self::voice::VoiceProgressDto;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sage_acp_core::DisplayVersionCache;
use sage_acp_service::{AcpService, BindingRegistry, ServiceHostConfig};
use sage_acp_store::open_migrated_database;
use sage_core::error::{AppError, AppResult};
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::ProjectLayoutRequest;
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
    MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, SearchHit, validate_safe_svg_bytes,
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
    QuotaUpdated(sage_acp_service::ProviderUsageSummaryDto),
    QuotaProbeFinished {
        summary: Option<sage_acp_service::ProviderUsageSummaryDto>,
        error: Option<String>,
    },
    VoiceProgress(VoiceProgressDto),
    VoiceDownloadFinished(Result<(), String>),
    VoiceDictationEvent {
        target_chat_id: String,
        text: String,
        stable_text: String,
        unstable_tail: String,
        is_final: bool,
    },
    VoiceDictationEnded {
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
    pub database: Database,
    pub settings: SettingsStore,
    pub repo_state: sage_repo_state::RepoStateService,
    pub acp: AcpService,
    pub harnesses: HarnessCatalog,
    pub harness_version_cache: DisplayVersionCache,
    pub harness_refresh_in_flight: std::sync::atomic::AtomicBool,
    quota_probe_queue: Mutex<QuotaProbeQueue>,
    pub terminals: TerminalSessionPort,
    pub passwords: sage_browser::PasswordsState,
    pub browsing_history: sage_browser::BrowsingHistory,
    pub vault_provider: Mutex<ExternalVaultProvider>,
    pub resource_monitor: Mutex<ResourceMonitor>,
    pub last_acp_project_id: Arc<Mutex<Option<String>>>,
    pub last_layout: Arc<Mutex<Option<ProjectLayoutRequest>>>,
    pub rail_limits: Mutex<sage_workbench_store::RailChatLimits>,
    pub pending_active_chat: Arc<Mutex<Option<(String, String)>>>,
    pub active_chat_writer_busy: Arc<std::sync::atomic::AtomicBool>,
    pub(in crate::runtime) voice: Arc<voice::VoiceManager>,
    pub(crate) chat_page_load_delay_ms: std::sync::atomic::AtomicU64,
    pub events: broadcast::Sender<BackendEvent>,
}

impl BackendRuntime {
    pub fn open_default() -> AppResult<Self> {
        let profile_dir = resolve_profile_dir();
        std::fs::create_dir_all(&profile_dir)?;
        Self::open_in(profile_dir)
    }

    pub fn open_in(profile_dir: PathBuf) -> AppResult<Self> {
        std::fs::create_dir_all(&profile_dir)?;
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("sage-backend")
            .build()
            .map_err(|err| AppError::InvalidRequest(format!("tokio runtime init failed: {err}")))?;

        let db_path = profile_dir.join("sage.db");
        let database = open_migrated_database(
            &db_path,
            DatabaseOptions {
                reader_busy_timeout: sage_workbench_store::READER_BUSY_TIMEOUT,
                storage_limits: StorageLimits::production(),
            },
        )?;
        let _ = database.purge_side_chats();
        sage_workbench_store::cleanup_empty_private_chats(&database);

        let settings = SettingsStore::open(&profile_dir.join("settings.db"))?;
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
        let last_layout = Arc::new(Mutex::new(None));
        let acp = AcpService::new_with_notification_sink_and_registry(
            database.clone(),
            Arc::new(GpuiProjectionSink {
                tx: events.clone(),
                active_project_id: Arc::clone(&last_acp_project_id),
                last_layout: Arc::clone(&last_layout),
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
        acp.enable_agents_mcp();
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
        let inner = Arc::new(RuntimeInner {
            profile_dir,
            tokio: tokio_handle,
            _tokio_rt: BackgroundTokioRuntime(Some(tokio)),
            database,
            settings,
            repo_state,
            acp,
            harnesses,
            harness_version_cache,
            harness_refresh_in_flight: std::sync::atomic::AtomicBool::new(false),
            quota_probe_queue: Mutex::new(QuotaProbeQueue::default()),
            terminals: TerminalSessionPort::desktop(),
            passwords,
            browsing_history,
            vault_provider,
            resource_monitor: Mutex::new(ResourceMonitor::new()),
            last_acp_project_id,
            last_layout,
            rail_limits: Mutex::default(),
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
        let runtime = Self { inner };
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

    pub fn synced_acp_project_id(&self) -> Option<String> {
        self.inner
            .last_acp_project_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        let snap = self
            .inner
            .database
            .bootstrap_snapshot_with_catalog(&self.inner.harnesses, &self.rail_limits())?;
        if let Some(project) = &snap.project {
            *self
                .inner
                .last_layout
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ProjectLayoutRequest {
                project_id: project.id.clone(),
                tabs: snap.tabs.clone(),
                active_tab_id: snap.active_tab_id.clone(),
                selected_root_id: snap.selected_root_id.clone(),
                selected_resource: snap.selected_resource.clone(),
            });
        }
        Ok(snap)
    }

    pub fn harness_definitions(&self) -> Vec<HarnessDefinition> {
        self.inner.harnesses.onboarding_definitions()
    }

    pub fn sample_resources(&self) -> ResourceSnapshot {
        let monitor = self
            .inner
            .resource_monitor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

pub fn resolve_profile_dir() -> PathBuf {
    if let Some(explicit) = std::env::var_os("SAGE_PROFILE_DIR") {
        return PathBuf::from(explicit);
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Sage").join("profile");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Sage")
            .join("profile");
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("sage").join("profile");
    }
    std::env::var_os("HOME")
        .map(|h| {
            PathBuf::from(h)
                .join(".local")
                .join("share")
                .join("sage")
                .join("profile")
        })
        .unwrap_or_else(|| std::env::temp_dir().join("sage-profile"))
}
