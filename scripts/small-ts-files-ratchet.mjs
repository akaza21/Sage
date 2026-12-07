// Bidirectional ratchet for small (<40 non-comment line) production TS files in `src/`.
import { readFile } from "node:fs/promises";
import path from "node:path";
import {
  evaluateCountRatchet,
  readBaselineJson,
  runRatchetCli,
  toPosix,
  walkSrcFiles,
} from "./lib/ratchet-cli.mjs";

export const SMALL_TS_FILE_LINE_THRESHOLD = 40;
export const SMALL_TS_FILES_BASELINE_FILE =
  "scripts/small-ts-files-baseline.json";
const UPDATE_CMD = "node scripts/small-ts-files-ratchet.mjs --update";
const SMALL_TS_EXCLUDED = /^src\/test\/|\.(?:test|fixture)\.tsx?$|\.d\.ts$/u;

export const isSmallTsRatchetFile = (file) => {
  const rel = toPosix(file);
  return (
    rel.startsWith("src/") &&
    /\.tsx?$/u.test(rel) &&
    !SMALL_TS_EXCLUDED.test(rel)
  );
};

export const productionLineCount = (source) =>
  source
    .replace(/\/\*[\s\S]*?\*\//gu, (c) => c.replace(/[^\r\n]/gu, ""))
    .split(/\r?\n/u)
    .filter((line) => {
      const trimmed = line.trim();
      return trimmed.length > 0 && !trimmed.startsWith("//");
    }).length;

export function collectSmallTsFiles(
  fileLineCounts,
  threshold = SMALL_TS_FILE_LINE_THRESHOLD,
) {
  const files = [...fileLineCounts]
    .filter(([file, lines]) => isSmallTsRatchetFile(file) && lines < threshold)
    .map(([file]) => toPosix(file))
    .sort();
  return { threshold, count: files.length, files };
}

export async function measureSmallTsFiles(
  rootDir,
  threshold = SMALL_TS_FILE_LINE_THRESHOLD,
) {
  const counts = new Map();
  for (const rel of await walkSrcFiles(rootDir, isSmallTsRatchetFile)) {
    counts.set(
      rel,
      productionLineCount(await readFile(path.join(rootDir, rel), "utf8")),
    );
  }
  return collectSmallTsFiles(counts, threshold);
}

export function evaluateSmallTsFileRatchet(
  current,
  baseline,
  threshold = SMALL_TS_FILE_LINE_THRESHOLD,
) {
  const baseSet = new Set(Array.isArray(baseline?.files) ? baseline.files : []);
  const added = (current.files ?? []).filter((file) => !baseSet.has(file));
  const details = added
    .slice(0, 10)
    .join(", ")
    .concat(added.length > 10 ? ` (+${added.length - 10} more)` : "");
  return evaluateCountRatchet({
    currentCount: current.count,
    baselineCount: baseline?.count,
    validBaseline: baseline?.threshold === threshold,
    baselineFile: SMALL_TS_FILES_BASELINE_FILE,
    updateCmd: UPDATE_CMD,
    subject: `production TypeScript files with fewer than ${threshold} non-comment lines`,
    growthHint: "fold tiny glue modules into their caller or sibling module",
    growthDetails: details,
  });
}

export async function smallTsFileRatchetErrors(
  rootDir,
  fileLineCounts = null,
  threshold = SMALL_TS_FILE_LINE_THRESHOLD,
) {
  const baseline = await readBaselineJson(
    rootDir,
    SMALL_TS_FILES_BASELINE_FILE,
  );
  if (!baseline) {
    return [
      `${SMALL_TS_FILES_BASELINE_FILE} is missing; generate with: ${UPDATE_CMD}`,
    ];
  }
  const current = fileLineCounts
    ? collectSmallTsFiles(fileLineCounts, threshold)
    : await measureSmallTsFiles(rootDir, threshold);
  return evaluateSmallTsFileRatchet(current, baseline, threshold);
}

await runRatchetCli({
  importUrl: import.meta.url,
  label: "small-ts-files-ratchet",
  baselineFile: SMALL_TS_FILES_BASELINE_FILE,
  measure: measureSmallTsFiles,
  check: smallTsFileRatchetErrors,
  formatSummary: (c) =>
    `${c.count} file(s) with <${c.threshold} non-comment lines`,
});
