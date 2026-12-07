#!/usr/bin/env node
// Real Windows desktop runtime metrics collector for Sage.
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { percentile } from "./app-smoke.mjs";
import { killProcessTree } from "./lib/app-smoke-server.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const BYTES_PER_MB = 1024 * 1024;
const TICKS_PER_SECOND = 10_000_000;
const READY_TIMEOUT_MS = 30_000;
const DEFAULT_BINARY_CANDIDATES = [
  "target/release/sage.exe",
  "src-tauri/target/release/sage.exe",
  "target/debug/sage.exe",
  "src-tauri/target/debug/sage.exe",
];

export const PROFILE_MARKER_NAME = ".sage-disposable-profile-v1";
export const PROFILE_MARKER_CONTENT = "sage-disposable-profile-v1\n";

const roundTo = (v, d = 3) => Math.round(v * 10 ** d) / 10 ** d;
const delay = (ms) => new Promise((done) => setTimeout(done, ms));

function parsePositiveInt(raw, name, min, max) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n < min || n > max) {
    throw new Error(`${name} must be an integer between ${min} and ${max}`);
  }
  return n;
}

export function parseCliArgs(argv, cwd = repoRoot) {
  const readFlag = (name) => {
    const exact = `--${name}`;
    const prefix = `${exact}=`;
    for (let i = 0; i < argv.length; i += 1) {
      if (argv[i].startsWith(prefix)) return argv[i].slice(prefix.length);
      if (argv[i] === exact) {
        const next = argv[i + 1];
        if (next === undefined || next.startsWith("--")) {
          throw new Error(`${exact} requires a value`);
        }
        return next;
      }
    }
    return undefined;
  };
  const intFlag = (name, fallback, min, max) => {
    const raw = readFlag(name);
    return raw === undefined
      ? fallback
      : parsePositiveInt(raw, `--${name}`, min, max);
  };
  const binaryArg = readFlag("binary");
  const budgetsArg = readFlag("budgets");
  return {
    binaryPath: binaryArg ? resolve(cwd, binaryArg) : undefined,
    outPath: resolve(cwd, readFlag("out") ?? "work/perf/app-metrics.json"),
    budgetsPath: budgetsArg ? resolve(cwd, budgetsArg) : undefined,
    warmRuns: intFlag("warm-runs", 3, 1, 10),
    settleMs: intFlag("settle-ms", 15_000, 1_000, 60_000),
    idleMs: intFlag("idle-ms", 10_000, 1_000, 60_000),
    activeSamples: intFlag("active-samples", 4, 1, 20),
    idleSamples: intFlag("idle-samples", 5, 1, 20),
    enforce: argv.includes("--enforce"),
  };
}

export function resolveBinaryPath(explicitBinary, cwd = repoRoot) {
  if (explicitBinary) {
    const resolved = resolve(cwd, explicitBinary);
    if (!existsSync(resolved)) {
      throw new Error(`desktop binary not found: ${resolved}`);
    }
    return resolved;
  }
  for (const candidate of DEFAULT_BINARY_CANDIDATES) {
    const resolved = resolve(cwd, candidate);
    if (existsSync(resolved)) return resolved;
  }
  throw new Error(
    `no compiled sage.exe found; pass --binary <path> (checked: ${DEFAULT_BINARY_CANDIDATES.join(", ")})`,
  );
}

export function prepareDisposableWorkspace(baseDir = tmpdir()) {
  const root = resolve(baseDir, `sage-metrics-${randomUUID()}`);
  const profileDir = resolve(root, "profile");
  const webviewDir = resolve(profileDir, "webview");
  const projectDir = resolve(root, "project");
  const srcDir = resolve(projectDir, "src");
  mkdirSync(profileDir, { recursive: true });
  mkdirSync(srcDir, { recursive: true });
  writeFileSync(
    resolve(profileDir, PROFILE_MARKER_NAME),
    PROFILE_MARKER_CONTENT,
    "utf8",
  );
  writeFileSync(
    resolve(projectDir, "README.md"),
    "# Sage Metrics Workspace\n",
    "utf8",
  );
  for (let i = 0; i < 25; i += 1) {
    writeFileSync(
      resolve(srcDir, `module_${String(i).padStart(2, "0")}.ts`),
      `export const moduleIndex = ${i};\n`,
      "utf8",
    );
  }
  return { root, profileDir, webviewDir, projectDir };
}

export function buildIsolatedEnv(
  baseEnv,
  { profileDir, webviewDir, projectDir },
) {
  const clean = Object.fromEntries(
    Object.entries(baseEnv).filter(([k]) => !/^(SAGE_|WEBVIEW2_)/iu.test(k)),
  );
  return {
    ...clean,
    SAGE_DISPOSABLE_PROFILE_ROOT: profileDir,
    SAGE_PROJECT_ROOT: projectDir,
    WEBVIEW2_USER_DATA_FOLDER: webviewDir,
  };
}

export function extractProcessTree(allProcesses, rootPid) {
  const byPid = new Map();
  const byParent = new Map();
  for (const row of allProcesses) {
    const pid = Number(row.pid);
    if (!Number.isInteger(pid) || pid <= 0) continue;
    const parentPid = Number(row.parentPid);
    const norm = {
      pid,
      parentPid: Number.isInteger(parentPid) ? parentPid : 0,
      name: String(row.name ?? ""),
      workingSetBytes: Math.max(0, Number(row.workingSetBytes) || 0),
      privateBytes: Math.max(0, Number(row.privateBytes) || 0),
      kernelTime100ns: Math.max(0, Number(row.kernelTime100ns) || 0),
      userTime100ns: Math.max(0, Number(row.userTime100ns) || 0),
    };
    byPid.set(pid, norm);
    const list = byParent.get(norm.parentPid) ?? [];
    list.push(norm);
    byParent.set(norm.parentPid, list);
  }
  const host = byPid.get(rootPid) ?? null;
  if (!host) return { host: null, webview: [], excluded: [] };
  const webview = [];
  const excluded = [];
  const queue = [rootPid];
  const visited = new Set([rootPid]);
  while (queue.length > 0) {
    for (const child of byParent.get(queue.shift()) ?? []) {
      if (visited.has(child.pid)) continue;
      visited.add(child.pid);
      queue.push(child.pid);
      (child.name.toLowerCase() === "msedgewebview2.exe"
        ? webview
        : excluded
      ).push(child);
    }
  }
  return { host, webview, excluded };
}

export function summarizeProcessTree(tree) {
  const sum = (rows, field) =>
    rows.reduce((acc, row) => acc + (Number(row[field]) || 0), 0);
  const hostPriv = tree.host ? tree.host.privateBytes : 0;
  const hostWs = tree.host ? tree.host.workingSetBytes : 0;
  const wvPriv = sum(tree.webview, "privateBytes");
  const wvWs = sum(tree.webview, "workingSetBytes");
  const exclPriv = sum(tree.excluded, "privateBytes");
  const exclWs = sum(tree.excluded, "workingSetBytes");
  return {
    hostPrivateMb: roundTo(hostPriv / BYTES_PER_MB),
    hostWorkingSetMb: roundTo(hostWs / BYTES_PER_MB),
    webviewPrivateMb: roundTo(wvPriv / BYTES_PER_MB),
    webviewWorkingSetMb: roundTo(wvWs / BYTES_PER_MB),
    webviewProcessCount: tree.webview.length,
    totalAppPrivateMb: roundTo((hostPriv + wvPriv) / BYTES_PER_MB),
    totalAppWorkingSetMb: roundTo((hostWs + wvWs) / BYTES_PER_MB),
    excludedProcessCount: tree.excluded.length,
    excludedPrivateMb: roundTo(exclPriv / BYTES_PER_MB),
    excludedWorkingSetMb: roundTo(exclWs / BYTES_PER_MB),
  };
}

export function computeSingleCoreCpuPercent(beforeTree, afterTree, elapsedMs) {
  if (
    typeof elapsedMs !== "number" ||
    !Number.isFinite(elapsedMs) ||
    elapsedMs <= 0
  ) {
    throw new Error("elapsedMs must be a positive finite number");
  }
  const before = new Map();
  for (const r of [beforeTree.host, ...beforeTree.webview].filter(Boolean)) {
    before.set(r.pid, r.kernelTime100ns + r.userTime100ns);
  }
  let deltaTicks = 0;
  for (const r of [afterTree.host, ...afterTree.webview].filter(Boolean)) {
    const after = r.kernelTime100ns + r.userTime100ns;
    const prev = before.get(r.pid) ?? 0;
    if (after > prev) deltaTicks += after - prev;
  }
  return roundTo((deltaTicks / TICKS_PER_SECOND / (elapsedMs / 1000)) * 100, 3);
}

export function buildMetricsReport({
  binaryPath,
  platform = "windowsWebView2",
  warmWindowSamplesMs,
  backgroundHostRssSamplesMb,
  idleWorkbenchRssSamplesMb,
  activeLargeChatRssSamplesMb,
  idleCpuSamplesPercent,
  diagnostics = {},
}) {
  return {
    schemaVersion: 1,
    collectedAt: new Date().toISOString(),
    platform,
    binaryPath,
    backgroundHostRssP95Mb: roundTo(
      percentile(backgroundHostRssSamplesMb, 0.95),
    ),
    idleWorkbenchRssP95Mb: roundTo(percentile(idleWorkbenchRssSamplesMb, 0.95)),
    activeLargeChatRssP95Mb: roundTo(
      percentile(activeLargeChatRssSamplesMb, 0.95),
    ),
    idleCpuSingleCorePercent: roundTo(percentile(idleCpuSamplesPercent, 0.95)),
    warmWindowP50Ms: roundTo(percentile(warmWindowSamplesMs, 0.5)),
    warmWindowP95Ms: roundTo(percentile(warmWindowSamplesMs, 0.95)),
    backgroundHostRssSamplesMb,
    idleWorkbenchRssSamplesMb,
    activeLargeChatRssSamplesMb,
    idleCpuSamplesPercent,
    warmWindowSamplesMs,
    diagnostics,
  };
}

function runPowerShell(script, env = process.env, timeoutMs = 45_000) {
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  const res = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded],
    {
      env,
      encoding: "utf8",
      timeout: timeoutMs,
      maxBuffer: 16 * 1024 * 1024,
      windowsHide: true,
    },
  );
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(
      `PowerShell exited ${res.status}: ${(res.stderr || res.stdout).trim().slice(0, 400)}`,
    );
  }
  return res.stdout.trim();
}

function queryWindowsProcesses() {
  const raw = runPowerShell(
    "$r = Get-CimInstance Win32_Process | ForEach-Object { [pscustomobject]@{ pid=[int]$_.ProcessId; parentPid=[int]$_.ParentProcessId; name=[string]$_.Name; workingSetBytes=[double]$_.WorkingSetSize; privateBytes=[double]$_.PageFileUsage*1024; kernelTime100ns=[double]$_.KernelModeTime; userTime100ns=[double]$_.UserModeTime } }; ConvertTo-Json -InputObject @($r) -Compress",
  );
  return raw ? JSON.parse(raw) : [];
}

function launchAndAwaitWindowReady(
  binaryPath,
  env,
  timeoutMs = READY_TIMEOUT_MS,
) {
  const script = [
    "$ErrorActionPreference='Stop'",
    "$psi=New-Object System.Diagnostics.ProcessStartInfo; $psi.FileName=$env:SAGE_METRICS_BINARY; $psi.UseShellExecute=$false",
    "$sw=[System.Diagnostics.Stopwatch]::StartNew(); $p=[System.Diagnostics.Process]::Start($psi)",
    "Write-Output ('PID='+$p.Id); [Console]::Out.Flush(); $h=$null; $r=$null",
    `while($sw.ElapsedMilliseconds -lt ${timeoutMs}){ $p.Refresh(); if($p.HasExited){throw 'sage.exe exited '+$p.ExitCode}; if($null -eq $h -and $p.MainWindowHandle -ne [IntPtr]::Zero){$h=$sw.ElapsedMilliseconds}; if($null -ne $h -and (Get-CimInstance Win32_Process -Filter ("ParentProcessId=$($p.Id) AND Name='msedgewebview2.exe'"))){ $r=$sw.ElapsedMilliseconds; break }; Start-Sleep -Milliseconds 20 }`,
    "if($null -eq $r){throw 'Timed out waiting for Sage window + WebView2'}",
    "Write-Output ('RESULT='+(ConvertTo-Json -Compress ([pscustomobject]@{pid=$p.Id;hwndMs=$h;readyMs=$r})))",
  ].join("\n");
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  return new Promise((resolveLaunch, rejectLaunch) => {
    const child = spawn(
      "powershell.exe",
      ["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded],
      {
        env: { ...env, SAGE_METRICS_BINARY: binaryPath },
        stdio: ["ignore", "pipe", "pipe"],
        windowsHide: true,
      },
    );
    let settled = false;
    let launchedPid = null;
    let stderr = "";
    let buffer = "";
    const finish = (ok, val) => {
      if (settled) return;
      settled = true;
      clearTimeout(watchdog);
      child.stdout.destroy();
      child.stderr.destroy();
      if (ok) return resolveLaunch(val);
      if (child.exitCode === null) child.kill("SIGKILL");
      const err = new Error(val);
      err.launchedPid = launchedPid;
      rejectLaunch(err);
    };
    const watchdog = setTimeout(
      () => finish(false, `launch probe exceeded ${timeoutMs + 10_000}ms`),
      timeoutMs + 10_000,
    );
    const handleLine = (line) => {
      if (line.startsWith("PID=")) launchedPid = Number(line.slice(4));
      else if (line.startsWith("RESULT="))
        finish(true, JSON.parse(line.slice(7)));
    };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      buffer += chunk;
      const lines = buffer.split(/\r?\n/u);
      buffer = lines.pop() ?? "";
      for (const line of lines) handleLine(line);
    });
    child.stderr.on("data", (chunk) => {
      stderr = (stderr + chunk).slice(-2000);
    });
    child.once("error", (e) => finish(false, e.message));
    child.once("exit", (code) => {
      if (buffer.trim()) handleLine(buffer.trim());
      finish(
        false,
        `launch probe exited (${code}): ${stderr.trim() || "no result"}`,
      );
    });
  });
}

function reapProfileWebviews(webviewDir) {
  const escaped = webviewDir.replace(/'/gu, "''");
  try {
    runPowerShell(
      `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine.IndexOf('${escaped}',[System.StringComparison]::OrdinalIgnoreCase) -ge 0 } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`,
      process.env,
      10_000,
    );
  } catch {
    // Best-effort cleanup after taskkill.
  }
}

export async function collectAppMetrics({
  binaryPath,
  warmRuns = 3,
  settleMs = 15_000,
  idleMs = 10_000,
  activeSamples = 4,
  idleSamples = 5,
}) {
  if (process.platform !== "win32") {
    throw new Error(
      `real desktop metrics collection requires Windows (current platform: ${process.platform})`,
    );
  }
  const resolvedBinary = resolveBinaryPath(binaryPath);
  const workspace = prepareDisposableWorkspace();
  const env = buildIsolatedEnv(process.env, workspace);
  const activePids = new Set();
  const stopPid = async (pid) => {
    if (!Number.isInteger(pid) || pid <= 0) return;
    await killProcessTree(pid);
    activePids.delete(pid);
    await delay(400);
  };
  const launchTracked = async () => {
    try {
      const launched = await launchAndAwaitWindowReady(resolvedBinary, env);
      activePids.add(launched.pid);
      return launched;
    } catch (error) {
      if (Number.isInteger(error?.launchedPid) && error.launchedPid > 0) {
        activePids.add(error.launchedPid);
      }
      throw error;
    }
  };
  const requireTree = (pid, phase) => {
    const tree = extractProcessTree(queryWindowsProcesses(), pid);
    if (!tree.host)
      throw new Error(`sage.exe pid ${pid} exited during ${phase}`);
    return tree;
  };

  try {
    const cold = await launchTracked();
    await delay(2_000);
    await stopPid(cold.pid);
    reapProfileWebviews(workspace.webviewDir);

    const warmWindowSamplesMs = [];
    let liveRun = null;
    for (let run = 0; run < warmRuns; run += 1) {
      const launched = await launchTracked();
      warmWindowSamplesMs.push(roundTo(launched.readyMs, 2));
      if (run < warmRuns - 1) {
        await delay(1_000);
        await stopPid(launched.pid);
        reapProfileWebviews(workspace.webviewDir);
      } else {
        liveRun = { ...launched, startedAt: Date.now() };
      }
    }

    const settleDeadline =
      liveRun.startedAt + Math.max(settleMs + 10_000, 25_000);
    for (let quiet = 0; Date.now() < settleDeadline;) {
      const tree = requireTree(liveRun.pid, "startup settle");
      quiet =
        tree.excluded.length === 0 && Date.now() - liveRun.startedAt >= settleMs
          ? quiet + 1
          : 0;
      if (quiet >= 3) break;
      await delay(1_000);
    }

    const activeLargeChatRssSamplesMb = [];
    for (let i = 0; i < activeSamples; i += 1) {
      activeLargeChatRssSamplesMb.push(
        summarizeProcessTree(requireTree(liveRun.pid, "active sampling"))
          .totalAppPrivateMb,
      );
      if (i < activeSamples - 1) await delay(1_000);
    }

    await delay(4_000);
    const beforeAt = performance.now();
    const beforeTree = requireTree(liveRun.pid, "idle start");
    const backgroundHostRssSamplesMb = [];
    const idleWorkbenchRssSamplesMb = [];
    const stepMs = Math.max(500, Math.floor(idleMs / idleSamples));
    let lastTree = beforeTree;
    let lastAt = beforeAt;
    let lastSummary = summarizeProcessTree(beforeTree);
    for (let i = 0; i < idleSamples; i += 1) {
      await delay(stepMs);
      lastAt = performance.now();
      lastTree = requireTree(liveRun.pid, "idle window");
      lastSummary = summarizeProcessTree(lastTree);
      backgroundHostRssSamplesMb.push(lastSummary.hostPrivateMb);
      idleWorkbenchRssSamplesMb.push(lastSummary.totalAppPrivateMb);
    }

    const idleCpuPercent = computeSingleCoreCpuPercent(
      beforeTree,
      lastTree,
      lastAt - beforeAt,
    );
    return buildMetricsReport({
      binaryPath: resolvedBinary,
      platform: "windowsWebView2",
      warmWindowSamplesMs,
      backgroundHostRssSamplesMb,
      idleWorkbenchRssSamplesMb,
      activeLargeChatRssSamplesMb,
      idleCpuSamplesPercent: [idleCpuPercent],
      diagnostics: {
        coldLaunchMs: roundTo(cold.readyMs, 2),
        coldHwndMs: roundTo(cold.hwndMs, 2),
        warmRunCount: warmRuns,
        settleMs,
        idleWindowMeasuredMs: roundTo(lastAt - beforeAt, 1),
        settledHostWorkingSetMb: lastSummary.hostWorkingSetMb,
        settledWebviewPrivateMb: lastSummary.webviewPrivateMb,
        settledWebviewWorkingSetMb: lastSummary.webviewWorkingSetMb,
        settledWebviewProcessCount: lastSummary.webviewProcessCount,
        excludedProcessCount: lastSummary.excludedProcessCount,
        excludedPrivateMb: lastSummary.excludedPrivateMb,
        activePeakAppPrivateMb: Math.max(...activeLargeChatRssSamplesMb),
      },
    });
  } finally {
    for (const pid of [...activePids]) await stopPid(pid);
    reapProfileWebviews(workspace.webviewDir);
    rmSync(workspace.root, { recursive: true, force: true });
  }
}

async function runCli() {
  const options = parseCliArgs(process.argv.slice(2));
  const report = await collectAppMetrics(options);
  mkdirSync(dirname(options.outPath), { recursive: true });
  writeFileSync(
    options.outPath,
    `${JSON.stringify(report, null, 2)}\n`,
    "utf8",
  );
  console.log(
    `[collect-app-metrics] wrote ${options.outPath} hostP95=${report.backgroundHostRssP95Mb}MB idleP95=${report.idleWorkbenchRssP95Mb}MB activeP95=${report.activeLargeChatRssP95Mb}MB idleCpu=${report.idleCpuSingleCorePercent}% warmP50=${report.warmWindowP50Ms}ms warmP95=${report.warmWindowP95Ms}ms`,
  );
  if (options.enforce) {
    const smokeArgs = [
      resolve(repoRoot, "scripts", "app-smoke.mjs"),
      `--metrics=${options.outPath}`,
      "--metrics-only",
      ...(options.budgetsPath ? [`--budgets=${options.budgetsPath}`] : []),
    ];
    const smoke = spawnSync(process.execPath, smokeArgs, {
      cwd: repoRoot,
      stdio: "inherit",
    });
    process.exit(smoke.status ?? 1);
  }
}

function isMainModule() {
  if (!process.argv[1]) return false;
  const invoked = resolve(process.argv[1]);
  const current = fileURLToPath(import.meta.url);
  return process.platform === "win32"
    ? invoked.toLowerCase() === current.toLowerCase()
    : invoked === current;
}

if (isMainModule()) {
  runCli().catch((error) => {
    console.error(
      `[collect-app-metrics] FATAL ${error instanceof Error ? error.message : String(error)}`,
    );
    process.exit(1);
  });
}
