// Low-level regex alternative expansion and TypeScript AST static extractors
// shared by scripts/lib/guardrail-diff.mjs.

import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
export const ts = require("typescript");

const MAX_EXPANDED_ALTERNATIVES = 256;

export function propertyNameText(node) {
  if (ts.isIdentifier(node) || ts.isStringLiteral(node)) return node.text;
  return null;
}

function splitTopLevelPipe(pattern) {
  const parts = [];
  let start = 0;
  let depth = 0;
  let inCharClass = false;
  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i];
    if (ch === "\\") {
      i += 1;
      continue;
    }
    if (inCharClass) {
      if (ch === "]") inCharClass = false;
      continue;
    }
    if (ch === "[") {
      inCharClass = true;
    } else if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth < 0) return null;
    } else if (ch === "|" && depth === 0) {
      parts.push(pattern.slice(start, i));
      start = i + 1;
    }
  }
  if (depth !== 0 || inCharClass) return null;
  parts.push(pattern.slice(start));
  return parts;
}

function findExpandableNonCapturingGroup(pattern) {
  let inCharClass = false;
  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i];
    if (ch === "\\") {
      i += 1;
      continue;
    }
    if (inCharClass) {
      if (ch === "]") inCharClass = false;
      continue;
    }
    if (ch === "[") {
      inCharClass = true;
      continue;
    }
    if (pattern.startsWith("(?:", i)) {
      let depth = 1;
      let innerInClass = false;
      let j = i + 3;
      while (j < pattern.length && depth > 0) {
        const c = pattern[j];
        if (c === "\\") {
          j += 2;
          continue;
        }
        if (innerInClass) {
          if (c === "]") innerInClass = false;
        } else if (c === "[") {
          innerInClass = true;
        } else if (c === "(") {
          depth += 1;
        } else if (c === ")") {
          depth -= 1;
          if (depth === 0) break;
        }
        j += 1;
      }
      if (depth !== 0) return { error: true };
      const next = pattern[j + 1];
      const quantified =
        next === "?" || next === "*" || next === "+" || next === "{";
      if (!quantified) {
        const inner = pattern.slice(i + 3, j);
        const branches = splitTopLevelPipe(inner);
        if (branches && branches.length > 1) {
          return { start: i, end: j + 1, branches };
        }
      }
    }
  }
  return null;
}

export function expandRegexAlternatives(pattern) {
  if (typeof pattern !== "string") return null;
  const top = splitTopLevelPipe(pattern);
  if (!top) return null;
  const queue = [...top];
  const expanded = new Set();
  while (queue.length > 0) {
    const current = queue.pop();
    const group = findExpandableNonCapturingGroup(current);
    if (group?.error) return null;
    if (!group) {
      expanded.add(current);
      if (expanded.size > MAX_EXPANDED_ALTERNATIVES) return null;
      continue;
    }
    const prefix = current.slice(0, group.start);
    const suffix = current.slice(group.end);
    for (const branch of group.branches) {
      queue.push(`${prefix}${branch}${suffix}`);
      if (queue.length + expanded.size > MAX_EXPANDED_ALTERNATIVES) {
        return null;
      }
    }
  }
  return expanded;
}

export function isRegexPatternSubset(basePatterns, headPatterns) {
  if (
    basePatterns.length === headPatterns.length &&
    basePatterns.every((value, index) => value === headPatterns[index])
  ) {
    return true;
  }
  if (headPatterns.length === 0) return true;
  if (basePatterns.length === 0) return false;
  const baseSet = new Set();
  for (const pattern of basePatterns) {
    const expanded = expandRegexAlternatives(pattern);
    if (!expanded) return false;
    for (const item of expanded) baseSet.add(item);
  }
  const headSet = new Set();
  for (const pattern of headPatterns) {
    const expanded = expandRegexAlternatives(pattern);
    if (!expanded) return false;
    for (const item of expanded) headSet.add(item);
  }
  return [...headSet].every((item) => baseSet.has(item));
}

export function unwrapParens(node) {
  let current = node;
  while (current && ts.isParenthesizedExpression(current)) {
    current = current.expression;
  }
  return current;
}

export function regexSourceFromLiteral(node) {
  const text = node.text;
  const lastSlash = text.lastIndexOf("/");
  if (!text.startsWith("/") || lastSlash <= 0) return null;
  return text.slice(1, lastSlash);
}

export function evalStaticNumber(node) {
  const expr = unwrapParens(node);
  if (!expr) return null;
  if (ts.isNumericLiteral(expr)) {
    const value = Number(expr.text);
    return Number.isFinite(value) ? value : null;
  }
  if (ts.isPrefixUnaryExpression(expr)) {
    const inner = evalStaticNumber(expr.operand);
    if (inner === null) return null;
    if (expr.operator === ts.SyntaxKind.MinusToken) return -inner;
    if (expr.operator === ts.SyntaxKind.PlusToken) return inner;
    return null;
  }
  if (ts.isBinaryExpression(expr)) {
    const left = evalStaticNumber(expr.left);
    const right = evalStaticNumber(expr.right);
    if (left === null || right === null) return null;
    if (expr.operatorToken.kind === ts.SyntaxKind.AsteriskToken) {
      return left * right;
    }
    if (expr.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      return left + right;
    }
    if (expr.operatorToken.kind === ts.SyntaxKind.MinusToken) {
      return left - right;
    }
  }
  return null;
}

export function extractStaticStrings(node) {
  const expr = unwrapParens(node);
  if (!expr) return { static: false };
  if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) {
    return { static: true, values: [expr.text] };
  }
  if (ts.isRegularExpressionLiteral(expr)) {
    const source = regexSourceFromLiteral(expr);
    return source === null
      ? { static: false }
      : { static: true, values: [source] };
  }
  if (ts.isArrayLiteralExpression(expr)) {
    const values = [];
    for (const el of expr.elements) {
      const part = extractStaticStrings(el);
      if (!part.static) return { static: false };
      values.push(...part.values);
    }
    return { static: true, values };
  }
  if (
    ts.isNewExpression(expr) &&
    ts.isIdentifier(expr.expression) &&
    expr.expression.text === "Set"
  ) {
    if (!expr.arguments || expr.arguments.length === 0) {
      return { static: true, values: [] };
    }
    if (expr.arguments.length === 1) {
      return extractStaticStrings(expr.arguments[0]);
    }
  }
  return { static: false };
}

export function normalizeNodeText(node, sf) {
  return node.getText(sf).replace(/\s+/gu, " ").trim();
}
