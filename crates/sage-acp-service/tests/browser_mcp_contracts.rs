use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use sage_acp_core::{McpAdmission, ProjectionChangedV1};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
};
use sage_acp_service::{
    AcpHost, AcpHostError, AcpService, BindingRegistry, HostFuture, McpListenerGuard,
    ServiceHostConfig,
};
use sage_acp_store::open_migrated_database;
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{ProjectCreateStore, insert_new_chat};

struct NoopSink;
impl NotificationSink for NoopSink {
    fn observe_committed_projection(&self, _: &ProjectionChangedV1) {}
    fn observe_turn_notice(&self, _: &ProjectionChangedV1) {}
    fn observe_recovery_required(&self, _: NotificationRecovery) {}
    fn publish<'a>(&'a self, _: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        Box::pin(async { Ok::<(), NotificationError>(()) })
    }
}

struct TestBrowserHost {
    called: AtomicBool,
    service: std::sync::OnceLock<Arc<AcpService>>,
}

impl AcpHost for TestBrowserHost {
    fn service(&self) -> &AcpService {
        self.service.get().expect("service bound")
    }
    fn spawn(&self, _task: HostFuture<()>) {}
    fn open_external_link(&self, _url: &str) -> Result<(), AcpHostError> {
        Ok(())
    }
    fn retire_preview_owner(&self, _owner: &RuntimeOwner) -> bool {
        false
    }
    fn prepare_browser_mcp(
        &self,
        _database: &Database,
        owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)> {
        self.called.store(true, Ordering::Release);
        let env = [
            ("SAGE_BROWSER_MCP_ADDR".into(), "127.0.0.1:1".into()),
            ("SAGE_BROWSER_MCP_HOST_PID".into(), "1".into()),
            (
                "SAGE_BROWSER_MCP_SESSION".into(),
                owner.session_id.as_str().into(),
            ),
            ("SAGE_BROWSER_MCP_TOKEN".into(), "a".repeat(64)),
        ];
        let admission = McpAdmission::browser_stdio("/usr/bin/sage-host".into(), env).ok()?;
        Some((
            admission,
            McpListenerGuard::new(Arc::new(AtomicBool::new(false))),
        ))
    }
    fn close_browser_tab(&self, _label: String) -> HostFuture<Result<(), AcpHostError>> {
        Box::pin(async { Ok(()) })
    }
    fn close_browser_tab_for_shutdown(&self, _label: &str) -> Result<(), AcpHostError> {
        Ok(())
    }
    fn quarantine_browser_tab(&self, _label: &str) {}
    fn clear_browser_highlight(&self, _label: &str) {}
    fn emit_browser_agent_control(&self, _tab: &str) {}
}

#[test]
fn enable_browser_mcp_and_remote_attachment_sync_contracts() {
    let dir = TestTempDir::new("acp-browser-mcp");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let db = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let project = db.create_project_from_root(&repo).unwrap();
    let pid = SageProjectId::parse(&project.id).unwrap();
    let chat_id = {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        let id = insert_new_chat(&tx, pid.as_str(), false, None).unwrap();
        tx.commit().unwrap();
        id
    };
    let cid = SageChatId::parse(chat_id).unwrap();
    let sid = SageAgentSessionId::parse("sess-remote-1").unwrap();

    let host = Arc::new(TestBrowserHost {
        called: AtomicBool::new(false),
        service: std::sync::OnceLock::new(),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let service = rt.block_on(async {
        Arc::new(
            AcpService::new_with_notification_sink_and_registry(
                db,
                Arc::new(NoopSink),
                Arc::new(BindingRegistry::default()),
                ServiceHostConfig {
                    host: Some(Arc::clone(&host) as Arc<dyn AcpHost>),
                    title_settings: None,
                },
            )
            .unwrap(),
        )
    });
    let _ = host.service.set(Arc::clone(&service));
    service.enable_browser_mcp();
    service
        .sync_remote_browser_attach(&pid, &cid, "browser-7", "https://example.com/", 1, false)
        .expect("attach");
    assert_eq!(
        service.browser_attachment(&pid, &cid).unwrap().tab_revision,
        1
    );
    assert!(service.sync_remote_browser_take_over("browser-7"));
    assert!(service.browser_chat_under_user_control(&pid, &cid));
    assert!(service.sync_remote_browser_hand_back("browser-7"));
    assert!(!service.browser_chat_under_user_control(&pid, &cid));
    service.sync_remote_browser_navigated("browser-7", "https://example.com/next", 2);
    assert_eq!(
        service.browser_attachment(&pid, &cid).unwrap().tab_revision,
        2
    );
    service.sync_remote_browser_detach(&pid, &cid, "browser-7");
    assert!(service.browser_attachment(&pid, &cid).is_none());

    // Verify prepare_browser_mcp hook is reachable across all OSes when enabled.
    let owner = RuntimeOwner {
        project_id: pid,
        chat_id: cid,
        session_id: sid,
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let (admission, mut guard) = host
        .prepare_browser_mcp(service.database(), &owner)
        .unwrap();
    guard.commit();
    assert!(host.called.load(Ordering::Acquire));
    assert_eq!(admission.wire()[0]["name"], "sage-browser");
    let _ = service.shutdown_blocking();
}
