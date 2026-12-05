import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const MAX_PRODUCTION_GROWTH = 200;

const BASELINE_FILE = "scripts/line-count-baseline.json";

const TOP_LEVEL_EXCLUDED = new Set([
  ".git",
  "node_modules",
  "target",
  "dist",
  "coverage",
  "local-evidence",
  "output",
]);

const NESTED_EXCLUDED = new Set(["testdata", "fixtures"]);

const CODE_EXTENSIONS = new Set([
  ".rs",
  ".ts",
  ".tsx",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
  ".css",
]);

const TEST_PATH_PATTERN =
  /(?:^|\/)(?:tests(?:\/|\.rs$)|__tests__\/)|_tests\.rs$|\.test\.[cm]?[jt]sx?$|\.node-test\.mjs$|\.spec\.ts$/u;

const GENERATED_FILES = new Set([
  "package-lock.json",
  "Cargo.lock",
  "scripts/line-count-baseline.json",
  "scripts/knip-baseline.json",
  "scripts/rust-module-cycles-baseline.json",
  ".dependency-cruiser-known-violations.json",
]);

function normalizePath(filePath) {
  return filePath.split(path.sep).join("/");
}

export function classifyFile(relativePath) {
  const rel = normalizePath(relativePath);
  if (GENERATED_FILES.has(rel)) return null;
  const parts = rel.split("/");
  if (TOP_LEVEL_EXCLUDED.has(parts[0])) return null;
  if (parts.some((part) => NESTED_EXCLUDED.has(part))) return null;
  const ext = path.extname(rel);
  if (!CODE_EXTENSIONS.has(ext)) return null;

  const isTest = TEST_PATH_PATTERN.test(rel);
  if (rel.startsWith("src-tauri/src/") && ext === ".rs") {
    return { area: "rust-app", kind: isTest ? "test" : "production" };
  }
  if (/^crates\/[^/]+\/src\//u.test(rel) && ext === ".rs") {
    return { area: "rust-crates", kind: isTest ? "test" : "production" };
  }
  if (/^crates\/[^/]+\/tests\//u.test(rel) && ext === ".rs") {
    return { area: "rust-crates", kind: "test" };
  }
  if (rel.startsWith("src/") && ext === ".css") {
    return { area: "frontend-css", kind: "production" };
  }
  if (rel.startsWith("src/") && (ext === ".ts" || ext === ".tsx")) {
    return { area: "frontend-src", kind: isTest ? "test" : "production" };
  }
  if (rel.startsWith("tests/ui/") && (ext === ".ts" || ext === ".tsx")) {
    return { area: "playwright", kind: "test" };
  }
  if (rel.startsWith("scripts/")) {
    return { area: "scripts", kind: isTest ? "test" : "production" };
  }
  return null;
}

export function countNonEmptyLines(source) {
  let count = 0;
  for (const line of source.split(/\r?\n/u)) {
    if (line.trim().length > 0) count += 1;
  }
  return count;
}

function maskRustTokens(source) {
  let out = "";
  let i = 0;
  const flat =
    /r(#+)?"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\])'|\/\/[^\n]*/uy;
  while (i < source.length) {
    if (source.startsWith("/*", i)) {
      let depth = 1;
      let j = i + 2;
      while (j < source.length && depth > 0) {
        if (source.startsWith("/*", j)) {
          depth += 1;
          j += 2;
        } else if (source.startsWith("*/", j)) {
          depth -= 1;
          j += 2;
        } else {
          j += 1;
        }
      }
      out += source.slice(i, j).replace(/[^\n]/gu, " ");
      i = j;
      continue;
    }
    flat.lastIndex = i;
    const tok = flat.exec(source)?.[0];
    if (tok) {
      out += tok.replace(/[^\n]/gu, " ");
      i += tok.length;
    } else {
      out += source[i];
      i += 1;
    }
  }
  return out;
}

export function splitRustInlineTests(source) {
  const masked = maskRustTokens(source);
  const testMod =
    /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/gu;
  let production = "";
  let test = "";
  let prev = 0;
  for (const match of masked.matchAll(testMod)) {
    if (match.index < prev) continue;
    let end = match.index + match[0].length;
    let depth = 1;
    while (end < masked.length && depth > 0) {
      if (masked[end] === "{") depth += 1;
      else if (masked[end] === "}") depth -= 1;
      end += 1;
    }
    production += source.slice(prev, match.index);
    test += `\n${source.slice(match.index, end)}`;
    prev = end;
  }
  production += source.slice(prev);
  return { production, test };
}

async function walkDirectory(rootDir, relativeDir, results) {
  const fullDir = path.join(rootDir, relativeDir);
  let entries;
  try {
    entries = await readdir(fullDir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (NESTED_EXCLUDED.has(entry.name)) continue;
    if (!relativeDir && TOP_LEVEL_EXCLUDED.has(entry.name)) continue;
    const rel = relativeDir ? `${relativeDir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      await walkDirectory(rootDir, rel, results);
    } else if (entry.isFile()) {
      results.push(rel);
    }
  }
}

const TRACKED_ROOTS = ["src-tauri/src", "crates", "src", "tests/ui", "scripts"];

async function discoverCandidateFiles(rootDir) {
  if (existsSync(path.join(rootDir, ".git"))) {
    const raw = execFileSync(
      "git",
      ["ls-files", "-z", "--", ...TRACKED_ROOTS],
      {
        cwd: rootDir,
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
      },
    );
    return raw.split("\0").filter(Boolean);
  }
  const files = [];
  for (const top of TRACKED_ROOTS) {
    await walkDirectory(rootDir, top, files);
  }
  return files;
}

export async function measureAreas(rootDir) {
  const areas = {
    "rust-app": { production: 0, test: 0 },
    "rust-crates": { production: 0, test: 0 },
    "frontend-src": { production: 0, test: 0 },
    "frontend-css": { production: 0, test: 0 },
    playwright: { production: 0, test: 0 },
    scripts: { production: 0, test: 0 },
  };
  const files = await discoverCandidateFiles(rootDir);
  for (const rel of files) {
    const info = classifyFile(rel);
    if (!info) continue;
    let source;
    try {
      source = await readFile(path.join(rootDir, rel), "utf8");
    } catch {
      continue;
    }
    if (rel.endsWith(".rs") && info.kind === "production") {
      const split = splitRustInlineTests(source);
      areas[info.area].production += countNonEmptyLines(split.production);
      areas[info.area].test += countNonEmptyLines(split.test);
    } else {
      areas[info.area][info.kind] += countNonEmptyLines(source);
    }
  }
  let totalProduction = 0;
  let totalTest = 0;
  for (const counts of Object.values(areas)) {
    totalProduction += counts.production;
    totalTest += counts.test;
  }
  return { areas, totalProduction, totalTest };
}

export function evaluateRatchet(
  current,
  baseline,
  { allowIncrease = false, maxGrowth = MAX_PRODUCTION_GROWTH } = {},
) {
  const errors = [];
  const prodDelta = current.totalProduction - baseline.totalProduction;
  if (!allowIncrease && prodDelta > maxGrowth) {
    errors.push(
      `Total production lines grew by +${prodDelta} (baseline ${baseline.totalProduction}, current ${current.totalProduction}, max +${maxGrowth}). Set SAGE_ALLOW_LOC_INCREASE=1 (or apply the loc-increase label) or trim production lines.`,
    );
  } else if (prodDelta < -maxGrowth) {
    errors.push(
      `Total production lines shrank by ${prodDelta} below baseline (${baseline.totalProduction} -> ${current.totalProduction}). Tighten ${BASELINE_FILE} with: node scripts/line-count-ratchet.mjs --update`,
    );
  }
  return {
    errors,
    prodDelta,
    testDelta: current.totalTest - baseline.totalTest,
  };
}

export function formatDeltaReport(current, baseline) {
  const fmt = (delta) => (delta > 0 ? `+${delta}` : `${delta}`);
  const lines = [
    "Area             | Prod (delta)        | Test (delta)",
    "-----------------|---------------------|--------------------",
  ];
  for (const [area, counts] of Object.entries(current.areas)) {
    const base = baseline.areas?.[area] ?? { production: 0, test: 0 };
    const pDelta = counts.production - base.production;
    const tDelta = counts.test - base.test;
    lines.push(
      `${area.padEnd(16)} | ${String(counts.production).padStart(7)} (${fmt(pDelta).padStart(7)}) | ${String(counts.test).padStart(7)} (${fmt(tDelta).padStart(7)})`,
    );
  }
  const totalProdDelta = current.totalProduction - baseline.totalProduction;
  const totalTestDelta = current.totalTest - baseline.totalTest;
  lines.push(
    "-----------------|---------------------|--------------------",
    `${"TOTAL".padEnd(16)} | ${String(current.totalProduction).padStart(7)} (${fmt(totalProdDelta).padStart(7)}) | ${String(current.totalTest).padStart(7)} (${fmt(totalTestDelta).padStart(7)})`,
  );
  return lines.join("\n");
}

export async function lineCountRatchetErrors(
  rootDir,
  { allowIncrease = process.env.SAGE_ALLOW_LOC_INCREASE === "1" } = {},
) {
  const baselinePath = path.join(rootDir, BASELINE_FILE);
  const baseline = JSON.parse(await readFile(baselinePath, "utf8"));
  const current = await measureAreas(rootDir);
  const { errors } = evaluateRatchet(current, baseline, { allowIncrease });
  return errors;
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const rootDir = process.cwd();
  const args = new Set(process.argv.slice(2));
  const current = await measureAreas(rootDir);
  const baselinePath = path.join(rootDir, BASELINE_FILE);
  if (args.has("--update")) {
    await writeFile(
      baselinePath,
      `${JSON.stringify(current, null, 2)}\n`,
      "utf8",
    );
    console.log(`Updated ${BASELINE_FILE}`);
    console.log(formatDeltaReport(current, current));
  } else {
    const baseline = JSON.parse(await readFile(baselinePath, "utf8"));
    const report = formatDeltaReport(current, baseline);
    if (args.has("--diff")) {
      console.log(report);
    }
    const { errors } = evaluateRatchet(current, baseline, {
      allowIncrease: process.env.SAGE_ALLOW_LOC_INCREASE === "1",
    });
    if (errors.length > 0) {
      if (!args.has("--diff")) console.error(report);
      for (const error of errors) console.error(`line-ratchet: ${error}`);
      process.exitCode = 1;
    } else if (!args.has("--diff")) {
      console.log(
        `line-ratchet: passed (prod ${current.totalProduction}, delta ${current.totalProduction - baseline.totalProduction}, test ${current.totalTest})`,
      );
    }
  }
}
