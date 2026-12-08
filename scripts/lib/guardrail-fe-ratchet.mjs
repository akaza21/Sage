// Guardrail diff checks for bundle guard constants (MAX_LAZY_FEATURES, etc.)
// and scripts/fe-store-api-ratchet.mjs allow-lists and exclusion rules.

import {
  evalStaticNumber,
  extractStaticStrings,
  isRegexPatternSubset,
  normalizeNodeText,
  propertyNameText,
  regexSourceFromLiteral,
  ts,
  unwrapParens,
} from "./guardrail-patterns.mjs";

const WATCHED_BUNDLE_CONSTANTS = [
  "MAX_LAZY_FEATURES",
  "MAX_EDITOR_PACK_GZIP_BYTES",
  "MAX_EDITOR_PACKS_GZIP_BYTES",
];

export function extractNumericConstants(source, fileName, names) {
  if (typeof source !== "string") return new Map();
  const target = new Set(names);
  const sf = ts.createSourceFile(
    fileName,
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const result = new Map();
  function visit(node) {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      target.has(node.name.text) &&
      node.initializer
    ) {
      result.set(node.name.text, evalStaticNumber(node.initializer));
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return result;
}

export function bundleGuardConstantRegressions(
  baseSource,
  headSource,
  fileLabel = "scripts/verify-web-bundle.mjs",
) {
  if (baseSource === null || headSource === null) return [];
  const base = extractNumericConstants(
    baseSource,
    fileLabel,
    WATCHED_BUNDLE_CONSTANTS,
  );
  const head = extractNumericConstants(
    headSource,
    fileLabel,
    WATCHED_BUNDLE_CONSTANTS,
  );
  const issues = [];
  for (const [name, baseVal] of base) {
    if (typeof baseVal !== "number") continue;
    const headVal = head.get(name);
    if (typeof headVal !== "number") {
      issues.push(
        `${fileLabel}: ${name} was removed or made non-constant (was ${baseVal})`,
      );
    } else if (headVal > baseVal) {
      issues.push(
        `${fileLabel}: ${name} grew ${baseVal} -> ${headVal} (+${headVal - baseVal})`,
      );
    }
  }
  return issues;
}

function collectStaticBindings(sf) {
  const regexes = new Map();
  const sets = new Map();
  function visit(node) {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.initializer
    ) {
      const init = unwrapParens(node.initializer);
      if (ts.isRegularExpressionLiteral(init)) {
        const src = regexSourceFromLiteral(init);
        if (src !== null) regexes.set(node.name.text, [src]);
      } else {
        const extracted = extractStaticStrings(init);
        if (extracted.static) sets.set(node.name.text, extracted.values);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return { regexes, sets };
}

function unwrapPredicateBody(node) {
  const expr = unwrapParens(node);
  if (ts.isArrowFunction(expr)) {
    if (ts.isBlock(expr.body)) {
      if (
        expr.body.statements.length === 1 &&
        ts.isReturnStatement(expr.body.statements[0]) &&
        expr.body.statements[0].expression
      ) {
        return unwrapParens(expr.body.statements[0].expression);
      }
      return null;
    }
    return unwrapParens(expr.body);
  }
  if (ts.isFunctionExpression(expr)) {
    if (
      expr.body.statements.length === 1 &&
      ts.isReturnStatement(expr.body.statements[0]) &&
      expr.body.statements[0].expression
    ) {
      return unwrapParens(expr.body.statements[0].expression);
    }
    return null;
  }
  return expr;
}

function extractAllowDisjunction(node, bindings, out) {
  const expr = unwrapParens(node);
  if (!expr) return false;
  if (expr.kind === ts.SyntaxKind.FalseKeyword) return true;
  if (expr.kind === ts.SyntaxKind.TrueKeyword) {
    out.alwaysTrue = true;
    return true;
  }
  if (
    ts.isBinaryExpression(expr) &&
    expr.operatorToken.kind === ts.SyntaxKind.BarBarToken
  ) {
    return (
      extractAllowDisjunction(expr.left, bindings, out) &&
      extractAllowDisjunction(expr.right, bindings, out)
    );
  }
  if (
    ts.isBinaryExpression(expr) &&
    (expr.operatorToken.kind === ts.SyntaxKind.EqualsEqualsEqualsToken ||
      expr.operatorToken.kind === ts.SyntaxKind.EqualsEqualsToken)
  ) {
    const leftStr = extractStaticStrings(expr.left);
    const rightStr = extractStaticStrings(expr.right);
    if (leftStr.static && ts.isIdentifier(unwrapParens(expr.right))) {
      out.values.push(...leftStr.values);
      return true;
    }
    if (rightStr.static && ts.isIdentifier(unwrapParens(expr.left))) {
      out.values.push(...rightStr.values);
      return true;
    }
    return false;
  }
  if (
    ts.isCallExpression(expr) &&
    ts.isPropertyAccessExpression(expr.expression) &&
    expr.arguments.length === 1
  ) {
    const method = expr.expression.name.text;
    const recv = unwrapParens(expr.expression.expression);
    if (method === "test") {
      if (ts.isRegularExpressionLiteral(recv)) {
        const src = regexSourceFromLiteral(recv);
        if (src !== null) {
          out.patterns.push(src);
          return true;
        }
      }
      if (ts.isIdentifier(recv) && bindings.regexes.has(recv.text)) {
        out.patterns.push(...bindings.regexes.get(recv.text));
        return true;
      }
    }
    if (method === "has" || method === "includes") {
      if (ts.isIdentifier(recv) && bindings.sets.has(recv.text)) {
        out.values.push(...bindings.sets.get(recv.text));
        return true;
      }
      const inline = extractStaticStrings(recv);
      if (inline.static) {
        out.values.push(...inline.values);
        return true;
      }
    }
  }
  if (ts.isRegularExpressionLiteral(expr)) {
    const src = regexSourceFromLiteral(expr);
    if (src !== null) {
      out.patterns.push(src);
      return true;
    }
  }
  if (ts.isIdentifier(expr)) {
    if (bindings.regexes.has(expr.text)) {
      out.patterns.push(...bindings.regexes.get(expr.text));
      return true;
    }
    if (bindings.sets.has(expr.text)) {
      out.values.push(...bindings.sets.get(expr.text));
      return true;
    }
  }
  const direct = extractStaticStrings(expr);
  if (direct.static) {
    out.values.push(...direct.values);
    return true;
  }
  return false;
}

function extractAllowedSpec(node, sf, bindings) {
  const raw = normalizeNodeText(node, sf);
  const body = unwrapPredicateBody(node);
  const out = { alwaysTrue: false, patterns: [], values: [] };
  if (body && extractAllowDisjunction(body, bindings, out)) {
    return {
      kind: out.alwaysTrue ? "alwaysTrue" : "static",
      patterns: out.patterns,
      values: out.values,
      raw,
    };
  }
  return { kind: "opaque", patterns: [], values: [], raw };
}

function isAllowedSubset(baseSpec, headSpec) {
  if (baseSpec.raw === headSpec.raw) return true;
  if (headSpec.kind === "alwaysTrue") return false;
  if (
    headSpec.kind === "static" &&
    headSpec.patterns.length === 0 &&
    headSpec.values.length === 0
  ) {
    return true;
  }
  if (baseSpec.kind !== "static" || headSpec.kind !== "static") {
    return false;
  }
  if (!isRegexPatternSubset(baseSpec.patterns, headSpec.patterns)) {
    return false;
  }
  const baseValues = new Set(baseSpec.values);
  const baseRegexes = [];
  for (const pat of baseSpec.patterns) {
    try {
      baseRegexes.push(new RegExp(pat, "u"));
    } catch {
      return false;
    }
  }
  for (const val of headSpec.values) {
    if (baseValues.has(val)) continue;
    if (!baseRegexes.some((re) => re.test(val))) return false;
  }
  return true;
}

function extractFeRatchetConfig(source) {
  const sf = ts.createSourceFile(
    "scripts/fe-store-api-ratchet.mjs",
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const bindings = collectStaticBindings(sf);
  const rules = new Map();
  let testFile = null;
  let sourceFile = null;
  const roots = [];

  function visit(node) {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.initializer
    ) {
      const name = node.name.text;
      if (name === "RULES" && ts.isArrayLiteralExpression(node.initializer)) {
        for (const el of node.initializer.elements) {
          if (!ts.isObjectLiteralExpression(el)) continue;
          let id = null;
          let pattern = null;
          let allowed = null;
          for (const prop of el.properties) {
            if (!ts.isPropertyAssignment(prop)) continue;
            const key = propertyNameText(prop.name);
            if (key === "id" && ts.isStringLiteral(prop.initializer)) {
              id = prop.initializer.text;
            } else if (key === "pattern") {
              pattern = normalizeNodeText(prop.initializer, sf);
            } else if (key === "allowed") {
              allowed = extractAllowedSpec(prop.initializer, sf, bindings);
            }
          }
          if (id) rules.set(id, { pattern, allowed });
        }
      } else if (name === "TEST_FILE") {
        testFile = extractStaticStrings(node.initializer);
      } else if (name === "SOURCE_FILE") {
        sourceFile = extractStaticStrings(node.initializer);
      } else if (
        name === "FEATURES_ROOT" ||
        name === "SCAN_ROOTS" ||
        name === "SCANNED_ROOTS" ||
        name === "ROOTS"
      ) {
        const extracted = extractStaticStrings(node.initializer);
        if (extracted.static) roots.push(...extracted.values);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return { rules, testFile, sourceFile, roots };
}

function rootCoveredBy(baseRoot, headRoots) {
  const norm = (value) => value.replace(/\/+$/u, "");
  const target = norm(baseRoot);
  return headRoots.some((candidate) => {
    const c = norm(candidate);
    return target === c || target.startsWith(`${c}/`);
  });
}

export function feStoreApiRatchetRegressions(baseSource, headSource) {
  if (baseSource === null || headSource === null) return [];
  const base = extractFeRatchetConfig(baseSource);
  const head = extractFeRatchetConfig(headSource);
  const issues = [];

  for (const [id, baseRule] of base.rules) {
    const headRule = head.rules.get(id);
    if (!headRule) {
      issues.push(`scripts/fe-store-api-ratchet.mjs: rule "${id}" was removed`);
      continue;
    }
    if (baseRule.pattern !== headRule.pattern) {
      issues.push(
        `scripts/fe-store-api-ratchet.mjs: rule "${id}" pattern was modified`,
      );
    }
    if (baseRule.allowed && headRule.allowed) {
      if (!isAllowedSubset(baseRule.allowed, headRule.allowed)) {
        issues.push(
          `scripts/fe-store-api-ratchet.mjs: rule "${id}" allow-list was widened`,
        );
      }
    } else if (!baseRule.allowed && headRule.allowed) {
      issues.push(
        `scripts/fe-store-api-ratchet.mjs: rule "${id}" added an allow-list`,
      );
    }
  }

  if (base.testFile) {
    if (
      !head.testFile ||
      !head.testFile.static ||
      !base.testFile.static ||
      !isRegexPatternSubset(base.testFile.values, head.testFile.values)
    ) {
      issues.push(
        "scripts/fe-store-api-ratchet.mjs: TEST_FILE exclusion pattern was widened",
      );
    }
  }

  if (base.sourceFile) {
    if (
      !head.sourceFile ||
      !head.sourceFile.static ||
      !base.sourceFile.static ||
      !isRegexPatternSubset(head.sourceFile.values, base.sourceFile.values)
    ) {
      issues.push(
        "scripts/fe-store-api-ratchet.mjs: SOURCE_FILE pattern was narrowed",
      );
    }
  }

  for (const baseRoot of base.roots) {
    if (!rootCoveredBy(baseRoot, head.roots)) {
      issues.push(
        `scripts/fe-store-api-ratchet.mjs: scanned root "${baseRoot}" was removed or narrowed`,
      );
    }
  }

  return issues;
}
