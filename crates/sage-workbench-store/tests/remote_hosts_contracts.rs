//! Black-box contract tests for `remote_hosts` and `remote_hosts_preferences` persistence.
//!
//! Contracts locked in:
//! 1. `SettingsStore` persists `RemoteHostRecord`s and `RemoteHostsPreferences`, caps hosts at `MAX_REMOTE_HOSTS`, and rejects `FullAccess` or credential-bearing URLs.
//! 2. `promote_host_instance_id` atomically promotes pending hosts and deduplicates routes across SSH + Tailscale for matching `HostInstanceId`s.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::ListedThread;
use sage_workbench_store::{
    IdleShutdownPolicy, MAX_REMOTE_HOSTS, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord,
    RemoteHostRoute, RemoteHostSshTarget, RemoteHostSummaryCache, RemoteHostsPreferences,
    SettingsStore, SharingPreferences,
};
use uuid::Uuid;

fn ssh_host(id: &str, name: &str, host: &str) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: id.into(),
        display_name: name.into(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: Some("dev".into()),
                host: host.into(),
                port: None,
                identity_file: None,
                proxy_jump: None,
            },
        }],
        preferred_route_kind: Some("directSsh".into()),
        os_kind: None,
        arch: None,
        tailnet_name: None,
        always_on: true,
        auto_connect: true,
        idle_shutdown_policy: IdleShutdownPolicy::Exit30m,
        max_access_mode: SessionAccessMode::Auto,
        connect_timeout_secs: 15,
        last_seen_ms: None,
        cached_summary: None,
    }
}

#[test]
fn remote_hosts_crud_bounds_and_promotion_dedupe_contract() {
    let dir = std::env::temp_dir().join(format!("sage-remote-hosts-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("settings.db");
    let store = SettingsStore::open(&db).unwrap();

    let mut invalid = ssh_host("bad-1", "Bad", "ok.example");
    invalid.max_access_mode = SessionAccessMode::FullAccess;
    assert!(store.upsert_remote_host(invalid).is_err());

    let mut secret_url = ssh_host("bad-2", "Secret", "ok.example");
    secret_url.routes = vec![RemoteHostRoute::TailscaleServeWss {
        url: "wss://box.ts.net?token=leak".into(),
    }];
    assert!(store.upsert_remote_host(secret_url).is_err());

    let instance_id = Uuid::new_v4().hyphenated().to_string();
    store
        .upsert_remote_host(ssh_host("pending-ssh", "Akaza", "akaza.local"))
        .unwrap();
    let promoted = store
        .promote_host_instance_id("pending-ssh", &instance_id, vec![])
        .unwrap();
    assert_eq!(promoted.host_id, instance_id);

    let mut ts_dup = ssh_host("pending-ts", "Akaza TS", "akaza.ts.net");
    ts_dup.routes = vec![RemoteHostRoute::TailscaleServeWss {
        url: "wss://akaza.tailnet.ts.net/sage/v1/ws".into(),
    }];
    store.upsert_remote_host(ts_dup).unwrap();
    let merged = store
        .promote_host_instance_id("pending-ts", &instance_id, vec![])
        .unwrap();
    assert_eq!(merged.host_id, instance_id);
    assert_eq!(merged.routes.len(), 2);
    assert!(merged.routes[0].kind_name() == "tailscaleServeWss");
    assert!(store.get_remote_host("pending-ts").unwrap().is_none());

    store
        .update_remote_host_runtime_cache(
            &instance_id,
            1_700_000_000_000,
            Some(RemoteHostOsKind::Linux),
            Some(RemoteHostArch::X86_64),
            Some(RemoteHostSummaryCache {
                project_count: 3,
                thread_count: 8,
                active_turns: 1,
                open_requests: 0,
                host_name: Some("akaza".into()),
            }),
        )
        .unwrap();

    let threads: Vec<_> = (0..501_i64)
        .map(|at| ListedThread {
            project_id: "p".into(),
            project_name: None,
            thread_id: at.to_string(),
            title: "A thread".into(),
            updated_at: at,
            pinned: false,
            binding_id: None,
            created_at: at,
            parent_chat_id: None,
        })
        .collect();
    store
        .save_remote_host_threads(&instance_id, threads)
        .unwrap();

    for i in 1..MAX_REMOTE_HOSTS {
        store
            .upsert_remote_host(ssh_host(&format!("h-{i}"), &format!("Host {i}"), "h.local"))
            .unwrap();
    }
    assert!(
        store
            .upsert_remote_host(ssh_host("overflow", "Overflow", "h.local"))
            .is_err()
    );

    let prefs = RemoteHostsPreferences {
        auto_discover_tailscale: false,
        auto_import_ssh_config: true,
        default_idle_policy: IdleShutdownPolicy::KeepAlive,
        default_connect_timeout_secs: 60,
    };
    store.set_remote_hosts_preferences(prefs.clone()).unwrap();
    assert!(!store.sharing_preferences().unwrap().is_shared);
    let [over_ssh, sharing] = [None, Some(8443)].map(|https_port| SharingPreferences {
        is_shared: true,
        https_port,
    });
    store.set_sharing_preferences(over_ssh).unwrap();
    assert_eq!(store.sharing_preferences().unwrap(), over_ssh);
    store.set_sharing_preferences(sharing).unwrap();
    drop(store);

    let reopened = SettingsStore::open(&db).unwrap();
    assert_eq!(reopened.sharing_preferences().unwrap(), sharing);
    let loaded = reopened.get_remote_host(&instance_id).unwrap().unwrap();
    assert_eq!(loaded.os_kind, Some(RemoteHostOsKind::Linux));
    assert_eq!(loaded.cached_summary.unwrap().project_count, 3);
    let kept = reopened.remote_host_threads(&instance_id).unwrap();
    assert_eq!(kept.len(), 500);
    assert_eq!(
        kept.last().unwrap().thread_id,
        "1",
        "the oldest is left out"
    );
    assert_eq!(reopened.remote_hosts_preferences().unwrap(), prefs);
    reopened.delete_remote_host(&instance_id).unwrap();
    assert!(
        reopened
            .remote_host_threads(&instance_id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened.list_remote_hosts().unwrap().len(),
        MAX_REMOTE_HOSTS - 1
    );

    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
