// Shared Rust source helpers for the policy scripts: literal/comment masking,
// cfg(test) splitting, and test-only module classification. Offsets and
// newlines survive masking, so callers can map masked matches back to source.

import path from "node:path";

const RUST_FLAT_TOKEN =
  /r(#+)?"[\s\S]*?"\1|b?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\x[0-9a-fA-F]{2}|\\u\{[0-9a-fA-F]+\}|\\.|[^'\\])'|\/\/[^\n]*/uy;

function blank(token) {
  return token.replace(/[^\n]/gu, " ");
}

// Rust block comments nest, so each `/*` needs its own `*/`. An unterminated
// comment runs to the end of the source.
function blockCommentEnd(source, start) {
  let depth = 0;
  let index = start;
  while (index < source.length) {
    if (source.startsWith("/*", index)) {
      depth += 1;
      index += 2;
    } else if (source.startsWith("*/", index)) {
      depth -= 1;
      index += 2;
      if (depth === 0) return index;
    } else {
      index += 1;
    }
  }
  return source.length;
}

export function maskRustLiteralsAndComments(source) {
  let masked = "";
  let index = 0;
  while (index < source.length) {
    if (source.startsWith("/*", index)) {
      const end = blockCommentEnd(source, index);
      masked += blank(source.slice(index, end));
      index = end;
      continue;
    }
    RUST_FLAT_TOKEN.lastIndex = index;
    const token = RUST_FLAT_TOKEN.exec(source)?.[0];
    if (token) {
      masked += blank(token);
      index += token.length;
    } else {
      masked += source[index];
      index += 1;
    }
  }
  return masked;
}

// Cargo features that only test and fixture builds enable: release builds
// never turn them on (scripts/cargo-test-support-policy.mjs and
// scripts/cargo-feature-policy.mjs keep them out of production defaults).
const TEST_GATE_FEATURES = new Set(["test-support", "fixture", "acp-fixture"]);

const CFG_TOKEN =
  /\s*(?:([A-Za-z_][A-Za-z0-9_]*)|"((?:\\.|[^"\\])*)"|([(),=]))/uy;

function tokenizeCfg(text) {
  const tokens = [];
  let index = 0;
  while (index < text.length) {
    CFG_TOKEN.lastIndex = index;
    const match = CFG_TOKEN.exec(text);
    if (!match) {
      if (/^\s*$/u.test(text.slice(index))) break;
      return null;
    }
    if (match[1] !== undefined) tokens.push({ ident: match[1] });
    else if (match[2] !== undefined) tokens.push({ string: match[2] });
    else tokens.push({ punct: match[3] });
    index = CFG_TOKEN.lastIndex;
  }
  return tokens;
}

const FALSE = 0;
const UNKNOWN = 1;
const TRUE = 2;

// Evaluates a cfg predicate in Kleene logic with `test` (and, when
// `includeTestFeatures` is true, TEST_GATE_FEATURES) off and every other
// option unknown. FALSE means the gated code compiles only under those gates.
function evaluateCfgTokens(tokens, { includeTestFeatures = true } = {}) {
  let index = 0;
  function predicate() {
    const head = tokens[index];
    if (!head?.ident) throw new Error("cfg: expected identifier");
    index += 1;
    if (tokens[index]?.punct === "=") {
      index += 1;
      const value = tokens[index];
      if (value?.string === undefined) throw new Error("cfg: expected string");
      index += 1;
      return includeTestFeatures &&
        head.ident === "feature" &&
        TEST_GATE_FEATURES.has(value.string)
        ? FALSE
        : UNKNOWN;
    }
    if (tokens[index]?.punct !== "(") {
      return head.ident === "test" ? FALSE : UNKNOWN;
    }
    index += 1;
    const values = [];
    while (tokens[index]?.punct !== ")") {
      values.push(predicate());
      if (tokens[index]?.punct === ",") index += 1;
      else if (tokens[index]?.punct !== ")") throw new Error("cfg: bad list");
    }
    index += 1;
    if (head.ident === "all") return Math.min(TRUE, ...values);
    if (head.ident === "any") return Math.max(FALSE, ...values);
    if (head.ident === "not" && values.length === 1) return TRUE - values[0];
    return UNKNOWN;
  }
  const result = predicate();
  if (index !== tokens.length) throw new Error("cfg: trailing tokens");
  return result;
}

// True when a cfg predicate (the text inside `cfg(...)`) holds only in test
// or fixture builds: `test`, `any(test, feature = "test-support")`,
// `feature = "fixture"`, `all(windows, feature = "fixture")`, and so on.
export function isTestOnlyCfgPredicate(
  text,
  { includeTestFeatures = true } = {},
) {
  const tokens = tokenizeCfg(text);
  if (!tokens || tokens.length === 0) return false;
  try {
    return evaluateCfgTokens(tokens, { includeTestFeatures }) === FALSE;
  } catch {
    return false;
  }
}

export function isStrictCfgTestPredicate(text) {
  return isTestOnlyCfgPredicate(text, { includeTestFeatures: false });
}

const CFG_ATTRIBUTE = /^#\s*!?\s*\[\s*cfg\s*\(([\s\S]*)\)\s*\]$/u;

// True for a `#[cfg(...)]` or `#![cfg(...)]` attribute whose predicate is
// test-only. `cfg_attr` and every other attribute return false.
export function isTestOnlyCfgAttribute(
  attribute,
  { includeTestFeatures = true } = {},
) {
  const predicate = CFG_ATTRIBUTE.exec(attribute.trim())?.[1];
  return (
    predicate !== undefined &&
    isTestOnlyCfgPredicate(predicate, { includeTestFeatures })
  );
}

export function isStrictCfgTestAttribute(attribute) {
  return isTestOnlyCfgAttribute(attribute, { includeTestFeatures: false });
}

const ATTRIBUTE = String.raw`#\s*\[[^\]]*\]`;
const VISIBILITY = String.raw`(?:pub(?:\s*\([^)]*\))?\s+)?`;
const ATTRIBUTED_ITEM = new RegExp(
  `((?:${ATTRIBUTE}\\s*)+)${VISIBILITY}(?:unsafe\\s+|async\\s+|const\\s+|extern\\s+)*(?:(?:mod|fn|struct|enum|union|impl|trait|type|const|static|use)\\b|macro_rules!)`,
  "gu",
);

function attributesIn(text) {
  return text.match(/#\s*\[[^\]]*\]/gu) ?? [];
}

// Returns the end offset of the item starting at `start` in masked source:
// the first `;` outside brackets, or the close of the first top-level brace
// group (plus a trailing `;`, as in `static X: T = T { .. };`).
function itemEnd(masked, start) {
  let depth = 0;
  let index = start;
  while (index < masked.length) {
    const char = masked[index];
    if (char === "(" || char === "[") depth += 1;
    else if (char === ")" || char === "]") depth -= 1;
    else if (char === ";" && depth === 0) return index + 1;
    else if (char === "{" && depth === 0) {
      let braces = 1;
      index += 1;
      while (index < masked.length && braces > 0) {
        if (masked[index] === "{") braces += 1;
        else if (masked[index] === "}") braces -= 1;
        index += 1;
      }
      const rest = /^\s*;/u.exec(masked.slice(index, index + 64));
      return rest ? index + rest[0].length : index;
    }
    index += 1;
  }
  return masked.length;
}

// Splits Rust source into production and test-only parts. Inline test
// modules and items gated by a test-only cfg (see isTestOnlyCfgPredicate)
// count as test code; production code that follows them stays production.
// Cfg predicates are read from `source`, so pass unmasked source.
export function splitRustTestItems(
  source,
  { includeTestFeatures = true } = {},
) {
  const masked = maskRustLiteralsAndComments(source);
  const isTestAttr = includeTestFeatures
    ? isTestOnlyCfgAttribute
    : isStrictCfgTestAttribute;
  let production = "";
  let test = "";
  let previous = 0;
  for (const match of masked.matchAll(ATTRIBUTED_ITEM)) {
    if (match.index < previous) continue;
    const attributeText = source.slice(
      match.index,
      match.index + match[1].length,
    );
    if (!attributesIn(attributeText).some(isTestAttr)) continue;
    const end = itemEnd(masked, match.index + match[0].length);
    production += source.slice(previous, match.index);
    test += `\n${source.slice(match.index, end)}`;
    previous = end;
  }
  production += source.slice(previous);
  return { production, test };
}

// Strips only strictly `#[cfg(test)]`-gated items (leaving code compiled under
// `feature = "test-support"`, `feature = "fixture"`, `feature = "acp-fixture"`,
// or `any(test, feature = ...)` in `production` so the 400-line production cap
// still applies to feature-gated production modules).
export function splitRustCfgTestItems(source) {
  return splitRustTestItems(source, { includeTestFeatures: false });
}

// Production source with comments and literals masked and cfg(test) items
// removed, for pattern rules that must not see test-only code.
export function rustProductionCode(source) {
  return maskRustLiteralsAndComments(splitRustTestItems(source).production);
}

const DECLARED_MODULE = new RegExp(
  `((?:${ATTRIBUTE}\\s*)*)${VISIBILITY}mod\\s+(?:r#)?(\\w+)\\s*;`,
  "gu",
);
const PATH_ATTRIBUTE = /#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]/u;

function topLevelMask(masked) {
  let result = "";
  let depth = 0;
  for (let i = 0; i < masked.length; i += 1) {
    const ch = masked[i];
    if (ch === "{") {
      depth += 1;
      result += " ";
    } else if (ch === "}") {
      depth = Math.max(0, depth - 1);
      result += " ";
    } else if (depth > 0) {
      result += ch === "\n" ? "\n" : " ";
    } else {
      result += ch;
    }
  }
  return result;
}

// Lists the top-level out-of-line modules a file declares (`mod name;`), with
// the candidate files each may live in and whether its cfg is test-only.
export function declaredRustModules(file, source) {
  const masked = topLevelMask(maskRustLiteralsAndComments(source));
  const relative = file.split(path.sep).join("/");
  const directory = path.posix.dirname(relative);
  const base = path.posix.basename(relative, ".rs");
  const ownsDirectory = ["mod", "lib", "main"].includes(base);
  const childDirectory = ownsDirectory
    ? directory
    : path.posix.join(directory, base);
  const modules = [];
  for (const match of masked.matchAll(DECLARED_MODULE)) {
    const attributeText = source.slice(
      match.index,
      match.index + match[1].length,
    );
    const attributes = attributesIn(attributeText);
    const explicitPath = PATH_ATTRIBUTE.exec(attributeText)?.[1];
    const candidates = explicitPath
      ? [path.posix.normalize(path.posix.join(directory, explicitPath))]
      : [
          path.posix.join(childDirectory, `${match[2]}.rs`),
          path.posix.join(childDirectory, match[2], "mod.rs"),
        ];
    modules.push({
      name: match[2],
      candidates,
      cfgTest: attributes.some(isTestOnlyCfgAttribute),
    });
  }
  return modules;
}

// Paths whose modules exist only for tests and fixtures: the conventional
// test locations, the test-support and fixture crates, and the fixture,
// test-support, and wire replay/contract trees inside other crates.
const RUST_TEST_PATH =
  /^crates\/sage-test-(?:support|fixtures)\/|(?:^|\/)tests(?:\/|\.rs$)|_tests\.rs$|(?:^|\/)(?:fixture|fixtures|test_support)(?:\/|\.rs$)|(?:^|\/)[^/]*(?:wire_replay|wire_contract|store_fixtures)[^/]*(?:\/|\.rs$)/u;

export function isRustTestPath(file) {
  return RUST_TEST_PATH.test(file.split(path.sep).join("/"));
}

// True when nothing but private `use` items, inner attributes, and comments
// remains once cfg(test) items are removed: the file links no production
// code. `pub use` re-export facades and `mod` declarations stay production.
export function rustProductionIsEmpty(source) {
  const production = rustProductionCode(source)
    .replace(/#\s*!\s*\[[^\]]*\]/gu, "")
    .replace(/^\s*use\s[^;]*;/gmu, "");
  return production.trim().length === 0;
}

const INNER_CFG = /^\s*#\s*!\s*\[\s*cfg\s*\([^\]]*\]/gmu;

// True when the file carries a test-only inner `#![cfg(...)]` attribute.
function hasInnerTestOnlyCfg(source) {
  const masked = maskRustLiteralsAndComments(source);
  for (const match of masked.matchAll(INNER_CFG)) {
    const start = match.index + match[0].indexOf("#");
    const text = source.slice(start, match.index + match[0].length);
    if (isTestOnlyCfgAttribute(text)) return true;
  }
  return false;
}

// Returns the set of Rust files (repo-relative, `/`-separated) that compile
// only for tests: test paths, test-only `#![cfg(...)]` files, files whose production
// part is empty, files declared behind cfg(test), and every module declared
// below one of those.
export function rustTestOnlyFiles(sources) {
  const files = new Map(
    [...sources].map(([file, source]) => [
      file.split(path.sep).join("/"),
      source,
    ]),
  );
  const testOnly = new Set();
  const declarers = new Map();
  for (const [file, source] of files) {
    const declared = declaredRustModules(file, source).map((module) => ({
      ...module,
      file: module.candidates.find((candidate) => files.has(candidate)),
    }));
    for (const module of declared) {
      if (!module.file) continue;
      const list = declarers.get(module.file) ?? [];
      list.push({ parent: file, cfgTest: module.cfgTest });
      declarers.set(module.file, list);
    }
    if (
      isRustTestPath(file) ||
      hasInnerTestOnlyCfg(source) ||
      rustProductionIsEmpty(source)
    ) {
      testOnly.add(file);
    }
  }
  let changed = true;
  while (changed) {
    changed = false;
    for (const [file, parents] of declarers) {
      if (testOnly.has(file) || parents.length === 0) continue;
      if (parents.every((edge) => edge.cfgTest || testOnly.has(edge.parent))) {
        testOnly.add(file);
        changed = true;
      }
    }
  }
  return testOnly;
}

// A file whose header marks it as generated: a `// @generated` (or block
// comment) line among its first five lines.
export function isGeneratedSource(source) {
  return source
    .split(/\r?\n/u, 5)
    .some((line) => /^\s*(?:\/\/+|\/\*+|\*)\s*@generated\b/u.test(line));
}
