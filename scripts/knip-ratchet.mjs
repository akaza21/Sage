import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const BASELINE_FILE = "scripts/knip-baseline.json";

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

export function runKnipJson(rootDir) {
  const bin = path.join(rootDir, "node_modules", "knip", "bin", "knip.js");
  try {
    const stdout = execFileSync(
      process.execPath,
      [
        bin,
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
  const args = new Set(process.argv.slice(2));
  const baselinePath = path.join(rootDir, BASELINE_FILE);
  const report = runKnipJson(rootDir);
  const currentKeys = extractKnipKeys(report);

  if (args.has("--update")) {
    const payload = {
      count: currentKeys.length,
      entries: currentKeys,
    };
    await writeFile(
      baselinePath,
      `${JSON.stringify(payload, null, 2)}\n`,
      "utf8",
    );
    console.log(
      `Updated ${BASELINE_FILE} (${currentKeys.length} baselined entries)`,
    );
  } else {
    const baseline = JSON.parse(await readFile(baselinePath, "utf8"));
    const { added, resolved } = compareKnipBaseline(
      currentKeys,
      baseline.entries ?? [],
    );
    if (added.length > 0) {
      console.error(
        `knip-ratchet: ${added.length} new unused file/export issue(s) not in ${BASELINE_FILE}:`,
      );
      for (const entry of added.slice(0, 50)) {
        console.error(`  + ${entry}`);
      }
      process.exitCode = 1;
    } else {
      console.log(
        `knip-ratchet: passed (${currentKeys.length} known, ${resolved.length} resolved below baseline)`,
      );
    }
  }
}
