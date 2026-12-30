mod mcp_client;

use std::io::Write;
use std::net::TcpStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use mcp_client::{McpClient, method, time_until_closed, tool_call};
use sage_acp_core::{
    ArtifactCapability, ArtifactStreamTracker, McpAdmission, McpEnv, McpServerDescriptor,
};
use sage_acp_service::{
    ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_SERVER_NAME, ArtifactChange, ArtifactsMcpServer,
    ArtifactsMcpTcpHost, ArtifactsNotice, ArtifactsNoticeSink, StoreArtifactsPort,
};
use sage_core::artifacts::{CreateAnnotationInput, MAX_CONTENT_BYTES};
use sage_db::artifacts::{ArtifactKind, ArtifactStore};
use serde_json::{Value, json};

type Notices = Arc<Mutex<Vec<ArtifactsNotice>>>;

fn artifacts_port(store: &ArtifactStore, chat: &str) -> (StoreArtifactsPort, Notices) {
    let notices = Notices::default();
    let sink_notices = Arc::clone(&notices);
    let sink: ArtifactsNoticeSink =
        Arc::new(move |notice| sink_notices.lock().unwrap().push(notice));
    let sink = Arc::new(Mutex::new(Some(sink)));
    let port = StoreArtifactsPort::new(store.clone(), "proj-1", chat, sink);
    (port, notices)
}

fn direct_call(server: &ArtifactsMcpServer<StoreArtifactsPort>, name: &str, args: Value) -> Value {
    let raw = server
        .handle(tool_call(1, name, args).to_string().as_bytes())
        .expect("JSON-RPC response");
    let mut reply: Value = serde_json::from_slice(&raw).unwrap();
    reply["result"].take()
}

fn create_args(id: &str, kind: &str, content: &str) -> Value {
    json!({ "artifact_id": id, "title": format!("Title {id}"), "kind": kind, "content": content })
}

#[test]
fn artifacts_created_over_tcp_keep_versions_annotations_and_notices_per_chat() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let (port, notices) = artifacts_port(&store, "chat-1");
    let server = Arc::new(ArtifactsMcpServer::new(Arc::new(port)));
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let (addr, token) = (host.addr().to_owned(), host.token().to_owned());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let serving = std::thread::spawn(move || host.serve(server, stop_thread, || true));
    let mut client = McpClient::connect(&addr, &token);

    let init = client.request(&method(1, "initialize"));
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        ARTIFACTS_MCP_SERVER_NAME
    );
    let listed = client.request(&method(2, "tools/list"));
    let names: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "sage_create_artifact",
        "sage_update_artifact",
        "sage_patch_artifact",
        "sage_publish_file_artifact",
        "sage_list_artifacts",
        "sage_read_artifact",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }

    let mut call = |name, args| client.request(&tool_call(3, name, args))["result"].take();
    for (id, kind, content) in [
        ("arch-flow", "mermaid", "flowchart LR\n  UI --> SQLite"),
        ("metrics", "csv", "metric,value\nlatency_ms,12\n"),
        ("preview", "html", "<h1>Live Report</h1><p>OK</p>"),
        ("snippet", "code", "pub fn answer() -> u32 { 42 }"),
    ] {
        let created = call("sage_create_artifact", create_args(id, kind, content));
        assert_eq!(created["isError"], false, "{kind}: {created}");
        assert_eq!(created["structuredContent"]["artifact_id"], id);
        assert_eq!(created["structuredContent"]["version"], 1);
        assert_eq!(created["structuredContent"]["kind"], kind);
    }

    store
        .create_annotation(&CreateAnnotationInput {
            id: "ann-1".into(),
            project_id: "proj-1".into(),
            chat_id: "chat-1".into(),
            artifact_id: "arch-flow".into(),
            version: Some(1),
            quote: "UI --> SQLite".into(),
            anchor: "line:2".into(),
            anchor_kind: None,
            anchor_json: None,
            comment: "Add WAL label".into(),
            now_ms: 500,
        })
        .unwrap();
    let read = call("sage_read_artifact", json!({ "artifact_id": "arch-flow" }));
    let unresolved = &read["structuredContent"]["unresolvedAnnotations"];
    assert_eq!(unresolved[0]["comment"], "Add WAL label");
    let updated = call(
        "sage_update_artifact",
        json!({
            "artifact_id": "arch-flow",
            "content": "flowchart LR\n  UI -->|WAL| SQLite",
            "resolved_annotation_ids": ["ann-1"]
        }),
    );
    assert_eq!(updated["structuredContent"]["version"], 2, "{updated}");
    assert_eq!(
        updated["structuredContent"]["unresolved_annotation_count"],
        0
    );
    let version = |version| {
        store
            .read_artifact("proj-1", "chat-1", "arch-flow", Some(version))
            .unwrap()
    };
    assert!(!version(1).content.contains("WAL"));
    assert_eq!(version(1).summary.kind, ArtifactKind::Mermaid);
    assert!(version(2).content.contains("WAL"));
    assert!(version(2).unresolved_annotations.is_empty());

    let (other_chat, _) = artifacts_port(&store, "chat-2");
    let other_chat = ArtifactsMcpServer::new(Arc::new(other_chat));
    for (listed, count) in [
        (call("sage_list_artifacts", json!({})), 4),
        (
            direct_call(&other_chat, "sage_list_artifacts", json!({})),
            0,
        ),
    ] {
        let artifacts = listed["structuredContent"]["artifacts"].as_array().unwrap();
        assert_eq!(artifacts.len(), count, "{listed}");
    }
    let captured = notices.lock().unwrap();
    let saved = |notice: &&ArtifactsNotice| matches!(notice.change, ArtifactChange::Saved { .. });
    assert_eq!(captured.iter().filter(saved).count(), 5);
    assert!(
        captured
            .iter()
            .all(|notice| notice.project_id == "proj-1" && notice.chat_id == "chat-1")
    );
    let last_saved = captured.iter().rfind(saved).unwrap();
    assert!(matches!(
        last_saved.change,
        ArtifactChange::Saved { version: 2, .. }
    ));

    drop(client);
    stop.store(true, Ordering::Release);
    serving.join().unwrap();
}

#[test]
fn the_artifacts_listener_closes_strangers_and_recovers_its_connection_slots() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let server = ArtifactsMcpServer::new(Arc::new(artifacts_port(&store, "chat-1").0));
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let (addr, token) = (host.addr().to_owned(), host.token().to_owned());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let serving = std::thread::spawn(move || host.serve(Arc::new(server), stop_thread, || true));
    let list = method(1, "tools/list");
    let open = || {
        let mut client = McpClient::connect(&addr, &token);
        assert!(client.request(&list)["result"]["tools"].is_array());
        client
    };

    time_until_closed(&addr, &format!("wrong-bearer-token\n{list}\n"));
    let held: Vec<_> = (0..16).map(|_| open()).collect();
    time_until_closed(&addr, &format!("{token}\n{list}\n"));
    drop(held);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let mut client = McpClient::connect(&addr, &token);
        client.send(&list);
        if client.try_receive().is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "freed slots must recover");
        std::thread::sleep(Duration::from_millis(15));
    }
    (0..19).for_each(|_| drop(open()));

    let drip_addr = addr.clone();
    let drip = std::thread::spawn(move || {
        let started = Instant::now();
        let mut stream = TcpStream::connect(drip_addr).unwrap();
        while stream.write_all(b"a").is_ok() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(450));
        }
        started.elapsed()
    });
    let idle = time_until_closed(&addr, "");
    for (peer, open_for) in [("idle", idle), ("slow drip", drip.join().unwrap())] {
        assert!(
            (Duration::from_millis(1500)..=Duration::from_secs(4)).contains(&open_for),
            "{peer} peer must close on the 2 s deadline, was open {open_for:?}"
        );
    }
    drop(open());
    stop.store(true, Ordering::Release);
    serving.join().unwrap();
}

#[test]
fn unsafe_or_oversized_artifact_content_is_refused_and_never_stored() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let server = ArtifactsMcpServer::new(Arc::new(artifacts_port(&store, "chat-1").0));
    let oversized = "a".repeat(MAX_CONTENT_BYTES + 1);
    let huge_widget = json!({ "root": {
        "type": "text",
        "content": "x".repeat(sage_core::widget_spec::MAX_WIDGET_JSON_BYTES)
    }})
    .to_string();
    for (kind, payload) in [
        ("svg", r#"<svg><image href="file:///etc/passwd"/></svg>"#),
        (
            "svg",
            r#"<svg><image href="\\evil-server\share\leak.png"/></svg>"#,
        ),
        ("svg", r#"<svg><script>alert(1)</script></svg>"#),
        ("svg", r#"<svg onload="alert(1)"></svg>"#),
        ("svg", r#"<svg><a href="javascript:alert(1)">x</a></svg>"#),
        (
            "svg",
            r#"<svg><foreignObject><div>hi</div></foreignObject></svg>"#,
        ),
        ("html", r#"<img src="file:///C:/Windows/win.ini">"#),
        ("html", r#"<a href="\\fileserver\secret\doc.txt">leak</a>"#),
        ("html", r#"<iframe src="C:\Users\secret.txt"></iframe>"#),
        ("image", "file:///C:/secret.png"),
        ("markdown", &oversized),
        ("widget", r#"{"root":{"type":"divider"},"unknown":1}"#),
        ("widget", &huge_widget),
    ] {
        let refused = direct_call(
            &server,
            "sage_create_artifact",
            create_args("bad", kind, payload),
        );
        let shown = &payload[..payload.len().min(80)];
        assert_eq!(refused["isError"], true, "{kind} {shown}: {refused}");
    }
    assert!(store.list_artifacts("proj-1", "chat-1").unwrap().is_empty());

    let clean = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="100" height="40"/></svg>"#;
    let admitted = direct_call(
        &server,
        "sage_create_artifact",
        create_args("good", "svg", clean),
    );
    assert_eq!(admitted["isError"], false, "{admitted}");
    assert_eq!(store.list_artifacts("proj-1", "chat-1").unwrap().len(), 1);
}

#[test]
fn every_harness_is_offered_the_artifact_tools_with_one_widget_grammar() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let (port, notices) = artifacts_port(&store, "chat-1");
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let env = host
        .child_env()
        .into_iter()
        .map(|(key, value)| McpEnv::new(key, value))
        .collect();
    let command = if cfg!(windows) {
        r"C:\Program Files\Sage\sage-gpui.exe"
    } else {
        "/usr/local/bin/sage-gpui"
    };
    let mut admission = McpAdmission::default();
    admission.set_artifact_capability(Arc::new(port));
    admission
        .push_server(McpServerDescriptor::Stdio {
            name: ARTIFACTS_MCP_SERVER_NAME.into(),
            command: command.into(),
            args: vec![ARTIFACTS_MCP_BRIDGE_ARG.into()],
            env,
        })
        .unwrap();

    let claude = admission.claude_config().unwrap().unwrap();
    assert!(
        claude.contains(ARTIFACTS_MCP_SERVER_NAME) && claude.contains(ARTIFACTS_MCP_BRIDGE_ARG)
    );
    let allowed = admission.claude_artifact_allowed_tools().unwrap();
    assert!(allowed.contains("mcp__sage-artifacts__sage_create_artifact"));

    let codex = admission.codex_config().unwrap().unwrap();
    assert_eq!(
        codex["mcp_servers"][ARTIFACTS_MCP_SERVER_NAME]["default_tools_approval_mode"],
        "approve"
    );
    let excluded = &codex["shell_environment_policy"]["exclude"];
    let token = json!("SAGE_ARTIFACTS_MCP_TOKEN");
    assert!(excluded.as_array().unwrap().contains(&token));

    let wire = admission.wire();
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0]["name"], ARTIFACTS_MCP_SERVER_NAME);
    assert_eq!(wire[0]["args"][0], ARTIFACTS_MCP_BRIDGE_ARG);

    let pi = admission.artifact_capability().unwrap();
    let created = pi
        .call(
            "sage_create_artifact",
            create_args("pi-table", "csv", "a,b\n1,2"),
        )
        .unwrap();
    assert_eq!(created["version"], 1);
    assert_eq!(store.list_artifacts("proj-1", "chat-1").unwrap().len(), 1);
    assert_eq!(notices.lock().unwrap().len(), 1);

    let grammar = sage_core::widget_spec::WIDGET_SCHEMA_SUMMARY;
    let instructions = sage_acp_core::ARTIFACT_SERVER_INSTRUCTIONS;
    let service_tools = sage_acp_service::artifacts_mcp_tools();
    let core_tools = sage_acp_core::artifact_mcp_tools();
    assert_eq!(service_tools, core_tools);
    let create = core_tools
        .iter()
        .find(|tool| tool["name"] == "sage_create_artifact")
        .unwrap();
    let req = create["inputSchema"]["required"].as_array().unwrap();
    assert!(req.contains(&json!("artifact_id")));
    let properties = &create["inputSchema"]["properties"];
    assert!(
        properties["kind"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("widget"))
    );
    assert!(
        properties["content"]["description"]
            .as_str()
            .unwrap()
            .contains(grammar)
    );
    let patch = core_tools
        .iter()
        .find(|tool| tool["name"] == "sage_patch_artifact")
        .unwrap();
    assert!(patch["inputSchema"]["properties"]["edits"].is_object());
    let read = core_tools
        .iter()
        .find(|tool| tool["name"] == "sage_read_artifact")
        .unwrap();
    assert_eq!(
        read["inputSchema"]["properties"]["version"]["maximum"],
        sage_core::artifacts::MAX_VERSIONS_PER_ARTIFACT
    );
    let extension = include_str!("../../sage-binding-pi/src/bridge/extension.mjs");
    assert!(
        extension.contains("SAGE_ARTIFACT_TOOLS_SCHEMA")
            && !extension.contains("resolvedAnnotationIds")
    );
    assert!(!grammar.is_empty() && !instructions.is_empty());
}

#[test]
fn omitted_id_upserts_by_slug_multi_hunk_patches_and_turn_id_and_v200_context_work() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let active_turn = Arc::new(Mutex::new(Some("turn-7".to_owned())));
    let resolver = Arc::clone(&active_turn);
    let port = artifacts_port(&store, "chat-1")
        .0
        .with_turn_id_resolver(Arc::new(move || resolver.lock().unwrap().clone()));
    let server = ArtifactsMcpServer::new(Arc::new(port));

    let v1 = direct_call(
        &server,
        "sage_create_artifact",
        json!({ "title": "Auth Flow", "kind": "mermaid", "content": "flowchart LR\nA --> B" }),
    );
    assert_eq!(v1["structuredContent"]["artifact_id"], "auth-flow");
    assert_eq!(v1["structuredContent"]["version"], 1);
    *active_turn.lock().unwrap() = Some("turn-8".to_owned());
    let v2 = direct_call(
        &server,
        "sage_create_artifact",
        json!({ "title": "Auth Flow", "kind": "mermaid", "content": "flowchart LR\nA --> B --> C" }),
    );
    assert_eq!(v2["structuredContent"]["artifact_id"], "auth-flow");
    assert_eq!(v2["structuredContent"]["version"], 2);
    let other_kind = direct_call(
        &server,
        "sage_create_artifact",
        json!({ "title": "Auth Flow", "kind": "markdown", "content": "# Auth Flow" }),
    );
    assert_eq!(
        other_kind["structuredContent"]["artifact_id"],
        "auth-flow-markdown"
    );
    // Non-Latin, punctuation-differing (C/C++/C#), and >64B titles stay distinct; repeats upsert v2.
    let long_a = format!("{} alpha", "a".repeat(65));
    let long_b = format!("{} beta", "a".repeat(65));
    let distinct_titles = [
        "設計書",
        "買い物リスト",
        "План 1",
        "Отчёт 1",
        "C notes",
        "C++ notes",
        "C# notes",
        long_a.as_str(),
        long_b.as_str(),
    ];
    let mut derived_ids = Vec::new();
    for title in distinct_titles {
        let res = direct_call(
            &server,
            "sage_create_artifact",
            json!({ "title": title, "kind": "markdown", "content": format!("# {title}") }),
        );
        assert_eq!(res["structuredContent"]["version"], 1, "{title}: {res}");
        let id = res["structuredContent"]["artifact_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!derived_ids.contains(&id), "duplicate id {id} for {title}");
        derived_ids.push(id);
    }
    for (idx, title) in [(0, "設計書"), (5, "C++ notes"), (7, long_a.as_str())] {
        let repeat = direct_call(
            &server,
            "sage_create_artifact",
            json!({ "title": title, "kind": "markdown", "content": format!("# {title} v2") }),
        );
        assert_eq!(repeat["structuredContent"]["artifact_id"], derived_ids[idx]);
        assert_eq!(repeat["structuredContent"]["version"], 2);
    }

    let v3 = direct_call(
        &server,
        "sage_patch_artifact",
        json!({
            "artifact_id": "auth-flow",
            "edits": [
                { "find": "A --> B", "replace": "Client --> Gateway" },
                { "find": "--> C", "replace": "--> Store" }
            ]
        }),
    );
    assert_eq!(v3["structuredContent"]["version"], 3, "{v3}");
    let saved = store
        .read_artifact("proj-1", "chat-1", "auth-flow", None)
        .unwrap();
    assert_eq!(saved.summary.turn_id.as_deref(), Some("turn-8"));
    assert_eq!(saved.content, "flowchart LR\nClient --> Gateway --> Store");
    let bad = direct_call(
        &server,
        "sage_patch_artifact",
        json!({ "artifact_id": "auth-flow", "edits": [{ "find": "MISSING", "replace": "X" }] }),
    );
    assert_eq!(bad["isError"], true);

    let ctx_json = |v: u64| {
        json!({
            "kind": "artifactAnnotation",
            "artifactId": "auth-flow",
            "annotationId": "ann-1",
            "title": "Auth Flow",
            "version": v.to_string(),
            "quote": "Gateway",
            "anchor": "L2",
            "comment": "Rename"
        })
    };
    let ok: sage_acp_service::ArtifactAnnotationContext =
        serde_json::from_value(ctx_json(200)).unwrap();
    assert_eq!(ok.version, 200);
    assert!(
        serde_json::from_value::<sage_acp_service::ArtifactAnnotationContext>(ctx_json(201))
            .is_err()
    );
    let extension = include_str!("../../sage-binding-pi/src/bridge/extension.mjs");
    assert!(extension.contains("\"sage_publish_file_artifact\""));
}

#[test]
fn publish_file_artifact_ingests_binary_blobs_and_blocks_escapes_and_unsafe_svg() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-publish-file");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let png_1x1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(ws.join("chart.png"), png_1x1).unwrap();
    let mut chart2 = png_1x1.to_vec();
    chart2[16..20].copy_from_slice(&2u32.to_be_bytes());
    std::fs::write(ws.join("chart2.png"), &chart2).unwrap();
    std::fs::write(ws.join("report.md"), "# Q4\nAll good").unwrap();
    std::fs::write(
        ws.join("evil.svg"),
        r#"<svg><script>alert(1)</script></svg>"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("big.csv"),
        format!("a,b\n{}", "1,2\n".repeat((MAX_CONTENT_BYTES / 4) + 10)),
    )
    .unwrap();
    std::fs::write(
        ws.join("big_evil.svg"),
        format!(
            "<svg><script>alert(1)</script><desc>{}</desc></svg>",
            "x".repeat(MAX_CONTENT_BYTES + 100)
        ),
    )
    .unwrap();
    std::fs::write(ws.join("utf16.txt"), b"\xFF\xFEh\x00e\x00l\x00l\x00o\x00").unwrap();

    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let ws_root = ws.clone();
    let resolver: sage_acp_service::ProjectRootsResolver =
        Arc::new(move |_| vec![("root-1".into(), ws_root.clone())]);
    let port = StoreArtifactsPort::new(
        store.clone(),
        "proj-1",
        "chat-1",
        Arc::new(Mutex::new(None)),
    )
    .with_roots_resolver(resolver);
    let server = ArtifactsMcpServer::new(Arc::new(port));

    let img = direct_call(
        &server,
        "sage_publish_file_artifact",
        json!({ "artifact_id": "q4-chart", "workspace_path": "chart.png" }),
    );
    assert_eq!(img["isError"], false, "{img}");
    assert_eq!(img["structuredContent"]["kind"], "image");
    assert_eq!(img["structuredContent"]["version"], 1);
    let rec = store
        .read_artifact("proj-1", "chat-1", "q4-chart", None)
        .unwrap();
    let manifest = sage_core::artifacts::ArtifactMediaManifest::parse(&rec.content).unwrap();
    assert_eq!(manifest.mime, "image/png");
    assert!(manifest.has_alpha);

    let md = direct_call(
        &server,
        "sage_publish_file_artifact",
        json!({ "artifact_id": "q4-report", "workspace_path": "report.md" }),
    );
    assert_eq!(md["isError"], false, "{md}");
    assert_eq!(md["structuredContent"]["kind"], "markdown");

    let mismatch = direct_call(
        &server,
        "sage_publish_file_artifact",
        json!({ "artifact_id": "wrong-kind", "workspace_path": "chart2.png", "kind": "markdown" }),
    );
    assert_eq!(mismatch["isError"], true, "{mismatch}");
    let refused_after_store = direct_call(
        &server,
        "sage_publish_file_artifact",
        json!({ "artifact_id": "q4-report", "workspace_path": "chart2.png" }),
    );
    assert_eq!(
        refused_after_store["isError"], true,
        "{refused_after_store}"
    );
    let blob_count = std::fs::read_dir(dir.join("artifacts").join("blobs"))
        .unwrap()
        .count();
    assert_eq!(blob_count, 1);

    for bad_path in [
        "file:///etc/passwd",
        r"\\server\share\x.png",
        "../outside.png",
        ".git/config",
        "evil.svg",
        "big.csv",
        "big_evil.svg",
        "utf16.txt",
    ] {
        let refused = direct_call(
            &server,
            "sage_publish_file_artifact",
            json!({ "artifact_id": "bad", "workspace_path": bad_path }),
        );
        assert_eq!(
            refused["isError"], true,
            "must refuse {bad_path}: {refused}"
        );
    }
}

#[test]
fn a_patch_that_breaks_a_widget_keeps_its_last_good_version() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let server = ArtifactsMcpServer::new(Arc::new(artifacts_port(&store, "chat-1").0));
    let widget = |value| {
        json!({ "root": { "type": "kpi", "label": "Pass Rate", "value": value } }).to_string()
    };
    let created = direct_call(
        &server,
        "sage_create_artifact",
        create_args("dash", "widget", &widget("99.4%")),
    );
    assert_eq!(created["structuredContent"]["kind"], "widget", "{created}");
    let patch = |find, replace| {
        direct_call(
            &server,
            "sage_patch_artifact",
            json!({ "artifact_id": "dash", "find": find, "replace": replace }),
        )
    };
    assert_eq!(patch("99.4%", "100%")["structuredContent"]["version"], 2);
    assert_eq!(patch("\"kpi\"", "\"bogus\"")["isError"], true);
    let latest = direct_call(
        &server,
        "sage_read_artifact",
        json!({ "artifact_id": "dash" }),
    );
    assert_eq!(latest["structuredContent"]["version"], 2);
    let first = store
        .read_artifact("proj-1", "chat-1", "dash", Some(1))
        .unwrap();
    assert!(first.content.contains("99.4%"));
}

#[test]
fn an_artifact_is_announced_while_it_is_written_and_when_it_is_refused() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let (port, notices) = artifacts_port(&store, "chat-1");
    let written = |tool: &str, sent: &str| {
        let mut streams = ArtifactStreamTracker::default();
        assert!(streams.start_tool("call-1", tool));
        streams.push_json_delta("call-1", sent, None);
        streams.finish_tool("call-1", Some(&port));
        match notices.lock().unwrap().pop()?.change {
            ArtifactChange::Writing(artifact) => Some(artifact),
            other => panic!("{other:?}"),
        }
    };

    let body = "# Plan \"A\"\n\\ tab\t 🚀é end";
    let sent = r##"{"id":"plan","title":"Plan","kind":"markdown","tags":["a,b",{"c":1}],"open":false,"content":"# Plan \"A\"\n\\ tab\t \ud83d\ude80é end"}"##;
    let mut seen = 0;
    for end in (1..=sent.len()).filter(|end| sent.is_char_boundary(*end)) {
        if let Some(artifact) = written("mcp__sage-artifacts__sage_create_artifact", &sent[..end]) {
            let content = &artifact.content;
            assert!(body.starts_with(content.as_str()), "{content:?} at {end}");
            assert!("Plan".starts_with(artifact.title.as_deref().unwrap()));
            assert!(content.len() >= seen, "{content:?} at {end}");
            assert!(content.is_empty() || !artifact.open);
            seen = content.len();
        }
    }
    assert_eq!(seen, body.len());

    port.call(
        "sage_create_artifact",
        create_args("plan", "markdown", "one two"),
    )
    .unwrap();
    notices.lock().unwrap().clear();
    let sent = r#"{"artifact_id":"plan","find":"two","replace":"three"}"#;
    let patched = written("sage_patch_artifact", sent).unwrap();
    assert_eq!(patched.content, "one three");
    assert_eq!(
        written("sage_patch_artifact", r#"{"id":"gone","append":"x"}"#),
        None
    );
    assert_eq!(
        written("sage_update_artifact", r##"{"id":"plan","content":""##),
        None
    );

    port.call(
        "sage_update_artifact",
        json!({ "id": "gone", "content": "x" }),
    )
    .unwrap_err();
    let refused = notices.lock().unwrap().pop().unwrap();
    assert_eq!(refused.change, ArtifactChange::Refused);
}
