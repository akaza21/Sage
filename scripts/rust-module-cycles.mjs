import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const BASELINE_FILE = "scripts/rust-module-cycles-baseline.json";

const CARGO_MODULES_ARGS = [
  "modules",
  "dependencies",
  "-p",
  "sage",
  "--lib",
  "--no-externs",
  "--no-fns",
  "--no-sysroot",
  "--no-traits",
  "--no-types",
  // cfg(windows) and cfg(unix) modules differ, so analyze one fixed target
  // everywhere: the baseline then matches on every host, including the Linux
  // CI lane that enforces it. No target std install is needed.
  "--target",
  "x86_64-unknown-linux-gnu",
];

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

export function compareCycleBaseline(currentPairs, baselinePairs) {
  const baselineSet = new Set(baselinePairs);
  const currentSet = new Set(currentPairs);
  const added = currentPairs.filter((pair) => !baselineSet.has(pair));
  const resolved = baselinePairs.filter((pair) => !currentSet.has(pair));
  return { added, resolved };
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

function runCargoModules(rootDir) {
  return execFileSync("cargo", CARGO_MODULES_ARGS, {
    cwd: rootDir,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
}

async function readBaseline(rootDir) {
  const raw = await readFile(path.join(rootDir, BASELINE_FILE), "utf8");
  const baseline = JSON.parse(raw);
  if (!Array.isArray(baseline.pairs)) {
    throw new Error(`${BASELINE_FILE} is missing a "pairs" array`);
  }
  return baseline;
}

async function main(argv) {
  const rootDir = process.cwd();
  const args = new Set(argv);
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

  const pairs = findTwoWayModuleCycles(runCargoModules(rootDir));

  if (args.has("--update")) {
    const baseline = { count: pairs.length, pairs };
    await writeFile(
      path.join(rootDir, BASELINE_FILE),
      `${JSON.stringify(baseline, null, 2)}\n`,
      "utf8",
    );
    console.log(
      `rust-module-cycles: updated ${BASELINE_FILE} (${pairs.length} two-way pairs)`,
    );
    return 0;
  }

  const baseline = await readBaseline(rootDir);
  const baselineCount =
    typeof baseline.count === "number" ? baseline.count : baseline.pairs.length;
  const { added, resolved } = compareCycleBaseline(pairs, baseline.pairs);
  let failed = false;
  if (added.length > 0) {
    failed = true;
    console.error(
      `rust-module-cycles: ${added.length} new two-way module dependency cycle(s):`,
    );
    for (const pair of added) console.error(`  + ${pair}`);
  }
  if (pairs.length > baselineCount) {
    failed = true;
    console.error(
      `rust-module-cycles: cycle count ${pairs.length} exceeds baseline ${baselineCount}.`,
    );
  }
  if (failed) {
    console.error(
      "rust-module-cycles: break the cycle (move shared items to a lower module) instead of updating the baseline.",
    );
    return 1;
  }
  if (resolved.length > 0) {
    console.log(
      `rust-module-cycles: ${resolved.length} baseline cycle(s) resolved; tighten with: node scripts/rust-module-cycles.mjs --update`,
    );
    for (const pair of resolved) console.log(`  - ${pair}`);
  }
  console.log(
    `rust-module-cycles: passed (${pairs.length} two-way pairs, baseline ${baselineCount})`,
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
