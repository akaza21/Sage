//! Lean black-box contract tests for Milestone M2b (`Settings -> Remote Hosts` + local-FS decouplings).
//!
//! Contracts locked in:
//! 1. Markdown link pre-classification (`classify_pure_markdown_link`) and remote OSC 7 / relative
//!    terminal path resolution (`parse_osc7_remote_path`, `resolve_remote_relative_path_with_cwd`).
//! 2. `HostScoped` terminal authority/registry key isolation + `file_actions` remote branching.
//! 3. `Settings -> Remote Hosts` section rendering, form/store CRUD, and `BackendRuntime` isolation.

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteOsKind, RemotePath};
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget,
    RemoteHostsPreferences,
};
use uuid::Uuid;

use sage_gpui_chat::agent::md_links::{PureLinkClassification, classify_pure_markdown_link};
use sage_gpui_core::browser::{UrlSecurityKind, url_security_kind};
use sage_gpui_core::file_actions::{
    format_remote_resource_path, sanitize_download_filename, system_file_rows,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_core::terminal::links::{
    parse_osc7_remote_path, resolve_remote_relative_path_with_cwd,
};
use sage_gpui_core::terminal::{TerminalProjectAuthority, TerminalTabRegistry};
use sage_gpui_core::ui::ComputerStatus;
use sage_gpui_shell::settings::SettingsView;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-m2b-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn sample_remote_record(host_id: &str, name: &str) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: host_id.to_owned(),
        display_name: name.to_owned(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: Some("dev".into()),
                host: "build.internal".into(),
                port: Some(2222),
                identity_file: None,
                proxy_jump: None,
            },
        }],
        preferred_route_kind: Some("directSsh".into()),
        os_kind: None,
        arch: None,
        tailnet_name: None,
        always_on: false,
        auto_connect: true,
        idle_shutdown_policy: IdleShutdownPolicy::Exit30m,
        max_access_mode: SessionAccessMode::WorkspaceWrite,
        connect_timeout_secs: 60,
        last_seen_ms: None,
        cached_summary: None,
    }
}

fn quiet_preferences() -> RemoteHostsPreferences {
    RemoteHostsPreferences {
        auto_discover_tailscale: false,
        auto_import_ssh_config: false,
        default_idle_policy: IdleShutdownPolicy::KeepAlive,
        default_connect_timeout_secs: 60,
        ..RemoteHostsPreferences::default()
    }
}

#[test]
fn pure_markdown_links_and_remote_terminal_paths_contract() {
    let cases = [
        ("https://example.com/docs", false, true, false),
        ("mailto:user@example.com", false, true, false),
        ("javascript:alert(1)", false, false, false),
        ("data:text/html,hi", false, false, false),
        (r"\\server\share\file.txt", false, false, false),
        ("chat-workspaces/proj/file.rs", false, false, false),
        ("../secret.txt", false, false, false),
        ("src/lib.rs:42:7", false, false, true),
        ("src/lib.rs#L12", true, false, false),
    ];
    for (raw, priv_, is_web, is_cand) in cases {
        let got = classify_pure_markdown_link(raw, priv_);
        assert_eq!(
            matches!(got, PureLinkClassification::WebUrl(_)),
            is_web,
            "{raw}"
        );
        assert_eq!(
            matches!(got, PureLinkClassification::CandidatePath { .. }),
            is_cand,
            "{raw}"
        );
    }

    assert_eq!(
        parse_osc7_remote_path("file:///home/dev/repo%201", RemoteOsKind::Linux)
            .map(|p| p.as_str().to_owned()),
        Some("/home/dev/repo 1".to_owned())
    );
    assert_eq!(
        parse_osc7_remote_path(
            "file://localhost/home/dev/Caf%C3%A9%231%25",
            RemoteOsKind::Linux
        )
        .map(|p| p.as_str().to_owned()),
        Some("/home/dev/Café#1%".to_owned())
    );
    assert_eq!(
        parse_osc7_remote_path("file://otherhost/home/dev/repo", RemoteOsKind::Linux),
        None
    );
    let own_machine = sage_acp_core::detect_local_device_name();
    assert_eq!(
        parse_osc7_remote_path(&format!("file://{own_machine}/tmp/a"), RemoteOsKind::Linux)
            .map(|p| p.as_str().to_owned()),
        Some("/tmp/a".to_owned())
    );
    assert_eq!(
        sage_gpui_core::terminal::links::parse_osc7_remote_path_for_host(
            "file://gpu-box.local/tmp/a",
            RemoteOsKind::Linux,
            Some("gpu-box"),
        )
        .map(|p| p.as_str().to_owned()),
        Some("/tmp/a".to_owned())
    );
    assert_eq!(
        sage_gpui_core::terminal::links::parse_osc7_remote_path_for_host(
            "file://evil-other/tmp/a",
            RemoteOsKind::Linux,
            Some("gpu-box"),
        ),
        None
    );
    assert_eq!(
        parse_osc7_remote_path("file:///C:/Users/dev/Caf%C3%A9", RemoteOsKind::Windows)
            .map(|p| p.as_str().to_owned()),
        Some("C:\\Users\\dev\\Café".to_owned())
    );
    assert_eq!(
        parse_osc7_remote_path("file://nas/share/dir", RemoteOsKind::Windows),
        None
    );

    let root = RemotePath::new("/home/dev/app").expect("root path");
    let cwd = RemotePath::new("/home/dev/app/crates/ui").expect("cwd path");
    let rels = resolve_remote_relative_path_with_cwd(
        Some(&root),
        Some(&cwd),
        RemoteOsKind::Linux,
        "src/main.rs",
    );
    assert_eq!(
        rels,
        vec!["crates/ui/src/main.rs".to_owned(), "src/main.rs".to_owned()]
    );
    assert_eq!(
        url_security_kind(Some("http://localhost:5173")),
        UrlSecurityKind::Loopback
    );
}

#[test]
fn host_scoped_terminal_registry_and_file_path_helpers_contract() {
    let auth = TerminalProjectAuthority::new(Some("proj"));
    let mut reg = TerminalTabRegistry::default();
    let remote_id = HostInstanceId::new();
    let local_scope = auth.current_scope().expect("local scope");

    let local_pending = reg.begin_spawn(&local_scope, None);
    let remote_pending = reg.begin_spawn_for_host(HostId::Remote(remote_id), &local_scope, None);
    assert_ne!(local_pending, remote_pending);
    assert_eq!(reg.tabs_of_host(HostId::Local, "proj").count(), 1);
    assert_eq!(
        reg.tabs_of_host(HostId::Remote(remote_id), "proj").count(),
        1
    );

    assert_eq!(
        format_remote_resource_path(Some(r"C:\repo"), "src/main.rs", RemoteOsKind::Windows),
        r"C:\repo\src\main.rs"
    );
    assert_eq!(
        format_remote_resource_path(Some("/repo/"), "src/main.rs", RemoteOsKind::Linux),
        "/repo/src/main.rs"
    );
    assert_eq!(
        sanitize_download_filename("../evil/out.txt").as_deref(),
        Some("out.txt")
    );
    assert_eq!(sanitize_download_filename(".."), None);
}

#[gpui::test]
fn remote_hosts_settings_ui_store_and_file_actions_contract(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = temp_dir("settings");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");

    let saved = runtime
        .upsert_remote_host(sample_remote_record("pending:one", "Build Box"))
        .expect("upsert remote host");
    assert_eq!(runtime.list_remote_hosts().expect("list").len(), 1);
    assert_eq!(
        runtime.host_connection_state(&saved.host_id),
        HostConnectionState::Disconnected
    );

    let prefs = runtime
        .set_remote_hosts_preferences(quiet_preferences())
        .expect("save prefs");
    assert_eq!(prefs.default_connect_timeout_secs, 60);

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));

    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::RemoteHosts, cx)
    });
    vcx.run_until_parked();
    vcx.read(|cx| {
        assert_eq!(view.read(cx).active_section(), SettingsSection::RemoteHosts);
        let res = ResourceRef {
            root_id: "r0".into(),
            relative_path: "src/lib.rs".into(),
        };
        assert_eq!(
            system_file_rows(&state, HostId::Local, "p1", &res, false).len(),
            2
        );
        assert_eq!(
            system_file_rows(
                &state,
                HostId::Remote(HostInstanceId::new()),
                "p1",
                &res,
                false
            )
            .len(),
            2
        );
        assert_eq!(
            system_file_rows(
                &state,
                HostId::Remote(HostInstanceId::new()),
                "p1",
                &res,
                true
            )
            .len(),
            1
        );
    });
    let add_bounds = vcx
        .debug_bounds("remote-hosts-header-add")
        .expect("add host button rendered");
    assert!(vcx.debug_bounds("remote-host-conn-0").is_some());
    vcx.simulate_click(add_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("remote-form-save").is_some());
    assert!(vcx.debug_bounds("remote-form-test").is_some());

    runtime.mark_host_connecting(&saved.host_id);
    state.update(vcx, |s, _| s.refresh_host_registry());
    let shown = |vcx: &gpui::VisualTestContext| {
        state.read_with(vcx, |s, _| {
            ComputerStatus::of_first_connection(s, &s.palette()).map(|(_, label)| label)
        })
    };
    assert_eq!(shown(vcx).as_deref(), Some("Build Box · Connecting…"));

    runtime.delete_remote_host(&saved.host_id).expect("delete");
    state.update(vcx, |s, _| s.refresh_host_registry());
    assert_eq!(shown(vcx), None);
    assert!(runtime.list_remote_hosts().expect("list empty").is_empty());
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn a_computer_in_use_shows_stop_trying_beside_stop(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = temp_dir("stop-trying");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    runtime
        .set_remote_hosts_preferences(quiet_preferences())
        .expect("save prefs");
    let mut record = sample_remote_record("pending:one", "Build Box");
    record.auto_connect = false;
    let id = runtime.upsert_remote_host(record).expect("save").host_id;
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));
    runtime.fail_test_host(
        &id,
        HostConnectError::HelperInTheWay(HelperInTheWay::AppOpen),
    );
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.connect_later(&id, 0, cx);
    });
    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::RemoteHosts, cx)
    });
    vcx.run_until_parked();

    let stop = vcx.debug_bounds("remote-host-stop-0").expect("Stop");
    let stop_trying = vcx
        .debug_bounds("remote-host-stop-trying-0")
        .expect("Stop Trying has an id of its own");
    assert_ne!(stop, stop_trying);

    vcx.simulate_click(stop_trying.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        runtime.host_connection_state(&id),
        HostConnectionState::Disconnected
    );
    assert!(vcx.debug_bounds("remote-host-stop-trying-0").is_none());
    let _ = fs::remove_dir_all(&profile);
}
