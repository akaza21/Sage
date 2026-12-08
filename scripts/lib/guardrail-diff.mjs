// Pure comparison helpers for non-ratchet guardrails checked by
// scripts/baseline-diff-check.mjs: performance budget caps, dependency-cruiser
// and ESLint error rules, bundle guard constants, fe-store-api-ratchet
// allow-lists, check-policy productionLineExceptions, and eslint-disable
// comment counts in src/.

import {
  extractStaticStrings,
  isRegexPatternSubset,
  normalizeNodeText,
  propertyNameText,
  ts,
  unwrapParens,
} from "./guardrail-patterns.mjs";

export {
  bundleGuardConstantRegressions,
  extractNumericConstants,
  feStoreApiRatchetRegressions,
} from "./guardrail-fe-ratchet.mjs";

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

function lazyChunkKey(chunk) {
  if (!chunk || typeof chunk !== "object") return null;
  if (typeof chunk.entry === "string") return chunk.entry;
  if (typeof chunk.group === "string") return chunk.group;
  return null;
}

export function extractLazyChunkEntries(json) {
  const entries = new Set();
  const list = json?.bundle?.lazyFeatureChunks;
  if (!Array.isArray(list)) return entries;
  for (const chunk of list) {
    const key = lazyChunkKey(chunk);
    if (key) entries.add(key);
  }
  return entries;
}

export function extractBudgetCaps(json) {
  if (!json || typeof json !== "object") return {};
  const caps = {};
  if (json.bundle && typeof json.bundle === "object") {
    for (const [key, value] of Object.entries(json.bundle)) {
      if (key === "lazyFeatureChunks" && Array.isArray(value)) {
        for (const chunk of value) {
          const id = lazyChunkKey(chunk);
          if (!id) continue;
          if (typeof chunk.maxGzipBytes === "number") {
            caps[`bundle.lazyFeatureChunks[${id}].maxGzipBytes`] =
              chunk.maxGzipBytes;
          }
          if (typeof chunk.maxCssGzipBytes === "number") {
            caps[`bundle.lazyFeatureChunks[${id}].maxCssGzipBytes`] =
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
  const baseLazy = extractLazyChunkEntries(baseJson);
  const headLazy = extractLazyChunkEntries(headJson);
  const removedLazy = new Set();
  const issues = [];

  for (const [name, baseValue] of Object.entries(base)) {
    const headValue = head[name];
    if (typeof headValue === "number") {
      if (headValue > baseValue) {
        issues.push(
          `docs/performance/budgets.json: ${name} grew ${baseValue} -> ${headValue} (+${headValue - baseValue})`,
        );
      }
      continue;
    }
    const lazyMatch = /^bundle\.lazyFeatureChunks\[(.+)\]\.[^.]+$/u.exec(name);
    if (
      lazyMatch &&
      baseLazy.has(lazyMatch[1]) &&
      !headLazy.has(lazyMatch[1])
    ) {
      removedLazy.add(lazyMatch[1]);
      continue;
    }
    issues.push(
      `docs/performance/budgets.json: ${name} cap was removed (was ${baseValue})`,
    );
  }

  for (const entry of baseLazy) {
    if (!headLazy.has(entry) || removedLazy.has(entry)) {
      issues.push(
        `docs/performance/budgets.json: bundle.lazyFeatureChunks entry "${entry}" was removed`,
      );
    }
  }
  for (const entry of headLazy) {
    if (!baseLazy.has(entry)) {
      issues.push(
        `docs/performance/budgets.json: bundle.lazyFeatureChunks entry "${entry}" was added (lowers core total)`,
      );
    }
  }
  return issues;
}

function extractMatcherSide(node, sf) {
  const expr = unwrapParens(node);
  if (!expr || !ts.isObjectLiteralExpression(expr)) {
    return {
      path: null,
      pathNot: null,
      dependencyTypesNot: null,
      otherProps: new Map(),
      opaque: expr ? normalizeNodeText(expr, sf) : null,
    };
  }
  let pathSpec = null;
  let pathNotSpec = null;
  let depTypesNotSpec = null;
  const otherProps = new Map();
  for (const prop of expr.properties) {
    if (!ts.isPropertyAssignment(prop)) {
      otherProps.set(
        `__spread_${otherProps.size}`,
        normalizeNodeText(prop, sf),
      );
      continue;
    }
    const key = propertyNameText(prop.name);
    if (!key) continue;
    if (key === "path") {
      pathSpec = extractStaticStrings(prop.initializer);
    } else if (key === "pathNot") {
      pathNotSpec = extractStaticStrings(prop.initializer);
    } else if (key === "dependencyTypesNot") {
      depTypesNotSpec = extractStaticStrings(prop.initializer);
    } else {
      otherProps.set(key, normalizeNodeText(prop.initializer, sf));
    }
  }
  return {
    path: pathSpec,
    pathNot: pathNotSpec,
    dependencyTypesNot: depTypesNotSpec,
    otherProps,
    opaque: null,
  };
}

function extractOptionPatternSpec(node, sf) {
  const expr = unwrapParens(node);
  if (!expr) return null;
  if (ts.isObjectLiteralExpression(expr)) {
    let pathSpec = null;
    const extra = new Map();
    for (const prop of expr.properties) {
      if (!ts.isPropertyAssignment(prop))
        return { static: false, raw: normalizeNodeText(expr, sf) };
      const key = propertyNameText(prop.name);
      if (key === "path") {
        pathSpec = extractStaticStrings(prop.initializer);
      } else if (key) {
        extra.set(key, normalizeNodeText(prop.initializer, sf));
      }
    }
    if (!pathSpec || !pathSpec.static || extra.size > 0) {
      return { static: false, raw: normalizeNodeText(expr, sf) };
    }
    return {
      static: true,
      values: pathSpec.values,
      raw: normalizeNodeText(expr, sf),
    };
  }
  const direct = extractStaticStrings(expr);
  if (direct.static) {
    return {
      static: true,
      values: direct.values,
      raw: normalizeNodeText(expr, sf),
    };
  }
  return { static: false, raw: normalizeNodeText(expr, sf) };
}

function extractDepcruiseConfig(source) {
  if (typeof source !== "string") {
    return { rules: new Map(), exclude: null, doNotFollow: null };
  }
  const sf = ts.createSourceFile(
    ".dependency-cruiser.cjs",
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const rules = new Map();
  let exclude = null;
  let doNotFollow = null;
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
        let from = null;
        let to = null;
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
          } else if (key === "from") {
            from = extractMatcherSide(prop.initializer, sf);
          } else if (key === "to") {
            to = extractMatcherSide(prop.initializer, sf);
          }
        }
        if (name) {
          rules.set(name, { severity: severity ?? "warn", from, to });
        }
      }
    } else if (
      ts.isPropertyAssignment(node) &&
      propertyNameText(node.name) === "options" &&
      ts.isObjectLiteralExpression(node.initializer)
    ) {
      for (const prop of node.initializer.properties) {
        if (!ts.isPropertyAssignment(prop)) continue;
        const key = propertyNameText(prop.name);
        if (key === "exclude") {
          exclude = extractOptionPatternSpec(prop.initializer, sf);
        } else if (key === "doNotFollow") {
          doNotFollow = extractOptionPatternSpec(prop.initializer, sf);
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return { rules, exclude, doNotFollow };
}

export function extractDepcruiseRuleSeverities(source) {
  const { rules } = extractDepcruiseConfig(source);
  const severities = new Map();
  for (const [name, spec] of rules) {
    severities.set(name, spec.severity);
  }
  return severities;
}

function compareMatcherSide(ruleName, sideName, baseSide, headSide, issues) {
  if (!baseSide && !headSide) return;
  if (baseSide && !headSide) {
    issues.push(
      `.dependency-cruiser.cjs: error rule "${ruleName}" removed "${sideName}" matcher`,
    );
    return;
  }
  if (!baseSide && headSide) {
    issues.push(
      `.dependency-cruiser.cjs: error rule "${ruleName}" added "${sideName}" matcher restriction`,
    );
    return;
  }
  if (baseSide.opaque !== null || headSide.opaque !== null) {
    if (baseSide.opaque !== headSide.opaque) {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${ruleName}" modified ${sideName} matcher`,
      );
    }
    return;
  }
  // pathNot: adding/widening exclusions weakens the rule.
  if (headSide.pathNot) {
    const baseValues = baseSide.pathNot?.static ? baseSide.pathNot.values : [];
    const widened =
      !headSide.pathNot.static ||
      (baseSide.pathNot && !baseSide.pathNot.static) ||
      !isRegexPatternSubset(baseValues, headSide.pathNot.values);
    if (widened) {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${ruleName}" widened ${sideName}.pathNot`,
      );
    }
  }
  // dependencyTypesNot: adding new excluded dependency types weakens the rule.
  if (headSide.dependencyTypesNot) {
    if (
      !headSide.dependencyTypesNot.static ||
      (baseSide.dependencyTypesNot && !baseSide.dependencyTypesNot.static)
    ) {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${ruleName}" widened ${sideName}.dependencyTypesNot`,
      );
    } else {
      const baseSet = new Set(baseSide.dependencyTypesNot?.values ?? []);
      const added = headSide.dependencyTypesNot.values.filter(
        (item) => !baseSet.has(item),
      );
      if (added.length > 0) {
        issues.push(
          `.dependency-cruiser.cjs: error rule "${ruleName}" widened ${sideName}.dependencyTypesNot (added ${added.join(", ")})`,
        );
      }
    }
  }
  // path: positive scope; narrowing or removing path weakens the rule.
  if (baseSide.path && !headSide.path) {
    issues.push(
      `.dependency-cruiser.cjs: error rule "${ruleName}" removed ${sideName}.path`,
    );
  } else if (!baseSide.path && headSide.path) {
    issues.push(
      `.dependency-cruiser.cjs: error rule "${ruleName}" narrowed ${sideName}.path`,
    );
  } else if (baseSide.path && headSide.path) {
    const narrowed =
      !baseSide.path.static ||
      !headSide.path.static ||
      !isRegexPatternSubset(headSide.path.values, baseSide.path.values);
    if (narrowed) {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${ruleName}" narrowed ${sideName}.path`,
      );
    }
  }
  // Any other matcher property change on from/to fails closed.
  const otherKeys = new Set([
    ...baseSide.otherProps.keys(),
    ...headSide.otherProps.keys(),
  ]);
  for (const key of otherKeys) {
    if (baseSide.otherProps.get(key) !== headSide.otherProps.get(key)) {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${ruleName}" modified ${sideName}.${key}`,
      );
    }
  }
}

export function depcruiseRuleRegressions(baseSource, headSource) {
  if (baseSource === null || headSource === null) return [];
  const base = extractDepcruiseConfig(baseSource);
  const head = extractDepcruiseConfig(headSource);
  const issues = [];
  for (const [name, baseRule] of base.rules) {
    if (baseRule.severity !== "error") continue;
    const headRule = head.rules.get(name);
    if (!headRule) {
      issues.push(`.dependency-cruiser.cjs: error rule "${name}" was removed`);
    } else if (headRule.severity !== "error") {
      issues.push(
        `.dependency-cruiser.cjs: error rule "${name}" was downgraded ("error" -> "${headRule.severity}")`,
      );
    } else {
      compareMatcherSide(name, "from", baseRule.from, headRule.from, issues);
      compareMatcherSide(name, "to", baseRule.to, headRule.to, issues);
    }
  }
  for (const [optionName, baseOpt, headOpt] of [
    ["options.exclude", base.exclude, head.exclude],
    ["options.doNotFollow", base.doNotFollow, head.doNotFollow],
  ]) {
    if (!headOpt) continue;
    if (baseOpt && baseOpt.raw === headOpt.raw) continue;
    const widened =
      !headOpt.static ||
      (baseOpt && !baseOpt.static) ||
      !isRegexPatternSubset(baseOpt?.values ?? [], headOpt.values);
    if (widened) {
      issues.push(`.dependency-cruiser.cjs: ${optionName} was widened`);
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
