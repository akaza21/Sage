import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";

import {
  RUNTIME_BUDGET_KEYS,
  evaluateRuntimeBudgets,
  loadRuntimeBudgets,
} from "./app-smoke.mjs";
import {
  PROFILE_MARKER_CONTENT,
  PROFILE_MARKER_NAME,
  buildIsolatedEnv,
  buildMetricsReport,
  computeSequentialCpuSamples,
  computeSingleCoreCpuPercent,
  extractProcessTree,
  parseCliArgs,
  parseLaunchTraceLine,
  prepareDisposableWorkspace,
  seedActiveWorkbenchDatabase,
  summarizeProcessTree,
} from "./collect-app-metrics.mjs";

const MB = 1024 * 1024;

test("extractProcessTree partitions host, nested WebView2, and excluded harness processes", () => {
  const snapshot = [
    {
      pid: 100,
      parentPid: 1,
      name: "explorer.exe",
      workingSetBytes: 90 * MB,
      privateBytes: 40 * MB,
      kernelTime100ns: 1_000_000,
      userTime100ns: 1_000_000,
    },
    {
      pid: 1000,
      parentPid: 100,
      name: "sage.exe",
      workingSetBytes: 60 * MB,
      privateBytes: 22 * MB,
      kernelTime100ns: 5_000_000,
      userTime100ns: 3_000_000,
    },
    {
      pid: 1010,
      parentPid: 1000,
      name: "msedgewebview2.exe",
      workingSetBytes: 95 * MB,
      privateBytes: 30 * MB,
      kernelTime100ns: 2_000_000,
      userTime100ns: 4_000_000,
    },
    {
      pid: 1011,
      parentPid: 1010,
      name: "MSEdgeWebView2.exe",
      workingSetBytes: 120 * MB,
      privateBytes: 110 * MB,
      kernelTime100ns: 1_000_000,
      userTime100ns: 6_000_000,
    },
    {
      pid: 1020,
      parentPid: 1000,
      name: "node.exe",
      workingSetBytes: 80 * MB,
      privateBytes: 65 * MB,
      kernelTime100ns: 9_000_000,
      userTime100ns: 9_000_000,
    },
    {
      pid: 1021,
      parentPid: 1020,
      name: "codex.exe",
      workingSetBytes: 55 * MB,
      privateBytes: 45 * MB,
      kernelTime100ns: 8_000_000,
      userTime100ns: 8_000_000,
    },
  ];

  const tree = extractProcessTree(snapshot, 1000);
  assert.equal(tree.host?.pid, 1000);
  assert.deepEqual(
    tree.webview.map((row) => row.pid).sort((a, b) => a - b),
    [1010, 1011],
  );
  assert.deepEqual(
    tree.excluded.map((row) => row.pid).sort((a, b) => a - b),
    [1020, 1021],
  );

  const summary = summarizeProcessTree(tree);
  assert.equal(summary.hostPrivateMb, 22);
  assert.equal(summary.hostWorkingSetMb, 60);
  assert.equal(summary.webviewPrivateMb, 140);
  assert.equal(summary.webviewWorkingSetMb, 215);
  assert.equal(summary.webviewProcessCount, 2);
  assert.equal(summary.totalAppPrivateMb, 162);
  assert.equal(summary.totalAppWorkingSetMb, 275);
  assert.equal(summary.excludedProcessCount, 2);
  assert.equal(summary.excludedPrivateMb, 110);

  const missing = extractProcessTree(snapshot, 9999);
  assert.equal(missing.host, null);
  assert.deepEqual(missing.webview, []);
  assert.deepEqual(missing.excluded, []);
});

test("computeSingleCoreCpuPercent measures host + WebView2 CPU and excludes harness children", () => {
  const before = extractProcessTree(
    [
      {
        pid: 2000,
        parentPid: 1,
        name: "sage.exe",
        workingSetBytes: 50 * MB,
        privateBytes: 20 * MB,
        kernelTime100ns: 1_000_000,
        userTime100ns: 1_000_000,
      },
      {
        pid: 2001,
        parentPid: 2000,
        name: "msedgewebview2.exe",
        workingSetBytes: 80 * MB,
        privateBytes: 60 * MB,
        kernelTime100ns: 2_000_000,
        userTime100ns: 2_000_000,
      },
      {
        pid: 2002,
        parentPid: 2000,
        name: "node.exe",
        workingSetBytes: 40 * MB,
        privateBytes: 30 * MB,
        kernelTime100ns: 1_000_000,
        userTime100ns: 1_000_000,
      },
    ],
    2000,
  );

  // Over 10s wall time: sage.exe adds 0.015s (150_000 ticks), webview adds
  // 0.025s (250_000 ticks) => 0.04s / 10s = 0.4% single-core CPU.
  // Excluded node.exe burns 5s of CPU and must not affect the result.
  const after = extractProcessTree(
    [
      {
        pid: 2000,
        parentPid: 1,
        name: "sage.exe",
        workingSetBytes: 50 * MB,
        privateBytes: 20 * MB,
        kernelTime100ns: 1_050_000,
        userTime100ns: 1_100_000,
      },
      {
        pid: 2001,
        parentPid: 2000,
        name: "msedgewebview2.exe",
        workingSetBytes: 80 * MB,
        privateBytes: 60 * MB,
        kernelTime100ns: 2_100_000,
        userTime100ns: 2_150_000,
      },
      {
        pid: 2002,
        parentPid: 2000,
        name: "node.exe",
        workingSetBytes: 40 * MB,
        privateBytes: 30 * MB,
        kernelTime100ns: 26_000_000,
        userTime100ns: 26_000_000,
      },
    ],
    2000,
  );

  assert.equal(computeSingleCoreCpuPercent(before, after, 10_000), 0.4);
  assert.throws(
    () => computeSingleCoreCpuPercent(before, after, 0),
    /positive finite/u,
  );
});

test("buildMetricsReport matches app-smoke schema, requires multi-sample idle CPU, and enforces all six runtime keys", () => {
  const strictBudgets = loadRuntimeBudgets();
  const wvBudgets = loadRuntimeBudgets(undefined, {
    allowPlatformOverride: "windowsWebView2",
  });
  const report = buildMetricsReport({
    binaryPath: "target/release/sage.exe",
    warmWindowSamplesMs: [310, 325, 340],
    backgroundHostRssSamplesMb: [21.5, 22.1, 22.4],
    idleWorkbenchRssSamplesMb: [228.5, 231.2, 233.4],
    activeLargeChatRssSamplesMb: [241.0, 245.5, 248.2],
    idleCpuSamplesPercent: [0.05, 0.08, 0.12, 0.156, 0.21],
    diagnostics: { coldFirstPaintMs: 1210 },
  });

  assert.equal(report.platform, "windowsWebView2");
  for (const key of RUNTIME_BUDGET_KEYS) {
    assert.equal(typeof report[key], "number", `missing numeric ${key}`);
  }
  assert.equal(report.warmWindowP50Ms, 325);
  assert.equal(report.warmWindowP95Ms, 340);
  assert.equal(report.idleCpuSingleCorePercent, 0.21);

  // Fails against strict default caps (180 / 230 MB), passes only with explicit override.
  const strictEval = evaluateRuntimeBudgets(report, strictBudgets, {
    requireAll: true,
  });
  assert.equal(strictEval.ok, false);
  assert.deepEqual(strictEval.violations.map((entry) => entry.key).sort(), [
    "activeLargeChatRssP95Mb",
    "idleWorkbenchRssP95Mb",
  ]);

  const pass = evaluateRuntimeBudgets(report, wvBudgets, { requireAll: true });
  assert.equal(pass.ok, true);
  assert.deepEqual(pass.violations, []);
  assert.deepEqual(
    Object.keys(pass.checked).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );

  // Single-sample idleCpuSamplesPercent must be rejected (PF-7: real p95 over multiple windows).
  assert.throws(
    () =>
      buildMetricsReport({
        binaryPath: "target/release/sage.exe",
        warmWindowSamplesMs: [310, 325, 340],
        backgroundHostRssSamplesMb: [21.5, 22.1, 22.4],
        idleWorkbenchRssSamplesMb: [150, 155, 160],
        activeLargeChatRssSamplesMb: [180, 190, 200],
        idleCpuSamplesPercent: [0.156],
      }),
    /at least 2 sequential window samples/u,
  );

  const overBudgetReport = buildMetricsReport({
    binaryPath: "target/release/sage.exe",
    warmWindowSamplesMs: [310, 325, wvBudgets.warmWindowP95Ms + 100],
    backgroundHostRssSamplesMb: [21.5, 22.1, 22.4],
    idleWorkbenchRssSamplesMb: [228.5, 231.2, 233.4],
    activeLargeChatRssSamplesMb: [241.0, 245.5, 248.2],
    idleCpuSamplesPercent: [0.05, 0.1, 0.156],
  });
  const fail = evaluateRuntimeBudgets(overBudgetReport, wvBudgets, {
    requireAll: true,
  });
  assert.equal(fail.ok, false);
  assert.deepEqual(
    fail.violations.map((entry) => entry.key),
    ["warmWindowP95Ms"],
  );
});

test("PF-7: computeSequentialCpuSamples computes multi-window CPU% and rejects single-window snapshots", () => {
  const mkTree = (hostTicks, wvTicks) =>
    extractProcessTree(
      [
        {
          pid: 3000,
          parentPid: 1,
          name: "sage.exe",
          workingSetBytes: 40 * MB,
          privateBytes: 20 * MB,
          kernelTime100ns: hostTicks,
          userTime100ns: 0,
        },
        {
          pid: 3001,
          parentPid: 3000,
          name: "msedgewebview2.exe",
          workingSetBytes: 80 * MB,
          privateBytes: 60 * MB,
          kernelTime100ns: 0,
          userTime100ns: wvTicks,
        },
      ],
      3000,
    );
  // 5 consecutive 2-second windows with varying CPU ticks:
  // w0: +20_000 ticks / 2s = 0.1%
  // w1: +40_000 ticks / 2s = 0.2%
  // w2: +10_000 ticks / 2s = 0.05%
  // w3: +80_000 ticks / 2s = 0.4%
  // w4: +20_000 ticks / 2s = 0.1%
  const snapshots = [
    { atMs: 0, tree: mkTree(1_000_000, 1_000_000) },
    { atMs: 2_000, tree: mkTree(1_010_000, 1_010_000) },
    { atMs: 4_000, tree: mkTree(1_030_000, 1_030_000) },
    { atMs: 6_000, tree: mkTree(1_035_000, 1_035_000) },
    { atMs: 8_000, tree: mkTree(1_075_000, 1_075_000) },
    { atMs: 10_000, tree: mkTree(1_085_000, 1_085_000) },
  ];
  assert.deepEqual(
    computeSequentialCpuSamples(snapshots),
    [0.1, 0.2, 0.05, 0.4, 0.1],
  );
  assert.throws(
    () => computeSequentialCpuSamples(snapshots.slice(0, 2)),
    /at least 3 snapshots/u,
  );
});

test("PF-7: parseLaunchTraceLine extracts real first_paint_ms and first_interactive_ms from structured logs", () => {
  const line =
    "2026-12-08T10:00:00.123Z  INFO launch_trace first interactive milestone process_age_ms=14 setup_ms=18 db_ready_ms=42 backend_ready_ms=65 window_built_ms=120 navigation_start_ms=185 first_paint_ms=482 first_interactive_ms=610 parallel_prep_ms=21";
  assert.deepEqual(parseLaunchTraceLine(line), {
    processAgeMs: 14,
    setupMs: 18,
    dbReadyMs: 42,
    backendReadyMs: 65,
    windowBuiltMs: 120,
    navigationStartMs: 185,
    firstPaintMs: 482,
    firstInteractiveMs: 610,
    parallelPrepMs: 21,
  });
  assert.equal(parseLaunchTraceLine("INFO unrelated message"), null);
  assert.equal(parseLaunchTraceLine(null), null);
});

test("PF-7: seedActiveWorkbenchDatabase seeds a large multi-turn chat, file tab, and diff tab into SQLite", (t) => {
  const scratch = mkdtempSync(resolve(tmpdir(), "sage-seed-db-test-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));
  const dbPath = resolve(scratch, "sage.db");
  const db = new DatabaseSync(dbPath);
  db.exec(`
    PRAGMA foreign_keys = ON;
    CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_opened_at INTEGER NOT NULL) STRICT;
    CREATE TABLE project_roots (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), absolute_path TEXT NOT NULL, ordinal INTEGER NOT NULL) STRICT;
    CREATE TABLE workbench_tabs (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, position INTEGER NOT NULL, pinned INTEGER NOT NULL, dirty INTEGER NOT NULL, status TEXT, metadata_json TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL) STRICT;
    CREATE TABLE project_layouts (project_id TEXT PRIMARY KEY, active_tab_id TEXT, selected_root_id TEXT, selected_relative_path TEXT, updated_at INTEGER NOT NULL) STRICT;
    CREATE TABLE chats (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, ordinal INTEGER NOT NULL, title TEXT NOT NULL, projection_revision INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL) STRICT;
    CREATE TABLE chat_tabs (project_id TEXT NOT NULL, chat_id TEXT PRIMARY KEY, tab_id TEXT NOT NULL UNIQUE, attached_at INTEGER NOT NULL) STRICT;
    CREATE TABLE agent_sessions (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, chat_id TEXT NOT NULL, ordinal INTEGER NOT NULL, binding_id TEXT NOT NULL, binding_digest TEXT NOT NULL, harness_version TEXT, model_id TEXT, external_session_id TEXT, capabilities_json TEXT NOT NULL, state TEXT NOT NULL, residency TEXT NOT NULL, legacy INTEGER NOT NULL, revision INTEGER NOT NULL, projection_revision INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, terminal_at INTEGER, CHECK ((state IN ('closed', 'failed', 'incompatible')) = (terminal_at IS NOT NULL))) STRICT;
    CREATE TABLE chat_session_heads (project_id TEXT NOT NULL, chat_id TEXT PRIMARY KEY, session_id TEXT NOT NULL UNIQUE, installed_revision INTEGER NOT NULL, installed_at INTEGER NOT NULL) STRICT;
    CREATE TRIGGER require_head_nonterminal BEFORE INSERT ON chat_session_heads WHEN NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.id = NEW.session_id AND s.state IN ('created', 'starting', 'ready', 'active', 'recovering', 'closing')) BEGIN SELECT RAISE(ABORT, 'chat head must reference a nonterminal owning session'); END;
    CREATE TABLE session_runtime_epochs (project_id TEXT NOT NULL, chat_id TEXT NOT NULL, session_id TEXT NOT NULL, runtime_epoch INTEGER NOT NULL, state TEXT NOT NULL, artifact_digest TEXT, started_at INTEGER NOT NULL, terminal_at INTEGER, exit_kind TEXT, PRIMARY KEY (session_id, runtime_epoch)) STRICT;
    CREATE TABLE turns (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, chat_id TEXT NOT NULL, session_id TEXT NOT NULL, runtime_epoch INTEGER NOT NULL, ordinal INTEGER NOT NULL, client_intent_id TEXT NOT NULL, state TEXT NOT NULL, delivery_state TEXT NOT NULL, revision INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, terminal_at INTEGER) STRICT;
    CREATE TABLE items (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, chat_id TEXT NOT NULL, session_id TEXT NOT NULL, turn_id TEXT NOT NULL, runtime_epoch INTEGER NOT NULL, ordinal INTEGER NOT NULL, origin TEXT NOT NULL, kind TEXT NOT NULL, lifecycle TEXT NOT NULL, tool_state TEXT, external_item_id TEXT, payload_json TEXT NOT NULL, payload_bytes INTEGER NOT NULL, payload_digest TEXT NOT NULL, revision INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, terminal_at INTEGER) STRICT;
    CREATE TABLE acp_project_usage (project_id TEXT PRIMARY KEY, chat_count INTEGER NOT NULL, session_count INTEGER NOT NULL, turn_count INTEGER NOT NULL, item_count INTEGER NOT NULL, fact_count INTEGER NOT NULL, payload_bytes INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;
    CREATE TABLE acp_session_usage (project_id TEXT NOT NULL, chat_id TEXT NOT NULL, session_id TEXT PRIMARY KEY, turn_count INTEGER NOT NULL, item_count INTEGER NOT NULL, item_bytes INTEGER NOT NULL, fact_count INTEGER NOT NULL, fact_bytes INTEGER NOT NULL, payload_bytes INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;
    CREATE TABLE acp_store_usage (singleton INTEGER PRIMARY KEY, chat_count INTEGER NOT NULL, session_count INTEGER NOT NULL, turn_count INTEGER NOT NULL, item_count INTEGER NOT NULL, item_bytes INTEGER NOT NULL, fact_count INTEGER NOT NULL, fact_bytes INTEGER NOT NULL, shared_payload_bytes INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;
    INSERT INTO projects VALUES ('proj-1', 'metrics', 1, 1, 1);
    INSERT INTO project_roots VALUES ('root-1', 'proj-1', 'C:\\repo', 0);
  `);
  db.close();

  const summary = seedActiveWorkbenchDatabase(dbPath, { turnCount: 12 });
  assert.equal(summary.turnCount, 12);
  assert.equal(summary.itemCount, 36);
  assert.ok(summary.totalPayloadBytes > 10_000);

  const verify = new DatabaseSync(dbPath, { readOnly: true });
  try {
    const tabs = verify
      .prepare(
        "SELECT kind, metadata_json FROM workbench_tabs ORDER BY position",
      )
      .all();
    assert.deepEqual(
      tabs.map((row) => row.kind),
      ["chat", "file", "diff"],
    );
    assert.equal(
      JSON.parse(tabs[1].metadata_json).resource.relativePath,
      "src/large_module.ts",
    );
    assert.equal(JSON.parse(tabs[2].metadata_json).repository.rootId, "root-1");
    const turnCount = verify.prepare("SELECT COUNT(*) AS n FROM turns").get().n;
    const itemCount = verify.prepare("SELECT COUNT(*) AS n FROM items").get().n;
    const layout = verify
      .prepare(
        "SELECT active_tab_id FROM project_layouts WHERE project_id = 'proj-1'",
      )
      .get();
    assert.equal(turnCount, 12);
    assert.equal(itemCount, 36);
    assert.equal(layout.active_tab_id, summary.chatTabId);
  } finally {
    verify.close();
  }
});

test("prepareDisposableWorkspace and buildIsolatedEnv isolate profile and strip inherited env", (t) => {
  const scratch = mkdtempSync(resolve(tmpdir(), "sage-collect-test-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  const ws = prepareDisposableWorkspace(scratch);
  const markerPath = resolve(ws.profileDir, PROFILE_MARKER_NAME);
  assert.equal(existsSync(markerPath), true);
  assert.equal(readFileSync(markerPath, "utf8"), PROFILE_MARKER_CONTENT);
  assert.equal(existsSync(resolve(ws.projectDir, "README.md")), true);
  assert.equal(existsSync(resolve(ws.projectDir, ".git")), true);
  const gitStatus = execFileSync("git", ["status", "--short"], {
    cwd: ws.projectDir,
    encoding: "utf8",
  });
  assert.match(gitStatus, /src\/large_module\.ts/u);
  assert.match(gitStatus, /src\/untracked_change\.ts/u);

  const env = buildIsolatedEnv(
    {
      PATH: "C:\\Windows",
      SAGE_DISPOSABLE_PROFILE_ROOT: "C:\\stale",
      SAGE_CUSTOM_FLAG: "1",
      WEBVIEW2_USER_DATA_FOLDER: "C:\\stale-wv",
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--bad",
    },
    ws,
  );
  assert.equal(env.PATH, "C:\\Windows");
  assert.equal(env.SAGE_CUSTOM_FLAG, undefined);
  assert.equal(env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, undefined);
  assert.equal(env.SAGE_DISPOSABLE_PROFILE_ROOT, ws.profileDir);
  assert.equal(env.SAGE_PROJECT_ROOT, ws.projectDir);
  assert.equal(env.WEBVIEW2_USER_DATA_FOLDER, ws.webviewDir);
});

test("parseCliArgs parses space-separated and equals flags and rejects invalid values", () => {
  const parsed = parseCliArgs(
    [
      "--binary",
      "target/release/sage.exe",
      "--out=work/perf/out.json",
      "--warm-runs",
      "5",
      "--settle-ms=12000",
      "--idle-ms",
      "8000",
      "--idle-samples=6",
      "--active-turns=50",
      "--allow-platform-override",
      "windowsWebView2",
      "--enforce",
    ],
    resolve("."),
  );
  assert.equal(parsed.binaryPath, resolve(".", "target/release/sage.exe"));
  assert.equal(parsed.outPath, resolve(".", "work/perf/out.json"));
  assert.equal(parsed.warmRuns, 5);
  assert.equal(parsed.settleMs, 12_000);
  assert.equal(parsed.idleMs, 8_000);
  assert.equal(parsed.idleSamples, 6);
  assert.equal(parsed.activeTurns, 50);
  assert.equal(parsed.allowPlatformOverride, "windowsWebView2");
  assert.equal(parsed.enforce, true);

  assert.throws(() => parseCliArgs(["--binary", "--enforce"]), /requires/u);
  assert.throws(
    () => parseCliArgs(["--warm-runs", "0"]),
    /must be an integer/u,
  );
  assert.throws(
    () => parseCliArgs(["--idle-samples", "1"]),
    /must be an integer between 2 and 20/u,
  );
});
