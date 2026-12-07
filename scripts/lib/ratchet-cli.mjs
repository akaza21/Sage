import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const toPosix = (filePath) => filePath.split(path.sep).join("/");

export async function walkSrcFiles(rootDir, predicate) {
  const out = [];
  const visit = async (dir) => {
    let entries;
    try {
      entries = await readdir(dir, { withFileTypes: true });
    } catch (error) {
      if (error?.code === "ENOENT") return;
      throw error;
    }
    for (const entry of entries) {
      if (entry.name === "node_modules" || entry.name.startsWith(".")) continue;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) await visit(full);
      else if (entry.isFile()) {
        const rel = toPosix(path.relative(rootDir, full));
        if (predicate(rel)) out.push(rel);
      }
    }
  };
  await visit(path.join(rootDir, "src"));
  return out.sort();
}

export function evaluateCountRatchet({
  currentCount,
  baselineCount,
  validBaseline = true,
  baselineFile,
  updateCmd,
  subject,
  growthHint,
  growthDetails = "",
}) {
  if (!validBaseline || !Number.isInteger(baselineCount) || baselineCount < 0) {
    return [`${baselineFile} is invalid; regenerate with: ${updateCmd}`];
  }
  if (currentCount > baselineCount) {
    const suffix = growthDetails ? `: ${growthDetails}` : "";
    return [
      `Found ${currentCount} ${subject} (baseline ${baselineCount}, +${currentCount - baselineCount}); ${growthHint}${suffix}.`,
    ];
  }
  if (currentCount < baselineCount) {
    return [
      `Found ${currentCount} ${subject}, below baseline ${baselineCount} (-${baselineCount - currentCount}); tighten ${baselineFile} with: ${updateCmd}`,
    ];
  }
  return [];
}

export async function readBaselineJson(rootDir, baselineFile) {
  try {
    return JSON.parse(await readFile(path.join(rootDir, baselineFile), "utf8"));
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

export async function runRatchetCli({
  importUrl,
  label,
  baselineFile,
  measure,
  check,
  formatSummary,
}) {
  const isMain =
    process.argv[1] &&
    path.resolve(process.argv[1]) === path.resolve(fileURLToPath(importUrl));
  if (!isMain) return;
  const rootDir = process.cwd();
  const current = await measure(rootDir);
  if (process.argv.slice(2).includes("--update")) {
    await writeFile(
      path.join(rootDir, baselineFile),
      `${JSON.stringify(current, null, 2)}\n`,
      "utf8",
    );
    console.log(
      `${label}: updated ${baselineFile} (${formatSummary(current)})`,
    );
    return;
  }
  const errors = await check(rootDir);
  if (errors.length > 0) {
    for (const error of errors) console.error(`${label}: ${error}`);
    process.exitCode = 1;
  } else {
    console.log(`${label}: passed (${formatSummary(current)}, 0 new, 0 stale)`);
  }
}
