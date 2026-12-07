// Pure comparison helpers for non-ratchet guardrails checked by
// scripts/baseline-diff-check.mjs: performance budget caps, dependency-cruiser
// and ESLint error rules, check-policy productionLineExceptions, and
// eslint-disable comment counts in src/.

import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const ts = require("typescript");

function collectNumericCaps(value, prefix, out) {
  if (typeof value === "number" && Number.isFinite(value)) {
    out[prefix] = value;
    return;
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  for (const [key, child] of Object.entries(value)) {
    collectNumericCaps(child, prefix ? `${prefix}.${key}` : key, out);
  }
}

export function extractBudgetCaps(json) {
  if (!json || typeof json !== "object") return {};
  const caps = {};
  if (json.bundle && typeof json.bundle === "object") {
    for (const [key, value] of Object.entries(json.bundle)) {
      if (key === "lazyFeatureChunks" && Array.isArray(value)) {
        for (const chunk of value) {
          if (!chunk || typeof chunk.entry !== "string") continue;
          if (typeof chunk.maxGzipBytes === "number") {
            caps[`bundle.lazyFeatureChunks[${chunk.entry}].maxGzipBytes`] =
              chunk.maxGzipBytes;
          }
          if (typeof chunk.maxCssGzipBytes === "number") {
            caps[`bundle.lazyFeatureChunks[${chunk.entry}].maxCssGzipBytes`] =
              chunk.maxCssGzipBytes;
          }
        }
      } else {
        collectNumericCaps(value, `bundle.${key}`, caps);
      }
    }
  }
  if (json.runtime && typeof json.runtime === "object") {
    collectNumericCaps(json.runtime, "runtime", caps);
  }
  if (
    json.platformRuntimeOverrides &&
    typeof json.platformRuntimeOverrides === "object"
  ) {
    collectNumericCaps(
      json.platformRuntimeOverrides,
      "platformRuntimeOverrides",
      caps,
    );
  }
  return caps;
}

export function budgetCapIncreases(baseJson, headJson) {
  if (!baseJson || !headJson) return [];
  const base = extractBudgetCaps(baseJson);
  const head = extractBudgetCaps(headJson);
  const issues = [];
  for (const [name, baseValue] of Object.entries(base)) {
    const headValue = head[name];
    if (typeof headValue === "number" && headValue > baseValue) {
      issues.push(
        `docs/performance/budgets.json: ${name} grew ${baseValue} -> ${headValue} (+${headValue - baseValue})`,
      );
    }
  }
  return issues;
}

function propertyNameText(node) {
  if (ts.isIdentifier(node) || ts.isStringLiteral(node)) return node.text;
  return null;
}

export function extractDepcruiseRuleSeverities(source) {
  if (typeof source !== "string") return new Map();
  const sf = ts.createSourceFile(
    ".dependency-cruiser.cjs",
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const rules = new Map();
  function visit(node) {
    if (
      ts.isPropertyAssignment(node) &&
      propertyNameText(node.name) === "forbidden" &&
      ts.isArrayLiteralExpression(node.initializer)
    ) {
      for (const el of node.initializer.elements) {
        if (!ts.isObjectLiteralExpression(el)) continue;
        let name = null;
        let severity = null;
        for (const prop of el.properties) {
          if (!ts.isPropertyAssignment(prop)) continue;
          const key = propertyNameText(prop.name);
          if (key === "name" && ts.isStringLiteral(prop.initializer)) {
            name = prop.initializer.text;
          } else if (
            key === "severity" &&
            ts.isStringLiteral(prop.initializer)
          ) {
            severity = prop.initializer.text;
          }
        }
        if (name) rules.set(name, severity ?? "warn");
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return rules;
}

export function depcruiseRuleRegressions(baseSource, headSource) {
  if (baseSource === null || headSource === null) return [];
  const base = extractDepcruiseRuleSeverities(baseSource);
  const head = extractDepcruiseRuleSeverities(headSource);
  const issues = [];
  for (const [name, severity] of base) {
    if (severity !== "error") continue;
    const next = head.get(name);
    if (!next) {
      issues.push(`.dependency-cruiser.cjs: error rule "${name}" was removed`);
    } else if (next !== "error") {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${name}" was downgraded ("error" -> "${next}")`,
      );
    }
  }
  return issues;
}

function severityFromNode(node, errorFactories) {
  if (ts.isStringLiteral(node)) return node.text;
  if (ts.isNumericLiteral(node)) {
    const n = Number(node.text);
    return n === 2 ? "error" : n === 1 ? "warn" : "off";
  }
  if (ts.isArrayLiteralExpression(node) && node.elements.length > 0) {
    return severityFromNode(node.elements[0], errorFactories);
  }
  if (
    ts.isCallExpression(node) &&
    ts.isIdentifier(node.expression) &&
    errorFactories.has(node.expression.text)
  ) {
    return "error";
  }
  return null;
}

export function extractEslintErrorRuleCounts(source) {
  if (typeof source !== "string") return new Map();
  const sf = ts.createSourceFile(
    "eslint.config.js",
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  // Track helper arrow functions like `const restrictedTauriImports = (...) => ["error", ...]`.
  const errorFactories = new Set();
  function findFactories(node) {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.initializer &&
      ts.isArrowFunction(node.initializer) &&
      ts.isArrayLiteralExpression(node.initializer.body) &&
      node.initializer.body.elements.length > 0 &&
      ts.isStringLiteral(node.initializer.body.elements[0]) &&
      node.initializer.body.elements[0].text === "error"
    ) {
      errorFactories.add(node.name.text);
    }
    ts.forEachChild(node, findFactories);
  }
  findFactories(sf);

  const counts = new Map();
  function visit(node) {
    if (
      ts.isPropertyAssignment(node) &&
      propertyNameText(node.name) === "rules" &&
      ts.isObjectLiteralExpression(node.initializer)
    ) {
      for (const prop of node.initializer.properties) {
        if (!ts.isPropertyAssignment(prop)) continue;
        const name = propertyNameText(prop.name);
        if (!name) continue;
        const sev = severityFromNode(prop.initializer, errorFactories);
        if (sev === "error") {
          counts.set(name, (counts.get(name) ?? 0) + 1);
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return counts;
}

export function eslintRuleRegressions(baseSource, headSource) {
  if (baseSource === null || headSource === null) return [];
  const base = extractEslintErrorRuleCounts(baseSource);
  const head = extractEslintErrorRuleCounts(headSource);
  const issues = [];
  for (const [name, baseCount] of base) {
    const headCount = head.get(name) ?? 0;
    if (headCount === 0) {
      issues.push(
        `eslint.config.js: error rule "${name}" was removed or downgraded`,
      );
    } else if (headCount < baseCount) {
      issues.push(
        `eslint.config.js: error rule "${name}" error blocks shrunk ${baseCount} -> ${headCount}`,
      );
    }
  }
  return issues;
}

export function extractProductionLineExceptions(source) {
  if (typeof source !== "string") return [];
  const sf = ts.createSourceFile(
    "scripts/check-policy.mjs",
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const keys = [];
  function visit(node) {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.name.text === "productionLineExceptions" &&
      node.initializer &&
      ts.isNewExpression(node.initializer) &&
      node.initializer.arguments?.length
    ) {
      const firstArg = node.initializer.arguments[0];
      if (ts.isArrayLiteralExpression(firstArg)) {
        for (const el of firstArg.elements) {
          if (
            ts.isArrayLiteralExpression(el) &&
            el.elements.length > 0 &&
            ts.isStringLiteral(el.elements[0])
          ) {
            keys.push(el.elements[0].text);
          } else {
            keys.push(el.getText(sf));
          }
        }
      }
    }
    if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      ts.isIdentifier(node.expression.expression) &&
      node.expression.expression.text === "productionLineExceptions" &&
      node.expression.name.text === "set" &&
      node.arguments.length > 0
    ) {
      const arg = node.arguments[0];
      keys.push(ts.isStringLiteral(arg) ? arg.text : arg.getText(sf));
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return keys;
}

export function productionLineExceptionAdditions(baseSource, headSource) {
  if (baseSource === null || headSource === null) return [];
  const baseSet = new Set(extractProductionLineExceptions(baseSource));
  const added = extractProductionLineExceptions(headSource).filter(
    (entry) => !baseSet.has(entry),
  );
  return added.map(
    (entry) =>
      `scripts/check-policy.mjs: added productionLineExceptions entry "${entry}"`,
  );
}

const JS_COMMENT_OR_STRING_RE =
  /"(?:\\[\s\S]|[^"\\\r\n])*"|'(?:\\[\s\S]|[^'\\\r\n])*'|\/\/[^\r\n]*|\/\*[^*]*(?:\*(?!\/)[^*]*)*\*\//gu;
const ESLINT_DISABLE_DIRECTIVE_RE = /\beslint-disable(?:-next-line|-line)?\b/u;

export function countEslintDisablesInSource(source) {
  if (typeof source !== "string") return 0;
  let count = 0;
  for (const match of source.matchAll(JS_COMMENT_OR_STRING_RE)) {
    const token = match[0];
    if (
      (token.startsWith("//") || token.startsWith("/*")) &&
      ESLINT_DISABLE_DIRECTIVE_RE.test(token)
    ) {
      count += 1;
    }
  }
  return count;
}
