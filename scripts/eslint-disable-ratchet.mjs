// Bidirectional ratchet for `eslint-disable` comments in `src/`.
import { readFile } from "node:fs/promises";
import path from "node:path";
import { countEslintDisablesInSource } from "./lib/guardrail-diff.mjs";
import {
  evaluateCountRatchet,
  readBaselineJson,
  runRatchetCli,
  walkSrcFiles,
} from "./lib/ratchet-cli.mjs";

export const ESLINT_DISABLE_BASELINE_FILE =
  "scripts/eslint-disable-baseline.json";
const UPDATE_CMD = "node scripts/eslint-disable-ratchet.mjs --update";
const SOURCE_FILE_RE = /\.[cm]?[jt]sx?$/u;

export async function measureEslintDisables(rootDir) {
  const files = {};
  let count = 0;
  for (const rel of await walkSrcFiles(rootDir, (f) =>
    SOURCE_FILE_RE.test(f),
  )) {
    const source = await readFile(path.join(rootDir, rel), "utf8");
    const n = source.includes("eslint-disable")
      ? countEslintDisablesInSource(source)
      : 0;
    if (n > 0) {
      files[rel] = n;
      count += n;
    }
  }
  return { count, files };
}

export function evaluateEslintDisableRatchet(current, baseline) {
  const baseFiles = baseline?.files ?? {};
  const grew = Object.entries(current.files ?? {})
    .filter(([file, n]) => n > (baseFiles[file] ?? 0))
    .map(([file, n]) => `${file} (${baseFiles[file] ?? 0} -> ${n})`)
    .join(", ");
  return evaluateCountRatchet({
    currentCount: current.count,
    baselineCount: baseline?.count,
    baselineFile: ESLINT_DISABLE_BASELINE_FILE,
    updateCmd: UPDATE_CMD,
    subject: "eslint-disable comment(s) in src/",
    growthHint: "remove the new suppression(s) instead of raising the baseline",
    growthDetails: grew,
  });
}

export async function eslintDisableRatchetErrors(rootDir) {
  const baseline = await readBaselineJson(
    rootDir,
    ESLINT_DISABLE_BASELINE_FILE,
  );
  if (!baseline) {
    return [
      `${ESLINT_DISABLE_BASELINE_FILE} is missing; generate with: ${UPDATE_CMD}`,
    ];
  }
  return evaluateEslintDisableRatchet(
    await measureEslintDisables(rootDir),
    baseline,
  );
}

await runRatchetCli({
  importUrl: import.meta.url,
  label: "eslint-disable-ratchet",
  baselineFile: ESLINT_DISABLE_BASELINE_FILE,
  measure: measureEslintDisables,
  check: eslintDisableRatchetErrors,
  formatSummary: (c) =>
    `${c.count} comment(s) across ${Object.keys(c.files).length} file(s)`,
});
