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
      "crates/sage-gpui-shell/src/shell/mod.rs",
      'fn run() { std::process::Command::new("sh"); }',
    ).length,
    0,
  );
  assert.deepEqual(
    sourceSecurityErrors(
      "crates/sage-gpui-core/src/browser/chromium_launch.rs",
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
      "crates/sage-gpui-core/src/state/mod.rs",
      "use std::sync::mpsc; fn f() { let _ = mpsc::channel::<u8>(); }",
    ).length,
    0,
  );
  assert.notEqual(
    directSqliteErrors(
      "crates/sage-gpui-core/src/runtime/mod.rs",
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
      "crates/sage-gpui-core/src/state/mod.rs",
      "pub struct FakeRuntime;",
    ).length,
    0,
  );
});

test("layering policy bans retired Tauri stack and enforces UI crate isolation", () => {
  assert.equal(CRATE_LAYERS["sage-gpui-core"], 6);
  assert.equal(CRATE_LAYERS["sage-gpui-titlebar"], 7);
  assert.equal(CRATE_LAYERS["sage-gpui"], 10);
  const errors = workspaceLayeringErrors({
    workspace_members: [
      "sage-gpui",
      "sage-gpui-shell",
      "sage-gpui-chat",
      "sage-gpui-editor",
      "sage-gpui-diagrams",
      "sage-gpui-titlebar",
      "sage-gpui-core",
      "sage-host",
    ],
    packages: [
      {
        id: "sage-gpui",
        name: "sage-gpui",
        dependencies: [{ name: "tauri", kind: null, features: [] }],
        features: {},
      },
      {
        id: "sage-gpui-shell",
        name: "sage-gpui-shell",
        dependencies: [{ name: "sage-gpui-titlebar", kind: null, features: [] }],
        features: {},
      },
      {
        id: "sage-gpui-chat",
        name: "sage-gpui-chat",
        dependencies: [
          { name: "sage-gpui-titlebar", kind: null, features: [] },
          { name: "sage-gpui-editor", kind: null, features: [] },
        ],
        features: {},
      },
      {
        id: "sage-gpui-editor",
        name: "sage-gpui-editor",
        dependencies: [{ name: "sage-gpui-diagrams", kind: null, features: [] }],
        features: {},
      },
      {
        id: "sage-gpui-diagrams",
        name: "sage-gpui-diagrams",
        dependencies: [],
        features: {},
      },
      {
        id: "sage-gpui-titlebar",
        name: "sage-gpui-titlebar",
        dependencies: [],
        features: {},
      },
      {
        id: "sage-gpui-core",
        name: "sage-gpui-core",
        dependencies: [{ name: "sage-binding-acp", kind: null, features: [] }],
        features: {},
      },
      {
        id: "sage-host",
        name: "sage-host",
        dependencies: [{ name: "sage-gpui-core", kind: null, features: [] }],
        features: {},
      },
    ],
    resolve: { nodes: [] },
  });
  assert.equal(errors.length, 7);
  assert.ok(errors.some((e) => /retired Tauri\/webview crate tauri/u.test(e)));
  assert.ok(
    errors.some((e) =>
      /sage-gpui-shell may not depend on sage-gpui-titlebar/u.test(e),
    ),
  );
  assert.ok(
    errors.some((e) =>
      /sage-gpui-chat may not depend on sage-gpui-titlebar/u.test(e),
    ),
  );
  assert.ok(
    errors.some((e) =>
      /sage-gpui-chat may not depend on sage-gpui-editor/u.test(e),
    ),
  );
  assert.ok(
    errors.some((e) =>
      /sage-gpui-editor may not depend sideways on sibling UI crate sage-gpui-diagrams/u.test(
        e,
      ),
    ),
  );
  assert.ok(
    errors.some((e) =>
      /sage-gpui-core may not depend directly on binding crate sage-binding-acp/u.test(
        e,
      ),
    ),
  );
  assert.ok(
    errors.some((e) =>
      /sage-host may not depend on GPUI crate sage-gpui-core/u.test(e),
    ),
  );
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
      "crates/sage-gpui-core/src/agent_shared/header_model.rs",
      "fn icon() { let _ = IconName::Bot; }",
    ).length,
    0,
  );
  assert.notEqual(
    noRobotSubagentErrors(
      "crates/sage-gpui-chat/src/agent/chat_pane/display_prefs.rs",
      "fn icon() { let _ = AssetIcon::Bot; }",
    ).length,
    0,
  );
  assert.notEqual(
    noRobotSubagentErrors(
      "crates/sage-gpui-chat/src/agent/chat_pane/subagent_row.rs",
      'const P: &str = "harnesses/generic.svg";',
    ).length,
    0,
  );
  assert.deepEqual(
    noRobotSubagentErrors(
      "crates/sage-gpui-chat/src/agent/chat_pane/subagent_row.rs",
      "fn icon() { harness_mark(&mark, 14.0, palette); }",
    ),
    [],
  );
});
