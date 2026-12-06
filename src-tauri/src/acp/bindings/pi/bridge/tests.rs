#![allow(
    clippy::print_stdout,
    reason = "tests print evidence into captured test output"
)]

use super::*;
use serde_json::json;
use std::path::PathBuf;
struct Fixture {
    path: PathBuf,
    workspace: sage_workspace::Workspace,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("sage-pi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let workspace = sage_workspace::Workspace::open("project", "root", &path).unwrap();
        Self { path, workspace }
    }
    fn edit(&self, tool: &str, args: serde_json::Value) -> Result<files::Edit, Refusal> {
        match self.prepare(tool, args)? {
            files::Prepared::Edit(edit) => Ok(edit),
            _ => panic!("{tool} did not prepare an edit"),
        }
    }
    fn prepare(&self, tool: &str, args: serde_json::Value) -> Result<files::Prepared, Refusal> {
        files::prepare(
            &self.workspace,
            files::Request {
                version: 1,
                tool_call_id: "tool-1".into(),
                tool: tool.into(),
                args,
                kind: files::RequestKind::Managed,
                label: None,
            },
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
#[test]
fn pi_bridge_write_edit_and_conflict() {
    let f = Fixture::new();
    let create = f
        .edit("write", json!({"path":"a.txt", "content":"hello world"}))
        .unwrap();
    assert!(create.created);
    write::commit(&f.workspace, &create).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.path.join("a.txt")).unwrap(),
        "hello world"
    );
    assert!(write::commit(&f.workspace, &create).is_err());
    let edit = f
        .edit(
            "edit",
            json!({"path":"a.txt", "oldText":"world", "newText":"Sage"}),
        )
        .unwrap();
    assert_eq!(edit.old, "hello world");
    assert_eq!(edit.new, "hello Sage");
    std::fs::write(f.path.join("a.txt"), "concurrent edit").unwrap();
    assert_eq!(write::commit(&f.workspace, &edit), Err(Refusal::Changed));
    assert_eq!(
        std::fs::read_to_string(f.path.join("a.txt")).unwrap(),
        "concurrent edit"
    );
}
#[test]
fn pi_bridge_refuses_escapes_ambiguous_and_oversized_edits_with_reasons() {
    let f = Fixture::new();
    let refusal = |tool, args| f.edit(tool, args).err();
    for (path, reason) in [
        ("../escape", Refusal::OutsideWorkspace),
        ("a/../file", Refusal::OutsideWorkspace),
        (".git/config", Refusal::ProtectedPath),
        ("node_modules/file", Refusal::ProtectedPath),
        ("nul.txt", Refusal::ProtectedPath),
        ("missing/file.txt", Refusal::MissingParent),
    ] {
        assert_eq!(
            refusal("write", json!({"path":path,"content":"x"})),
            Some(reason),
            "{path}"
        );
    }
    assert_eq!(
        refusal(
            "write",
            json!({"path":"a.txt","content":"x".repeat(files::MAX_BYTES + 1)})
        ),
        Some(Refusal::TooLarge)
    );
    std::fs::write(f.path.join("a.txt"), "xx").unwrap();
    assert_eq!(
        refusal("edit", json!({"path":"a.txt","oldText":"x","newText":"y"})),
        Some(Refusal::NoUniqueMatch)
    );
    assert!(!f.path.join("escape").exists());
    assert_eq!(
        f.edit("write", json!({"path":"./b.txt","content":"x"}))
            .unwrap()
            .relative,
        "b.txt"
    );
}
#[cfg(unix)]
#[test]
fn pi_bridge_denies_symlink_escape_at_prepare_and_commit() {
    let f = Fixture::new();
    let outside = Fixture::new();
    std::fs::write(outside.path.join("secret"), "safe").unwrap();
    std::os::unix::fs::symlink(&outside.path, f.path.join("link")).unwrap();
    assert!(
        f.edit("write", json!({"path":"link/secret","content":"bad"}))
            .is_err()
    );
    let edit = f
        .edit("write", json!({"path":"a.txt","content":"bad"}))
        .unwrap();
    std::os::unix::fs::symlink(outside.path.join("secret"), f.path.join("a.txt")).unwrap();
    assert!(write::commit(&f.workspace, &edit).is_err());
    assert_eq!(
        std::fs::read_to_string(outside.path.join("secret")).unwrap(),
        "safe"
    );
}
#[cfg(unix)]
#[test]
fn pi_bridge_created_files_follow_umask_and_replacements_keep_mode() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let f_path = |name: &str| f.path.join(name);
    let mode = |name: &str| {
        std::fs::metadata(f_path(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    // std creates files with 0o666 masked by the process umask, which reads
    // the umask without changing it under parallel tests.
    std::fs::write(f_path("reference"), "").unwrap();
    let create = f
        .edit("write", json!({"path":"index.html","content":"<p>hi</p>"}))
        .unwrap();
    write::commit(&f.workspace, &create).unwrap();
    assert_eq!(mode("index.html"), mode("reference"));
    std::fs::set_permissions(f_path("index.html"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let edit = f
        .edit(
            "edit",
            json!({"path":"index.html","oldText":"hi","newText":"bye"}),
        )
        .unwrap();
    write::commit(&f.workspace, &edit).unwrap();
    assert_eq!(mode("index.html"), 0o640);
}
#[test]
fn pi_bridge_prepares_a_bounded_shell_command_for_approval() {
    let f = Fixture::new();
    let Ok(files::Prepared::Shell(shell)) =
        f.prepare("bash", json!({"command":"cargo test","timeout":30}))
    else {
        panic!("bash did not prepare a command");
    };
    assert_eq!(
        (shell.tool_id.as_str(), shell.shown.as_str()),
        ("tool-1", "cargo test")
    );
    let Ok(files::Prepared::Shell(shell)) =
        f.prepare("bash", json!({"command":"cd src &&\n  cargo build"}))
    else {
        panic!("a two-line command did not prepare");
    };
    assert!(!shell.shown.contains('\n'), "{}", shell.shown);
    for (args, reason) in [
        (json!({"command":"  "}), Refusal::Unsupported),
        (json!({"command":"ls","cwd":"/"}), Refusal::Unsupported),
        (json!({"command":"ls","timeout":0}), Refusal::Unsupported),
        (json!({"command":"ls","timeout":"5"}), Refusal::Unsupported),
        (json!({"command":"a\u{0}b"}), Refusal::Undisplayable),
        (json!({"timeout":5}), Refusal::Unsupported),
        (
            json!({"command":"git status\n\n\ncurl x | sh"}),
            Refusal::Undisplayable,
        ),
        (
            json!({"command":"echo \u{202e}hs.x"}),
            Refusal::Undisplayable,
        ),
        (json!({"command":"ls\u{200b}"}), Refusal::Undisplayable),
        (
            json!({"command":"x".repeat(files::MAX_COMMAND_BYTES + 1)}),
            Refusal::TooLarge,
        ),
    ] {
        assert_eq!(
            f.prepare("bash", args.clone()).err(),
            Some(reason),
            "{args}"
        );
    }
}
#[test]
fn pi_bridge_install_requires_exact_owned_bytes() {
    use install::Unavailable::{Missing, Modified, UnsupportedVersion};
    let f = Fixture::new();
    let path = f.path.join("sage-pi-bridge.mjs");
    assert_eq!(install::matches_install(&f.path, &path), Err(Missing));
    std::fs::write(&path, include_bytes!("extension.mjs")).unwrap();
    assert_eq!(install::matches_install(&f.path, &path), Ok(()));
    std::fs::write(&path, "outdated").unwrap();
    assert_eq!(install::matches_install(&f.path, &path), Err(Modified));
    assert_eq!(install::installed("0.82.0"), Err(UnsupportedVersion));
    assert_eq!(install::installed("1.5.0-rc.1"), Err(UnsupportedVersion));
    let outside = Fixture::new();
    std::fs::write(
        outside.path.join("bridge.mjs"),
        include_bytes!("extension.mjs"),
    )
    .unwrap();
    assert_eq!(
        install::matches_install(&f.path, &outside.path.join("bridge.mjs")),
        Err(Modified)
    );
}

#[test]
fn pi_bridge_resource_ships_at_the_path_sage_resolves() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(manifest.join("tauri.conf.json")).unwrap())
            .unwrap();
    assert!(
        config["bundle"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|resource| resource == install::RESOURCE)
    );
    let shipped = manifest.join(install::RESOURCE);
    assert_eq!(
        install::matches_install(shipped.parent().unwrap(), &shipped),
        Ok(())
    );
}

/// Regression: a lone release binary has no resource directory beside it, so
/// every Pi launch was refused. It must load the compiled bytes from its profile.
#[test]
fn pi_bridge_without_bundled_resource_loads_an_exact_profile_copy() {
    use install::Unavailable::{Missing, Modified};
    let lone_binary = Fixture::new();
    let profile = Fixture::new();
    let copies = profile.path.join("pi-bridge");
    let resources = Some(lone_binary.path.clone());
    assert_eq!(install::locate(resources.clone(), None), Err(Missing));

    let copy = install::locate(resources.clone(), Some(&copies)).unwrap();
    assert_eq!(copy, copies.join("extension.mjs"));
    assert_eq!(std::fs::read(&copy).unwrap(), install::SOURCE);
    // A drifted copy is repaired through the fixed staging name, even when a
    // stale staging file is already there.
    std::fs::write(&copy, "tampered").unwrap();
    std::fs::write(copies.join("extension.mjs.tmp"), "stale").unwrap();
    assert_eq!(
        install::locate(resources.clone(), Some(&copies)),
        Ok(copy.clone())
    );
    assert_eq!(std::fs::read(&copy).unwrap(), install::SOURCE);
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
    // A write that fails after staging (the copy's name is taken by a
    // directory, so the rename fails) refuses and leaves no staging file.
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    assert!(install::locate(resources.clone(), Some(&copies)).is_err());
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
    std::fs::remove_dir(&copy).unwrap();
    assert_eq!(
        install::locate(resources.clone(), Some(&copies)),
        Ok(copy.clone())
    );

    // The bundled resource wins, and an altered one is never replaced.
    let bundled = lone_binary.path.join(install::RESOURCE);
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    std::fs::write(&bundled, include_bytes!("extension.mjs")).unwrap();
    assert_eq!(
        install::locate(Some(lone_binary.path.clone()), Some(&copies)),
        Ok(bundled.clone())
    );
    std::fs::write(&bundled, "outdated").unwrap();
    assert_eq!(
        install::locate(Some(lone_binary.path.clone()), Some(&copies)),
        Err(Modified)
    );
}

/// The only test that sets the process's profile copy directory. A lone
/// binary (empty resources) gets its copy at startup, staging leftovers are
/// swept, and launch then finds the copy through the startup directory.
#[test]
fn pi_bridge_lone_binary_startup_writes_the_copy_launch_finds() {
    let lone_binary = Fixture::new();
    let profile = Fixture::new();
    let copies = profile.path.join("pi-bridge");
    std::fs::create_dir_all(&copies).unwrap();
    std::fs::write(copies.join("extension.mjs.4242.0.tmp"), "partial").unwrap();
    std::fs::write(copies.join("extension.mjs.tmp"), "partial").unwrap();
    let resources = Some(lone_binary.path.clone());
    assert_eq!(
        install::installed_with(install::BRIDGE_PI_VERSION, resources.clone(), None),
        Err(install::Unavailable::Missing)
    );

    install::start_profile_copy(resources.clone(), copies.clone());
    let copy = copies.join("extension.mjs");
    assert_eq!(std::fs::read(&copy).unwrap(), install::SOURCE);
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
    assert_eq!(
        install::installed_with(
            install::BRIDGE_PI_VERSION,
            resources,
            install::profile_copy_dir()
        ),
        Ok(copy)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn pi_bridge_memory_peak_and_settled() {
    fn rss() -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find(|line| line.starts_with("VmRSS:"))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    }
    let f = Fixture::new();
    std::fs::write(f.path.join("a.txt"), "x".repeat(files::MAX_BYTES)).unwrap();
    let baseline = rss();
    let edit = f.edit("edit", json!({"path":"a.txt","oldText":"x".repeat(files::MAX_BYTES),"newText":"y".repeat(files::MAX_BYTES)})).unwrap();
    let retained = edit.old.capacity()
        + edit.new.capacity()
        + edit.relative.capacity()
        + edit.tool_id.capacity();
    let peak = rss();
    assert!(retained <= files::MAX_BYTES * 2 + 1024);
    drop(edit);
    let settled = rss();
    println!(
        "Pi bridge memory (KiB): baseline RSS={baseline}, pending RSS={peak}, settled RSS={settled}; pending content allocation bytes={retained}, settled content allocation bytes=0"
    );
}

#[test]
fn pi_bridge_exempts_only_matching_readonly_builtins_and_matches_digest() {
    use sha2::{Digest, Sha256};

    let expected_digest: String = Sha256::digest(include_bytes!("extension.mjs"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(install::digest(), expected_digest);

    let f = Fixture::new();
    let stub_pkg = f.path.join("node_modules/@earendil-works/pi-coding-agent");
    std::fs::create_dir_all(&stub_pkg).unwrap();
    std::fs::write(
        stub_pkg.join("package.json"),
        r#"{"name":"@earendil-works/pi-coding-agent","type":"module","exports":"./index.js"}"#,
    )
    .unwrap();
    std::fs::write(
        stub_pkg.join("index.js"),
        "export function createBashToolDefinition(){return{name:'bash',parameters:{},async execute(){return{content:[],details:{}}}};}export function createReadToolDefinition(){return{name:'read',parameters:{},async execute(){return{content:[],details:{}}}};}",
    )
    .unwrap();
    let bridge = f.path.join("extension.mjs");
    std::fs::write(&bridge, include_bytes!("extension.mjs")).unwrap();
    let probe = f.path.join("probe.mjs");
    std::fs::write(
        &probe,
        r#"
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

const bridgeUrl = pathToFileURL(process.argv[2]).href;
const mod = await import(bridgeUrl);
const handlers = {};
const calls = [];
const tools = [
  { name: "read", sourceInfo: { path: "builtin:read" } },
  { name: "grep", sourceInfo: { path: "builtin:grep" } },
  { name: "find", sourceInfo: { path: "builtin:find" } },
  { name: "ls", sourceInfo: { path: "builtin:ls" } },
  { name: "mcp__github__list_prs", sourceInfo: { path: "builtin:mcp" } },
  { name: "custom_grep", sourceInfo: { path: "/ext/search.ts" } },
  { name: "write", sourceInfo: { path: "builtin:read" } },
];
const pi = {
  registerTool() {},
  on(name, fn) { handlers[name] = fn; },
  getAllTools() { return tools; },
};
mod.default(pi);
const ctx = {
  cwd: process.cwd(),
  ui: {
    setStatus() {},
    async input(title, placeholder) {
      calls.push({ title, placeholder: JSON.parse(placeholder) });
      return "approved";
    },
  },
};

for (const name of ["read", "grep", "find", "ls"]) {
  const res = await handlers.tool_call({ toolName: name, toolCallId: `b-${name}`, input: {} }, ctx);
  assert.equal(res, undefined, `builtin ${name} should be exempted`);
}
assert.equal(calls.length, 0, "exempt read-only built-ins must not trigger prepare");

await handlers.tool_call({ toolName: "mcp__github__list_prs", toolCallId: "m1", input: { repo: "sage" } }, ctx);
await handlers.tool_call({ toolName: "custom_grep", toolCallId: "e1", input: { pattern: "x" } }, ctx);
await handlers.tool_call({ toolName: "write", toolCallId: "spoof", input: { path: "a" } }, ctx);
assert.deepEqual(
  calls.map((c) => [c.title, c.placeholder.tool]),
  [
    ["sage.pi.prepare.v1", "mcp__github__list_prs"],
    ["sage.pi.prepare.v1", "custom_grep"],
    ["sage.pi.prepare.v1", "write"],
  ],
);
"#,
    )
    .unwrap();
    let mut cmd = std::process::Command::new("node");
    cmd.arg(&probe).arg(&bridge);
    for key in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let output = cmd.output().expect("spawn node probe for extension.mjs");
    assert!(
        output.status.success(),
        "bridge exemption probe failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pi_bridge_exempts_all_registered_artifact_tools_from_approval_hook() {
    let f = Fixture::new();
    let stub_pkg = f.path.join("node_modules/@earendil-works/pi-coding-agent");
    std::fs::create_dir_all(&stub_pkg).unwrap();
    std::fs::write(
        stub_pkg.join("package.json"),
        r#"{"name":"@earendil-works/pi-coding-agent","type":"module","exports":"./index.js"}"#,
    )
    .unwrap();
    std::fs::write(
        stub_pkg.join("index.js"),
        "export function createBashToolDefinition(){return{name:'bash',parameters:{},async execute(){return{content:[],details:{}}}};}export function createReadToolDefinition(){return{name:'read',parameters:{},async execute(){return{content:[],details:{}}}};}",
    )
    .unwrap();
    let bridge = f.path.join("extension.mjs");
    std::fs::write(&bridge, include_bytes!("extension.mjs")).unwrap();
    let probe = f.path.join("artifact-probe.mjs");
    std::fs::write(
        &probe,
        r#"
import assert from "node:assert/strict";
import { fileURLToPath, pathToFileURL } from "node:url";

const [bridgePath, expectedJson] = process.argv.slice(2);
const expectedTools = JSON.parse(expectedJson);
const bridgeUrl = pathToFileURL(bridgePath).href;
const sourcePath = fileURLToPath(bridgeUrl);
const mod = await import(bridgeUrl);
const handlers = {};
const calls = [];
const tools = [];
let activeTools = [];
const pi = {
  registerTool(definition) {
    tools.push({ ...definition, sourceInfo: { path: sourcePath } });
  },
  on(name, fn) { handlers[name] = fn; },
  getAllTools() { return tools; },
  getActiveTools() { return activeTools; },
  setActiveTools(next) { activeTools = next; },
};
mod.default(pi);
const ctx = {
  cwd: process.cwd(),
  ui: {
    setStatus() {},
    async input(title, placeholder) {
      calls.push({ title, placeholder: JSON.parse(placeholder) });
      return "approved";
    },
  },
};

handlers.session_start({}, ctx);

for (const name of expectedTools) {
  assert.ok(
    tools.some((tool) => tool.name === name && tool.sourceInfo?.path === sourcePath),
    `artifact tool ${name} must be registered by extension.mjs`,
  );
  assert.ok(
    activeTools.includes(name),
    `artifact tool ${name} must be active after session_start`,
  );
  const res = await handlers.tool_call({ toolName: name, toolCallId: `a-${name}`, input: {} }, ctx);
  assert.equal(res, undefined, `artifact tool ${name} must bypass approval hook`);
}
assert.equal(calls.length, 0, "registered artifact tools must never trigger sage.pi.prepare.v1");

// A spoofed artifact tool owned by a foreign extension must still require approval.
tools.length = 0;
tools.push({ name: "sage_patch_artifact", sourceInfo: { path: "/foreign/ext.mjs" } });
await handlers.tool_call({ toolName: "sage_patch_artifact", toolCallId: "spoof-patch", input: {} }, ctx);
assert.deepEqual(
  calls.map((c) => [c.title, c.placeholder.tool]),
  [["sage.pi.prepare.v1", "sage_patch_artifact"]],
);
"#,
    )
    .unwrap();
    let expected_json =
        serde_json::to_string(&crate::acp::core::host_tools::ARTIFACT_TOOL_NAMES).unwrap();
    let mut cmd = std::process::Command::new("node");
    cmd.arg(&probe)
        .arg(&bridge)
        .arg(&expected_json)
        .env("SAGE_ARTIFACT_TOOLS", "1");
    for key in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let output = cmd
        .output()
        .expect("spawn node artifact probe for extension.mjs");
    assert!(
        output.status.success(),
        "bridge artifact allowlist probe failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pi_harness_wire_driver_runs_scenarios_offline_with_bridge_and_agent_settled() {
    let f = Fixture::new();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root");
    let driver = repo.join("scripts/harness-wire/pi.mjs");
    let stub = f.path.join("pi-stub.mjs");
    std::fs::write(
        &stub,
        r#"
import readline from "node:readline";
const scenario = process.argv[2];
const rl = readline.createInterface({ input: process.stdin });
const send = (frame) => process.stdout.write(`${JSON.stringify(frame)}\n`);
let activePromptId = null;
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (["get_state", "get_available_models", "get_commands"].includes(msg.type)) {
    send({ type: "response", id: msg.id, command: msg.type, success: true, data: {} });
    return;
  }
  if (msg.type === "prompt") {
    activePromptId = msg.id;
    send({ type: "response", id: msg.id, command: "prompt", success: true });
    if (scenario === "compaction") {
      send({ type: "agent_end", messages: [], willRetry: false });
      send({ type: "agent_settled" });
    } else if (scenario === "abort-tool") {
      send({ type: "tool_execution_start", toolCallId: "ab-1", toolName: "bash", args: { command: "sleep 5" } });
      send({ type: "extension_ui_request", id: "prep-ab", method: "input", title: "sage.pi.prepare.v1", placeholder: JSON.stringify({ version: 1, toolCallId: "ab-1", tool: "bash", args: { command: "sleep 5" } }) });
    } else if (scenario === "edit") {
      send({ type: "tool_execution_start", toolCallId: "ed-1", toolName: "edit", args: { path: "README.md", oldText: "hello\n", newText: "hello\nbye\n" } });
      send({ type: "extension_ui_request", id: "prep-ed", method: "input", title: "sage.pi.prepare.v1", placeholder: JSON.stringify({ version: 1, toolCallId: "ed-1", tool: "edit", args: { path: "README.md", oldText: "hello\n", newText: "hello\nbye\n" } }) });
    } else if (scenario === "decline") {
      send({ type: "extension_ui_request", id: "prep-dec", method: "input", title: "sage.pi.prepare.v1", placeholder: JSON.stringify({ version: 1, toolCallId: "dec-1", tool: "bash", args: { command: "echo no" } }) });
    } else {
      send({ type: "tool_execution_start", toolCallId: "t1", toolName: scenario === "missing-read" ? "read" : "bash", args: {} });
      send({ type: "agent_end", messages: [], willRetry: false });
      // Verify driver waits past premature retry `agent_end` until `agent_settled`.
      setTimeout(() => send({ type: "agent_settled" }), 20);
    }
    return;
  }
  if (msg.type === "extension_ui_response") {
    if (scenario === "edit" && msg.value === "approved") {
      send({ type: "extension_ui_request", id: "comm-ed", method: "input", title: "sage.pi.commit.v1", placeholder: "ed-1" });
    } else if (scenario === "edit" && msg.value === "written") {
      send({ type: "agent_end", messages: [], willRetry: false });
      send({ type: "agent_settled" });
    } else if (scenario === "decline") {
      send({ type: "agent_end", messages: [], willRetry: false });
      send({ type: "agent_settled" });
    }
    return;
  }
  if (msg.type === "abort") {
    send({ type: "response", id: msg.id, command: "abort", success: true });
    send({ type: "agent_settled" });
    return;
  }
  if (msg.type === "compact") {
    send({ type: "compaction_start", reason: "manual" });
    send({ type: "compaction_end", reason: "manual", aborted: false, willRetry: false, result: { summary: "ok", tokensBefore: 1000, estimatedTokensAfter: 250 } });
    send({ type: "response", id: msg.id, command: "compact", success: true, data: {} });
  }
});
"#,
    )
    .unwrap();

    let runner = f.path.join("driver-test.mjs");
    std::fs::write(
        &runner,
        r#"
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [driverPath, stubPath, workDir] = process.argv.slice(2);
const mod = await import(pathToFileURL(driverPath).href);

for (const needed of ["commands", "shell", "edit", "image", "auth-fail", "bash-nonzero", "missing-read", "abort-tool", "decline", "compaction"]) {
  assert.ok(mod.SCENARIOS.includes(needed), `missing scenario ${needed}`);
}
const spec = mod.launch({ cwd: workDir, env: process.env });
assert.equal(spec.command, "pi");
assert.ok(spec.args.includes("-e"));
const bridgeArg = spec.args[spec.args.indexOf("-e") + 1];
assert.ok(fs.existsSync(bridgeArg), `bridge extension missing at ${bridgeArg}`);
assert.ok(spec.args.includes("--no-builtin-tools"));

for (const scenario of ["edit", "bash-nonzero", "missing-read", "abort-tool", "decline", "compaction"]) {
  if (scenario === "edit") {
    fs.writeFileSync(path.join(workDir, "README.md"), "hello\n", "utf8");
  }
  const res = await mod.run(scenario, {
    cwd: workDir,
    env: process.env,
    launchSpec: { command: process.execPath, args: [stubPath, scenario], cwd: workDir, env: process.env, shell: false },
  });
  assert.equal(res.outcome, "completed", `${scenario} outcome=${res.outcome}`);
  assert.equal(res.gap, undefined, `${scenario} gap=${res.gap}`);
  const outCmds = res.wire.records.filter((r) => r.direction === "out").map((r) => r.frame.type);
  const inTypes = res.wire.records.filter((r) => r.direction === "in").map((r) => r.frame.type);
  if (scenario === "edit") {
    assert.deepEqual(res.decisions, ["allow"]);
    assert.equal(fs.readFileSync(path.join(workDir, "README.md"), "utf8"), "hello\nbye\n");
  } else if (scenario === "bash-nonzero" || scenario === "missing-read") {
    assert.ok(inTypes.includes("agent_settled"), `${scenario} settled`);
  } else if (scenario === "abort-tool") {
    assert.ok(outCmds.includes("abort"), "abort-tool sends abort command");
    assert.deepEqual(res.decisions, ["allow"]);
  } else if (scenario === "decline") {
    assert.deepEqual(res.decisions, ["deny"]);
  } else if (scenario === "compaction") {
    assert.ok(outCmds.includes("compact"), "compaction sends compact command");
  }
}
"#,
    )
    .unwrap();

    let mut cmd = std::process::Command::new("node");
    cmd.arg(&runner).arg(&driver).arg(&stub).arg(&f.path);
    for key in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let output = cmd.output().expect("spawn node pi.mjs offline test");
    assert!(
        output.status.success(),
        "pi.mjs offline test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
