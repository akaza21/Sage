use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use sage_acp_core::{McpAdmission, McpEnv, McpServerDescriptor};
use sage_acp_service::{
    ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_SERVER_NAME, ArtifactsChangedNotice,
    ArtifactsMcpServer, ArtifactsMcpTcpHost, StoreArtifactsPort,
};
use sage_core::artifacts::{CreateAnnotationInput, MAX_CONTENT_BYTES};
use sage_db::artifacts::{ArtifactKind, ArtifactStore};
use serde_json::{Value, json};

fn temp_profile(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sage-artifacts-mcp-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tcp_rpc(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, req: &Value) -> Value {
    let line = serde_json::to_string(req).unwrap();
    stream.write_all(line.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    stream.flush().unwrap();
    let mut reply = String::new();
    let n = reader.read_line(&mut reply).unwrap();
    assert!(n > 0, "expected JSON-RPC reply line");
    serde_json::from_str(reply.trim()).unwrap()
}

fn direct_call(server: &ArtifactsMcpServer<StoreArtifactsPort>, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let raw = server
        .handle(serde_json::to_string(&req).unwrap().as_bytes())
        .expect("JSON-RPC response");
    serde_json::from_slice(&raw).unwrap()
}

#[test]
fn mcp_jsonrpc_lifecycle_persists_rich_kinds_versions_annotations_and_notices() {
    let dir = temp_profile("lifecycle");
    let store = ArtifactStore::open_in_directory(&dir).unwrap();
    let notices: Arc<Mutex<Vec<ArtifactsChangedNotice>>> = Arc::new(Mutex::new(Vec::new()));
    let notices_sink = Arc::clone(&notices);
    let sink_slot = Arc::new(Mutex::new(Some(
        Arc::new(move |ev: ArtifactsChangedNotice| {
            notices_sink.lock().unwrap().push(ev);
        }) as sage_acp_service::ArtifactsNoticeSink,
    )));

    let port = Arc::new(StoreArtifactsPort::new(
        store.clone(),
        "proj-1",
        "chat-1",
        Arc::clone(&sink_slot),
    ));
    let server = Arc::new(ArtifactsMcpServer::new(port));
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let addr = host.addr().to_owned();
    let token = host.token().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let srv_thread = Arc::clone(&server);
    let handle = std::thread::spawn(move || {
        host.serve(srv_thread, stop_thread, || true);
    });

    // Unauthenticated / wrong-token connections must be closed immediately with no reply.
    {
        let mut bad = TcpStream::connect(&addr).unwrap();
        bad.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        bad.write_all(b"wrong-bearer-token\n").unwrap();
        bad.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
            .unwrap();
        bad.flush().unwrap();
        let mut reader = BufReader::new(bad);
        let mut line = String::new();
        assert_eq!(reader.read_line(&mut line).unwrap_or(0), 0);
    }

    // Authenticated loopback connection exercises full MCP JSON-RPC lifecycle.
    let mut tcp = TcpStream::connect(&addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.write_all(format!("{token}\n").as_bytes()).unwrap();
    tcp.flush().unwrap();
    let mut reader = BufReader::new(tcp.try_clone().unwrap());

    let init = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        ARTIFACTS_MCP_SERVER_NAME
    );
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("mermaid")
            && instructions.contains("ASCII")
            && instructions.contains("--sage-bg")
            && instructions.contains("--sage-chart-1..6")
    );

    let listed = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "sage_create_artifact",
        "sage_update_artifact",
        "sage_patch_artifact",
        "sage_list_artifacts",
        "sage_read_artifact",
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }
    let create_tool = tools
        .iter()
        .find(|t| t["name"] == "sage_create_artifact")
        .unwrap();
    let desc = create_tool["description"].as_str().unwrap();
    assert!(desc.contains("mermaid") && desc.contains("svg") && desc.contains("ASCII"));
    let kind_enum: Vec<&str> = create_tool["inputSchema"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        kind_enum,
        vec![
            "markdown", "mermaid", "svg", "html", "csv", "code", "image", "audio", "video",
            "widget"
        ]
    );

    // Create mermaid, csv, html, and code artifacts over MCP TCP.
    let created_mmd = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "sage_create_artifact",
                "arguments": {
                    "artifact_id": "arch-flow",
                    "title": "System Architecture",
                    "kind": "mermaid",
                    "content": "flowchart LR\n  UI --> Runtime\n  Runtime --> SQLite",
                    "summary": "Core dataflow"
                }
            }
        }),
    );
    assert_eq!(created_mmd["result"]["isError"], false);
    assert_eq!(
        created_mmd["result"]["structuredContent"]["artifact_id"],
        "arch-flow"
    );
    assert_eq!(created_mmd["result"]["structuredContent"]["version"], 1);
    assert_eq!(
        created_mmd["result"]["structuredContent"]["kind"],
        "mermaid"
    );

    for (id, kind, content, lang) in [
        ("metrics-csv", "csv", "metric,value\nlatency_ms,12\n", None),
        (
            "preview-html",
            "html",
            "<h1>Live Report</h1><p>OK</p>",
            None,
        ),
        (
            "snippet-rs",
            "code",
            "pub fn answer() -> u32 { 42 }",
            Some("rust"),
        ),
    ] {
        let mut args = json!({
            "artifact_id": id,
            "title": format!("Title {id}"),
            "kind": kind,
            "content": content
        });
        if let Some(l) = lang {
            args["language"] = json!(l);
        }
        let resp = tcp_rpc(
            &mut tcp,
            &mut reader,
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "sage_create_artifact", "arguments": args }
            }),
        );
        assert_eq!(
            resp["result"]["isError"], false,
            "failed creating {kind}: {resp}"
        );
        assert_eq!(resp["result"]["structuredContent"]["kind"], kind);
    }

    // Add a user highlight annotation directly in artifacts.db, then read via MCP.
    store
        .create_annotation(&CreateAnnotationInput {
            id: "ann-1".into(),
            project_id: "proj-1".into(),
            chat_id: "chat-1".into(),
            artifact_id: "arch-flow".into(),
            version: Some(1),
            quote: "Runtime --> SQLite".into(),
            anchor: "line:3".into(),
            comment: "Add WAL checkpoint label".into(),
            now_ms: 500,
        })
        .unwrap();

    let read_v1 = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "sage_read_artifact",
                "arguments": { "artifact_id": "arch-flow" }
            }
        }),
    );
    assert_eq!(read_v1["result"]["isError"], false);
    let unresolved = read_v1["result"]["structuredContent"]["unresolvedAnnotations"]
        .as_array()
        .unwrap();
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0]["comment"], "Add WAL checkpoint label");

    // Update to v2 and resolve the user annotation.
    let updated = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "sage_update_artifact",
                "arguments": {
                    "artifact_id": "arch-flow",
                    "content": "flowchart LR\n  UI --> Runtime\n  Runtime -->|WAL| SQLite",
                    "summary": "Added WAL label",
                    "resolved_annotation_ids": ["ann-1"]
                }
            }
        }),
    );
    assert_eq!(updated["result"]["isError"], false);
    assert_eq!(updated["result"]["structuredContent"]["version"], 2);
    assert_eq!(
        updated["result"]["structuredContent"]["unresolved_annotation_count"],
        0
    );

    // Verify SQLite persistence across versions and list/isolation contracts.
    let db_v1 = store
        .read_artifact("proj-1", "chat-1", "arch-flow", Some(1))
        .unwrap();
    let db_v2 = store
        .read_artifact("proj-1", "chat-1", "arch-flow", Some(2))
        .unwrap();
    assert_eq!(db_v1.summary.kind, ArtifactKind::Mermaid);
    assert_eq!(db_v2.versions.len(), 2);
    assert!(db_v2.content.contains("WAL"));
    assert!(db_v2.unresolved_annotations.is_empty());

    let listed_artifacts = tcp_rpc(
        &mut tcp,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "sage_list_artifacts", "arguments": {} }
        }),
    );
    assert_eq!(
        listed_artifacts["result"]["structuredContent"]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // Cross-chat isolation: chat-2 cannot see chat-1's artifacts.
    let other_server = ArtifactsMcpServer::new(Arc::new(StoreArtifactsPort::new(
        store.clone(),
        "proj-1",
        "chat-2",
        Arc::new(Mutex::new(None)),
    )));
    let other_list = direct_call(&other_server, "sage_list_artifacts", json!({}));
    assert!(
        other_list["result"]["structuredContent"]["artifacts"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Notices fired for all 4 creates + 1 update = 5 notices scoped to (proj-1, chat-1).
    let captured = notices.lock().unwrap();
    assert_eq!(captured.len(), 5);
    assert!(
        captured
            .iter()
            .all(|n| n.project_id == "proj-1" && n.chat_id == "chat-1")
    );
    assert_eq!(captured.last().unwrap().version, 2);

    drop(reader);
    drop(tcp);
    // Cap concurrent connections at 16 and reuse slots cleanly across >16 sequential connections.
    let req = json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" });
    let open = || {
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(format!("{token}\n").as_bytes()).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        assert!(tcp_rpc(&mut s, &mut r, &req)["result"]["tools"].is_array());
        (s, r)
    };
    let closed = |res: std::io::Result<usize>| {
        use std::io::ErrorKind as EK;
        matches!(res, Ok(0))
            || matches!(&res, Err(e) if matches!(e.kind(), EK::ConnectionReset | EK::ConnectionAborted | EK::BrokenPipe))
    };
    let held: Vec<_> = (0..16).map(|_| open()).collect();
    let mut extra = TcpStream::connect(&addr).unwrap();
    let _ = extra.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = extra.write_all(format!("{token}\n{req}\n").as_bytes());
    assert!(
        closed(BufReader::new(extra).read_line(&mut String::new())),
        "17th conn must close cleanly"
    );
    drop(held);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut recovered = false;
    while Instant::now() < deadline {
        if let Ok(mut s) = TcpStream::connect(&addr)
            && s.set_read_timeout(Some(Duration::from_secs(2))).is_ok()
            && s.write_all(format!("{token}\n{req}\n").as_bytes()).is_ok()
            && BufReader::new(s).read_line(&mut String::new()).unwrap_or(0) > 0
        {
            recovered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(recovered, "freed connection slots must recover after drop");
    (0..19).for_each(|_| drop(open()));

    // Total 2 s pre-auth deadline defeats both idle and slow-drip partial-line senders.
    let drip_addr = addr.clone();
    let drip = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut s = TcpStream::connect(&drip_addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let w = std::thread::spawn(move || {
            for _ in 0..8 {
                if s.write_all(b"a").is_err() || s.flush().is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(450));
            }
        });
        let res = r.read_line(&mut String::new());
        let _ = w.join();
        (res, t0.elapsed())
    });
    let idle_t0 = Instant::now();
    let idle = TcpStream::connect(&addr).unwrap();
    idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let idle_res = BufReader::new(idle).read_line(&mut String::new());
    let idle_dt = idle_t0.elapsed();
    let (drip_res, drip_dt) = drip.join().unwrap();
    for (label, res, dt) in [
        ("idle", idle_res, idle_dt),
        ("slow-drip", drip_res, drip_dt),
    ] {
        assert!(
            closed(res) && dt >= Duration::from_millis(1500) && dt <= Duration::from_secs(4),
            "{label} pre-auth peer must close on 2 s deadline (got {dt:?})"
        );
    }
    drop(open());

    stop.store(true, Ordering::Release);
    handle.join().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mcp_boundary_rejects_unsafe_svg_html_file_uri_and_unc_payloads() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let server = ArtifactsMcpServer::new(Arc::new(StoreArtifactsPort::new(
        store.clone(),
        "proj-sec",
        "chat-sec",
        Arc::new(Mutex::new(None)),
    )));

    let oversized = "a".repeat(MAX_CONTENT_BYTES + 1);
    let bad_cases = [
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
        ("image", r#"file:///C:/secret.png"#),
        ("markdown", oversized.as_str()),
    ];

    for (idx, (kind, payload)) in bad_cases.into_iter().enumerate() {
        let resp = direct_call(
            &server,
            "sage_create_artifact",
            json!({
                "artifact_id": format!("bad-{idx}"),
                "title": format!("Bad {idx}"),
                "kind": kind,
                "content": payload
            }),
        );
        assert_eq!(
            resp["result"]["isError"], true,
            "expected rejection for kind={kind} case={idx}: {resp}"
        );
    }
    assert!(
        store
            .list_artifacts("proj-sec", "chat-sec")
            .unwrap()
            .is_empty()
    );

    // Clean SVG & HTML payloads pass boundary validation and persist cleanly.
    let ok_svg = direct_call(
        &server,
        "sage_create_artifact",
        json!({
            "artifact_id": "good-svg",
            "title": "Clean SVG",
            "kind": "svg",
            "content": r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect width="100" height="40" rx="6"/></svg>"#
        }),
    );
    assert_eq!(ok_svg["result"]["isError"], false);
    assert_eq!(
        store.list_artifacts("proj-sec", "chat-sec").unwrap().len(),
        1
    );
}

#[test]
fn mcp_admission_exposes_sage_artifacts_across_claude_codex_pi_and_acp() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let notices: Arc<Mutex<Vec<ArtifactsChangedNotice>>> = Arc::new(Mutex::new(Vec::new()));
    let notices_sink = Arc::clone(&notices);
    let sink_slot = Arc::new(Mutex::new(Some(
        Arc::new(move |ev: ArtifactsChangedNotice| {
            notices_sink.lock().unwrap().push(ev);
        }) as sage_acp_service::ArtifactsNoticeSink,
    )));

    let port = Arc::new(StoreArtifactsPort::new(
        store.clone(),
        "proj-all",
        "chat-all",
        sink_slot,
    ));
    let host = ArtifactsMcpTcpHost::bind().unwrap();
    let env = host
        .child_env()
        .into_iter()
        .map(|(k, v)| McpEnv::new(k, v))
        .collect();
    let mut admission = McpAdmission::default();
    admission.set_artifact_capability(port);
    admission
        .push_server(McpServerDescriptor::Stdio {
            name: ARTIFACTS_MCP_SERVER_NAME.into(),
            command: if cfg!(windows) {
                r"C:\Program Files\Sage\sage-gpui.exe".into()
            } else {
                "/usr/local/bin/sage-gpui".into()
            },
            args: vec![ARTIFACTS_MCP_BRIDGE_ARG.into()],
            env,
        })
        .unwrap();

    // 1. Claude Code config + auto-allowed tool list.
    let claude_json = admission.claude_config().unwrap().unwrap();
    assert!(claude_json.contains(ARTIFACTS_MCP_SERVER_NAME));
    assert!(claude_json.contains(ARTIFACTS_MCP_BRIDGE_ARG));
    let allowed = admission.claude_artifact_allowed_tools().unwrap();
    assert!(allowed.contains("mcp__sage-artifacts__sage_create_artifact"));

    // 2. Codex config + env exclusion.
    let codex_cfg = admission.codex_config().unwrap().unwrap();
    assert_eq!(
        codex_cfg["mcp_servers"][ARTIFACTS_MCP_SERVER_NAME]["default_tools_approval_mode"],
        "approve"
    );
    let excluded = codex_cfg["shell_environment_policy"]["exclude"]
        .as_array()
        .unwrap();
    assert!(excluded.iter().any(|v| v == "SAGE_ARTIFACTS_MCP_TOKEN"));

    // 3. Standard ACP / Antigravity wire descriptor.
    let wire = admission.wire();
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0]["name"], ARTIFACTS_MCP_SERVER_NAME);
    assert_eq!(wire[0]["args"][0], ARTIFACTS_MCP_BRIDGE_ARG);

    // 4. Pi direct ArtifactCapability seam persists and notifies identically (including widget).
    let cap = admission.artifact_capability().unwrap();
    let pi_res = cap
        .call(
            "sage_create_artifact",
            json!({
                "artifact_id": "pi-table",
                "title": "Pi CSV",
                "kind": "csv",
                "content": "a,b\n1,2"
            }),
        )
        .unwrap();
    assert_eq!(pi_res["version"], 1);
    let pi_widget = cap
        .call(
            "sage_create_artifact",
            json!({
                "artifact_id": "pi-widget",
                "title": "Pi KPI",
                "kind": "widget",
                "content": "{\"root\":{\"type\":\"kpi\",\"label\":\"RAM\",\"value\":\"108 MB\"}}"
            }),
        )
        .unwrap();
    assert_eq!(pi_widget["kind"], "widget");
    assert_eq!(
        store.list_artifacts("proj-all", "chat-all").unwrap().len(),
        2
    );
    assert_eq!(notices.lock().unwrap().len(), 2);

    // 5. All three schemas (sage-artifacts MCP, browser/acp-core MCP, Pi extension.mjs) advertise
    // "widget" and carry the identical canonical widget JSON grammar + example (W-10).
    let expected_grammar = sage_core::widget_spec::WIDGET_SCHEMA_SUMMARY;
    let svc_create = sage_acp_service::artifacts_mcp_tools()
        .into_iter()
        .find(|t| t["name"] == "sage_create_artifact")
        .unwrap();
    assert!(
        svc_create["inputSchema"]["properties"]["content"]["description"]
            .as_str()
            .unwrap()
            .contains(expected_grammar)
    );
    let acp_core_tools = sage_acp_core::artifact_mcp_tools();
    let acp_create = acp_core_tools
        .iter()
        .find(|t| t["name"] == "sage_create_artifact")
        .unwrap();
    let acp_kinds: Vec<&str> = acp_create["inputSchema"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(acp_kinds.contains(&"widget"));
    assert!(
        acp_create["inputSchema"]["properties"]["content"]["description"]
            .as_str()
            .unwrap()
            .contains(expected_grammar)
    );
    let pi_ext = include_str!("../../sage-binding-pi/src/bridge/extension.mjs").replace("\\'", "'");
    assert!(pi_ext.contains("\"widget\""));
    assert!(pi_ext.contains(expected_grammar));
}

#[test]
fn mcp_widget_artifact_lifecycle_and_boundary_validation_contract() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let port = Arc::new(StoreArtifactsPort::new(
        store.clone(),
        "proj-w",
        "chat-w",
        Arc::new(Mutex::new(None)),
    ));
    let server = ArtifactsMcpServer::new(port);

    let init_req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let init_raw = server
        .handle(serde_json::to_string(&init_req).unwrap().as_bytes())
        .unwrap();
    let init: Value = serde_json::from_slice(&init_raw).unwrap();
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("widget")
    );

    let v1 = json!({
        "title": "Build Health",
        "root": { "type": "kpi", "label": "Pass Rate", "value": "99.4%", "tone": "positive" }
    })
    .to_string();
    let created = direct_call(
        &server,
        "sage_create_artifact",
        json!({
            "artifact_id": "dash-1",
            "title": "Build Health",
            "kind": "widget",
            "content": v1
        }),
    );
    assert_eq!(created["result"]["isError"], false);
    assert_eq!(created["result"]["structuredContent"]["kind"], "widget");
    assert_eq!(created["result"]["structuredContent"]["version"], 1);

    let v2 = json!({
        "title": "Build Health",
        "root": { "type": "kpi", "label": "Pass Rate", "value": "100%", "tone": "positive" }
    })
    .to_string();
    let updated = direct_call(
        &server,
        "sage_update_artifact",
        json!({ "artifact_id": "dash-1", "content": v2 }),
    );
    assert_eq!(updated["result"]["isError"], false);
    assert_eq!(updated["result"]["structuredContent"]["version"], 2);

    let read_v1 = direct_call(
        &server,
        "sage_read_artifact",
        json!({ "artifact_id": "dash-1", "version": 1 }),
    );
    assert!(
        read_v1["result"]["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("99.4%")
    );

    let bad = direct_call(
        &server,
        "sage_create_artifact",
        json!({
            "artifact_id": "dash-bad",
            "title": "Bad",
            "kind": "widget",
            "content": "{\"root\":{\"type\":\"divider\"},\"unknown\":1}"
        }),
    );
    assert_eq!(bad["result"]["isError"], true);

    // Oversized > 128 KiB widget maps to Capacity error at the MCP boundary.
    let huge = format!(
        "{{\"root\":{{\"type\":\"text\",\"content\":\"{}\"}}}}",
        "x".repeat(sage_core::widget_spec::MAX_WIDGET_JSON_BYTES + 64)
    );
    let err = sage_acp_service::validate_artifact_payload(ArtifactKind::Widget, &huge).unwrap_err();
    assert!(matches!(
        err,
        sage_acp_service::ArtifactsPortError::Capacity(_)
    ));
    let huge_mcp = direct_call(
        &server,
        "sage_create_artifact",
        json!({
            "artifact_id": "dash-huge",
            "title": "Huge",
            "kind": "widget",
            "content": huge
        }),
    );
    assert_eq!(huge_mcp["result"]["isError"], true);

    // Patching an existing widget into invalid JSON fails closed and preserves v2 intact.
    let bad_patch = direct_call(
        &server,
        "sage_patch_artifact",
        json!({
            "artifact_id": "dash-1",
            "find": "\"type\":\"kpi\"",
            "replace": "\"type\":\"bogus\""
        }),
    );
    assert_eq!(bad_patch["result"]["isError"], true);
    let latest = direct_call(
        &server,
        "sage_read_artifact",
        json!({ "artifact_id": "dash-1" }),
    );
    assert_eq!(latest["result"]["structuredContent"]["version"], 2);
}
