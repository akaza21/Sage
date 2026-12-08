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
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import {
  budgetCapIncreases,
  bundleGuardConstantRegressions,
  countEslintDisablesInSource,
  depcruiseRuleRegressions,
  eslintRuleRegressions,
  feStoreApiRatchetRegressions,
  productionLineExceptionAdditions,
} from "./lib/guardrail-diff.mjs";
import { compareBase, MAX_PRODUCTION_GROWTH } from "./line-count-ratchet.mjs";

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
  {
    file: "scripts/eslint-disable-baseline.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({
      "eslint-disable comments":
        typeof json?.count === "number" ? json.count : 0,
    }),
  },
  {
    file: "scripts/small-ts-files-baseline.json",
    optIn: BASELINE_OPT_IN,
    counts: (json) => ({
      "small production TS files (<40 lines)":
        typeof json?.count === "number" ? json.count : 0,
    }),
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

export function readBaseText(rootDir, baseRef, file) {
  try {
    return git(rootDir, ["show", `${baseRef}:${file}`]);
  } catch {
    return null;
  }
}

export function readBaseJson(rootDir, baseRef, file) {
  const raw = readBaseText(rootDir, baseRef, file);
  return raw === null ? null : JSON.parse(raw);
}

async function readHeadText(rootDir, file) {
  try {
    return await readFile(path.join(rootDir, file), "utf8");
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

async function readHeadJson(rootDir, file) {
  const raw = await readHeadText(rootDir, file);
  return raw === null ? null : JSON.parse(raw);
}

const SOURCE_FILE_RE = /\.[cm]?[jt]sx?$/u;

function countBaseSrcEslintDisables(rootDir, baseRef) {
  let listed;
  try {
    listed = git(rootDir, ["ls-tree", "-r", "--name-only", baseRef, "src"]);
  } catch {
    return null;
  }
  const files = listed
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter((file) => file && SOURCE_FILE_RE.test(file));
  if (files.length === 0) return null;
  let grepOut;
  try {
    grepOut = git(rootDir, [
      "grep",
      "-l",
      "eslint-disable",
      baseRef,
      "--",
      "src",
    ]);
  } catch (error) {
    if (error?.status === 1) return 0;
    throw error;
  }
  let total = 0;
  for (const line of grepOut.split(/\r?\n/u)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    const file = colon >= 0 ? trimmed.slice(colon + 1) : trimmed;
    if (!SOURCE_FILE_RE.test(file)) continue;
    const text = readBaseText(rootDir, baseRef, file);
    if (text !== null) total += countEslintDisablesInSource(text);
  }
  return total;
}

async function countHeadSrcEslintDisables(rootDir) {
  const srcDir = path.join(rootDir, "src");
  let entries;
  try {
    entries = await readdir(srcDir, { withFileTypes: true });
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
  let total = 0;
  const stack = entries.map((entry) => ({ dir: srcDir, entry }));
  while (stack.length > 0) {
    const { dir, entry } = stack.pop();
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      const children = await readdir(full, { withFileTypes: true });
      for (const child of children) stack.push({ dir: full, entry: child });
    } else if (entry.isFile() && SOURCE_FILE_RE.test(entry.name)) {
      const text = await readFile(full, "utf8");
      if (text.includes("eslint-disable")) {
        total += countEslintDisablesInSource(text);
      }
    }
  }
  return total;
}

export function evaluateGuardrailDiff(issues, env = process.env) {
  const errors = [];
  const allowed = [];
  for (const message of issues) {
    if (env[BASELINE_OPT_IN] === "1") {
      allowed.push(message);
    } else {
      errors.push(
        `${message}. Remove the regression, or opt in with ${BASELINE_OPT_IN}=1 (the baseline-increase label).`,
      );
    }
  }
  return { errors, allowed };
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
  const baselineResult = evaluateBaselineDiff(pairs, env);

  const locComparison = await compareBase(rootDir, baseRef, {
    allowIncrease: false,
    maxGrowth: MAX_PRODUCTION_GROWTH,
  });
  const locErrors = [];
  const locAllowed = [];
  for (const message of locComparison.errors) {
    if (env[LOC_OPT_IN] === "1") locAllowed.push(message);
    else locErrors.push(message);
  }
  const lineCountPair = pairs.find(
    ({ spec }) => spec.file === "scripts/line-count-baseline.json",
  );
  if (
    lineCountPair &&
    lineCountPair.baseJson !== null &&
    lineCountPair.headJson !== null &&
    baselineIncreases(
      lineCountPair.spec,
      lineCountPair.baseJson,
      lineCountPair.headJson,
    ).length === 0
  ) {
    const baseCounts = lineCountPair.spec.counts(lineCountPair.baseJson);
    const headCounts = lineCountPair.spec.counts(lineCountPair.headJson);
    const singleClassifierBaseCounts = lineCountPair.spec.counts(
      locComparison.base,
    );
    let untouchedHeadroom = 0;
    for (const [name, headVal] of Object.entries(headCounts)) {
      if (name === "total production lines") continue;
      if (headVal === baseCounts[name]) {
        const scBase = singleClassifierBaseCounts[name] ?? 0;
        if (headVal > scBase) untouchedHeadroom += headVal - scBase;
      }
    }
    for (const increase of baselineIncreases(
      lineCountPair.spec,
      locComparison.base,
      lineCountPair.headJson,
    )) {
      if (headCounts[increase.name] === baseCounts[increase.name]) continue;
      if (
        increase.name === "total production lines" &&
        increase.head <= increase.base + untouchedHeadroom
      ) {
        continue;
      }
      const message = `${increase.file} (single-classifier vs ${baseRef}): ${increase.name} grew ${increase.base} -> ${increase.head} (+${increase.head - increase.base})`;
      if (env[LOC_OPT_IN] === "1") locAllowed.push(message);
      else {
        locErrors.push(
          `${message}. Remove the new debt, or opt in with ${LOC_OPT_IN}=1 (the loc-increase label).`,
        );
      }
    }
  }

  const guardrailIssues = [
    ...budgetCapIncreases(
      readBaseJson(rootDir, baseRef, "docs/performance/budgets.json"),
      await readHeadJson(rootDir, "docs/performance/budgets.json"),
    ),
    ...depcruiseRuleRegressions(
      readBaseText(rootDir, baseRef, ".dependency-cruiser.cjs"),
      await readHeadText(rootDir, ".dependency-cruiser.cjs"),
    ),
    ...eslintRuleRegressions(
      readBaseText(rootDir, baseRef, "eslint.config.js"),
      await readHeadText(rootDir, "eslint.config.js"),
    ),
    ...productionLineExceptionAdditions(
      readBaseText(rootDir, baseRef, "scripts/check-policy.mjs"),
      await readHeadText(rootDir, "scripts/check-policy.mjs"),
    ),
    ...bundleGuardConstantRegressions(
      readBaseText(rootDir, baseRef, "scripts/verify-web-bundle.mjs"),
      await readHeadText(rootDir, "scripts/verify-web-bundle.mjs"),
      "scripts/verify-web-bundle.mjs",
    ),
    ...bundleGuardConstantRegressions(
      readBaseText(rootDir, baseRef, "scripts/web-bundle-lazy-features.mjs"),
      await readHeadText(rootDir, "scripts/web-bundle-lazy-features.mjs"),
      "scripts/web-bundle-lazy-features.mjs",
    ),
    ...feStoreApiRatchetRegressions(
      readBaseText(rootDir, baseRef, "scripts/fe-store-api-ratchet.mjs"),
      await readHeadText(rootDir, "scripts/fe-store-api-ratchet.mjs"),
    ),
  ];

  const baseDisables = countBaseSrcEslintDisables(rootDir, baseRef);
  const headDisables = await countHeadSrcEslintDisables(rootDir);
  if (
    baseDisables !== null &&
    headDisables !== null &&
    headDisables > baseDisables
  ) {
    guardrailIssues.push(
      `src/: eslint-disable comments grew ${baseDisables} -> ${headDisables} (+${headDisables - baseDisables})`,
    );
  }

  const guardrailResult = evaluateGuardrailDiff(guardrailIssues, env);
  return {
    errors: [...baselineResult.errors, ...locErrors, ...guardrailResult.errors],
    allowed: [
      ...baselineResult.allowed,
      ...locAllowed,
      ...guardrailResult.allowed,
    ],
    introduced,
    locComparison,
  };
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
  const { errors, allowed, introduced, locComparison } =
    await baselineDiffCheck(process.cwd(), baseRef);
  const fmt = (delta) => (delta > 0 ? `+${delta}` : `${delta}`);
  console.log(
    `baseline-diff: single-classifier LOC delta vs ${baseRef}: prod ${fmt(locComparison.prodDelta)} (${locComparison.base.totalProduction} -> ${locComparison.head.totalProduction}), test ${fmt(locComparison.testDelta)}`,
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
