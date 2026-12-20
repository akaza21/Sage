import assert from "node:assert/strict";
import test from "node:test";

import {
  crateUntypedResultErrors,
  noRobotSubagentErrors,
  rustProductionCapLineCount,
  sourceSecurityErrors,
  testDoubleStructErrors,
} from "./check-policy.mjs";
import {
  CRATE_LAYERS,
  crateManifestHygieneErrors,
  workspaceLayeringErrors,
} from "./cargo-layering-policy.mjs";
import {
  directSqliteErrors,
  stringErrorNewtypeErrors,
  unboundedStdChannelErrors,
} from "./rust-source-policy.mjs";

test("raw process spawning is blocked outside reviewed spawn modules", () => {
  assert.notEqual(
    sourceSecurityErrors(
      "apps/sage-gpui/src/shell/mod.rs",
      'fn run() { std::process::Command::new("sh"); }',
    ).length,
    0,
  );
  assert.deepEqual(
    sourceSecurityErrors(
      "apps/sage-gpui/src/browser/chromium_launch.rs",
      'fn run() { std::process::Command::new("chrome"); }',
    ),
    [],
  );
  assert.deepEqual(
    sourceSecurityErrors(
      "crates/sage-git/src/process.rs",
      'fn run() { Command::new("git"); }',
    ),
    [],
  );
});

test("production Rust rejects unbounded channels, direct SQLite, untyped errors, and test doubles", () => {
  assert.notEqual(
    unboundedStdChannelErrors(
      "apps/sage-gpui/src/state/mod.rs",
      "use std::sync::mpsc; fn f() { let _ = mpsc::channel::<u8>(); }",
    ).length,
    0,
  );
  assert.notEqual(
    directSqliteErrors(
      "apps/sage-gpui/src/runtime/mod.rs",
      "use rusqlite::Connection; fn f() {}",
    ).length,
    0,
  );
  assert.deepEqual(
    directSqliteErrors(
      "crates/sage-workbench-store/src/lib.rs",
      "use rusqlite::Connection; fn f() {}",
    ),
    [],
  );
  assert.notEqual(
    stringErrorNewtypeErrors(
      "crates/sage-core/src/err.rs",
      "pub struct BadError(pub String);",
    ).length,
    0,
  );
  assert.notEqual(
    crateUntypedResultErrors(
      "crates/sage-core/src/api.rs",
      "pub fn load() -> Result<(), String> { Ok(()) }",
    ).length,
    0,
  );
  assert.notEqual(
    testDoubleStructErrors(
      "apps/sage-gpui/src/state/mod.rs",
      "pub struct FakeRuntime;",
    ).length,
    0,
  );
});

test("layering policy bans retired Tauri stack for all crates including sage-gpui", () => {
  assert.equal(CRATE_LAYERS["sage-gpui"], 6);
  const errors = workspaceLayeringErrors({
    workspace_members: ["sage-gpui"],
    packages: [
      {
        id: "sage-gpui",
        name: "sage-gpui",
        dependencies: [{ name: "tauri", kind: null, features: [] }],
        features: {},
      },
    ],
    resolve: { nodes: [] },
  });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /retired Tauri\/webview crate tauri/u);
});

test("manifest hygiene and production line cap strip cfg(test) blocks", () => {
  assert.deepEqual(
    crateManifestHygieneErrors(
      "apps/sage-gpui/Cargo.toml",
      "[lib]\ndoctest = false\n[lints]\nworkspace = true\n",
    ),
    [],
  );
  const src = "fn live() {}\n#[cfg(test)]\nmod tests {\n  fn t() {}\n}\n";
  assert.equal(rustProductionCapLineCount(src), 1);
});

test("R0 no-robot policy fails on Bot icons or generic.svg in subagent surfaces", () => {
  assert.notEqual(
    noRobotSubagentErrors(
      "apps/sage-gpui/src/agent/right_pane/header_model.rs",
      "fn icon() { let _ = IconName::Bot; }",
    ).length,
    0,
  );
  assert.notEqual(
    noRobotSubagentErrors(
      "apps/sage-gpui/src/agent/chat_pane/display_prefs.rs",
      "fn icon() { let _ = AssetIcon::Bot; }",
    ).length,
    0,
  );
  assert.notEqual(
    noRobotSubagentErrors(
      "apps/sage-gpui/src/agent/chat_pane/subagent_row.rs",
      'const P: &str = "harnesses/generic.svg";',
    ).length,
    0,
  );
  assert.deepEqual(
    noRobotSubagentErrors(
      "apps/sage-gpui/src/agent/chat_pane/subagent_row.rs",
      "fn icon() { harness_mark(&mark, 14.0, palette); }",
    ),
    [],
  );
});
