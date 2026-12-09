mod harness_refresh;

use sage_core::error::AppResult;

use crate::{editor_runtime::coordination::EditorOperationCoordinator, harnesses::HarnessCatalog};
use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_acp_runtime::{NotificationError, NotificationSink, NotificationSinkFuture};
use sage_acp_service::{ACP_PROJECTION_CHANGED_EVENT, AcpService, BindingRegistry};
use sage_db::database::Database;
use sage_workbench_store::ProjectRegistryStore;
use sage_workbench_store::SettingsStore;
use tauri::Manager;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveProjectError {
    GenerationUnavailable,
    StaleGeneration,
    ForeignProject,
    Storage,
}

#[derive(Debug)]
pub(crate) struct ProjectTransitionLock(tokio::sync::RwLock<u64>);

impl ProjectTransitionLock {
    pub(crate) fn new(epoch: u64) -> Self {
        Self(tokio::sync::RwLock::new(epoch))
    }

    pub(crate) async fn lock(&self) -> tokio::sync::RwLockWriteGuard<'_, u64> {
        self.0.write().await
    }

    pub(crate) fn try_lock(
        &self,
    ) -> Result<tokio::sync::RwLockWriteGuard<'_, u64>, tokio::sync::TryLockError> {
        self.0.try_write()
    }

    pub(crate) async fn read(&self) -> tokio::sync::RwLockReadGuard<'_, u64> {
        self.0.read().await
    }
}

pub(crate) struct ActiveProjectContext<'a> {
    _transition: tokio::sync::RwLockReadGuard<'a, u64>,
    project_id: SageProjectId,
    generation: ProjectGeneration,
}

impl ActiveProjectContext<'_> {
    pub(crate) fn project_id(&self) -> &SageProjectId {
        &self.project_id
    }

    pub(crate) fn generation(&self) -> ProjectGeneration {
        self.generation
    }
}

#[derive(Debug)]
pub(crate) struct AppState {
    pub database: Database,
    pub settings: SettingsStore,
    pub acp: AcpService,
    pub harnesses: HarnessCatalog,
    pub harness_version_cache: sage_acp_core::DisplayVersionCache,
    pub editor_operations: EditorOperationCoordinator,
    pub project_transitions: ProjectTransitionLock,
    pub startup_recovery_notice: Option<String>,
    pub terminals: crate::user_terminal::TerminalSessionPort,
    pub archive_releases: crate::commands::chat::archive::ArchiveReleases,
}

impl AppState {
    pub(crate) fn release_idle_runtimes_periodically(app: tauri::AppHandle) {
        tauri::async_runtime::spawn(async move {
            let interval = sage_acp_service::AcpService::IDLE_SWEEP_INTERVAL;
            let mut sweeps =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            sweeps.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut pressure_streak: u8 = 0;
            loop {
                sweeps.tick().await;
                let state = app.state::<AppState>();
                if state.acp.is_idle_release_stopped() {
                    break;
                }
                crate::window::memory::try_suspend_if_minimized(&app);
                let voice_running = app
                    .try_state::<crate::voice_input::VoiceInputState>()
                    .is_some_and(|voice| voice.has_worker());
                if !voice_running && !state.acp.has_active_lanes() {
                    pressure_streak = 0;
                    continue;
                }
                let app_for_sweep = app.clone();
                let current_streak = pressure_streak;
                let swept = tauri::async_runtime::spawn_blocking(move || {
                    let now = std::time::Instant::now();
                    if let Some(voice) =
                        app_for_sweep.try_state::<crate::voice_input::VoiceInputState>()
                    {
                        voice.sweep_idle(&app_for_sweep);
                    }
                    let raw_pressure = crate::window::memory::is_under_memory_pressure();
                    let next_streak = if raw_pressure {
                        current_streak.saturating_add(1)
                    } else {
                        0
                    };
                    let sustained_pressure = next_streak >= 2;
                    if sustained_pressure {
                        crate::window::memory::reclaim_on_pressure(&app_for_sweep);
                    }
                    let parked = app_for_sweep
                        .state::<AppState>()
                        .acp
                        .release_idle_runtimes_with_pressure(now, sustained_pressure);
                    (parked, next_streak)
                })
                .await;
                match swept {
                    Ok((Some(0), next_streak)) => pressure_streak = next_streak,
                    Ok((Some(parked), next_streak)) => {
                        pressure_streak = next_streak;
                        tracing::info!(parked, "released idle Chats' runtimes");
                        crate::window::memory::try_suspend_if_minimized(&app);
                    }
                    Err(_) => tracing::warn!("an idle-release sweep failed"),
                    Ok((None, _)) => break,
                }
            }
        });
    }

    pub(crate) async fn lock_active_project(
        &self,
        project_id: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<ActiveProjectContext<'_>, ActiveProjectError> {
        let transition = self.project_transitions.read().await;
        let expected = ProjectGeneration::new(*transition)
            .map_err(|_| ActiveProjectError::GenerationUnavailable)?;
        if generation != expected {
            return Err(ActiveProjectError::StaleGeneration);
        }
        let active = self
            .database
            .active_project_id()
            .map_err(|_| ActiveProjectError::Storage)?;
        if active.as_deref() != Some(project_id.as_str()) {
            return Err(ActiveProjectError::ForeignProject);
        }
        Ok(ActiveProjectContext {
            _transition: transition,
            project_id: project_id.clone(),
            generation,
        })
    }

    #[cfg(test)]
    pub(crate) fn try_new(database: Database) -> AppResult<Self> {
        let settings = SettingsStore::in_memory()?;
        let trash_recovery =
            crate::commands::editor::resource_trash::recover_pending_at_startup(&database)?;
        let transition_epoch = trash_recovery
            .as_ref()
            .map_or(0, |recovery| recovery.transition_epoch);
        let registry = std::sync::Arc::new(BindingRegistry::default());
        let acp = AcpService::new_with_registry_for_test(database.clone(), registry.clone())
            .map_err(|_| {
                sage_core::error::AppError::InvalidRequest(
                    "bounded ACP restart recovery failed; durable history was preserved".into(),
                )
            })?;
        Ok(Self {
            database,
            settings,
            acp,
            harnesses: HarnessCatalog::with_registry(registry),
            harness_version_cache: sage_acp_core::DisplayVersionCache::default(),
            editor_operations: EditorOperationCoordinator::default(),
            project_transitions: ProjectTransitionLock::new(transition_epoch),
            startup_recovery_notice: trash_recovery.map(|recovery| recovery.notice),
            terminals: crate::user_terminal::TerminalSessionPort::desktop(),
            archive_releases: Default::default(),
        })
    }

    pub(crate) fn try_new_desktop(
        database: Database,
        settings: SettingsStore,
        app: tauri::AppHandle,
    ) -> AppResult<Self> {
        Self::try_new_desktop_with_registry(
            database,
            settings,
            app,
            std::sync::Arc::new(BindingRegistry::default()),
            false,
        )
    }

    fn try_new_desktop_with_registry(
        database: Database,
        settings: SettingsStore,
        app: tauri::AppHandle,
        registry: std::sync::Arc<BindingRegistry>,
        fixture_isolation: bool,
    ) -> AppResult<Self> {
        let trash_recovery =
            crate::commands::editor::resource_trash::recover_pending_at_startup(&database)?;
        let transition_epoch = trash_recovery
            .as_ref()
            .map_or(0, |recovery| recovery.transition_epoch);
        let title_settings = settings.clone();
        let acp = AcpService::new_with_notification_sink_and_registry(
            database.clone(),
            std::sync::Arc::new(DesktopProjectionSink::new(app.clone(), database.clone())),
            registry.clone(),
            sage_acp_service::ServiceHostConfig {
                host: Some(std::sync::Arc::new(crate::acp::host::AppAcpHost(
                    app.clone(),
                ))),
                title_settings: Some(std::sync::Arc::new(move || {
                    title_settings.title_preferences().ok()
                })),
            },
        )
        .map_err(|_| {
            sage_core::error::AppError::InvalidRequest(
                "bounded ACP restart recovery failed; durable history was preserved".into(),
            )
        })?;
        if !fixture_isolation {
            acp.enable_agents_mcp();
        }
        #[cfg(windows)]
        if !fixture_isolation {
            acp.enable_browser();
        }
        let goal_app = app.clone();
        let commands_app = app.clone();
        let access_app = app.clone();
        acp.set_harness_turn_access(std::sync::Arc::new(move |owner| {
            use tauri::Manager;
            let state = access_app.try_state::<AppState>()?;
            crate::commands::acp::session_access::harness_turn_grant(&state, owner)
        }));
        acp.set_commands_notice_sink(std::sync::Arc::new(move |notice| {
            use tauri::Emitter;
            crate::commands::draft_commands::follow_live_catalog(&commands_app, &notice);
            let _ = commands_app.emit("acp-commands-changed-v1", notice);
        }));
        acp.set_session_config_notice_sink(std::sync::Arc::new(move |notice| {
            use tauri::Emitter;
            let _ = app.emit("acp-session-config-changed-v1", notice);
        }));
        let mcp_app = goal_app.clone();
        acp.set_goal_notice_sink(std::sync::Arc::new(move |notice| {
            use tauri::Emitter;
            crate::commands::settings::overview::persist_goal_notice(&goal_app, &notice);
            let _ = goal_app.emit("acp-goal-changed-v1", notice);
        }));
        acp.set_mcp_notice_sink(std::sync::Arc::new(
            move |notice: sage_acp_core::McpChangedV1| {
                use tauri::Emitter;
                let _ = mcp_app.emit("acp-mcp-changed-v1", notice);
            },
        ));
        crate::commands::chat::archive::forget_read_marks_of_deleted_chats(&database, &settings);
        let harnesses = HarnessCatalog::with_registry(registry);
        crate::commands::settings::harness_overrides::apply_saved_to_catalog(&settings, &harnesses);
        if fixture_isolation {
            harnesses.apply_presence(Vec::new());
        }
        sage_workbench_store::forget_removed_chat_access(&database, &settings);
        let harness_version_cache = database
            .profile_directory()
            .ok()
            .map(|dir| {
                sage_acp_core::DisplayVersionCache::open_persisted(
                    dir.join("harness-display-versions-v1.json"),
                )
            })
            .unwrap_or_default();
        Ok(Self {
            database,
            settings,
            acp,
            harnesses,
            harness_version_cache,
            editor_operations: EditorOperationCoordinator::default(),
            project_transitions: ProjectTransitionLock::new(transition_epoch),
            startup_recovery_notice: trash_recovery.map(|recovery| recovery.notice),
            terminals: crate::user_terminal::TerminalSessionPort::desktop(),
            archive_releases: Default::default(),
        })
    }

    #[cfg(all(windows, feature = "acp-fixture"))]
    pub(crate) fn try_new_characterization_desktop(
        database: Database,
        settings: SettingsStore,
        app: tauri::AppHandle,
        binding: sage_acp_service::CharacterizationBinding,
    ) -> AppResult<Self> {
        let trash_recovery =
            crate::commands::editor::resource_trash::recover_pending_at_startup(&database)?;
        let transition_epoch = trash_recovery
            .as_ref()
            .map_or(0, |recovery| recovery.transition_epoch);
        let registry = std::sync::Arc::new(BindingRegistry::default());
        let acp = AcpService::new_with_characterization_sink(
            database.clone(),
            std::sync::Arc::new(DesktopProjectionSink::new(app.clone(), database.clone())),
            binding,
            registry.clone(),
            sage_acp_service::ServiceHostConfig {
                host: Some(std::sync::Arc::new(crate::acp::host::AppAcpHost(app))),
                title_settings: None,
            },
        )
        .map_err(|_| {
            sage_core::error::AppError::InvalidRequest(
                "bounded ACP restart recovery failed; durable history was preserved".into(),
            )
        })?;
        acp.enable_agents_mcp();
        acp.enable_browser();
        Ok(Self {
            database,
            settings,
            acp,
            harnesses: HarnessCatalog::with_registry_and_characterization(registry),
            harness_version_cache: sage_acp_core::DisplayVersionCache::default(),
            editor_operations: EditorOperationCoordinator::default(),
            project_transitions: ProjectTransitionLock::new(transition_epoch),
            startup_recovery_notice: trash_recovery.map(|recovery| recovery.notice),
            terminals: crate::user_terminal::TerminalSessionPort::desktop(),
            archive_releases: Default::default(),
        })
    }

    #[cfg(all(test, windows, feature = "acp-fixture"))]
    pub(crate) fn try_new_characterization(
        database: Database,
        binding: sage_acp_service::CharacterizationBinding,
    ) -> AppResult<Self> {
        let settings = SettingsStore::in_memory()?;
        settings.editor_settings()?;
        let trash_recovery =
            crate::commands::editor::resource_trash::recover_pending_at_startup(&database)?;
        let transition_epoch = trash_recovery
            .as_ref()
            .map_or(0, |recovery| recovery.transition_epoch);
        let registry = std::sync::Arc::new(BindingRegistry::default());
        let acp =
            AcpService::new_characterization_for_test(database.clone(), binding, registry.clone())
                .map_err(|_| {
                    sage_core::error::AppError::InvalidRequest(
                        "bounded ACP restart recovery failed; durable history was preserved".into(),
                    )
                })?;
        Ok(Self {
            database,
            settings,
            acp,
            harnesses: HarnessCatalog::with_registry_and_characterization(registry),
            harness_version_cache: sage_acp_core::DisplayVersionCache::default(),
            editor_operations: EditorOperationCoordinator::default(),
            project_transitions: ProjectTransitionLock::new(transition_epoch),
            startup_recovery_notice: trash_recovery.map(|recovery| recovery.notice),
            terminals: crate::user_terminal::TerminalSessionPort::desktop(),
            archive_releases: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn new(database: Database) -> Self {
        Self::try_new(database).expect("test ACP state must recover")
    }
}

use sage_acp_store::{ProjectionDeltaTracker, ProjectionDeltaV1};

struct DesktopProjectionSink {
    app: tauri::AppHandle,
    database: Database,
    routes: std::sync::Mutex<sage_acp_runtime::ProjectionNoticeRoutes>,
    deltas: std::sync::Arc<std::sync::Mutex<ProjectionDeltaTracker>>,
}

impl DesktopProjectionSink {
    fn new(app: tauri::AppHandle, database: Database) -> Self {
        Self {
            app,
            database,
            routes: Default::default(),
            deltas: Default::default(),
        }
    }

    async fn projection_delta(&self, event: &ProjectionChangedV1) -> Option<ProjectionDeltaV1> {
        if self.app.webview_windows().is_empty()
            || self.database.profile_directory().is_err()
            || !sage_acp_core::visibility::is_chat_visible(event.chat_id.as_str())
        {
            return None;
        }
        let (database, deltas, event) = (self.database.clone(), self.deltas.clone(), event.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let mut tracker = match deltas.try_lock() {
                Ok(tracker) => tracker,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return None,
            };
            tracker.compute_pooled(&database, &event)
        })
        .await
        .ok()
        .flatten()
    }
}

impl NotificationSink for DesktopProjectionSink {
    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        crate::notifications::observe(&self.app, event);
    }
    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        Box::pin(async move {
            use tauri::Emitter;
            let routed = {
                let mut routes = self
                    .routes
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                sage_acp_runtime::route_projection_notice(&mut routes, event)
            };
            match routed {
                Ok(event) => {
                    if let Some(delta) = self.projection_delta(&event).await {
                        let _ = self
                            .app
                            .emit(sage_acp_service::ACP_PROJECTION_DELTA_EVENT, delta);
                    }
                    self.app.emit(ACP_PROJECTION_CHANGED_EVENT, event)
                }
                Err(child) => self
                    .app
                    .emit(sage_acp_service::ACP_CHILD_PROJECTION_CHANGED_EVENT, child),
            }
            .map_err(|_| NotificationError::SinkUnavailable)
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
#[path = "state_fixture.rs"]
mod desktop_fixture;
