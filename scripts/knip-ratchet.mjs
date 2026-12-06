// Bidirectional knip ratchet over two passes. The full pass (knip.json)
// treats tests as entries; the production pass (knip.prod.json) admits only
// the shipped entry, so exports kept alive only by tests show up there. Each
// pass has its own baseline. A new unused file/export/type fails, and so does
// a baseline entry that no longer occurs: tighten with --update.

import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const KNIP_PASSES = [
  { name: "full", config: "knip.json", baseline: "scripts/knip-baseline.json" },
  {
    name: "production",
    config: "knip.prod.json",
    baseline: "scripts/knip-prod-baseline.json",
  },
];

const REPORT_LIMIT = 50;

function normalizeFile(filePath) {
  return filePath.replaceAll("\\", "/");
}

export function extractKnipKeys(report) {
  const keys = new Set();
  for (const file of report.files ?? []) {
    keys.add(`file:${normalizeFile(file)}`);
  }
  for (const issue of report.issues ?? []) {
    const file = normalizeFile(issue.file);
    for (const unusedFile of issue.files ?? []) {
      const target =
        typeof unusedFile === "string"
          ? unusedFile
          : (unusedFile?.name ?? file);
      keys.add(`file:${normalizeFile(target)}`);
    }
    for (const exp of issue.exports ?? []) {
      keys.add(`export:${file}:${exp.name}`);
    }
    for (const typeExp of issue.types ?? []) {
      keys.add(`type:${file}:${typeExp.name}`);
    }
  }
  return [...keys].sort();
}

export function compareKnipBaseline(currentKeys, baselineKeys) {
  const baselineSet = new Set(baselineKeys);
  const currentSet = new Set(currentKeys);
  const added = currentKeys.filter((key) => !baselineSet.has(key));
  const resolved = baselineKeys.filter((key) => !currentSet.has(key));
  return { added, resolved };
}

// Both directions fail: `added` is new dead code, `resolved` is a stale
// baseline entry that would let the same dead code return unnoticed.
export function knipPassErrors(pass, currentKeys, baselineKeys) {
  const { added, resolved } = compareKnipBaseline(currentKeys, baselineKeys);
  const errors = [];
  const list = (sign, keys) =>
    keys
      .slice(0, REPORT_LIMIT)
      .map((key) => `\n  ${sign} ${key}`)
      .join("") +
    (keys.length > REPORT_LIMIT
      ? `\n  ... ${keys.length - REPORT_LIMIT} more`
      : "");
  if (added.length > 0) {
    errors.push(
      `${pass.name} pass: ${added.length} new unused file/export issue(s) not in ${pass.baseline}:${list("+", added)}`,
    );
  }
  if (resolved.length > 0) {
    errors.push(
      `${pass.name} pass: ${resolved.length} stale ${pass.baseline} entr${resolved.length === 1 ? "y" : "ies"} no longer reported; tighten with: node scripts/knip-ratchet.mjs --update${list("-", resolved)}`,
    );
  }
  return errors;
}

export function runKnipJson(rootDir, config = "knip.json") {
  const bin = path.join(rootDir, "node_modules", "knip", "bin", "knip.js");
  try {
    const stdout = execFileSync(
      process.execPath,
      [
        bin,
        "--config",
        config,
        "--no-progress",
        "--reporter",
        "json",
        "--include",
        "files,exports,types",
      ],
      {
        cwd: rootDir,
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
      },
    );
    return JSON.parse(stdout || "{}");
  } catch (error) {
    // Knip exits with status 1 when issues are present; stdout still contains JSON.
    if (
      typeof error?.stdout === "string" &&
      error.stdout.trim().startsWith("{")
    ) {
      return JSON.parse(error.stdout);
    }
    throw error;
  }
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const rootDir = process.cwd();
  const update = process.argv.slice(2).includes("--update");
  const summaries = [];
  const errors = [];
  for (const pass of KNIP_PASSES) {
    const currentKeys = extractKnipKeys(runKnipJson(rootDir, pass.config));
    const baselinePath = path.join(rootDir, pass.baseline);
    if (update) {
      const payload = { count: currentKeys.length, entries: currentKeys };
      await writeFile(
        baselinePath,
        `${JSON.stringify(payload, null, 2)}\n`,
        "utf8",
      );
      summaries.push(
        `updated ${pass.baseline} (${currentKeys.length} baselined entries)`,
      );
      continue;
    }
    const baseline = JSON.parse(await readFile(baselinePath, "utf8"));
    errors.push(...knipPassErrors(pass, currentKeys, baseline.entries ?? []));
    summaries.push(`${pass.name} ${currentKeys.length} known`);
  }
  if (errors.length > 0) {
    for (const error of errors) console.error(`knip-ratchet: ${error}`);
    process.exitCode = 1;
  } else {
    console.log(
      `knip-ratchet: ${update ? summaries.join("; ") : `passed (${summaries.join(", ")}, 0 new, 0 stale)`}`,
    );
  }
}
