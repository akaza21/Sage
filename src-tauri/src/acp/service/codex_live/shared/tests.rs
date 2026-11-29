use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;
use uuid::Uuid;

use super::pool::SharedHostKey;
use super::*;
use crate::acp::{
    bindings::codex::{CodexBindingRegistration, CodexProjectRootAuthority, CodexRuntime},
    process::{
        BoundedEnvironment, BoundedOsArgs, LaunchSpec, PlatformSupervisor, TreeCapacityPool,
        TreeExit,
    },
    runtime::RunnerProcessControl,
    transport::OutboundFrame,
};
use crate::project_registry::ProjectRootAuthority;
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};

struct TempAppServer {
    dir: PathBuf,
    log_path: PathBuf,
    launcher: PathBuf,
    node_dir: PathBuf,
}

impl TempAppServer {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-shared-{name}-{}", Uuid::new_v4()));
        let package = dir.join("node_modules/@openai/codex");
        fs::create_dir_all(package.join("bin")).unwrap();
        let log_path = dir.join("events.jsonl");
        let script = format!(
            r#"const fs = require("fs");
const readline = require("readline");
const logPath = {log_path};
const log = (entry) => fs.appendFileSync(logPath, JSON.stringify({{ pid: process.pid, ...entry }}) + "\n");
const rl = readline.createInterface({{ input: process.stdin, crlfDelay: Infinity }});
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
    log({{ method: "thread/start", id: msg.id }});
    send({{
      id: msg.id,
      result: {{
        thread: {{ id: "thread-" + msg.id }},
        model: "gpt-6.2-sol",
        modelProvider: "openai",
        cwd: msg.params && msg.params.cwd ? msg.params.cwd : "C:\\repo",
        reasoningEffort: null
      }}
    }});
  }} else if (msg.id !== undefined) {{
    send({{ id: msg.id, result: {{ echoedId: msg.id }} }});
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
        let node_dir = find_node_dir();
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

    fn launch_spec(&self, project_id: &str, root_dir: &Path) -> LaunchSpec {
        let registration = self.registration();
        let binding = registration.refresh().unwrap();
        let root = ProjectRootAuthority::for_test(
            SageProjectId::parse(project_id).unwrap(),
            ProjectGeneration::ZERO,
            SageRootId::parse("root-shared-test").unwrap(),
            root_dir,
        )
        .unwrap();
        CodexRuntime::from_admitted_binding(
            binding,
            CodexProjectRootAuthority::for_test(root),
            RuntimeEpoch::new(1).unwrap(),
            SageAgentSessionId::parse("session-shared-test").unwrap(),
        )
        .unwrap()
        .launch_spec()
        .unwrap()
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

impl Drop for TempAppServer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn find_node_dir() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH env var");
    std::env::split_paths(&path)
        .find(|dir| dir.join("node.exe").is_file())
        .expect("node.exe must exist on PATH for shared host tests")
}

fn live_trees() -> u32 {
    TreeCapacityPool::global().observation_usage().0
}

#[test]
#[cfg(windows)]
fn shared_host_key_isolates_divergent_specs_and_gates_fixture_args() {
    let server = TempAppServer::new("key");
    let base = server.launch_spec("project-key-a", &server.dir);
    assert!(CodexSharedHostPool::can_share(&base));
    assert_eq!(
        SharedHostKey::from_spec("digest-1", &base),
        SharedHostKey::from_spec("digest-1", &base)
    );
    assert_ne!(
        SharedHostKey::from_spec("digest-1", &base),
        SharedHostKey::from_spec("digest-2", &base)
    );

    // Identical environment variables inserted in opposite order still share a key.
    let mut env_a = base.environment.as_slice().to_vec();
    env_a.push((OsString::from("SAGE_Z"), OsString::from("1")));
    env_a.push((OsString::from("SAGE_A"), OsString::from("2")));
    let mut env_b = base.environment.as_slice().to_vec();
    env_b.push((OsString::from("SAGE_A"), OsString::from("2")));
    env_b.push((OsString::from("SAGE_Z"), OsString::from("1")));
    let mut spec_a = server.launch_spec("project-key-a", &server.dir);
    spec_a.environment = BoundedEnvironment::new(env_a).unwrap();
    let mut spec_b = server.launch_spec("project-key-a", &server.dir);
    spec_b.environment = BoundedEnvironment::new(env_b).unwrap();
    assert_eq!(
        SharedHostKey::from_spec("digest-1", &spec_a),
        SharedHostKey::from_spec("digest-1", &spec_b)
    );

    // Differing environment value (e.g. per-chat browser token) splits hosts.
    let mut env_c = base.environment.as_slice().to_vec();
    env_c.push((OsString::from("SAGE_BROWSER_TOKEN"), OsString::from("t2")));
    let mut spec_c = server.launch_spec("project-key-a", &server.dir);
    spec_c.environment = BoundedEnvironment::new(env_c).unwrap();
    assert_ne!(
        SharedHostKey::from_spec("digest-1", &spec_a),
        SharedHostKey::from_spec("digest-1", &spec_c)
    );

    // Differing project isolates hosts.
    let other_project = server.launch_spec("project-key-b", &server.dir);
    assert_ne!(
        SharedHostKey::from_spec("digest-1", &base),
        SharedHostKey::from_spec("digest-1", &other_project)
    );

    // Scripted `--case` fixtures must never enter the shared pool.
    let mut case_spec = server.launch_spec("project-key-a", &server.dir);
    case_spec.fixed_args = BoundedOsArgs::new(vec![
        OsString::from("--case"),
        OsString::from("characterization-two-turn-success"),
        OsString::from("--seed"),
        OsString::from("0"),
    ])
    .unwrap();
    assert!(!CodexSharedHostPool::can_share(&case_spec));
    assert_ne!(
        SharedHostKey::from_spec("digest-1", &base),
        SharedHostKey::from_spec("digest-1", &case_spec)
    );

    let mut hook_spec = server.launch_spec("project-key-a", &server.dir);
    hook_spec.test_after_artifact_verified = Some(Box::new(|| {}));
    assert!(!CodexSharedHostPool::can_share(&hook_spec));
}

#[test]
#[cfg(windows)]
fn shared_host_pool_multiplexes_four_leases_spills_on_fifth_and_reuses_freed_slot() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    let server = TempAppServer::new("pool");
    let pool = Arc::new(CodexSharedHostPool::default());
    let spec = server.launch_spec("project-pool", &server.dir);
    let handshake_deadline = Instant::now() + Duration::from_secs(10);
    let cleanup_deadline = Instant::now() + Duration::from_secs(10);

    let spawn_host = |epoch: u64| {
        let lease = TreeCapacityPool::global()
            .try_acquire(spec.limits.descendants)
            .expect("process lease");
        let tree = PlatformSupervisor::launch(&spec, lease).expect("launch shared node host");
        let (stdin, stdout, control) = tree.into_parts();
        pool.launch_first(
            "digest-pool",
            &spec,
            epoch,
            (stdin, stdout, control),
            (handshake_deadline, cleanup_deadline),
        )
        .expect("pool accepts host")
        .0
    };

    let lease1 = spawn_host(1);
    let mut leases = vec![
        pool.try_acquire_existing("digest-pool", &spec, 2)
            .expect("lease 2"),
        pool.try_acquire_existing("digest-pool", &spec, 3)
            .expect("lease 3"),
        pool.try_acquire_existing("digest-pool", &spec, 4)
            .expect("lease 4"),
    ];
    assert_eq!(live_trees(), 1, "leases 1..=4 must share one OS host");

    // 5th concurrent lease overflows MAX_LEASES = 4 to a second OS host.
    assert!(pool.try_acquire_existing("digest-pool", &spec, 5).is_none());
    let lease5 = spawn_host(5);
    assert_eq!(live_trees(), 2, "5th lease must spill to a 2nd OS host");

    // Releasing lease 1 keeps Host 1 alive and frees a slot for lease 6.
    lease1
        .control
        .terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline)
        .expect("detach lease 1");
    drop(lease1);
    assert_eq!(live_trees(), 2);

    let mut lease6 = pool
        .try_acquire_existing("digest-pool", &spec, 6)
        .expect("lease 6 reuses freed slot on Host 1");
    let _ = &mut leases;
    assert_eq!(live_trees(), 2, "no 3rd host spawned when slot reopened");

    // Verify independent lease handshake + response correlation through Host 1.
    assert_eq!(
        lease6.stdin.write_frame(
            &OutboundFrame::new(b"{\"id\":99,\"method\":\"initialize\",\"params\":{}}".to_vec())
                .unwrap()
        ),
        crate::acp::transport::FrameWriteOutcome::Complete
    );
    let mut buf = [0u8; 4096];
    let n = lease6
        .stdout
        .read_chunk(&mut buf)
        .expect("synthetic initialize reply");
    let line_end = buf[..n].iter().position(|&b| b == b'\n').unwrap_or(n);
    let init_json: Value = serde_json::from_slice(&buf[..line_end]).unwrap();
    assert_eq!(init_json["id"], 99);

    drop((lease5, lease6, leases));
    pool.shutdown_all(Instant::now() + Duration::from_secs(10));
    assert_eq!(
        live_trees(),
        0,
        "shutdown_all must reap every shared OS host"
    );

    let logs = server.read_log();
    let init_count = logs
        .iter()
        .filter(|entry| entry["method"] == "initialize")
        .count();
    assert_eq!(init_count, 2, "exactly one initialize sent per OS host");
}
