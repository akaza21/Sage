// Bidirectional dependency-cruiser ratchet. Runs depcruise without ignoring
// known violations, then compares the result with
// .dependency-cruiser-known-violations.json: a new error-severity violation
// fails, and so does a known violation that no longer occurs (a stale entry
// would let the same violation come back unnoticed). Violations match the
// way dependency-cruiser's own --ignore-known matches them.

import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const KNOWN_VIOLATIONS_FILE =
  ".dependency-cruiser-known-violations.json";
const CONFIG_FILE = ".dependency-cruiser.cjs";
const SOURCE_ROOT = "src";
const REPORT_LIMIT = 50;

function moduleNames(list) {
  return (list ?? []).map((entry) => entry.name);
}

// Mirrors dependency-cruiser's is-same-violation: cycles compare as the same
// set of modules, `via` paths likewise, everything else by from/to.
export function isSameViolation(left, right) {
  if (left.rule?.name !== right.rule?.name) return false;
  if (left.cycle && right.cycle) {
    const rightNames = moduleNames(right.cycle);
    return (
      left.cycle.length === right.cycle.length &&
      moduleNames(left.cycle).every((name) => rightNames.includes(name))
    );
  }
  if (left.via && right.via) {
    const rightNames = moduleNames(right.via);
    return (
      left.from === right.from &&
      left.to === right.to &&
      left.via.length === right.via.length &&
      moduleNames(left.via).every((name) => rightNames.includes(name))
    );
  }
  return left.from === right.from && left.to === right.to;
}

export function describeViolation(violation) {
  const cycle = violation.cycle
    ? ` [${moduleNames(violation.cycle).join(" -> ")}]`
    : "";
  return `${violation.rule?.name}: ${violation.from} -> ${violation.to}${cycle}`;
}

// `added`: current error violations no known entry covers. `stale`: known
// entries no current violation matches. Both fail the ratchet.
export function compareKnownViolations(current, known) {
  const added = current.filter(
    (violation) =>
      violation.rule?.severity === "error" &&
      !known.some((entry) => isSameViolation(entry, violation)),
  );
  const stale = known.filter(
    (entry) => !current.some((violation) => isSameViolation(entry, violation)),
  );
  return { added, stale };
}

function runDepcruise(rootDir, extraArgs) {
  const bin = path.join(
    rootDir,
    "node_modules",
    "dependency-cruiser",
    "bin",
    "dependency-cruiser.mjs",
  );
  return execFileSync(
    process.execPath,
    [bin, SOURCE_ROOT, "--config", CONFIG_FILE, "--no-progress", ...extraArgs],
    { cwd: rootDir, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 },
  );
}

export function runDepcruiseJson(rootDir) {
  let stdout;
  try {
    stdout = runDepcruise(rootDir, ["--output-type", "json"]);
  } catch (error) {
    // depcruise may exit non-zero when violations exist; stdout still holds
    // the full JSON result.
    if (typeof error?.stdout !== "string" || !error.stdout.trim()) throw error;
    stdout = error.stdout;
  }
  return JSON.parse(stdout);
}

export async function depcruiseRatchet(rootDir, { update = false } = {}) {
  const knownPath = path.join(rootDir, KNOWN_VIOLATIONS_FILE);
  if (update) {
    // dependency-cruiser's own baseline reporter writes the file in the
    // order and shape --ignore-known reads.
    runDepcruise(rootDir, [
      "--output-type",
      "baseline",
      "--output-to",
      KNOWN_VIOLATIONS_FILE,
    ]);
    const known = JSON.parse(await readFile(knownPath, "utf8"));
    return { current: known, known, added: [], stale: [] };
  }
  const result = runDepcruiseJson(rootDir);
  const current = result.summary?.violations ?? [];
  const known = JSON.parse(await readFile(knownPath, "utf8"));
  return { current, known, ...compareKnownViolations(current, known) };
}

function report(label, sign, violations) {
  console.error(`depcruise-ratchet: ${violations.length} ${label}:`);
  for (const violation of violations.slice(0, REPORT_LIMIT)) {
    console.error(`  ${sign} ${describeViolation(violation)}`);
  }
  if (violations.length > REPORT_LIMIT) {
    console.error(`  ... ${violations.length - REPORT_LIMIT} more`);
  }
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const update = process.argv.slice(2).includes("--update");
  const { known, added, stale } = await depcruiseRatchet(process.cwd(), {
    update,
  });
  if (update) {
    console.log(
      `depcruise-ratchet: updated ${KNOWN_VIOLATIONS_FILE} (${known.length} known violations)`,
    );
  } else if (added.length > 0 || stale.length > 0) {
    if (added.length > 0) {
      report(
        `new violation(s) not in ${KNOWN_VIOLATIONS_FILE}; fix the dependency instead of baselining it`,
        "+",
        added,
      );
    }
    if (stale.length > 0) {
      report(
        `stale known violation(s) no longer occur; tighten with: node scripts/depcruise-ratchet.mjs --update`,
        "-",
        stale,
      );
    }
    process.exitCode = 1;
  } else {
    console.log(
      `depcruise-ratchet: passed (${known.length} known violations, 0 new, 0 stale)`,
    );
  }
}
