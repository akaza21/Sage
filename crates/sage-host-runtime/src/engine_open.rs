//! `LocalHostEngine::open_in` bootstrap and shared subsystem wiring.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use sage_acp_core::DisplayVersionCache;
use sage_acp_service::{AcpService, BindingRegistry, ServiceHostConfig};
use sage_acp_store::open_migrated_database;
use sage_core::error::{AppError, AppResult};
use sage_core::profile_dir::create_profile_dir;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_harness_catalog::HarnessCatalog;
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_resource_monitor::{ResourceMonitor, SelfMemorySampler};
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::SettingsStore;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::acp_turn_access::install_harness_turn_access;
use crate::artifact_ops::wire_artifacts_mcp;
use crate::delegation_ops::wire_agents_mcp;
use crate::editor_open_cache::EditorOpenCache;
use crate::editor_transfer::EditorTransferStore;
use crate::engine_lifecycle::spawn_idle_maintenance_loop;
use crate::engine_state_types::{HostRunMode, QuotaProbeQueue};
use crate::event_sink::HostProjectionSink;
use crate::kept_reads::KeptReads;
use crate::local_engine::{EngineInner, LocalHostEngine, RemoteBrowserState};
use crate::local_engine_helpers::{
    BackgroundTokioRuntime, build_repo_state, read_or_create_host_id,
};
use crate::port_probe::DevPortProbeCache;
use crate::pty_manager::TerminalStreamManager;
use crate::quota_ops::usage_to_wire;
use crate::remote_host_host::HeadlessAcpHost;

impl LocalHostEngine {
    pub fn open_in(profile_dir: PathBuf, mode: HostRunMode) -> AppResult<Self> {
        create_profile_dir(&profile_dir)?;
        let host_instance_id = read_or_create_host_id(&profile_dir)?;
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("sage-host-backend")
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

        let settings = SettingsStore::open(&profile_dir.join("settings.db"))?;
        #[cfg(unix)]
        if let Err(error) = sage_core::profile_dir::close_profile_to_others(&profile_dir) {
            tracing::warn!(%error, "other users of this computer may be able to read the profile");
        }

        let event_log_id = Uuid::new_v4();
        let event_seq = Arc::new(AtomicU64::new(0));
        let (events_tx, _) = broadcast::channel(256);
        let emit: Arc<dyn Fn(HostEvent) + Send + Sync> = {
            let tx = events_tx.clone();
            let seq_counter = Arc::clone(&event_seq);
            Arc::new(move |event| {
                // Client-private unicast commands and scoped streaming text deltas must not
                // advance the shared sequence stream, otherwise other connected clients
                // observe a sequence gap and trigger Resync.
                let seq = if matches!(
                    event,
                    HostEvent::BrowserMcpCommand { .. } | HostEvent::ChatStreamDelta(_)
                ) {
                    0
                } else {
                    seq_counter.fetch_add(1, Ordering::AcqRel) + 1
                };
                let _ = tx.send(SequencedHostEvent {
                    event_log_id,
                    seq,
                    event,
                });
            })
        };

        let registry = Arc::new(BindingRegistry::default());
        if let Ok(custom) = settings.custom_acp_agents() {
            registry.apply_custom_acp_agents(&custom);
        }
        let title_settings = settings.clone();
        let last_acp_project_id = Arc::new(Mutex::new(None));
        let open_request_watch = Arc::default();
        let tokio_handle = tokio.handle().clone();
        let remote_browser = Arc::new(RemoteBrowserState::default());
        let headless_host = matches!(mode, HostRunMode::Daemon { .. }).then(|| {
            Arc::new(HeadlessAcpHost::with_browser_state(
                tokio_handle.clone(),
                Arc::clone(&emit),
                Arc::clone(&remote_browser),
            ))
        });

        let acp = AcpService::new_with_notification_sink_and_registry(
            database.clone(),
            Arc::new(HostProjectionSink {
                emit: Arc::clone(&emit),
                active_project_id: Arc::clone(&last_acp_project_id),
                open_request_watch: Arc::clone(&open_request_watch),
            }),
            registry.clone(),
            ServiceHostConfig {
                host: headless_host
                    .as_ref()
                    .map(|h| Arc::clone(h) as Arc<dyn sage_acp_service::AcpHost>),
                title_settings: Some(Arc::new(move || title_settings.title_preferences().ok())),
            },
        )
        .map_err(|_| {
            AppError::InvalidRequest(
                "bounded ACP restart recovery failed; history preserved".into(),
            )
        })?;
        let terminals = Arc::new(TerminalSessionPort::desktop());
        acp.attach_terminal_port(Arc::clone(&terminals));
        wire_artifacts_mcp(&acp, Arc::clone(&emit));
        if matches!(mode, HostRunMode::Daemon { .. }) {
            acp.enable_browser_mcp();
        }
        acp.acknowledge_projection_bootstrap();

        let harnesses = HarnessCatalog::with_registry(registry);
        let harness_version_cache =
            DisplayVersionCache::open_persisted(profile_dir.join("harness-versions.json"));
        sage_acp_service::configure_antigravity_models_cache_path(
            profile_dir.join("antigravity-models-cache.json"),
        );

        let repo_state = build_repo_state(
            &database,
            &settings,
            &tokio_handle,
            headless_host.is_some(),
            Arc::clone(&emit),
        );
        let editor_open_cache = EditorOpenCache::with_file_events(repo_state.subscribe_files());
        let editor_transfers = EditorTransferStore::new(profile_dir.join("editor-transfers"));
        let (reconcile_ready_tx, reconcile_ready_rx) = tokio::sync::watch::channel(false);

        let inner = Arc::new(EngineInner {
            profile_dir,
            host_instance_id,
            mode,
            started_at: Instant::now(),
            tokio: tokio_handle.clone(),
            _tokio_rt: BackgroundTokioRuntime(Some(tokio)),
            sent_originals: Default::default(),
            database,
            settings,
            repo_state,
            acp: Arc::new(acp),
            harnesses,
            harness_version_cache,
            installed_programs: Default::default(),
            harness_refresh_in_flight: AtomicBool::new(false),
            harness_prewarm_in_flight: AtomicBool::new(false),
            preferred_harness_id: Mutex::new(None),
            startup_reconcile_done: AtomicBool::new(false),
            startup_reconcile_ready: reconcile_ready_rx,
            deferred_maintenance_started: AtomicBool::new(false),
            deferred_maintenance_completed: AtomicBool::new(false),
            quota_probe_queue: Mutex::new(QuotaProbeQueue::default()),
            terminals,
            terminal_streams: TerminalStreamManager::default(),
            resource_monitor: Mutex::new(ResourceMonitor::new()),
            self_memory_sampler: Mutex::new(SelfMemorySampler::new()),
            dev_port_cache: DevPortProbeCache::default(),
            editor_open_cache,
            editor_transfers,
            last_acp_project_id,
            layout_lock: Mutex::default(),
            saves_and_moves: Mutex::default(),
            is_quitting: AtomicBool::new(false),
            git_writers: Arc::default(),
            clones: Default::default(),
            logins: Default::default(),
            import_jobs: Default::default(),
            harness_installs: Default::default(),
            chats_holding_sends: tokio::sync::watch::Sender::default(),
            open_request_watch,
            pending_active_chat: Arc::new(Mutex::new(None)),
            active_chat_writer_busy: Arc::new(AtomicBool::new(false)),
            chat_page_load_delay_ms: AtomicU64::new(0),
            active_sends: Mutex::default(),
            cold_activations: Mutex::default(),
            client_intents: Mutex::default(),
            resolved_permissions: Mutex::default(),
            staged_uploads: Mutex::default(),
            access_limits: Mutex::default(),
            guest_projects: Mutex::default(),
            remote_browser,
            kept_reads: KeptReads::default(),
            bootstrap_fast_hits: AtomicU64::new(0),
            bootstrap_full_builds: AtomicU64::new(0),
            chat_refresh_reused_terminal_turns: AtomicU64::new(0),
            chat_refresh_reused_turn_json: AtomicU64::new(0),
            chat_refresh_reused_live_items: AtomicU64::new(0),
            event_log_id,
            event_seq: Arc::clone(&event_seq),
            events: events_tx,
            emit,
            idle_release_abort: Mutex::new(None),
            under_memory_pressure: AtomicBool::new(false),
            save_recovery_done: AtomicBool::new(false),
            save_recovery_pending: Mutex::new(None),
            save_recovery_locks: Mutex::default(),
            last_persisted_harness_auth: Mutex::default(),
            search_catchup_in_flight: Mutex::default(),
        });

        if let Some(host) = &headless_host {
            host.bind_service(Arc::clone(&inner.acp));
        }
        let weak = Arc::downgrade(&inner);
        inner.acp.set_quota_changed_listener(Arc::new(move || {
            if let Some(rt) = weak.upgrade()
                && let Ok(summary) = rt.acp.provider_usage()
                && let Some(wire) = usage_to_wire(summary)
            {
                (rt.emit)(HostEvent::QuotaUpdated(wire));
            }
        }));
        let goal_emit = Arc::clone(&inner.emit);
        inner.acp.set_goal_notice_sink(Arc::new(move |owner| {
            goal_emit(HostEvent::projection_changed(
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
            ));
        }));
        let cmd_emit = Arc::clone(&inner.emit);
        inner.acp.set_commands_notice_sink(Arc::new(move |_| {
            cmd_emit(HostEvent::CommandsChanged);
        }));
        if headless_host.is_none() {
            let mcp_emit = Arc::clone(&inner.emit);
            inner.acp.set_mcp_notice_sink(Arc::new(move |_| {
                mcp_emit(HostEvent::McpServersChanged);
            }));
        }
        install_harness_turn_access(&inner);
        wire_agents_mcp(&inner, reconcile_ready_tx);

        let idle_handle = spawn_idle_maintenance_loop(&inner, &tokio_handle);
        *inner
            .idle_release_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(idle_handle);

        let engine = Self::from_inner(inner);
        engine.sync_active_project_to_acp();
        if matches!(mode, HostRunMode::Daemon { .. }) {
            sage_acp_core::visibility::set_headless_mode(true);
            engine.spawn_deferred_startup_maintenance();
            engine.tokio_handle().spawn_blocking(|| {
                sage_acp_core::load_folders_beside_home();
            });
            engine.spawn_harness_discovery();
        }
        Ok(engine)
    }
}
