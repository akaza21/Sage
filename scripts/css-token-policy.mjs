import {
  lineAt,
  maskCssCommentsAndStrings,
  readSourceFiles,
} from "./lib/css-source.mjs";

const DEFINITION = /(?:^|[{;\s])(--[a-z0-9_-]+)\s*:/giu;
// A read with a fallback (`var(--x, …)`) is allowed to stay undefined.
const READ_WITHOUT_FALLBACK = /var\(\s*(--[a-z0-9_-]+)\s*\)/giu;
// Script sets a property by its literal name: `style={{ "--w": … }}` or
// `style.setProperty("--w", …)`.
const SCRIPT_NAME = /["'`](--[a-z0-9_-]+)["'`]/giu;

/**
 * Every `var(--x)` with no fallback must name a property some stylesheet
 * defines, or one the app sets from script by its literal name. A read of an
 * undefined property computes to the initial value, so the declaration
 * silently does nothing (a border that never draws).
 */
export function undefinedCustomProperties(cssFiles, scriptFiles) {
  const defined = new Set();
  const reads = [];
  for (const { relativePath, source } of cssFiles) {
    // Comments and quoted strings can neither define nor read a property.
    const { masked } = maskCssCommentsAndStrings(source);
    for (const match of masked.matchAll(DEFINITION)) defined.add(match[1]);
    for (const match of masked.matchAll(READ_WITHOUT_FALLBACK)) {
      reads.push({
        line: lineAt(masked, match.index),
        name: match[1],
        relativePath,
      });
    }
  }
  for (const { source } of scriptFiles) {
    for (const match of source.matchAll(SCRIPT_NAME)) defined.add(match[1]);
  }
  return reads
    .filter(({ name }) => !defined.has(name))
    .sort(
      (left, right) =>
        left.relativePath.localeCompare(right.relativePath) ||
        left.line - right.line,
    );
}

export async function cssTokenPolicyErrors(root, cssFiles, scriptFiles) {
  const undefinedReads = undefinedCustomProperties(
    await readSourceFiles(root, cssFiles),
    await readSourceFiles(root, scriptFiles),
  );
  return undefinedReads.map(
    ({ line, name, relativePath }) =>
      `${relativePath}:${line} reads var(${name}), which no stylesheet defines and no script sets; define it, use an existing token, or give var() a fallback.`,
  );
}
