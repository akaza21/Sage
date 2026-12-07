import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  RUNTIME_BUDGET_KEYS,
  evaluateRuntimeBudgets,
  loadRuntimeBudgets,
} from "./app-smoke.mjs";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const budgetsPath = resolve(
  repositoryRoot,
  "docs",
  "performance",
  "budgets.json",
);

const RUNTIME_BUDGET_ENFORCERS = {
  backgroundHostRssP95Mb: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  idleWorkbenchRssP95Mb: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  activeLargeChatRssP95Mb: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  idleCpuSingleCorePercent: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  warmWindowP50Ms: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  warmWindowP95Ms: {
    enforcer: "scripts/app-smoke.mjs",
    testFile: "scripts/app-smoke-cli.node-test.mjs",
  },
  tabSwitchP95Ms: {
    enforcer: "tests/ui/chat-performance-budgets.spec.ts",
    testFile: "tests/ui/chat-performance-budgets.spec.ts",
  },
  inputToPaintP95Ms: {
    enforcer: "tests/ui/chat-performance-budgets.spec.ts",
    testFile: "tests/ui/chat-performance-budgets.spec.ts",
  },
  maxCommitsPerScrollFrame: {
    enforcer: "tests/ui/chat-performance-budgets.spec.ts",
    testFile: "tests/ui/chat-performance-budgets.spec.ts",
  },
  maxCommitsPerKeystroke: {
    enforcer: "tests/ui/chat-performance-budgets.spec.ts",
    testFile: "tests/ui/chat-performance-budgets.spec.ts",
  },
  maxCommitsPerStreamingUpdate: {
    enforcer: "tests/ui/chat-performance-budgets.spec.ts",
    testFile: "tests/ui/chat-performance-budgets.spec.ts",
  },
  quickOpenFirstResultP95Ms: {
    enforcer: "crates/sage-workspace/tests/search_budget.rs",
    testFile: "crates/sage-workspace/tests/search_budget.rs",
  },
  searchFirstBatchP95Ms: {
    enforcer: "crates/sage-workspace/tests/search_budget.rs",
    testFile: "crates/sage-workspace/tests/search_budget.rs",
  },
  gitStatusP95Ms: {
    enforcer: "crates/sage-git/tests/status_budget.rs",
    testFile: "crates/sage-git/tests/status_budget.rs",
  },
};

const BUDGET_READ_PATTERN = /budgets\.json/u;
const ENFORCEMENT_PATTERN =
  /(?:expect\s*\(|assert!\s*\(|assert\.(?:equal|deepEqual|ok)\s*\(|measured\s*>\s*limit)/u;

test("every runtime key in docs/performance/budgets.json is read and enforced by a real test", () => {
  const parsed = JSON.parse(readFileSync(budgetsPath, "utf8"));
  const runtimeKeys = Object.keys(parsed.runtime ?? {}).sort();
  const mappedKeys = Object.keys(RUNTIME_BUDGET_ENFORCERS).sort();

  assert.ok(runtimeKeys.length > 0, "budgets.json runtime section is empty");
  assert.deepEqual(
    mappedKeys,
    runtimeKeys,
    "every runtime key in docs/performance/budgets.json must map to an enforcing test",
  );

  const fileCache = new Map();
  const readSource = (relativePath) => {
    if (!fileCache.has(relativePath)) {
      const absolute = resolve(repositoryRoot, relativePath);
      assert.equal(
        existsSync(absolute),
        true,
        `enforcing file does not exist: ${relativePath}`,
      );
      fileCache.set(relativePath, readFileSync(absolute, "utf8"));
    }
    return fileCache.get(relativePath);
  };

  for (const key of runtimeKeys) {
    const { enforcer, testFile } = RUNTIME_BUDGET_ENFORCERS[key];
    const enforcerSource = readSource(enforcer);
    const testSource = readSource(testFile);

    assert.match(
      enforcerSource,
      BUDGET_READ_PATTERN,
      `${enforcer} must read docs/performance/budgets.json for runtime.${key}`,
    );
    assert.ok(
      enforcerSource.includes(key),
      `${enforcer} must reference runtime.${key}`,
    );
    assert.match(
      enforcerSource,
      ENFORCEMENT_PATTERN,
      `${enforcer} must enforce runtime.${key} with a real check`,
    );
    assert.ok(testSource.includes(key), `${testFile} must test runtime.${key}`);
    assert.match(
      testSource,
      ENFORCEMENT_PATTERN,
      `${testFile} must assert runtime.${key}`,
    );
  }
});

test("app-smoke runtime budget evaluator passes within budget and fails over budget for all six keys", () => {
  const budgets = loadRuntimeBudgets(budgetsPath);
  const within = {};
  for (const key of RUNTIME_BUDGET_KEYS) {
    within[key] = budgets[key];
  }
  const pass = evaluateRuntimeBudgets(within, budgets, { requireAll: true });
  assert.equal(pass.ok, true);
  assert.deepEqual(pass.violations, []);

  for (const key of RUNTIME_BUDGET_KEYS) {
    const over = { ...within, [key]: budgets[key] + 1 };
    const fail = evaluateRuntimeBudgets(over, budgets, { requireAll: true });
    assert.equal(fail.ok, false, `expected over-budget ${key} to fail`);
    assert.deepEqual(
      fail.violations.map((entry) => entry.key),
      [key],
    );
  }
});
