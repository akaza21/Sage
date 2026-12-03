#!/usr/bin/env node
// Runs every portable Node budget and policy test under `scripts/*.node-test.mjs`,
// excluding the Windows browser-backed lane (`npm run test:budgets:windows`).

import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptsDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(scriptsDir, "..");

const windowsOnlyTests = new Set([
  "app-smoke-cli.node-test.mjs",
  "chat-performance-budget.node-test.mjs",
]);

const testFiles = readdirSync(scriptsDir)
  .filter(
    (name) => name.endsWith(".node-test.mjs") && !windowsOnlyTests.has(name),
  )
  .sort()
  .map((name) => `scripts/${name}`);

if (testFiles.length === 0) {
  console.error("No portable scripts/*.node-test.mjs files found.");
  process.exit(1);
}

const result = spawnSync(
  process.execPath,
  ["--test", "--test-concurrency=1", ...testFiles],
  {
    cwd: repoRoot,
    stdio: "inherit",
  },
);

process.exit(result.status ?? 1);
