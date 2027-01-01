import { execFileSync, spawn } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { changedFiles } from "./touched-crates.mjs";

const BASELINE_FILE = "scripts/rust-module-cycles-baseline.json";
export const DEFAULT_SCAN_JOBS = 2;
export const MAX_SCAN_JOBS = 8;
export const MAX_SUBPROCESS_STDOUT_BYTES = 64 * 1024 * 1024;
export const MAX_SUBPROCESS_STDERR_BYTES = 1 * 1024 * 1024;

const LIB_TARGET_KINDS = new Set([
  "lib",
  "rlib",
  "dylib",
  "cdylib",
  "staticlib",
  "proc-macro",
]);

// cfg(windows) and cfg(unix) modules differ, so the scan analyzes every
// shipped target and unions the two-way pairs per crate. The baseline then
// matches on every host and covers modules that only one platform compiles.
// cargo-modules resolves cfgs from rustc target metadata; no target std
// install is needed.
export const CYCLE_SCAN_TARGETS = Object.freeze([
  "x86_64-unknown-linux-gnu",
  "x86_64-pc-windows-msvc",
]);

export function cargoModulesArgsForCrate(crateName, target) {
  if (typeof target !== "string" || target.length === 0) {
    throw new Error(`rust-module-cycles: missing --target for ${crateName}`);
  }
  return [
    "modules",
    "dependencies",
    "-p",
    crateName,
    "--lib",
    "--no-externs",
    "--no-fns",
    "--no-sysroot",
    "--no-traits",
    "--no-types",
    "--target",
    target,
  ];
}

const NODE_DECLARATION = /^\s*"([^"]+)"\s*\[label="([^"|]*)\|/u;
const EDGE_DECLARATION = /^\s*"([^"]+)"\s*->\s*"([^"]+)"/u;

function isModuleLabel(label) {
  return /\b(?:mod|crate)$/u.test(label.trim());
}

function parseDot(dotSource) {
  const modules = new Set();
  const edges = [];
  for (const line of dotSource.split(/\r?\n/u)) {
    const edge = EDGE_DECLARATION.exec(line);
    if (edge) {
      edges.push([edge[1], edge[2]]);
      continue;
    }
    const node = NODE_DECLARATION.exec(line);
    if (node && isModuleLabel(node[2])) modules.add(node[1]);
  }
  return { modules, edges };
}

// Maps an edge endpoint to its owning module. When the DOT declares module
// nodes, item leaves (consts, statics, macros, ...) collapse to the longest
// declared module prefix; otherwise endpoints are already module paths.
function toModulePath(nodePath, modules) {
  if (modules.size === 0 || modules.has(nodePath)) return nodePath;
  const segments = nodePath.split("::");
  while (segments.length > 1) {
    segments.pop();
    const candidate = segments.join("::");
    if (modules.has(candidate)) return candidate;
  }
  return nodePath;
}

function isAncestorOrDescendant(a, b) {
  return a.startsWith(`${b}::`) || b.startsWith(`${a}::`);
}

export function findTwoWayModuleCycles(dotSource) {
  const { modules, edges } = parseDot(dotSource);
  const directed = new Set();
  for (const [rawFrom, rawTo] of edges) {
    const from = toModulePath(rawFrom, modules);
    const to = toModulePath(rawTo, modules);
    if (from === to || isAncestorOrDescendant(from, to)) continue;
    directed.add(`${from}\0${to}`);
  }
  const pairs = new Set();
  for (const key of directed) {
    const [from, to] = key.split("\0");
    if (!directed.has(`${to}\0${from}`)) continue;
    const [first, second] = from < to ? [from, to] : [to, from];
    pairs.add(`${first} <-> ${second}`);
  }
  return [...pairs].sort();
}

// Unions the per-target pair lists for one crate into one canonical list.
export function unionTargetPairs(pairsByTarget) {
  const union = new Set();
  for (const pairs of Object.values(pairsByTarget)) {
    for (const pair of pairs) union.add(pair);
  }
  return [...union].sort();
}

// Scans every crate on every target; `dotFor(crateName, target)` returns the
// cargo-modules DOT source. Any failing target run throws (fail closed).
export function collectWorkspaceCycles(
  crateNames,
  dotFor,
  targets = CYCLE_SCAN_TARGETS,
) {
  if (targets.length === 0) {
    throw new Error("rust-module-cycles: no scan targets configured");
  }
  const currentByCrate = {};
  for (const crateName of crateNames) {
    const pairsByTarget = {};
    for (const target of targets) {
      pairsByTarget[target] = findTwoWayModuleCycles(dotFor(crateName, target));
    }
    currentByCrate[crateName] = unionTargetPairs(pairsByTarget);
  }
  return currentByCrate;
}

export function parseScanJobs(argv, env = process.env) {
  let raw;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg.startsWith("--jobs=")) {
      raw = arg.slice("--jobs=".length).trim();
      break;
    }
    if (arg === "--jobs") {
      const next = argv[i + 1]?.trim();
      if (!next || next.startsWith("--")) {
        throw new Error(
          `--jobs must be an integer between 1 and ${MAX_SCAN_JOBS}`,
        );
      }
      raw = next;
      break;
    }
  }
  if (raw === undefined) {
    const fromEnv = env.SAGE_CYCLES_JOBS?.trim();
    if (!fromEnv) return DEFAULT_SCAN_JOBS;
    raw = fromEnv;
  }
  if (!/^[1-9]\d*$/u.test(raw)) {
    throw new Error(`--jobs must be an integer between 1 and ${MAX_SCAN_JOBS}`);
  }
  const jobs = Number(raw);
  if (!Number.isInteger(jobs) || jobs < 1 || jobs > MAX_SCAN_JOBS) {
    throw new Error(`--jobs must be an integer between 1 and ${MAX_SCAN_JOBS}`);
  }
  return jobs;
}

// Scans every crate on every target with a bounded worker pool. Output is
// deterministically keyed by sorted crate name and canonical pair order, and
// any failing worker aborts remaining scans and rejects (fail closed).
export async function collectWorkspaceCyclesAsync(
  crateNames,
  dotForAsync,
  { targets = CYCLE_SCAN_TARGETS, jobs = DEFAULT_SCAN_JOBS } = {},
) {
  if (targets.length === 0) {
    throw new Error("rust-module-cycles: no scan targets configured");
  }
  if (!Number.isInteger(jobs) || jobs < 1 || jobs > MAX_SCAN_JOBS) {
    throw new Error(`--jobs must be an integer between 1 and ${MAX_SCAN_JOBS}`);
  }
  const sortedCrates = [...new Set(crateNames)].sort();
  const tasks = [];
  for (const target of targets) {
    for (const crateName of sortedCrates) {
      tasks.push({ crateName, target });
    }
  }
  const resultsByCrate = new Map(
    sortedCrates.map((crateName) => [crateName, {}]),
  );
  if (tasks.length === 0) return {};

  const controller = new AbortController();
  let nextIndex = 0;
  let firstError = null;
  const workerCount = Math.min(jobs, tasks.length);

  async function worker() {
    while (!firstError) {
      const index = nextIndex;
      if (index >= tasks.length) return;
      nextIndex += 1;
      const { crateName, target } = tasks[index];
      try {
        const dot = await dotForAsync(crateName, target, {
          signal: controller.signal,
        });
        if (firstError) return;
        resultsByCrate.get(crateName)[target] = findTwoWayModuleCycles(dot);
      } catch (error) {
        if (!firstError) {
          firstError = error;
          controller.abort();
        }
        return;
      }
    }
  }

  await Promise.all(Array.from({ length: workerCount }, () => worker()));
  if (firstError) throw firstError;

  const currentByCrate = {};
  for (const crateName of sortedCrates) {
    currentByCrate[crateName] = unionTargetPairs(resultsByCrate.get(crateName));
  }
  return currentByCrate;
}

export function compareCycleBaseline(currentPairs, baselinePairs) {
  const baselineSet = new Set(baselinePairs);
  const currentSet = new Set(currentPairs);
  const added = currentPairs.filter((pair) => !baselineSet.has(pair));
  const resolved = baselinePairs.filter((pair) => !currentSet.has(pair));
  return { added, resolved };
}

const FULL_SCAN_FILES = new Set([
  "Cargo.toml",
  "Cargo.lock",
  "rust-toolchain.toml",
  "scripts/rust-module-cycles.mjs",
  BASELINE_FILE,
]);

function normalizeRelative(filePath) {
  return filePath.replaceAll("\\", "/").replace(/^\.\//u, "").replace(/\/+$/u, "");
}

function isFullScanTrigger(relativePath) {
  return FULL_SCAN_FILES.has(relativePath) || /(?:^|\/)Cargo\.toml$/u.test(relativePath);
}

export function parseChangedSince(argv, env = process.env) {
  const requireTool = argv.includes("--require-tool");
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg.startsWith("--changed-since=")) {
      const value = arg.slice("--changed-since=".length).trim();
      if (!value) throw new Error("--changed-since requires a git ref");
      return value;
    }
    if (arg === "--changed-since") {
      const next = argv[i + 1]?.trim();
      if (!next || next.startsWith("--")) {
        throw new Error("--changed-since requires a git ref");
      }
      return next;
    }
  }
  if (requireTool) return undefined;
  const fromEnv = env.SAGE_CYCLES_CHANGED_BASE?.trim();
  return fromEnv ? fromEnv : undefined;
}

export function discoverWorkspaceLibCratesWithPaths(metadata, rootDir) {
  const memberIds = new Set(metadata.workspace_members ?? []);
  return (metadata.packages ?? [])
    .filter(
      (pkg) =>
        memberIds.has(pkg.id) &&
        (pkg.targets ?? []).some((target) =>
          (target.kind ?? []).some((kind) => LIB_TARGET_KINDS.has(kind)),
        ),
    )
    .map((pkg) => ({
      name: pkg.name,
      dir: pkg.manifest_path
        ? normalizeRelative(path.relative(rootDir, path.dirname(pkg.manifest_path)))
        : "",
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function discoverWorkspaceLibCrates(metadata) {
  return discoverWorkspaceLibCratesWithPaths(metadata, ".").map((entry) => entry.name);
}

export function selectChangedLibCrates(changedFiles, libCrateEntries) {
  const normalized = changedFiles
    .map((file) => normalizeRelative(file.trim()))
    .filter(Boolean);
  for (const file of normalized) {
    if (isFullScanTrigger(file)) {
      return {
        mode: "full",
        reason: `${file} changed`,
        crates: libCrateEntries.map((entry) => entry.name),
      };
    }
  }
  const selected = new Set();
  for (const file of normalized) {
    if (!file.endsWith(".rs")) continue;
    for (const entry of libCrateEntries) {
      if (!entry.dir || !file.startsWith(`${entry.dir}/`)) continue;
      const inner = file.slice(entry.dir.length + 1);
      if (
        inner.startsWith("tests/") ||
        inner.startsWith("benches/") ||
        inner.startsWith("examples/")
      ) {
        continue;
      }
      selected.add(entry.name);
    }
  }
  return {
    mode: "changed",
    reason: null,
    crates: [...selected].sort(),
  };
}

export function buildWorkspaceBaseline(currentByCrate) {
  const crates = {};
  let total = 0;
  for (const crateName of Object.keys(currentByCrate).sort()) {
    const pairs = [...new Set(currentByCrate[crateName])].sort();
    crates[crateName] = { count: pairs.length, pairs };
    total += pairs.length;
  }
  return { total, crates };
}

export function compareWorkspaceCycles(
  currentByCrate,
  baseline,
  { partial = false } = {},
) {
  if (
    !baseline ||
    typeof baseline.crates !== "object" ||
    baseline.crates === null
  ) {
    throw new Error(`${BASELINE_FILE} is missing a "crates" object`);
  }
  const crateNames = partial
    ? Object.keys(currentByCrate).sort()
    : [
        ...new Set([
          ...Object.keys(currentByCrate),
          ...Object.keys(baseline.crates),
        ]),
      ].sort();

  const crateResults = {};
  let totalCurrent = 0;
  let sumBaselineCounts = 0;
  let totalAdded = 0;
  let totalResolved = 0;
  let failed = false;

  for (const crateName of crateNames) {
    const currentPairs = currentByCrate[crateName] ?? [];
    const baselineEntry = baseline.crates[crateName];
    const baselinePairs = baselineEntry?.pairs ?? [];
    if (!Array.isArray(baselinePairs)) {
      throw new Error(
        `${BASELINE_FILE} entry for "${crateName}" is missing a "pairs" array`,
      );
    }
    const baselineCount =
      typeof baselineEntry?.count === "number"
        ? baselineEntry.count
        : baselinePairs.length;
    const { added, resolved } = compareCycleBaseline(
      currentPairs,
      baselinePairs,
    );
    const exceeded = currentPairs.length > baselineCount;
    // A resolved pair (or a count above the current one) is a stale entry
    // that would let the cycle return unnoticed: it fails until tightened.
    const stale = resolved.length > 0 || currentPairs.length < baselineCount;
    if (added.length > 0 || exceeded || stale) failed = true;
    totalCurrent += currentPairs.length;
    sumBaselineCounts += baselineCount;
    totalAdded += added.length;
    totalResolved += resolved.length;
    crateResults[crateName] = {
      currentCount: currentPairs.length,
      baselineCount,
      added,
      resolved,
      exceeded,
      stale,
    };
  }

  const totalBaseline = partial
    ? sumBaselineCounts
    : typeof baseline.total === "number"
      ? baseline.total
      : sumBaselineCounts;
  const totalExceeded = !partial && totalCurrent > totalBaseline;
  const totalStale = !partial && totalCurrent < totalBaseline;
  if (totalExceeded || totalStale) failed = true;

  return {
    failed,
    partial,
    totalCurrent,
    totalBaseline,
    totalExceeded,
    totalStale,
    totalAdded,
    totalResolved,
    crateResults,
  };
}

function cargoModulesInstalled(rootDir) {
  try {
    execFileSync("cargo", ["modules", "--version"], {
      cwd: rootDir,
      stdio: ["ignore", "ignore", "ignore"],
    });
    return true;
  } catch {
    return false;
  }
}

function readWorkspaceMetadata(rootDir) {
  const stdout = execFileSync(
    "cargo",
    ["metadata", "--no-deps", "--format-version", "1"],
    {
      cwd: rootDir,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  return JSON.parse(stdout);
}

export function runCargoModulesAsync(
  rootDir,
  crateName,
  target,
  {
    signal,
    maxStdoutBytes = MAX_SUBPROCESS_STDOUT_BYTES,
    maxStderrBytes = MAX_SUBPROCESS_STDERR_BYTES,
  } = {},
) {
  return new Promise((resolve, reject) => {
    const child = spawn("cargo", cargoModulesArgsForCrate(crateName, target), {
      cwd: rootDir,
      stdio: ["ignore", "pipe", "pipe"],
      signal,
    });
    const stdoutChunks = [];
    const stderrChunks = [];
    let stdoutBytes = 0;
    let stderrBytes = 0;
    let settled = false;
    const fail = (error) => {
      if (settled) return;
      settled = true;
      child.kill();
      reject(error);
    };

    child.stdout.on("data", (chunk) => {
      stdoutBytes += chunk.length;
      if (stdoutBytes > maxStdoutBytes) {
        fail(
          new Error(
            `rust-module-cycles: ${crateName} (${target}) stdout exceeded ${maxStdoutBytes} bytes`,
          ),
        );
        return;
      }
      stdoutChunks.push(chunk);
    });

    child.stderr.on("data", (chunk) => {
      if (stderrBytes >= maxStderrBytes) return;
      const keep = chunk.subarray(0, maxStderrBytes - stderrBytes);
      stderrBytes += keep.length;
      stderrChunks.push(keep);
    });

    child.on("error", (error) => {
      if (settled) return;
      settled = true;
      reject(error);
    });

    child.on("close", (code, exitSignal) => {
      if (settled) return;
      settled = true;
      if (code !== 0) {
        const detail = Buffer.concat(stderrChunks).toString("utf8").trim();
        reject(
          new Error(
            `rust-module-cycles: cargo modules failed for ${crateName} (${target}, exit ${code ?? exitSignal})${detail ? `\n${detail}` : ""}`,
          ),
        );
        return;
      }
      resolve(Buffer.concat(stdoutChunks).toString("utf8"));
    });
  });
}

async function readBaseline(rootDir) {
  const raw = await readFile(path.join(rootDir, BASELINE_FILE), "utf8");
  const baseline = JSON.parse(raw);
  if (
    !baseline ||
    typeof baseline.crates !== "object" ||
    baseline.crates === null ||
    Array.isArray(baseline.crates)
  ) {
    throw new Error(`${BASELINE_FILE} is missing a "crates" object`);
  }
  return baseline;
}

async function main(argv) {
  const rootDir = process.cwd();
  const args = new Set(argv);
  let changedSince;
  let jobs;
  try {
    changedSince = parseChangedSince(argv);
    jobs = parseScanJobs(argv);
  } catch (error) {
    console.error(`rust-module-cycles: ${error.message}`);
    return 1;
  }
  if (
    args.has("--require-tool") &&
    !changedSince &&
    process.env.SAGE_CYCLES_CHANGED_BASE?.trim()
  ) {
    console.log(
      "rust-module-cycles: ignoring SAGE_CYCLES_CHANGED_BASE because --require-tool enforces a full scan",
    );
  }
  if (changedSince && args.has("--update")) {
    console.error(
      "rust-module-cycles: --changed-since cannot be combined with --update.",
    );
    return 1;
  }
  // Node-only CI lanes (the frontend job's `check:policy`) delegate this
  // check to the Rust lint lane, which installs cargo-modules and runs it
  // with --require-tool.
  if (
    process.env.SAGE_RUST_CYCLES_ENFORCED_ELSEWHERE === "1" &&
    !args.has("--require-tool") &&
    !args.has("--update")
  ) {
    console.log(
      "rust-module-cycles: skipped (enforced by the Rust lint lane with --require-tool)",
    );
    return 0;
  }
  const requireTool =
    args.has("--require-tool") ||
    args.has("--update") ||
    process.env.CI === "true";

  if (!cargoModulesInstalled(rootDir)) {
    if (requireTool) {
      console.error(
        "rust-module-cycles: cargo-modules is required but not installed. Install with: cargo install cargo-modules --locked",
      );
      return 1;
    }
    console.log(
      "rust-module-cycles: skipped (cargo-modules not installed; CI enforces this check). Install with: cargo install cargo-modules --locked",
    );
    return 0;
  }

  const metadata = readWorkspaceMetadata(rootDir);
  const libCrateEntries = discoverWorkspaceLibCratesWithPaths(metadata, rootDir);
  let scanCrates = libCrateEntries.map((entry) => entry.name);
  let partial = false;

  if (changedSince) {
    let diffFiles = null;
    try {
      diffFiles = changedFiles(rootDir, changedSince);
    } catch {
      console.log(
        `rust-module-cycles: --changed-since ${changedSince} failed to diff; falling back to full scan`,
      );
    }
    if (diffFiles !== null) {
      const selection = selectChangedLibCrates(diffFiles, libCrateEntries);
      if (selection.mode === "full") {
        console.log(
          `rust-module-cycles: --changed-since ${changedSince} fell back to full scan (${selection.reason})`,
        );
      } else {
        scanCrates = selection.crates;
        partial = true;
        if (scanCrates.length === 0) {
          console.log(
            `rust-module-cycles: passed (0 lib crates changed since ${changedSince})`,
          );
          return 0;
        }
      }
    }
  }

  let currentByCrate;
  try {
    currentByCrate = await collectWorkspaceCyclesAsync(
      scanCrates,
      (crateName, target, options) =>
        runCargoModulesAsync(rootDir, crateName, target, options),
      { jobs },
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    return 1;
  }

  if (args.has("--update")) {
    const baseline = buildWorkspaceBaseline(currentByCrate);
    await writeFile(
      path.join(rootDir, BASELINE_FILE),
      `${JSON.stringify(baseline, null, 2)}\n`,
      "utf8",
    );
    console.log(
      `rust-module-cycles: updated ${BASELINE_FILE} (${baseline.total} two-way pairs across ${scanCrates.length} crates, targets ${CYCLE_SCAN_TARGETS.join(", ")})`,
    );
    return 0;
  }

  const baseline = await readBaseline(rootDir);
  const report = compareWorkspaceCycles(currentByCrate, baseline, { partial });
  if (report.failed) {
    for (const [crateName, result] of Object.entries(report.crateResults)) {
      if (result.added.length > 0) {
        console.error(
          `rust-module-cycles: ${crateName} added ${result.added.length} new two-way module dependency cycle(s):`,
        );
        for (const pair of result.added) {
          console.error(`  + [${crateName}] ${pair}`);
        }
      }
      if (result.exceeded) {
        console.error(
          `rust-module-cycles: ${crateName} cycle count ${result.currentCount} exceeds baseline ${result.baselineCount}.`,
        );
      }
    }
    if (report.totalExceeded) {
      console.error(
        `rust-module-cycles: total cycle count ${report.totalCurrent} exceeds baseline ${report.totalBaseline}.`,
      );
    }
    const regressed =
      report.totalAdded > 0 ||
      report.totalExceeded ||
      Object.values(report.crateResults).some((result) => result.exceeded);
    if (regressed) {
      console.error(
        "rust-module-cycles: break the cycle (move shared items to a lower module) instead of updating the baseline.",
      );
    }
    const anyCrateStale = Object.values(report.crateResults).some(
      (result) => result.stale,
    );
    if (report.totalResolved > 0 || report.totalStale || anyCrateStale) {
      console.error(
        `rust-module-cycles: stale baseline (${report.totalResolved} resolved pair(s), total ${report.totalCurrent} below baseline ${report.totalBaseline}); tighten with: node scripts/rust-module-cycles.mjs --update`,
      );
      for (const [crateName, result] of Object.entries(report.crateResults)) {
        for (const pair of result.resolved) {
          console.error(`  - [${crateName}] ${pair}`);
        }
      }
    }
    return 1;
  }

  const scope = partial
    ? `${scanCrates.length} changed crate(s) since ${changedSince}`
    : `${scanCrates.length} crates`;
  console.log(
    `rust-module-cycles: passed (${report.totalCurrent} two-way pairs across ${scope} on ${CYCLE_SCAN_TARGETS.join(" + ")}, baseline ${report.totalBaseline})`,
  );
  return 0;
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  process.exitCode = await main(process.argv.slice(2));
}
