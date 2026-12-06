// Compares every ratchet baseline with its copy at a base git ref (the pull
// request base in CI) and fails when any baselined count grew. Each ratchet
// tolerates its baseline, so regenerating a baseline with --update must never
// be how a change admits more debt. A count may grow only with an explicit
// opt-in: SAGE_ALLOW_LOC_INCREASE=1 (the `loc-increase` label) for production
// line counts, SAGE_ALLOW_BASELINE_INCREASE=1 (the `baseline-increase` label)
// for the dead-code, boundary, and module-cycle baselines.
//
//   node scripts/baseline-diff-check.mjs --base <sha>

import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const LOC_OPT_IN = "SAGE_ALLOW_LOC_INCREASE";
const BASELINE_OPT_IN = "SAGE_ALLOW_BASELINE_INCREASE";

function entryCount(json) {
  return Array.isArray(json?.entries) ? json.entries.length : 0;
}

function depcruiseKey(violation) {
  return JSON.stringify([
    violation?.type ?? "",
    violation?.from ?? "",
    violation?.to ?? "",
    violation?.rule?.name ?? "",
    violation?.cycle ?? null,
  ]);
}

function locCounts(json) {
  const areas = json?.areas ?? {};
  const counts = {};
  const hasRustBoth = "rust-app" in areas && "rust-crates" in areas;
  if (hasRustBoth) {
    counts["rust production lines"] =
      (areas["rust-app"]?.production ?? 0) +
      (areas["rust-crates"]?.production ?? 0);
  }
  for (const [area, value] of Object.entries(areas)) {
    if (hasRustBoth && (area === "rust-app" || area === "rust-crates")) {
      continue;
    }
    counts[`${area} production lines`] = value?.production ?? 0;
  }
  counts["total production lines"] = json?.totalProduction ?? 0;
  return counts;
}

// Each baseline maps to named counts (and optional set-based items so 1-for-1
// debt substitution is also caught). A count absent at the base is 0, so a new
// area or crate that arrives with debt counts as an increase.
export const BASELINES = [
  {
    file: "scripts/line-count-baseline.json",
    optIn: LOC_OPT_IN,
    counts: locCounts,
  },
  {
    file: "scripts/knip-baseline.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({ "unused files/exports/types": entryCount(json) }),
    items: (json) => (Array.isArray(json?.entries) ? json.entries : []),
    itemLabel: "unused files/exports/types",
  },
  {
    file: "scripts/knip-prod-baseline.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({
      "production-only unused files/exports/types": entryCount(json),
    }),
    items: (json) => (Array.isArray(json?.entries) ? json.entries : []),
    itemLabel: "production-only unused files/exports/types",
  },
  {
    file: "scripts/rust-module-cycles-baseline.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({
      ...Object.fromEntries(
        Object.entries(json?.crates ?? {}).map(([crate, value]) => [
          `${crate} module cycles`,
          Array.isArray(value?.pairs) ? value.pairs.length : 0,
        ]),
      ),
      "total module cycles": json?.total ?? 0,
    }),
    items: (json) =>
      Object.entries(json?.crates ?? {}).flatMap(([crate, value]) =>
        (Array.isArray(value?.pairs) ? value.pairs : []).map(
          (pair) => `[${crate}] ${pair}`,
        ),
      ),
    itemLabel: "module cycles",
  },
  {
    file: ".dependency-cruiser-known-violations.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({
      "known dependency violations": Array.isArray(json) ? json.length : 0,
    }),
    items: (json) => (Array.isArray(json) ? json.map(depcruiseKey) : []),
    itemLabel: "known dependency violations",
  },
];

// Returns the grown counts (or newly added set entries) of one baseline. A
// baseline new at head (absent at the base) has nothing to grow from.
export function baselineIncreases(spec, baseJson, headJson) {
  if (baseJson === null || headJson === null) return [];
  const base = spec.counts(baseJson);
  const head = spec.counts(headJson);
  const increases = Object.entries(head)
    .filter(([name, count]) => count > (base[name] ?? 0))
    .map(([name, count]) => ({
      file: spec.file,
      name,
      base: base[name] ?? 0,
      head: count,
      optIn: spec.optIn,
    }));
  if (increases.length === 0 && typeof spec.items === "function") {
    const baseSet = new Set(spec.items(baseJson));
    const added = spec.items(headJson).filter((item) => !baseSet.has(item));
    if (added.length > 0) {
      increases.push({
        file: spec.file,
        name: `new ${spec.itemLabel} entries`,
        base: 0,
        head: added.length,
        optIn: spec.optIn,
      });
    }
  }
  return increases;
}

export function evaluateBaselineDiff(pairs, env = process.env) {
  const errors = [];
  const allowed = [];
  for (const { spec, baseJson, headJson } of pairs) {
    for (const increase of baselineIncreases(spec, baseJson, headJson)) {
      const message = `${increase.file}: ${increase.name} grew ${increase.base} -> ${increase.head} (+${increase.head - increase.base})`;
      if (env[increase.optIn] === "1") allowed.push(message);
      else {
        errors.push(
          `${message}. Remove the new debt, or opt in with ${increase.optIn}=1 (the ${increase.optIn === LOC_OPT_IN ? "loc-increase" : "baseline-increase"} label).`,
        );
      }
    }
  }
  return { errors, allowed };
}

function git(rootDir, args) {
  return execFileSync("git", args, {
    cwd: rootDir,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

export function readBaseJson(rootDir, baseRef, file) {
  let raw;
  try {
    raw = git(rootDir, ["show", `${baseRef}:${file}`]);
  } catch {
    return null;
  }
  return JSON.parse(raw);
}

async function readHeadJson(rootDir, file) {
  try {
    return JSON.parse(await readFile(path.join(rootDir, file), "utf8"));
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

export async function baselineDiffCheck(rootDir, baseRef, env = process.env) {
  try {
    git(rootDir, ["rev-parse", "--verify", "--quiet", `${baseRef}^{commit}`]);
  } catch {
    throw new Error(
      `base ref ${baseRef} is not a commit in this checkout; fetch it first (git fetch --depth=1 origin ${baseRef})`,
    );
  }
  const pairs = [];
  for (const spec of BASELINES) {
    pairs.push({
      spec,
      baseJson: readBaseJson(rootDir, baseRef, spec.file),
      headJson: await readHeadJson(rootDir, spec.file),
    });
  }
  const introduced = pairs
    .filter(({ baseJson, headJson }) => baseJson === null && headJson !== null)
    .map(({ spec }) => spec.file);
  return { ...evaluateBaselineDiff(pairs, env), introduced };
}

function parseBase(argv) {
  const index = argv.indexOf("--base");
  const value = index >= 0 ? argv[index + 1] : undefined;
  if (!value || value.startsWith("--")) {
    throw new Error("usage: node scripts/baseline-diff-check.mjs --base <ref>");
  }
  return value;
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

async function main() {
  const baseRef = parseBase(process.argv.slice(2));
  const { errors, allowed, introduced } = await baselineDiffCheck(
    process.cwd(),
    baseRef,
  );
  for (const file of introduced) {
    console.log(
      `baseline-diff: ${file} is new at this ref; nothing to compare`,
    );
  }
  for (const message of allowed) {
    console.log(`baseline-diff: allowed by opt-in: ${message}`);
  }
  if (errors.length > 0) {
    for (const error of errors) console.error(`baseline-diff: ${error}`);
    process.exitCode = 1;
  } else {
    console.log(
      `baseline-diff: passed (${BASELINES.length} baselines compared with ${baseRef})`,
    );
  }
}

if (isMain) {
  try {
    await main();
  } catch (error) {
    console.error(`baseline-diff: ${error.message}`);
    process.exitCode = 1;
  }
}
