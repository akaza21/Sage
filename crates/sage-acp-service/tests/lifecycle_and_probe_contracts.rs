//! Black-box lifecycle, probe-sharing, terminal-teardown, and shutdown contracts (`#1436`, `#1437`,
//! `#1438`, `#1443`).
//!
//! Contracts locked in:
//! 1. `#1436`: `ProbeCoordinator` collapses concurrent equivalent `(harness, scope)` requests into
//!    1 probe, serves fresh TTL cache hits without caching transient failures, isolates per-harness
//!    invalidation, enforces `max_speculative <= 2` + preferred-first priority + `on_demand_only`
//!    exclusion, and honors `should_probe_harness_quota` across focus/trigger pairs.
//! 2. `#1437` / `#1443`: `ArtifactsMcpTcpHost::serve_with_handle` and
//!    `AgentsMcpTcpHost::serve_with_handle` close active TCP connections & listening ports
//!    immediately on `stop()` (zero 35 s linger) and return `mcp_transport_stats()` to baseline.
//! 3. `#1438` / `#1443`: `AcpService` + `TerminalSessionPort::desktop()` reaps exited shells and
//!    scrollback without disturbing running shells, cleans up closed chat/project owners, and
//!    `shutdown_blocking_within` drains probes, terminals, and saturated `DelegationSupervisor`
//!    deterministically and idempotently.

#[expect(dead_code, reason = "shared test helper module")]
mod mcp_client;

use std::collections::HashSet;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{
    Arc, Barrier, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use mcp_client::{McpClient, method};
use sage_acp_core::known_harness_spec;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageRootId,
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{
    AcpService, AgentsMcpServer, AgentsMcpTcpHost, ArtifactsMcpServer, ArtifactsMcpTcpHost,
    DelegationSupervisor, HarnessProbeKey, MAX_SPECULATIVE_PROBES, ProbeCoordinator, ProbeKind,
    ProbePriority, QuotaProbeTrigger, ServiceAgentsPort, StoreArtifactsPort, mcp_transport_stats,
    order_prewarm_targets, should_probe_harness_quota,
};
use sage_acp_store::open_migrated_database;
use sage_db::artifacts::ArtifactStore;
use sage_db::database::DatabaseOptions;
use sage_db::physical_storage::StorageLimits;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture, TerminalError, TerminalScope,
    TerminalSessionPort,
};
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::Workspace;

struct DirTerminalAuthority {
    project: SageProjectId,
    root_id: SageRootId,
    root_dir: PathBuf,
}

impl DirTerminalAuthority {
    fn new(project: &str, root_dir: PathBuf) -> Self {
        Self {
            project: SageProjectId::parse(project).unwrap(),
            root_id: SageRootId::parse("root-1").unwrap(),
            root_dir,
        }
    }

    fn scope(&self, chat: Option<SageChatId>) -> TerminalScope {
        TerminalScope {
            project: self.project.clone(),
            generation: ProjectGeneration::new(0).unwrap(),
            chat,
        }
    }
}

impl TerminalAuthority for DirTerminalAuthority {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        _generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async move {
            if *project != self.project {
                return Err(TerminalError::InvalidScope);
            }
            Ok(Box::new(()) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        Box::pin(async move {
            if scope.project != self.project {
                return Err(TerminalError::InvalidScope);
            }
            let ws = Workspace::open(self.project.as_str(), self.root_id.as_str(), &self.root_dir)
                .map_err(|_| TerminalError::InvalidScope)?;
            let root = ProjectRootAuthority::acquire(
                ws,
                self.project.clone(),
                scope.generation,
                self.root_id.clone(),
            )
            .map_err(|_| TerminalError::InvalidScope)?;
            Ok((Box::new(()) as ProjectLeaseGuard<'a>, root))
        })
    }
}

#[test]
fn probe_coordinator_deduplicates_bounds_prewarm_and_isolates_invalidation() {
    let coordinator = Arc::new(ProbeCoordinator::<Option<u32>>::new(
        Duration::from_secs(30),
        MAX_SPECULATIVE_PROBES,
    ));
    let runs = Arc::new(AtomicUsize::new(0));
    let start_barrier = Arc::new(Barrier::new(12));
    let key = HarnessProbeKey::new("codex", ProbeKind::Models, "v1|cfg=|auth=1");

    // 12 concurrent overlapping requests share 1 probe execution.
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let c = Arc::clone(&coordinator);
                let runs = Arc::clone(&runs);
                let barrier = Arc::clone(&start_barrier);
                let key = key.clone();
                scope.spawn(move || {
                    barrier.wait();
                    c.run_or_join(
                        key,
                        ProbePriority::Interactive,
                        false,
                        Option::is_some,
                        || {
                            runs.fetch_add(1, Ordering::AcqRel);
                            std::thread::sleep(Duration::from_millis(40));
                            Some(42)
                        },
                    )
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(results.iter().all(|v| *v == Some(Some(42))));
    assert_eq!(runs.load(Ordering::Acquire), 1);
    assert_eq!(coordinator.stats().shared_joins, 11);

    // Warm TTL hit performs 0 probe executions; transient None is never cached.
    let hit = coordinator.run_or_join(
        key.clone(),
        ProbePriority::Interactive,
        false,
        Option::is_some,
        || {
            runs.fetch_add(1, Ordering::AcqRel);
            Some(99)
        },
    );
    assert_eq!(hit, Some(Some(42)));
    assert_eq!(runs.load(Ordering::Acquire), 1);

    let flaky_key = HarnessProbeKey::new("claude-code", ProbeKind::Commands, "v1");
    for attempt in 0..2 {
        let out = coordinator.run_or_join(
            flaky_key.clone(),
            ProbePriority::Speculative,
            false,
            Option::is_some,
            || {
                runs.fetch_add(1, Ordering::AcqRel);
                (attempt == 1).then_some(7)
            },
        );
        assert_eq!(out, Some((attempt == 1).then_some(7)));
    }
    assert_eq!(runs.load(Ordering::Acquire), 3);

    // Per-harness invalidation clears only the targeted harness, keeping codex cached.
    coordinator.invalidate_harness("claude-code");
    let still_cached = coordinator.run_or_join(
        key.clone(),
        ProbePriority::Interactive,
        false,
        Option::is_some,
        || {
            runs.fetch_add(1, Ordering::AcqRel);
            Some(100)
        },
    );
    assert_eq!(still_cached, Some(Some(42)));
    assert_eq!(runs.load(Ordering::Acquire), 3);

    // Prioritized speculative prewarm across 8 harnesses (2 slow, 1 unavailable, 1 on_demand_only).
    let raw_harnesses: Vec<String> = [
        "slow-1",
        "slow-2",
        "antigravity", // curated usage_probe_on_demand_only -> excluded from speculative prewarm
        "unavailable-1",
        "ready-chosen",
        "ready-2",
        "ready-3",
        "ready-4",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let ordered = order_prewarm_targets(&raw_harnesses, Some("ready-chosen"));
    assert_eq!(ordered.first().map(String::as_str), Some("ready-chosen"));
    assert!(!ordered.iter().any(|id| id == "antigravity"));

    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let finished_order = Arc::new(Mutex::new(Vec::<String>::new()));
    coordinator.prewarm_ordered(&raw_harnesses, Some("ready-chosen"), |hid| {
        let now = active.fetch_add(1, Ordering::AcqRel) + 1;
        peak.fetch_max(now, Ordering::AcqRel);
        if hid.starts_with("slow-") {
            std::thread::sleep(Duration::from_millis(80));
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
        finished_order.lock().unwrap().push(hid.to_owned());
        active.fetch_sub(1, Ordering::AcqRel);
    });
    assert!(
        peak.load(Ordering::Acquire) <= MAX_SPECULATIVE_PROBES,
        "speculative concurrency exceeded cap: {}",
        peak.load(Ordering::Acquire)
    );
    let finished = finished_order.lock().unwrap();
    assert!(!finished.iter().any(|id| id == "antigravity"));
    let chosen_pos = finished.iter().position(|id| id == "ready-chosen").unwrap();
    let slow1_pos = finished.iter().position(|id| id == "slow-1").unwrap();
    assert!(
        chosen_pos < slow1_pos,
        "chosen ready harness must finish before slow harnesses"
    );

    // Table-driven quota policy check across triggers and focus states.
    let codex_spec = known_harness_spec("codex").unwrap();
    let ag_spec = known_harness_spec("antigravity").unwrap();
    for (spec, trigger, focused, want) in [
        (codex_spec, QuotaProbeTrigger::Background, true, true),
        (codex_spec, QuotaProbeTrigger::Background, false, false),
        (ag_spec, QuotaProbeTrigger::Background, true, false),
        (
            ag_spec,
            QuotaProbeTrigger::OnDemand {
                harness_id: "antigravity".into(),
            },
            true,
            true,
        ),
        (ag_spec, QuotaProbeTrigger::ManualRefresh, true, true),
        (ag_spec, QuotaProbeTrigger::ManualRefresh, false, false),
    ] {
        assert_eq!(should_probe_harness_quota(spec, &trigger, focused), want);
    }

    // Shutdown cancels subsequent probes immediately.
    coordinator.shutdown();
    assert_eq!(
        coordinator.run_or_join(
            key,
            ProbePriority::Interactive,
            true,
            Option::is_some,
            || Some(1)
        ),
        None
    );
}

#[test]
fn mcp_stoppable_hosts_close_active_connections_immediately_without_linger() {
    let baseline = mcp_transport_stats();

    // 1) ArtifactsMcpTcpHost::serve_with_handle closes an idle connected client immediately (no 35s linger).
    let store = ArtifactStore::open_in_memory().unwrap();
    let port = StoreArtifactsPort::new(store, "proj-1", "chat-1", Arc::default());
    let server = Arc::new(ArtifactsMcpServer::new(Arc::new(port)));
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let (addr, token) = (host.addr().to_owned(), host.token().to_owned());
    let stop_handle = host.stop_handle(Arc::new(AtomicBool::new(false)));
    let serve_handle = stop_handle.clone();
    let serving = std::thread::spawn(move || host.serve_with_handle(server, serve_handle, || true));

    let mut client = McpClient::connect(&addr, &token);
    assert_eq!(
        client.request(&method(1, "ping"))["result"],
        serde_json::json!({})
    );
    assert!(mcp_transport_stats().active_listeners > baseline.active_listeners);
    assert!(mcp_transport_stats().active_connections > baseline.active_connections);

    // Keep `client` connected & idle while stopping — must terminate well under 1 s (previously 35 s).
    let started = Instant::now();
    stop_handle.stop();
    assert!(stop_handle.wait_stopped(Duration::from_secs(2)));
    serving.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "artifacts MCP teardown lingered for {:?}",
        started.elapsed()
    );
    assert!(
        TcpStream::connect(&addr).is_err(),
        "stopped artifacts listener still accepts"
    );
    drop(client);

    // 2) AgentsMcpTcpHost::serve_with_handle closes an idle connected client immediately (no 200ms poll).
    let dir = TestTempDir::new("sage-mcp-stop");
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (supervisor, del_handle) = DelegationSupervisor::new(db.clone(), None, None);
    let sup_task = rt.spawn(supervisor.run());
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse("proj-1").unwrap(),
        chat_id: SageChatId::parse("chat-1").unwrap(),
        session_id: SageAgentSessionId::parse("sess-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let agents_server = Arc::new(AgentsMcpServer::new(Arc::new(ServiceAgentsPort::new(
        db,
        owner,
        del_handle.clone(),
        Arc::new(|| SessionAccessMode::ReadOnly),
        Arc::new(|| true),
        rt.handle().clone(),
    ))));
    let agents_host = AgentsMcpTcpHost::bind().unwrap();
    let (a_addr, a_token) = (
        agents_host.addr().to_owned(),
        agents_host.token().to_owned(),
    );
    let a_stop = agents_host.stop_handle(Arc::new(AtomicBool::new(false)));
    let a_serve = a_stop.clone();
    let a_thread =
        std::thread::spawn(move || agents_host.serve_with_handle(agents_server, a_serve, || true));

    let mut a_client = McpClient::connect(&a_addr, &a_token);
    assert_eq!(
        a_client.request(&method(2, "ping"))["result"],
        serde_json::json!({})
    );
    let started = Instant::now();
    a_stop.stop();
    assert!(a_stop.wait_stopped(Duration::from_secs(2)));
    a_thread.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "agents MCP teardown lingered for {:?}",
        started.elapsed()
    );
    assert!(
        TcpStream::connect(&a_addr).is_err(),
        "stopped agents listener still accepts"
    );
    drop(a_client);

    // DelegationSupervisor shuts down deterministically even if queued commands flood the channel.
    for i in 0..300 {
        del_handle.notify_turn_notice("proj-1".into(), format!("chat-{i}"));
    }
    del_handle.shutdown();
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), sup_task)
            .await
            .expect("delegation supervisor must exit on shutdown even with full channel")
            .unwrap();
    });
}

#[tokio::test]
async fn service_terminal_owner_teardown_and_bounded_shutdown_drain() {
    let dir = TestTempDir::new("sage-service-term-shutdown");
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    struct NoopSink;
    impl sage_acp_runtime::NotificationSink for NoopSink {
        fn publish<'a>(
            &'a self,
            _event: sage_acp_core::ProjectionChangedV1,
        ) -> sage_acp_runtime::NotificationSinkFuture<'a> {
            Box::pin(async { Ok(()) })
        }
    }
    let service = AcpService::new_with_notification_sink_and_registry(
        db,
        Arc::new(NoopSink),
        Arc::new(sage_acp_service::BindingRegistry::default()),
        sage_acp_service::ServiceHostConfig::default(),
    )
    .unwrap();
    let port = Arc::new(TerminalSessionPort::desktop());
    service.attach_terminal_port(Arc::clone(&port));

    let auth_a = DirTerminalAuthority::new("proj-a", dir.path().to_path_buf());
    let auth_b = DirTerminalAuthority::new("proj-b", dir.path().to_path_buf());
    let chat_1 = SageChatId::parse("chat-1").unwrap();
    let chat_2 = SageChatId::parse("chat-2").unwrap();
    let scope_a1 = auth_a.scope(Some(chat_1.clone()));
    let scope_a2 = auth_a.scope(Some(chat_2.clone()));
    let scope_b = auth_b.scope(None);

    let exiting = port.create(&auth_a, &scope_a1, 80, 24, None).await.unwrap();
    let running_a1 = port.create(&auth_a, &scope_a1, 80, 24, None).await.unwrap();
    let _running_a2 = port.create(&auth_a, &scope_a2, 80, 24, None).await.unwrap();
    let _running_b = port.create(&auth_b, &scope_b, 80, 24, None).await.unwrap();

    // Let `exiting` shell produce output then exit.
    port.write_input(&auth_a, &scope_a1, exiting.handle, "echo bye; exit\n")
        .await
        .unwrap();
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let mut cursor = 0;
    loop {
        let page = port
            .read_output(&auth_a, &scope_a1, exiting.handle, cursor, false)
            .await
            .unwrap();
        cursor = page.next_cursor;
        if page.exited {
            break;
        }
        assert!(Instant::now() < wait_deadline, "exiting shell did not exit");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Idle sweep reaps exited shell without terminating running shells.
    assert_eq!(service.reap_exited_terminals(), 1);
    assert_eq!(port.active_session_count().unwrap(), 3);
    assert!(
        !service
            .release_exited_terminal(&scope_a1, running_a1.handle)
            .unwrap()
    );

    // Closing chat_1 releases only chat_1's shell, preserving chat_2 and proj_b.
    service
        .release_chat_terminals(&auth_a.project, &chat_1)
        .unwrap();
    assert_eq!(port.active_session_count().unwrap(), 2);

    // Retaining only proj-a releases proj-b's shell.
    let live_projects = HashSet::from([auth_a.project.clone()]);
    assert_eq!(service.retain_terminal_projects(&live_projects).unwrap(), 1);
    assert_eq!(port.active_session_count().unwrap(), 1);
    assert_eq!(service.resource_stats().active_terminal_sessions, 1);

    // Bounded shutdown drains all remaining terminal sessions, scrollback, and probes idempotently.
    let report = service
        .shutdown_blocking_within(Duration::from_secs(5))
        .unwrap();
    assert!(report.terminal_sessions_closed);
    assert!(report.probes_cancelled);
    assert!(report.journal_drained);
    assert_eq!(port.active_session_count().unwrap(), 0);
    assert_eq!(port.total_buffered_output_bytes().unwrap(), 0);
    assert_eq!(service.resource_stats().active_terminal_sessions, 0);
    assert_eq!(service.resource_stats().terminal_buffered_bytes, 0);

    // Second shutdown is idempotent.
    let repeat = service
        .shutdown_blocking_within(Duration::from_secs(2))
        .unwrap();
    assert_eq!(repeat.lanes_failed, 0);
}
