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
import {
  parseLaunchTraceLine,
  populateGitProject,
  seedActiveWorkbenchDatabase,
} from "./lib/metrics-workload.mjs";

export { parseLaunchTraceLine, seedActiveWorkbenchDatabase };

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const BYTES_PER_MB = 1024 * 1024;
const TICKS_PER_SECOND = 10_000_000;
const READY_TIMEOUT_MS = 30_000;
const MIN_PAINTED_COLORS = 6;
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
  const allowPlatformOverride = readFlag("allow-platform-override");
  return {
    binaryPath: binaryArg ? resolve(cwd, binaryArg) : undefined,
    outPath: resolve(cwd, readFlag("out") ?? "work/perf/app-metrics.json"),
    budgetsPath: budgetsArg ? resolve(cwd, budgetsArg) : undefined,
    allowPlatformOverride,
    warmRuns: intFlag("warm-runs", 3, 1, 10),
    settleMs: intFlag("settle-ms", 15_000, 1_000, 60_000),
    idleMs: intFlag("idle-ms", 10_000, 2_000, 60_000),
    activeSamples: intFlag("active-samples", 4, 1, 20),
    activeTurns: intFlag("active-turns", 40, 10, 200),
    idleSamples: intFlag("idle-samples", 5, 2, 20),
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

export function prepareDisposableWorkspace(
  baseDir = tmpdir(),
  { initGit = true } = {},
) {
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
  if (initGit) {
    populateGitProject(projectDir);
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

/**
 * Computes sequential single-core CPU% windows across a series of
 * `{ tree, atMs }` snapshots so idle CPU p95 is always over multiple windows.
 */
export function computeSequentialCpuSamples(snapshots) {
  if (!Array.isArray(snapshots) || snapshots.length < 3) {
    throw new Error(
      "computeSequentialCpuSamples requires at least 3 snapshots (>= 2 windows)",
    );
  }
  const samples = [];
  for (let i = 1; i < snapshots.length; i += 1) {
    const prev = snapshots[i - 1];
    const curr = snapshots[i];
    samples.push(
      computeSingleCoreCpuPercent(prev.tree, curr.tree, curr.atMs - prev.atMs),
    );
  }
  return samples;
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
  if (
    !Array.isArray(idleCpuSamplesPercent) ||
    idleCpuSamplesPercent.length < 2
  ) {
    throw new Error(
      "idleCpuSamplesPercent must contain at least 2 sequential window samples",
    );
  }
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
  const fullScript = `$ProgressPreference='SilentlyContinue'\n${script}`;
  const encoded = Buffer.from(fullScript, "utf16le").toString("base64");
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

const WIN_PAINT_CSHARP = `
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class SageWinPaint {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
  private const uint KEYEVENTF_KEYUP = 0x0002;
  private const byte VK_CONTROL = 0x11;
  private const byte VK_SHIFT = 0x10;
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }

  public static void SendCtrlShift(byte vk) {
    keybd_event(VK_CONTROL, 0, 0, UIntPtr.Zero);
    keybd_event(VK_SHIFT, 0, 0, UIntPtr.Zero);
    keybd_event(vk, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(40);
    keybd_event(vk, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
    keybd_event(VK_SHIFT, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
    keybd_event(VK_CONTROL, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
  }

  public static IntPtr FindMainVisibleWindow(uint targetPid) {
    IntPtr best = IntPtr.Zero;
    long bestArea = 0;
    EnumWindows((hwnd, _) => {
      uint pid;
      GetWindowThreadProcessId(hwnd, out pid);
      if (pid == targetPid && IsWindowVisible(hwnd)) {
        RECT r;
        if (GetClientRect(hwnd, out r)) {
          int w = r.R - r.L, h = r.B - r.T;
          long area = (long)w * h;
          if (area > bestArea && w >= 200 && h >= 200) {
            bestArea = area;
            best = hwnd;
          }
        }
      }
      return true;
    }, IntPtr.Zero);
    return best;
  }

  public static bool HasRenderWidget(IntPtr hwnd) {
    bool found = false;
    EnumChildWindows(hwnd, (child, _) => {
      var sb = new StringBuilder(128);
      GetClassName(child, sb, sb.Capacity);
      if (sb.ToString() == "Chrome_RenderWidgetHostHWND" && IsWindowVisible(child)) {
        found = true;
        return false;
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }

  public static int CountDistinctSampleColors(IntPtr hwnd) {
    RECT r;
    if (!GetClientRect(hwnd, out r)) return 0;
    int w = r.R - r.L, h = r.B - r.T;
    if (w < 64 || h < 64) return 0;
    using (var bmp = new System.Drawing.Bitmap(w, h)) {
      using (var g = System.Drawing.Graphics.FromImage(bmp)) {
        IntPtr hdc = g.GetHdc();
        try { PrintWindow(hwnd, hdc, 2); } finally { g.ReleaseHdc(hdc); }
      }
      var colors = new HashSet<int>();
      int stepX = Math.Max(1, w / 24);
      int stepY = Math.Max(1, h / 24);
      for (int y = stepY; y < h - stepY; y += stepY) {
        for (int x = stepX; x < w - stepX; x += stepX) {
          colors.Add(bmp.GetPixel(x, y).ToArgb());
        }
      }
      return colors.Count;
    }
  }
}
`;

function launchAndAwaitFirstPaint(
  binaryPath,
  env,
  timeoutMs = READY_TIMEOUT_MS,
) {
  const script = [
    "$ErrorActionPreference='Stop'",
    "Add-Type -AssemblyName System.Drawing",
    `Add-Type -TypeDefinition @'\n${WIN_PAINT_CSHARP}\n'@ -ReferencedAssemblies System.Drawing`,
    "$psi = New-Object System.Diagnostics.ProcessStartInfo",
    "$psi.FileName = $env:SAGE_METRICS_BINARY",
    "$psi.UseShellExecute = $false",
    "$psi.RedirectStandardOutput = $true",
    "$psi.RedirectStandardError = $true",
    "$traceLine = $null",
    "$sw = [System.Diagnostics.Stopwatch]::StartNew()",
    "$p = [System.Diagnostics.Process]::Start($psi)",
    "Write-Output ('PID=' + $p.Id); [Console]::Out.Flush()",
    "$outTask = $p.StandardOutput.ReadLineAsync()",
    "$errTask = $p.StandardError.ReadLineAsync()",
    "$hwndMs = $null; $rwMs = $null; $paintMs = $null; $colors = 0",
    `while ($sw.ElapsedMilliseconds -lt ${timeoutMs}) {`,
    "  if ($outTask.IsCompleted) { $l = $outTask.Result; if ($null -ne $l) { if ($l.Contains('launch_trace')) { $traceLine = $l }; $outTask = $p.StandardOutput.ReadLineAsync() } }",
    "  if ($errTask.IsCompleted) { $l = $errTask.Result; if ($null -ne $l) { if ($l.Contains('launch_trace')) { $traceLine = $l }; $errTask = $p.StandardError.ReadLineAsync() } }",
    "  $p.Refresh()",
    "  if ($p.HasExited) { throw ('sage.exe exited ' + $p.ExitCode) }",
    "  $h = [SageWinPaint]::FindMainVisibleWindow([uint32]$p.Id)",
    "  if ($h -ne [IntPtr]::Zero) {",
    "    if ($null -eq $hwndMs) { $hwndMs = $sw.ElapsedMilliseconds }",
    "    if ($null -eq $rwMs -and [SageWinPaint]::HasRenderWidget($h)) { $rwMs = $sw.ElapsedMilliseconds }",
    "    if ($null -ne $rwMs -and $null -eq $paintMs) {",
    `      $c = [SageWinPaint]::CountDistinctSampleColors($h); if ($c -ge ${MIN_PAINTED_COLORS}) { $colors = $c; $paintMs = $sw.ElapsedMilliseconds }`,
    "    }",
    "  }",
    "  if ($null -ne $traceLine -or $null -ne $paintMs) { break }",
    "  Start-Sleep -Milliseconds 15",
    "}",
    "if ($null -eq $traceLine -and $null -eq $paintMs) { throw 'Timed out waiting for Sage first paint' }",
    "Write-Output ('RESULT=' + (ConvertTo-Json -Compress ([pscustomobject]@{pid=$p.Id;hwndMs=$hwndMs;renderWidgetMs=$rwMs;windowPaintMs=$paintMs;paintedColorCount=$colors;traceLine=$traceLine})))",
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
      () => finish(false, `launch probe exceeded ${timeoutMs + 15_000}ms`),
      timeoutMs + 15_000,
    );
    const handleLine = (line) => {
      if (line.startsWith("PID=")) {
        launchedPid = Number(line.slice(4));
      } else if (line.startsWith("RESULT=")) {
        const raw = JSON.parse(line.slice(7));
        const parsedTrace = parseLaunchTraceLine(raw.traceLine);
        const firstPaintMs = parsedTrace?.firstPaintMs ?? raw.windowPaintMs;
        const firstPaintSource =
          parsedTrace?.firstPaintMs != null
            ? "launch_trace"
            : "window_first_paint";
        finish(true, {
          pid: raw.pid,
          hwndMs: raw.hwndMs,
          renderWidgetMs: raw.renderWidgetMs,
          windowPaintMs: raw.windowPaintMs,
          paintedColorCount: raw.paintedColorCount,
          launchTrace: parsedTrace,
          firstPaintMs,
          firstPaintSource,
        });
      }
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

function driveActiveWorkbenchStates(pid) {
  const script = [
    "$ErrorActionPreference='Stop'",
    "Add-Type -AssemblyName System.Drawing",
    `Add-Type -TypeDefinition @'\n${WIN_PAINT_CSHARP}\n'@ -ReferencedAssemblies System.Drawing`,
    `$h = [SageWinPaint]::FindMainVisibleWindow([uint32]${pid})`,
    "if ($h -eq [IntPtr]::Zero) { throw 'active workbench window not found' }",
    "[void][SageWinPaint]::SetForegroundWindow($h)",
    "Start-Sleep -Milliseconds 500",
    // Agent Changes (Ctrl+Shift+G — diff review over modified Git workspace)
    "[SageWinPaint]::SendCtrlShift(0x47)",
    "Start-Sleep -Milliseconds 1200",
    // Switch to Editor mode (Ctrl+Shift+E — mounts seeded File & Diff tabs + Editor shell)
    "[SageWinPaint]::SendCtrlShift(0x45)",
    "Start-Sleep -Milliseconds 1500",
    // Open Editor Search across repository (Ctrl+Shift+F)
    "[SageWinPaint]::SendCtrlShift(0x46)",
    "Start-Sleep -Milliseconds 1000",
    // Return to Agent mode with the seeded large Chat active (Ctrl+Shift+E)
    "[SageWinPaint]::SendCtrlShift(0x45)",
    "Start-Sleep -Milliseconds 1500",
    "Write-Output 'DRIVEN=ok'",
  ].join("\n");
  runPowerShell(script, process.env, 30_000);
  return [
    "seeded-large-chat",
    "agent-changes",
    "editor-file-diff",
    "editor-search",
    "agent-large-chat-return",
  ];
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
  activeTurns = 40,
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
    await delay(500);
  };
  const launchTracked = async () => {
    try {
      const launched = await launchAndAwaitFirstPaint(resolvedBinary, env);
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
  const waitUntilSettled = async (pid, startedAt, phase) => {
    const deadline = startedAt + Math.max(settleMs + 10_000, 25_000);
    for (let quiet = 0; Date.now() < deadline;) {
      const tree = requireTree(pid, phase);
      quiet =
        tree.excluded.length === 0 && Date.now() - startedAt >= settleMs
          ? quiet + 1
          : 0;
      if (quiet >= 3) break;
      await delay(1_000);
    }
  };

  try {
    // 1. Cold launch warms WebView2 cache and initializes durable/sage.db schema.
    const cold = await launchTracked();
    await delay(2_500);
    await stopPid(cold.pid);
    reapProfileWebviews(workspace.webviewDir);

    // 2. Warm launches measure real first paint (launch_trace or painted window).
    const warmWindowSamplesMs = [];
    const warmRunTimings = [];
    let idleRun = null;
    for (let run = 0; run < warmRuns; run += 1) {
      const launched = await launchTracked();
      warmWindowSamplesMs.push(roundTo(launched.firstPaintMs, 2));
      warmRunTimings.push({
        hwndMs: launched.hwndMs,
        renderWidgetMs: launched.renderWidgetMs,
        firstPaintMs: launched.firstPaintMs,
        firstPaintSource: launched.firstPaintSource,
        paintedColorCount: launched.paintedColorCount,
      });
      if (run < warmRuns - 1) {
        await delay(1_000);
        await stopPid(launched.pid);
        reapProfileWebviews(workspace.webviewDir);
      } else {
        idleRun = { ...launched, startedAt: Date.now() };
      }
    }

    // 3. Settled idle phase: collect multi-sample sequential CPU windows + idle RSS.
    await waitUntilSettled(idleRun.pid, idleRun.startedAt, "idle settle");
    await delay(2_000);

    const idleSnapshots = [
      {
        atMs: performance.now(),
        tree: requireTree(idleRun.pid, "idle window start"),
      },
    ];
    const backgroundHostRssSamplesMb = [];
    const idleWorkbenchRssSamplesMb = [];
    const stepMs = Math.max(500, Math.floor(idleMs / idleSamples));
    let lastIdleSummary = summarizeProcessTree(idleSnapshots[0].tree);
    for (let i = 0; i < idleSamples; i += 1) {
      await delay(stepMs);
      const atMs = performance.now();
      const tree = requireTree(idleRun.pid, "idle window");
      idleSnapshots.push({ atMs, tree });
      lastIdleSummary = summarizeProcessTree(tree);
      backgroundHostRssSamplesMb.push(lastIdleSummary.hostPrivateMb);
      idleWorkbenchRssSamplesMb.push(lastIdleSummary.totalAppPrivateMb);
    }
    const idleCpuSamplesPercent = computeSequentialCpuSamples(idleSnapshots);
    const idleMeasuredMs =
      idleSnapshots[idleSnapshots.length - 1].atMs - idleSnapshots[0].atMs;

    await stopPid(idleRun.pid);
    reapProfileWebviews(workspace.webviewDir);

    // 4. Active populated workbench phase: seed large Chat + File + Diff into
    //    durable/sage.db, launch, drive real active UI states, then sample active RSS.
    const dbPath = resolve(workspace.profileDir, "durable", "sage.db");
    const seeded = seedActiveWorkbenchDatabase(dbPath, {
      turnCount: activeTurns,
    });
    const activeLaunch = await launchTracked();
    await waitUntilSettled(
      activeLaunch.pid,
      Date.now(),
      "active workbench settle",
    );
    const drivenStates = driveActiveWorkbenchStates(activeLaunch.pid);

    const activeLargeChatRssSamplesMb = [];
    let lastActiveSummary = null;
    for (let i = 0; i < activeSamples; i += 1) {
      const summary = summarizeProcessTree(
        requireTree(activeLaunch.pid, "active sampling"),
      );
      lastActiveSummary = summary;
      activeLargeChatRssSamplesMb.push(summary.totalAppPrivateMb);
      if (i < activeSamples - 1) await delay(1_000);
    }

    return buildMetricsReport({
      binaryPath: resolvedBinary,
      platform: "windowsWebView2",
      warmWindowSamplesMs,
      backgroundHostRssSamplesMb,
      idleWorkbenchRssSamplesMb,
      activeLargeChatRssSamplesMb,
      idleCpuSamplesPercent,
      diagnostics: {
        coldFirstPaintMs: roundTo(cold.firstPaintMs, 2),
        coldFirstPaintSource: cold.firstPaintSource,
        coldHwndMs: roundTo(cold.hwndMs, 2),
        warmRunCount: warmRuns,
        warmRunTimings,
        settleMs,
        idleCpuWindowCount: idleCpuSamplesPercent.length,
        idleWindowMeasuredMs: roundTo(idleMeasuredMs, 1),
        settledHostWorkingSetMb: lastIdleSummary.hostWorkingSetMb,
        settledWebviewPrivateMb: lastIdleSummary.webviewPrivateMb,
        settledWebviewWorkingSetMb: lastIdleSummary.webviewWorkingSetMb,
        settledWebviewProcessCount: lastIdleSummary.webviewProcessCount,
        excludedProcessCount: lastIdleSummary.excludedProcessCount,
        excludedPrivateMb: lastIdleSummary.excludedPrivateMb,
        activePeakAppPrivateMb: Math.max(...activeLargeChatRssSamplesMb),
        activeWebviewPrivateMb: lastActiveSummary?.webviewPrivateMb ?? 0,
        activeHostPrivateMb: lastActiveSummary?.hostPrivateMb ?? 0,
        activeWorkload: {
          turnCount: seeded.turnCount,
          itemCount: seeded.itemCount,
          totalPayloadBytes: seeded.totalPayloadBytes,
          seededTabs: ["chat", "file", "diff"],
          drivenStates,
        },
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
    `[collect-app-metrics] wrote ${options.outPath} hostP95=${report.backgroundHostRssP95Mb}MB idleP95=${report.idleWorkbenchRssP95Mb}MB activeP95=${report.activeLargeChatRssP95Mb}MB idleCpuP95=${report.idleCpuSingleCorePercent}% (${report.idleCpuSamplesPercent.length} windows) warmP50=${report.warmWindowP50Ms}ms warmP95=${report.warmWindowP95Ms}ms`,
  );
  if (options.enforce) {
    const smokeArgs = [
      resolve(repoRoot, "scripts", "app-smoke.mjs"),
      `--metrics=${options.outPath}`,
      "--metrics-only",
      ...(options.budgetsPath ? [`--budgets=${options.budgetsPath}`] : []),
      ...(options.allowPlatformOverride
        ? [`--allow-platform-override=${options.allowPlatformOverride}`]
        : []),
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
