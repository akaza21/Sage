use super::*;
use serde_json::json;
struct Fixture {
    workspace: sage_workspace::Workspace,
    path: sage_test_support::temp_dir::TestTempDir,
}
impl Fixture {
    fn new() -> Self {
        let path = sage_test_support::temp_dir::TestTempDir::new("sage-pi");
        let workspace = sage_workspace::Workspace::open("project", "root", path.path()).unwrap();
        Self { workspace, path }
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
    for (args, reason) in [
        (json!({"command":"  "}), Refusal::Unsupported),
        (json!({"command":"ls","cwd":"/"}), Refusal::Unsupported),
        (json!({"command":"ls","timeout":0}), Refusal::Unsupported),
        (json!({"command":"a\u{0}b"}), Refusal::Undisplayable),
        (
            json!({"command":"echo \u{202e}hs.x"}),
            Refusal::Undisplayable,
        ),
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
    use sage_acp_core::Unavailable::{Missing, Modified, UnsupportedVersion};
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

fn run_probe(script: &str) {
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
    std::fs::write(&probe, script).unwrap();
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
        "bridge probe failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pi_bridge_exempts_only_matching_readonly_builtins() {
    run_probe(
        r#"
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

const mod = await import(pathToFileURL(process.argv[2]).href);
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
    );
}

#[test]
fn pi_bridge_registers_seven_agents_tools_only_when_capability_enabled() {
    run_probe(
        r#"
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

const mod = await import(pathToFileURL(process.argv[2]).href);
const run = (enabled) => {
  if (enabled) process.env.SAGE_AGENTS_TOOLS = "1";
  else delete process.env.SAGE_AGENTS_TOOLS;
  const handlers = {};
  const registered = [];
  const pi = {
    registerTool(def) { registered.push(def.name); },
    registerCommand() {},
    setActiveTools() {},
    getActiveTools() { return []; },
    getAllTools() { return []; },
    on(name, fn) { handlers[name] = fn; },
  };
  mod.default(pi);
  handlers.session_start({}, { ui: { setStatus() {} } });
  return registered;
};
const off = run(false);
const agents = run(true).filter((name) => !off.includes(name));
assert.deepEqual(agents.sort(), [
  "sage_cancel_subthread",
  "sage_list_harnesses",
  "sage_list_subthreads",
  "sage_message_subthread",
  "sage_read_subthread",
  "sage_spawn_subthread",
  "sage_wait_subthread",
]);
"#,
    );
}

#[test]
fn pi_bridge_question_waits_until_answered_stopped_or_given_up() {
    run_probe(
        r#"
import assert from "node:assert/strict";
import { mock } from "node:test";
import { setImmediate as settle } from "node:timers/promises";
import { pathToFileURL } from "node:url";

mock.timers.enable({ apis: ["setTimeout"] });
const mod = await import(pathToFileURL(process.argv[2]).href);
const handlers = {};
const tools = [];
mod.default({
  getAllTools: () => tools,
  registerTool: (tool) => tools.push({ ...tool, sourceInfo: { path: process.argv[2] } }),
  getActiveTools: () => [],
  setActiveTools() {},
  on: (name, fn) => (handlers[name] = fn),
});
handlers.session_start({}, { ui: { setStatus() {} } });
const open = new Map();
const withdrawn = [];
const input = (title, body, { signal, timeout } = {}) => {
  if (title === "sage.pi.withdraw.v1") {
    withdrawn.push(body);
    return Promise.resolve("withdrawn");
  }
  const id = JSON.parse(body).toolCallId;
  return new Promise((resolve) => {
    const done = (value) => open.delete(id) && resolve(value);
    open.set(id, done);
    signal?.addEventListener("abort", () => done(undefined));
    if (timeout) setTimeout(() => done(undefined), timeout);
  });
};
const turn = new AbortController();
const ask = (toolCallId, parentToolCallId, signal = turn.signal) =>
  handlers.tool_call(
    { toolName: "deploy", toolCallId, parentToolCallId, input: {} },
    { signal, ui: { input } },
  );

const first = ask("first");
const second = ask("second");
await settle();
mock.timers.tick(24 * 60 * 60 * 1000);
await settle();
assert.deepEqual([[...open.keys()], withdrawn], [["first"], []]);
open.get("first")("approved");
assert.equal(await first, undefined);
await settle();
assert.deepEqual([...open.keys()], ["second"]);

const nested = Array.from({ length: 8 }, (_, index) => ask(`nested-${index}`, "script"));
assert.match((await ask("ninth")).reason, /queue is full/);
handlers.tool_execution_end({ toolCallId: "script" });
for (const call of await Promise.all(nested)) assert.equal(call.block, true);
open.get("second")("approved");
assert.equal(await second, undefined);

const ctx = { signal: turn.signal, ui: { input } };
const bash = { toolName: "bash", toolCallId: "bash", parentToolCallId: "script", input: {} };
await handlers.tool_call(bash, ctx);
const left = tools.find((tool) => tool.name === "bash").execute("bash", {}, turn.signal, null, ctx);
await settle();
assert.deepEqual([...open.keys()], ["bash"]);
handlers.tool_execution_end({ toolCallId: "script" });
await assert.rejects(left, /Cancelled/);

const orphan = ask("orphan", "late");
await settle();
handlers.agent_end();
assert.equal((await orphan).block, true);
const stopped = [ask("stopped"), ask("waiting")];
await settle();
turn.abort();
for (const call of await Promise.all(stopped)) assert.equal(call.block, true);
assert.deepEqual([withdrawn, open.size], [["bash", "orphan", "stopped"], 0]);
const next = ask("next", undefined, new AbortController().signal);
await settle();
open.get("next")("approved");
assert.equal(await next, undefined);
"#,
    );
}

#[test]
fn pi_bridge_registers_canonical_artifact_tools_from_env_schema() {
    let canonical = serde_json::to_string(&sage_acp_core::artifact_mcp_tools()).unwrap();
    let escaped = serde_json::to_string(&canonical).unwrap();
    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const canonicalJson = {escaped};
const canonical = JSON.parse(canonicalJson);
const mod = await import(pathToFileURL(process.argv[2]).href);
process.env.SAGE_ARTIFACT_TOOLS = "1";
process.env.SAGE_ARTIFACT_TOOLS_SCHEMA = canonicalJson;
const handlers = {{}};
const registered = [];
const pi = {{
  registerTool(t) {{ registered.push(t); }},
  registerCommand() {{}},
  on(name, fn) {{ handlers[name] = fn; }},
  getAllTools() {{ return []; }},
  getActiveTools() {{ return []; }},
  setActiveTools() {{}},
}};
mod.default(pi);
handlers.session_start({{}}, {{ ui: {{ setStatus() {{}} }} }});
const artifacts = registered.filter((t) => canonical.some((c) => c.name === t.name));
assert.equal(artifacts.length, canonical.length);
for (const c of canonical) {{
  const got = artifacts.find((t) => t.name === c.name);
  assert.ok(got, `missing ${{c.name}}`);
  assert.equal(got.description, c.description);
  assert.deepEqual(got.parameters, c.inputSchema);
}}
"#
    );
    run_probe(&script);
}
