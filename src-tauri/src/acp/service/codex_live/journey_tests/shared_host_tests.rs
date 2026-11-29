use std::{collections::BTreeSet, fs, path::PathBuf, time::Duration};

use serde_json::Value;

use super::*;

struct TempLiveAppServer {
    dir: PathBuf,
    log_path: PathBuf,
    launcher: PathBuf,
    node_dir: PathBuf,
}

impl TempLiveAppServer {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sage-live-shared-{name}-{}", uuid::Uuid::new_v4()));
        let package = dir.join("node_modules/@openai/codex");
        fs::create_dir_all(package.join("bin")).unwrap();
        let log_path = dir.join("events.jsonl");
        let script = format!(
            r#"const fs = require("fs");
const readline = require("readline");
const logPath = {log_path};
const log = (entry) => fs.appendFileSync(logPath, JSON.stringify({{ pid: process.pid, ...entry }}) + "\n");
const rl = readline.createInterface({{ input: process.stdin, crlfDelay: Infinity }});
let nextThread = 0;
let nextTurn = 0;
const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
rl.on("line", (line) => {{
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {{
    log({{ method: "initialize" }});
    send({{
      id: msg.id,
      result: {{
        userAgent: {user_agent},
        codexHome: "C:\\fixture-workspace\\config",
        platformFamily: "windows",
        platformOs: "windows"
      }}
    }});
  }} else if (msg.method === "thread/start") {{
    nextThread += 1;
    const threadId = "00000000-0000-4000-8000-" + String(nextThread).padStart(12, "0");
    log({{ method: "thread/start", threadId }});
    send({{
      id: msg.id,
      result: {{
        thread: {{ id: threadId }},
        model: "gpt-6.2-sol",
        modelProvider: "openai",
        cwd: msg.params && msg.params.cwd ? msg.params.cwd : "C:\\repo",
        reasoningEffort: null
      }}
    }});
    send({{ method: "thread/started", params: {{ thread: {{ id: threadId }} }} }});
  }} else if (msg.method === "skills/list") {{
    send({{ id: msg.id, result: {{ data: [] }} }});
  }} else if (msg.method === "model/list") {{
    send({{ id: msg.id, result: {{ data: [], nextCursor: null }} }});
  }} else if (msg.method === "mcpServerStatus/list") {{
    send({{ id: msg.id, result: {{ data: [], nextCursor: null }} }});
  }} else if (msg.method === "thread/goal/get") {{
    send({{ id: msg.id, result: {{ goal: null }} }});
  }} else if (msg.method === "account/read") {{
    send({{ id: msg.id, result: {{ account: null, requiresOpenaiAuth: false }} }});
  }} else if (msg.method === "account/rateLimits/read") {{
    send({{ id: msg.id, result: {{ rateLimits: null }} }});
  }} else if (msg.method === "turn/start") {{
    const threadId = msg.params.threadId;
    nextTurn += 1;
    const turnId = "turn-" + nextTurn;
    const itemId = "item-" + nextTurn;
    const text = "Reply from " + threadId;
    log({{ method: "turn/start", threadId, turnId }});
    send({{ id: msg.id, result: {{ turn: {{ id: turnId, status: "inProgress" }} }} }});
    send({{ method: "turn/started", params: {{ threadId, turn: {{ id: turnId, status: "inProgress" }} }} }});
    send({{ method: "item/started", params: {{ threadId, turnId, item: {{ type: "agentMessage", id: itemId, text: "", phase: "final_answer" }} }} }});
    send({{ method: "item/agentMessage/delta", params: {{ threadId, turnId, itemId, delta: text }} }});
    send({{ method: "item/completed", params: {{ threadId, turnId, item: {{ type: "agentMessage", id: itemId, text, phase: "final_answer" }} }} }});
    send({{ method: "turn/completed", params: {{ threadId, turn: {{ id: turnId, status: "completed" }} }} }});
  }} else if (msg.method === "thread/unsubscribe") {{
    log({{ method: "thread/unsubscribe", threadId: msg.params.threadId }});
    send({{ id: msg.id, result: {{}} }});
  }} else if (msg.id !== undefined) {{
    send({{ id: msg.id, result: {{}} }});
  }}
}});
rl.on("close", () => process.exit(0));
"#,
            log_path = serde_json::to_string(&log_path.to_string_lossy().into_owned()).unwrap(),
            user_agent = serde_json::to_string(
                &crate::acp::bindings::codex::test_identity::user_agent("sage", "unknown")
            )
            .unwrap(),
        );
        fs::write(package.join("bin/codex.js"), script).unwrap();
        fs::write(
            package.join("package.json"),
            br#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
        )
        .unwrap();
        let launcher = dir.join("codex.cmd");
        fs::write(
            &launcher,
            "@echo off\r\nnode \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
        )
        .unwrap();
        let path = std::env::var_os("PATH").expect("PATH env var");
        let node_dir = std::env::split_paths(&path)
            .find(|dir| dir.join("node.exe").is_file())
            .expect("node.exe on PATH");
        Self {
            dir,
            log_path,
            launcher,
            node_dir,
        }
    }

    fn registration(&self) -> CodexBindingRegistration {
        let registration = CodexBindingRegistration::unavailable_for_test();
        registration
            .authenticate_observed_with_node_for_test(
                self.launcher.clone(),
                crate::acp::bindings::codex::test_identity::version_line("codex"),
                self.node_dir.clone(),
            )
            .unwrap();
        registration
    }

    fn read_log(&self) -> Vec<Value> {
        let Ok(raw) = fs::read_to_string(&self.log_path) else {
            return Vec::new();
        };
        raw.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect()
    }
}

impl Drop for TempLiveAppServer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn live_trees() -> u32 {
    crate::acp::process::TreeCapacityPool::global()
        .observation_usage()
        .0
}

fn serialized_turn(setup: &FixtureSetup, owner: &RuntimeOwner, turn_id: &SageTurnId) -> String {
    let page = setup.page(owner);
    let turn = page
        .turns
        .as_slice()
        .iter()
        .find(|turn| &turn.id == turn_id)
        .expect("turn on chat page");
    serde_json::to_string(turn).unwrap()
}

#[test]
fn concurrent_codex_app_server_chats_share_one_host_isolate_turns_and_survive_single_close() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    tauri::async_runtime::block_on(async {
        let server = TempLiveAppServer::new("journey");
        let setup = FixtureSetup::in_memory(server.registration()).await;

        let owner_a = setup
            .start_and_activate(RuntimeEpoch::new(1).unwrap())
            .await;
        let owner_b = setup
            .start_session_for_chat(setup.create_chat(), RuntimeEpoch::new(1).unwrap())
            .await;
        setup.activate(&owner_b).await.unwrap();
        setup.wait_for_ready(&owner_b);
        assert_eq!(
            live_trees(),
            1,
            "two chats in one project share one OS host"
        );

        // Interleave turns concurrently across both chats over the single host process.
        let before_a = setup.completed_turns(&owner_a);
        let before_b = setup.completed_turns(&owner_b);
        setup
            .service
            .send_codex_turn(setup.turn_command(&owner_a))
            .unwrap();
        setup
            .service
            .send_codex_turn(setup.turn_command(&owner_b))
            .unwrap();
        let turn_a = setup.wait_for_completed_after(&owner_a, &before_a);
        let turn_b = setup.wait_for_completed_after(&owner_b, &before_b);
        assert_completed_turns(&setup, &owner_a, std::slice::from_ref(&turn_a));
        assert_completed_turns(&setup, &owner_b, std::slice::from_ref(&turn_b));

        let thread_a = "00000000-0000-4000-8000-000000000001";
        let thread_b = "00000000-0000-4000-8000-000000000002";
        let body_a = serialized_turn(&setup, &owner_a, &turn_a);
        let body_b = serialized_turn(&setup, &owner_b, &turn_b);
        assert!(body_a.contains(&format!("Reply from {thread_a}")));
        assert!(!body_a.contains(thread_b));
        assert!(body_b.contains(&format!("Reply from {thread_b}")));
        assert!(!body_b.contains(thread_a));

        // Closing Chat 1 unsubscribes only thread_a and leaves Chat 2 alive on the same PID.
        setup.close(&owner_a);
        assert_eq!(
            live_trees(),
            1,
            "closing one chat keeps the shared host alive"
        );
        let turn_b2 = setup.send_and_wait_completed(&owner_b).await;
        assert_completed_turns(&setup, &owner_b, &[turn_b, turn_b2]);

        // Add Chats 3 and 4, then close Chat 3 and open Chat 5 -> stays on the exact same host.
        let owner_c = setup
            .start_session_for_chat(setup.create_chat(), RuntimeEpoch::new(1).unwrap())
            .await;
        setup.activate(&owner_c).await.unwrap();
        setup.wait_for_ready(&owner_c);
        let owner_d = setup
            .start_session_for_chat(setup.create_chat(), RuntimeEpoch::new(1).unwrap())
            .await;
        setup.activate(&owner_d).await.unwrap();
        setup.wait_for_ready(&owner_d);
        assert_eq!(
            live_trees(),
            1,
            "three concurrent chats still reuse the shared host"
        );
        setup.close(&owner_c);
        let owner_e = setup
            .start_session_for_chat(setup.create_chat(), RuntimeEpoch::new(1).unwrap())
            .await;
        setup.activate(&owner_e).await.unwrap();
        setup.wait_for_ready(&owner_e);
        assert_eq!(live_trees(), 1, "freed shared slot reuses the same OS host");

        let log = server.read_log();
        let pids: BTreeSet<u64> = log
            .iter()
            .filter_map(|entry| entry["pid"].as_u64())
            .collect();
        assert_eq!(pids.len(), 1, "all requests ran in one OS process: {log:?}");
        let init_count = log
            .iter()
            .filter(|entry| entry["method"] == "initialize")
            .count();
        assert_eq!(init_count, 1, "only one OS initialize across five sessions");
        assert!(log.iter().any(|entry| {
            entry["method"] == "thread/unsubscribe" && entry["threadId"] == thread_a
        }));
        assert!(!log.iter().any(|entry| {
            entry["method"] == "thread/unsubscribe" && entry["threadId"] == thread_b
        }));

        setup.close(&owner_b);
        setup.close(&owner_d);
        setup.close(&owner_e);
        let deadline = Instant::now() + Duration::from_secs(5);
        while live_trees() != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            live_trees(),
            0,
            "closing last chat must release the OS host"
        );
        setup.wait_for_job_zero();
        setup.service.shutdown_blocking().unwrap();
    });
}
