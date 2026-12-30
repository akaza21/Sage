//! `LocalHostEngine::open_in` bootstrap and `shutdown_blocking` lifecycle.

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
use sage_resource_monitor::ResourceMonitor;
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::SettingsStore;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::acp_turn_access::install_harness_turn_access;
use crate::artifact_ops::wire_artifacts_mcp;
use crate::delegation_ops::wire_agents_mcp;
use crate::engine_state_types::{HostRunMode, QuotaProbeQueue};
use crate::event_sink::HostProjectionSink;
use crate::kept_reads::KeptReads;
use crate::local_engine::{EngineInner, LocalHostEngine, RemoteBrowserState};
use crate::local_engine_helpers::{
    BackgroundTokioRuntime, DATABASE_CLOSE_LIMIT, build_repo_state, read_or_create_host_id,
};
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
        let _ = sage_workbench_store::purge_side_chats(&database);
        sage_workbench_store::cleanup_empty_private_chats(&database);

        let settings = SettingsStore::open(&profile_dir.join("settings.db"))?;
        #[cfg(unix)]
        if let Err(error) = sage_core::profile_dir::close_profile_to_others(&profile_dir) {
            tracing::warn!(%error, "other users of this computer may be able to read the profile");
        }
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

        let event_log_id = Uuid::new_v4();
        let event_seq = Arc::new(AtomicU64::new(0));
        let (events_tx, _) = broadcast::channel(256);
        let emit: Arc<dyn Fn(HostEvent) + Send + Sync> = {
            let tx = events_tx.clone();
            let seq_counter = Arc::clone(&event_seq);
            Arc::new(move |event| {
                // Client-private unicast commands must not advance the shared sequence stream,
                // otherwise other connected clients observe a sequence gap and trigger Resync.
                let seq = if matches!(event, HostEvent::BrowserMcpCommand { .. }) {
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
            startup_reconcile_done: AtomicBool::new(false),
            startup_reconcile_ready: reconcile_ready_rx,
            quota_probe_queue: Mutex::new(QuotaProbeQueue::default()),
            terminals: TerminalSessionPort::desktop(),
            terminal_streams: TerminalStreamManager::default(),
            resource_monitor: Mutex::new(ResourceMonitor::new()),
            last_acp_project_id,
            layout_lock: Mutex::default(),
            saves_and_moves: Mutex::default(),
            is_quitting: AtomicBool::new(false),
            git_writers: Arc::default(),
            clones: Default::default(),
            logins: Default::default(),
            chats_holding_sends: tokio::sync::watch::Sender::default(),
            open_request_watch,
            pending_active_chat: Arc::new(Mutex::new(None)),
            active_chat_writer_busy: Arc::new(AtomicBool::new(false)),
            chat_page_load_delay_ms: AtomicU64::new(0),
            active_sends: Mutex::default(),
            client_intents: Mutex::default(),
            resolved_permissions: Mutex::default(),
            staged_uploads: Mutex::default(),
            access_limits: Mutex::default(),
            guest_projects: Mutex::default(),
            remote_browser,
            kept_reads: KeptReads::default(),
            event_log_id,
            event_seq: Arc::clone(&event_seq),
            events: events_tx,
            emit,
            idle_release_abort: Mutex::new(None),
            under_memory_pressure: AtomicBool::new(false),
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
            goal_emit(HostEvent::ProjectionChanged {
                project_id: owner.project_id.as_str().to_owned(),
                chat_id: owner.chat_id.as_str().to_owned(),
            });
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

        let idle_weak = Arc::downgrade(&inner);
        let idle_handle = tokio_handle
            .spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut load_meter = sage_resource_monitor::LoadMeter::default();
                let mut prev_low_mem = false;
                let mut low_mem = false;
                tick.tick().await;
                loop {
                    tick.tick().await;
                    let Some(rt) = idle_weak.upgrade() else {
                        break;
                    };
                    let reading_low_mem = load_meter.read().load().is_low_on_memory;
                    if std::mem::replace(&mut prev_low_mem, reading_low_mem) == reading_low_mem {
                        low_mem = reading_low_mem;
                    }
                    rt.under_memory_pressure.store(low_mem, Ordering::Release);
                    let now = Instant::now();
                    rt.acp.release_idle_runtimes_with_pressure(now, low_mem);
                    sage_workspace::path_index::evict_if_idle_with_pressure(now, low_mem);
                    if low_mem {
                        sage_git::evict_status_cache_under_pressure();
                    }
                }
            })
            .abort_handle();
        *inner
            .idle_release_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(idle_handle);

        let engine = Self::from_inner(inner);
        engine.forget_old_unsaved_text();
        engine.sync_active_project_to_acp();
        if matches!(mode, HostRunMode::Daemon { .. }) {
            sage_acp_core::visibility::set_headless_mode(true);
            engine.tokio_handle().spawn_blocking(|| {
                sage_acp_core::load_folders_beside_home();
            });
            engine.spawn_harness_discovery();
        }
        Ok(engine)
    }

    pub fn is_under_memory_pressure(&self) -> bool {
        self.inner
            .under_memory_pressure
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn shutdown_blocking(&self) {
        if let Some(abort) = self
            .inner
            .idle_release_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            abort.abort();
        }
        self.cancel_clones();
        self.inner.logins.end_all();
        self.inner.remote_browser.clear_all();
        self.inner.terminal_streams.clear_all();
        let _ = self.inner.terminals.shutdown();
        let _ = self.inner.acp.shutdown_blocking();
        let database = self.inner.database.clone();
        let settings = self.inner.settings.clone();
        let closing = self.inner.tokio.spawn_blocking(move || {
            (
                database.checkpoint_and_close(),
                settings.checkpoint_and_close(),
            )
        });
        let closed = self
            .inner
            .tokio
            .block_on(async { tokio::time::timeout(DATABASE_CLOSE_LIMIT, closing).await });
        match closed {
            Ok(Ok((db_res, settings_res))) => {
                if let Err(error) = db_res {
                    tracing::warn!(%error, "could not close the database cleanly");
                }
                if let Err(error) = settings_res {
                    tracing::warn!(%error, "could not close the settings store cleanly");
                }
            }
            Err(_) => tracing::warn!("the database was still busy, the next start cleans it up"),
            _ => {}
        }
    }
}
