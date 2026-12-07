import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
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
  computeSingleCoreCpuPercent,
  extractProcessTree,
  parseCliArgs,
  prepareDisposableWorkspace,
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

test("buildMetricsReport matches app-smoke schema and enforces all six runtime keys", () => {
  const budgets = loadRuntimeBudgets(undefined, {
    platform: "windowsWebView2",
  });
  const report = buildMetricsReport({
    binaryPath: "target/release/sage.exe",
    warmWindowSamplesMs: [310, 325, 340],
    backgroundHostRssSamplesMb: [21.5, 22.1, 22.4],
    idleWorkbenchRssSamplesMb: [228.5, 231.2, 233.4],
    activeLargeChatRssSamplesMb: [241.0, 245.5, 248.2],
    idleCpuSamplesPercent: [0.156],
    diagnostics: { coldLaunchMs: 1210 },
  });

  assert.equal(report.platform, "windowsWebView2");
  for (const key of RUNTIME_BUDGET_KEYS) {
    assert.equal(typeof report[key], "number", `missing numeric ${key}`);
  }
  assert.equal(report.warmWindowP50Ms, 325);
  assert.equal(report.warmWindowP95Ms, 340);

  const pass = evaluateRuntimeBudgets(report, budgets, { requireAll: true });
  assert.equal(pass.ok, true);
  assert.deepEqual(pass.violations, []);
  assert.deepEqual(
    Object.keys(pass.checked).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );

  const overBudgetReport = buildMetricsReport({
    binaryPath: "target/release/sage.exe",
    warmWindowSamplesMs: [310, 325, budgets.warmWindowP95Ms + 100],
    backgroundHostRssSamplesMb: [21.5, 22.1, 22.4],
    idleWorkbenchRssSamplesMb: [228.5, 231.2, 233.4],
    activeLargeChatRssSamplesMb: [241.0, 245.5, 248.2],
    idleCpuSamplesPercent: [0.156],
  });
  const fail = evaluateRuntimeBudgets(overBudgetReport, budgets, {
    requireAll: true,
  });
  assert.equal(fail.ok, false);
  assert.deepEqual(
    fail.violations.map((entry) => entry.key),
    ["warmWindowP95Ms"],
  );
});

test("prepareDisposableWorkspace and buildIsolatedEnv isolate profile and strip inherited env", (t) => {
  const scratch = mkdtempSync(resolve(tmpdir(), "sage-collect-test-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  const ws = prepareDisposableWorkspace(scratch);
  const markerPath = resolve(ws.profileDir, PROFILE_MARKER_NAME);
  assert.equal(existsSync(markerPath), true);
  assert.equal(readFileSync(markerPath, "utf8"), PROFILE_MARKER_CONTENT);
  assert.equal(existsSync(resolve(ws.projectDir, "README.md")), true);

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
      "--enforce",
    ],
    resolve("."),
  );
  assert.equal(parsed.binaryPath, resolve(".", "target/release/sage.exe"));
  assert.equal(parsed.outPath, resolve(".", "work/perf/out.json"));
  assert.equal(parsed.warmRuns, 5);
  assert.equal(parsed.settleMs, 12_000);
  assert.equal(parsed.idleMs, 8_000);
  assert.equal(parsed.enforce, true);

  assert.throws(() => parseCliArgs(["--binary", "--enforce"]), /requires/u);
  assert.throws(
    () => parseCliArgs(["--warm-runs", "0"]),
    /must be an integer/u,
  );
});
