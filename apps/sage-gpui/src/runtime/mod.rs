//! In-process backend runtime seam wrapping Sage's pure-Rust crates.
//!
//! Split cleanly into `mod.rs` (lifecycle, bootstrap, harnesses, resources, pinned apps),
//! `acp.rs` (projects, chats & ACP turn dispatch), `workspace.rs` (atomic `sage-editor`
//! & bounded walks), and `git.rs` (Git CLI facade).

mod acp;
mod chats;
mod harnesses;
pub use self::harnesses::VerifiedHarnessBinary;
pub use self::model_discovery::{
    EffortSelection, SendPromptRequest, build_command_prompt, select_effort_option,
};
pub use self::session_lifecycle::{
    ModelSelection, SessionReusePlan, plan_session_reuse, same_binding, select_model_option,
};
mod external_vault;
mod git;
mod model_discovery;
mod passwords;
mod session_lifecycle;
mod workspace;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sage_acp_core::{DisplayVersionCache, ProjectionChangedV1};
use sage_acp_runtime::{NotificationError, NotificationSink, NotificationSinkFuture};
use sage_acp_service::{AcpService, BindingRegistry, ServiceHostConfig};
use sage_acp_store::open_migrated_database;
use sage_core::error::{AppError, AppResult};
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::harness::HarnessDefinition;
use sage_domain::project::BootstrapSnapshot;
use sage_harness_catalog::HarnessCatalog;
use sage_resource_monitor::{ResourceMonitor, ResourceSnapshot};
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::{
    PinnedAppIconKind, PinnedAppRecord, PinnedAppScope, PinnedAppStore, ProjectRegistryStore,
    SettingsStore, SideChatStore, WorkbenchStore, canonical_app_origin, default_access_for_url,
    sanitize_pinned_app_title,
};
use sage_workspace::Workspace;
use tokio::sync::broadcast;
use uuid::Uuid;

pub use passwords::{
    CredentialSource, ExternalCliStatus, ExternalVaultProvider, OriginCredential,
    exact_autofill_origin, probe_external_vault_clis,
};
pub use workspace::{
    MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, SearchHit, validate_safe_svg_bytes,
};

/// Live events pushed from Rust backend services to the GPUI UI layer.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    ProjectionChanged { project_id: String, chat_id: String },
    HarnessesUpdated,
    Toast { message: String, is_error: bool },
    Resync,
}

struct GpuiProjectionSink {
    tx: broadcast::Sender<BackendEvent>,
}

impl NotificationSink for GpuiProjectionSink {
    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        let tx = self.tx.clone();
        Box::pin(async move {
            let _ = tx.send(BackendEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
            });
            Ok::<(), NotificationError>(())
        })
    }
}

/// Shared, thread-safe handle to all Sage backend engines.
#[derive(Clone)]
pub struct BackendRuntime {
    pub(super) inner: Arc<RuntimeInner>,
}

pub(super) struct RuntimeInner {
    pub profile_dir: PathBuf,
    pub tokio: tokio::runtime::Runtime,
    pub database: Database,
    pub settings: SettingsStore,
    pub acp: AcpService,
    pub harnesses: HarnessCatalog,
    pub harness_version_cache: DisplayVersionCache,
    pub terminals: TerminalSessionPort,
    pub passwords: sage_browser::PasswordsState,
    pub vault_provider: Mutex<ExternalVaultProvider>,
    pub resource_monitor: Mutex<ResourceMonitor>,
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
        let acp = AcpService::new_with_notification_sink_and_registry(
            database.clone(),
            Arc::new(GpuiProjectionSink { tx: events.clone() }),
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
        acp.acknowledge_projection_bootstrap();

        let harnesses = HarnessCatalog::with_registry(registry);
        let passwords = sage_browser::PasswordsState::new(&profile_dir.join("passwords"));
        let vault_provider = Mutex::new(passwords::load_vault_provider(&profile_dir));

        Ok(Self {
            inner: Arc::new(RuntimeInner {
                profile_dir,
                tokio,
                database,
                settings,
                acp,
                harnesses,
                harness_version_cache: DisplayVersionCache::default(),
                terminals: TerminalSessionPort::desktop(),
                passwords,
                vault_provider,
                resource_monitor: Mutex::new(ResourceMonitor::new()),
                events,
            }),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.inner.events.subscribe()
    }

    pub fn emit(&self, event: BackendEvent) {
        let _ = self.inner.events.send(event);
    }

    pub fn profile_dir(&self) -> &Path {
        &self.inner.profile_dir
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
        self.inner.tokio.handle().clone()
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        self.inner
            .database
            .bootstrap_snapshot_with_catalog(&self.inner.harnesses)
    }

    /// Runs 2-phase CLI harness presence + version discovery synchronously.
    ///
    /// Phase 1 finds executables and marks them detecting; Phase 2 probes versions per binary
    /// so bindings that require version verification (Claude Code, Antigravity, Pi, OpenCode)
    /// are admitted into `BindingRegistry` as soon as each probe completes.
    pub fn rediscover_harnesses_blocking(&self) {
        let _lock = self.inner.harnesses.lock_rediscovery();
        let saved = self.inner.settings.harness_overrides().unwrap_or_default();
        let mut config_dirs = BTreeMap::new();
        let mut overrides: HashMap<String, PathBuf> = HashMap::new();
        for ov in saved {
            if let Some(dir) = ov.config_dir {
                config_dirs.insert(ov.harness_id.clone(), dir);
            }
            if let Some(path) = ov.binary_path {
                overrides.insert(ov.harness_id, PathBuf::from(path));
            }
        }
        self.inner.harnesses.apply_overrides(config_dirs);
        if let Ok(custom) = self.inner.settings.custom_acp_agents() {
            self.inner
                .harnesses
                .binding_registry()
                .apply_custom_acp_agents(&custom);
        }

        let presence =
            sage_acp_core::discover_installed_harness_presence_with_overrides(&overrides);
        self.inner
            .harnesses
            .apply_presence_with_sources(presence.clone());
        self.emit(BackendEvent::HarnessesUpdated);

        let discovered = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
            &presence,
            &self.inner.harness_version_cache,
            |(probed, source)| {
                self.inner
                    .harnesses
                    .apply_probed_with_source(probed, *source);
                self.emit(BackendEvent::HarnessesUpdated);
            },
        );
        self.inner
            .harnesses
            .apply_discovery_with_sources(discovered);
        self.emit(BackendEvent::HarnessesUpdated);
    }

    /// Runs non-blocking 2-phase CLI harness discovery on a background thread.
    pub fn spawn_harness_discovery(&self) {
        let rt = self.clone();
        std::thread::Builder::new()
            .name("sage-harness-discovery".into())
            .spawn(move || rt.rediscover_harnesses_blocking())
            .ok();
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

    pub fn pinned_apps(&self, project_id: Option<&str>) -> Vec<PinnedAppRecord> {
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        PinnedAppStore::open(&path)
            .list_for_project(project_id)
            .unwrap_or_default()
    }

    pub fn add_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        let (parsed, allowed_origin) =
            canonical_app_origin(raw_url).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let fallback_host = parsed.host_str().unwrap_or("app");
        let now = sage_core::time::now_millis();
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        let store = PinnedAppStore::open(&path);
        let record = PinnedAppRecord {
            id: format!("app-{}", Uuid::new_v4()),
            title: sanitize_pinned_app_title(title, fallback_host),
            url: parsed.to_string(),
            allowed_origin,
            icon_kind: PinnedAppIconKind::Monogram,
            icon_value: title.chars().next().map(|c| c.to_uppercase().to_string()),
            scope: PinnedAppScope::Global,
            project_id: None,
            agent_access: default_access_for_url(&parsed),
            keep_alive: false,
            sort_order: 0,
            last_active_at: now,
            created_at: now,
        };
        store
            .insert(record)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        store
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    pub fn delete_pinned_app(
        &self,
        id: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        let store = PinnedAppStore::open(&path);
        store
            .delete(id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        store
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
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

    /// Reads real ACP slash commands advertised by an active session, excluding panel-only entries.
    pub fn available_slash_commands(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
    ) -> Vec<sage_acp_core::AvailableCommand> {
        use sage_acp_core::CommandDispatch;
        use sage_acp_protocol::contract::{SageAgentSessionId, SageChatId, SageProjectId};
        use sage_acp_protocol::scheduler::RuntimeOwner;
        let (Ok(project_id), Ok(chat_id), Ok(session_id)) = (
            SageProjectId::parse(project_id),
            SageChatId::parse(chat_id),
            SageAgentSessionId::parse(session_id),
        ) else {
            return Vec::new();
        };
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        self.inner
            .acp
            .available_commands(&owner)
            .map(|state| {
                state
                    .snapshot()
                    .commands
                    .into_iter()
                    .filter(|c| !matches!(c.dispatch, CommandDispatch::Panel(_)))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn resolve_profile_dir() -> PathBuf {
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
