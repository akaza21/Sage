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

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

function stripComments(source, filePath = "") {
  const isRust = filePath.endsWith(".rs");
  let output = "";
  let index = 0;

  while (index < source.length) {
    const ch = source[index];
    const next = source[index + 1];

    if (ch === "/" && next === "/") {
      index += 2;
      while (index < source.length && source[index] !== "\n") {
        index += 1;
      }
      continue;
    }

    if (ch === "/" && next === "*") {
      let depth = 1;
      index += 2;
      while (index < source.length && depth > 0) {
        if (isRust && source[index] === "/" && source[index + 1] === "*") {
          depth += 1;
          index += 2;
        } else if (source[index] === "*" && source[index + 1] === "/") {
          depth -= 1;
          index += 2;
        } else {
          if (source[index] === "\n") output += "\n";
          index += 1;
        }
      }
      continue;
    }

    if (isRust && ch === "r" && (next === '"' || next === "#")) {
      let hashes = 0;
      let cursor = index + 1;
      while (source[cursor] === "#") {
        hashes += 1;
        cursor += 1;
      }
      if (source[cursor] === '"') {
        const closing = `"${"#".repeat(hashes)}`;
        const end = source.indexOf(closing, cursor + 1);
        if (end !== -1) {
          output += source.slice(index, end + closing.length);
          index = end + closing.length;
          continue;
        }
      }
    }

    if (isRust && ch === "'") {
      if (next === "\\") {
        const end = source.indexOf("'", index + 2);
        if (end !== -1 && end - index <= 12) {
          output += source.slice(index, end + 1);
          index = end + 1;
          continue;
        }
      } else if (source[index + 2] === "'") {
        output += source.slice(index, index + 3);
        index += 3;
        continue;
      }
      output += ch;
      index += 1;
      continue;
    }

    if (ch === '"' || (!isRust && (ch === "'" || ch === "`"))) {
      const quote = ch;
      output += quote;
      index += 1;
      while (index < source.length) {
        const current = source[index];
        output += current;
        index += 1;
        if (current === "\\" && index < source.length) {
          output += source[index];
          index += 1;
          continue;
        }
        if (current === quote) break;
      }
      continue;
    }

    output += ch;
    index += 1;
  }

  return output;
}

function extractBalancedBlock(source, openIndex, openChar, closeChar) {
  let depth = 0;
  for (let index = openIndex; index < source.length; index += 1) {
    if (source[index] === openChar) depth += 1;
    else if (source[index] === closeChar) {
      depth -= 1;
      if (depth === 0) return source.slice(openIndex, index + 1);
    }
  }
  return null;
}

function hasCoupledRustEnforcement(stripped, key) {
  const escapedKey = escapeRegExp(key);
  const fnPattern = /\bfn\s+[A-Za-z_]\w*\s*\([^)]*\)\s*(?:->[^{]+)?\{/gu;
  for (const match of stripped.matchAll(fnPattern)) {
    const braceIndex = match.index + match[0].length - 1;
    const body = extractBalancedBlock(stripped, braceIndex, "{", "}");
    if (!body) continue;

    const binding = body.match(
      new RegExp(
        `let\\s+(?:mut\\s+)?([A-Za-z_]\\w*)(?:\\s*:\\s*[^=]+)?\\s*=\\s*read_runtime_budget_ms\\(\\s*"${escapedKey}"\\s*\\)\\s*;`,
        "su",
      ),
    );
    if (!binding) continue;

    const varName = escapeRegExp(binding[1]);
    const assertionPattern = new RegExp(
      `assert!\\s*\\([^;]*?(?:(?:<=|<)\\s*${varName}\\b|\\b${varName}\\s*(?:>=|>))`,
      "su",
    );
    if (assertionPattern.test(body)) {
      return true;
    }
  }
  return false;
}

function hasCoupledJsAssertion(stripped, key) {
  const escapedKey = escapeRegExp(key);
  const directExpect = new RegExp(
    `expect\\s*\\([^;]+?\\)\\s*\\.toBeLessThan(?:OrEqual)?\\s*\\(\\s*[A-Za-z_$][\\w$]*\\.${escapedKey}\\b`,
    "su",
  );
  return directExpect.test(stripped);
}

function hasCoupledSmokeEvaluator(stripped, key) {
  const escapedKey = escapeRegExp(key);
  const keysIdx = stripped.indexOf("RUNTIME_BUDGET_KEYS");
  const specsIdx = stripped.indexOf("RUNTIME_BUDGET_SPECS");
  if (keysIdx === -1 || specsIdx === -1) return false;

  const keysBracket = stripped.indexOf("[", keysIdx);
  const specsBracket = stripped.indexOf("[", specsIdx);
  if (keysBracket === -1 || specsBracket === -1) return false;

  const keysBlock = extractBalancedBlock(stripped, keysBracket, "[", "]");
  const specsBlock = extractBalancedBlock(stripped, specsBracket, "[", "]");
  if (!keysBlock || !specsBlock) return false;

  const inKeys = new RegExp(`"${escapedKey}"`, "u").test(keysBlock);
  const inSpecs = new RegExp(`\\bkey\\s*:\\s*"${escapedKey}"`, "u").test(
    specsBlock,
  );
  const loadsKeys =
    /for\s*\(\s*const\s+key\s+of\s+RUNTIME_BUDGET_KEYS\s*\)/u.test(stripped);
  const enforcesLimit =
    /for\s*\(\s*const\s+spec\s+of\s+RUNTIME_BUDGET_SPECS\s*\)/u.test(
      stripped,
    ) &&
    /const\s+limit\s*=\s*budgets\[spec\.key\]/u.test(stripped) &&
    /if\s*\(\s*measured\s*>\s*limit\s*\)/u.test(stripped) &&
    /budgetViolations\.length\s*>\s*0/u.test(stripped);

  return inKeys && inSpecs && loadsKeys && enforcesLimit;
}

function hasCoupledSmokeTestAssertion(stripped, key) {
  const escapedKey = escapeRegExp(key);
  const referencesKeyBudget = new RegExp(
    `\\b${escapedKey}\\s*:\\s*budgets\\.${escapedKey}\\b`,
    "u",
  ).test(stripped);
  const invokesEvaluator =
    /evaluateRuntimeBudgets\s*\(/u.test(stripped) &&
    /assert\.equal\(\s*failResult\.ok\s*,\s*false/u.test(stripped) &&
    /assert\.equal\(\s*failingRun\.code\s*,\s*1\s*\)/u.test(stripped);
  return referencesKeyBudget && invokesEvaluator;
}

function verifyKeyCoupledEnforcement(source, key, filePath, role = "enforcer") {
  const stripped = stripComments(source, filePath);
  if (filePath.endsWith(".rs")) {
    return (
      BUDGET_READ_PATTERN.test(stripped) &&
      hasCoupledRustEnforcement(stripped, key)
    );
  }
  if (role === "enforcer" && filePath.endsWith("app-smoke.mjs")) {
    return (
      BUDGET_READ_PATTERN.test(stripped) &&
      hasCoupledSmokeEvaluator(stripped, key)
    );
  }
  if (role === "test" && filePath.endsWith("app-smoke-cli.node-test.mjs")) {
    return hasCoupledSmokeTestAssertion(stripped, key);
  }
  return (
    BUDGET_READ_PATTERN.test(stripped) && hasCoupledJsAssertion(stripped, key)
  );
}

test("stripComments removes line and block comments without corrupting strings or Rust lifetimes", () => {
  const jsSample = [
    'const url = "http://127.0.0.1:8080"; // expect(x).toBeLessThanOrEqual(budgets.fakeKey)',
    "/* budgets.json expect(x).toBeLessThanOrEqual(budgets.blockKey) */",
    "expect(val).toBeLessThanOrEqual(budgets.realKey);",
  ].join("\n");
  const strippedJs = stripComments(jsSample, "sample.ts");
  assert.ok(strippedJs.includes("http://127.0.0.1:8080"));
  assert.equal(strippedJs.includes("fakeKey"), false);
  assert.equal(strippedJs.includes("blockKey"), false);
  assert.ok(strippedJs.includes("budgets.realKey"));

  const rsSample = [
    "fn check(label: &'static str) {",
    '    // let budget_ms = read_runtime_budget_ms("commentedKey"); assert!(p95 <= budget_ms);',
    '    /* outer /* inner read_runtime_budget_ms("nestedKey") */ still comment */',
    '    let budget_ms = read_runtime_budget_ms("realRustKey");',
    "    let quote = '\"';",
    "    assert!(p95_ms <= budget_ms);",
    "}",
  ].join("\n");
  const strippedRs = stripComments(rsSample, "sample.rs");
  assert.equal(strippedRs.includes("commentedKey"), false);
  assert.equal(strippedRs.includes("nestedKey"), false);
  assert.ok(strippedRs.includes("realRustKey"));
  assert.ok(strippedRs.includes("assert!(p95_ms <= budget_ms)"));
});

test("verifyKeyCoupledEnforcement rejects commented-out or disconnected key references", () => {
  const commentedJs = [
    'const p = "docs/performance/budgets.json";',
    "// expect(x).toBeLessThanOrEqual(budgets.tabSwitchP95Ms);",
    "/* expect(x).toBeLessThanOrEqual(budgets.tabSwitchP95Ms); */",
    "expect(1).toBeLessThanOrEqual(2);",
  ].join("\n");
  assert.equal(
    verifyKeyCoupledEnforcement(commentedJs, "tabSwitchP95Ms", "check.spec.ts"),
    false,
  );

  const disconnectedJs = [
    'const p = "docs/performance/budgets.json";',
    'const mention = "tabSwitchP95Ms";',
    "expect(1).toBeLessThanOrEqual(2);",
  ].join("\n");
  assert.equal(
    verifyKeyCoupledEnforcement(
      disconnectedJs,
      "tabSwitchP95Ms",
      "check.spec.ts",
    ),
    false,
  );

  const disconnectedRust = [
    'const PATH: &str = "budgets.json";',
    "fn dummy() {",
    '    let _unused = "gitStatusP95Ms";',
    "    assert!(1.0 <= 2.0);",
    "}",
  ].join("\n");
  assert.equal(
    verifyKeyCoupledEnforcement(
      disconnectedRust,
      "gitStatusP95Ms",
      "status_budget.rs",
    ),
    false,
  );

  const unassertedRust = [
    'const PATH: &str = "budgets.json";',
    "fn dummy() {",
    '    let budget_ms = read_runtime_budget_ms("gitStatusP95Ms");',
    "    let other = 100.0;",
    "    assert!(1.0 <= other);",
    "}",
  ].join("\n");
  assert.equal(
    verifyKeyCoupledEnforcement(
      unassertedRust,
      "gitStatusP95Ms",
      "status_budget.rs",
    ),
    false,
  );
});

test("every runtime key in docs/performance/budgets.json is read and enforced by a real key-coupled check", () => {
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

    assert.equal(
      verifyKeyCoupledEnforcement(enforcerSource, key, enforcer, "enforcer"),
      true,
      `${enforcer} must read budgets.json and enforce runtime.${key} with a key-coupled assertion`,
    );
    assert.equal(
      verifyKeyCoupledEnforcement(testSource, key, testFile, "test"),
      true,
      `${testFile} must assert runtime.${key} with a key-coupled check`,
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
