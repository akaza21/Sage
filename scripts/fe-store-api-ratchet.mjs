// FE-12 / FE-16 store and native-API ratchet for `src/features/`.
//
// Feature code reaches the workbench store only through its own
// `state/selectors.ts` (or a `state/*Slice.ts` that defines the slice), and
// reaches the desktop runtime only through `state/` or `api/` modules. Every
// other production module in `src/features/` must name neither
// `useWorkbenchStore` nor `invokeNative`. Tests are exempt: they fake the
// native IPC edge and seed store state directly.
//
// Self-contained on purpose: no other repo script is imported.

import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const FEATURES_ROOT = "src/features";

/** Each rule's allowed count is zero; the ratchet never admits a baseline. */
export const RULES = [
  {
    id: "useWorkbenchStore",
    pattern: /\buseWorkbenchStore\b/u,
    allowed: (rel) =>
      /\/state\/(?:selectors|[A-Za-z0-9]*Slice)\.tsx?$/u.test(rel),
    hint: "read and write through the feature's state/selectors.ts",
  },
  {
    id: "invokeNative",
    pattern: /\binvokeNative\b/u,
    allowed: (rel) => /\/(?:state|api)\//u.test(rel),
    hint: "call the desktop runtime through the feature's api/ module",
  },
];

const SOURCE_FILE = /\.(?:ts|tsx)$/u;
const TEST_FILE = /\.(?:test|spec|fixture)\.tsx?$|\.d\.ts$|\/__tests__\//u;

function toPosix(filePath) {
  return filePath.split(path.sep).join("/");
}

/** True for production TypeScript under `src/features/`. */
export function isFeatureProductionFile(rel) {
  const posix = toPosix(rel);
  return (
    posix.startsWith(`${FEATURES_ROOT}/`) &&
    SOURCE_FILE.test(posix) &&
    !TEST_FILE.test(posix)
  );
}

/**
 * Blanks comments and string contents so an identifier named only in a
 * comment or a message does not count, while line numbers stay intact.
 * Template literals keep their `${...}` expressions, which are code.
 */
export function stripCommentsAndStrings(source) {
  let out = "";
  let i = 0;
  const templateDepth = [];
  const blank = (text) => text.replace(/[^\n]/gu, " ");
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === "/" && next === "/") {
      const end = source.indexOf("\n", i);
      const stop = end === -1 ? source.length : end;
      out += blank(source.slice(i, stop));
      i = stop;
    } else if (ch === "/" && next === "*") {
      const end = source.indexOf("*/", i + 2);
      const stop = end === -1 ? source.length : end + 2;
      out += blank(source.slice(i, stop));
      i = stop;
    } else if (ch === '"' || ch === "'") {
      let j = i + 1;
      while (j < source.length && source[j] !== ch && source[j] !== "\n") {
        j += source[j] === "\\" ? 2 : 1;
      }
      out += ch + blank(source.slice(i + 1, j)) + (source[j] ?? "");
      i = j + 1;
    } else if (ch === "`" || (ch === "}" && templateDepth.at(-1) === 0)) {
      if (ch === "}") templateDepth.pop();
      let j = i + 1;
      while (j < source.length && source[j] !== "`") {
        if (source[j] === "\\") j += 2;
        else if (source[j] === "$" && source[j + 1] === "{") break;
        else j += 1;
      }
      out += ch + blank(source.slice(i + 1, j));
      if (source[j] === "$") {
        out += "${";
        templateDepth.push(0);
        i = j + 2;
      } else {
        out += source[j] ?? "";
        i = j + 1;
      }
    } else {
      if (templateDepth.length > 0) {
        if (ch === "{") templateDepth[templateDepth.length - 1] += 1;
        else if (ch === "}") templateDepth[templateDepth.length - 1] -= 1;
      }
      out += ch;
      i += 1;
    }
  }
  return out;
}

/** Every rule violation in one production feature file. */
export function scanSource(rel, source) {
  const posix = toPosix(rel);
  if (!isFeatureProductionFile(posix)) return [];
  const lines = stripCommentsAndStrings(source).split("\n");
  const violations = [];
  for (const rule of RULES) {
    if (rule.allowed(posix)) continue;
    lines.forEach((line, index) => {
      if (rule.pattern.test(line)) {
        violations.push({ rule: rule.id, file: posix, line: index + 1 });
      }
    });
  }
  return violations;
}

async function walk(dir, root, files) {
  let entries;
  try {
    entries = await readdir(dir, { withFileTypes: true });
  } catch (error) {
    if (error?.code === "ENOENT") return files;
    throw error;
  }
  for (const entry of entries) {
    if (entry.name === "node_modules" || entry.name.startsWith(".")) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) await walk(full, root, files);
    else if (entry.isFile()) files.push(toPosix(path.relative(root, full)));
  }
  return files;
}

/** Scans `src/features/` under `root` and counts violations per rule. */
export async function runRatchet(root) {
  const files = (await walk(path.join(root, FEATURES_ROOT), root, [])).filter(
    isFeatureProductionFile,
  );
  const violations = [];
  for (const rel of files.sort()) {
    const source = await readFile(path.join(root, rel), "utf8");
    violations.push(...scanSource(rel, source));
  }
  const counts = Object.fromEntries(RULES.map((rule) => [rule.id, 0]));
  for (const violation of violations) counts[violation.rule] += 1;
  return { scanned: files.length, counts, violations };
}

export function formatReport({ scanned, counts, violations }) {
  const lines = [
    `fe-store-api ratchet: scanned ${scanned} production files in ${FEATURES_ROOT}/`,
    ...RULES.map(
      (rule) =>
        `  ${rule.id}: ${counts[rule.id]} direct reference(s) outside allowed modules (allowed 0)`,
    ),
  ];
  for (const violation of violations) {
    const rule = RULES.find((candidate) => candidate.id === violation.rule);
    lines.push(
      `  ${violation.file}:${violation.line} names ${violation.rule}; ${rule.hint}.`,
    );
  }
  return lines.join("\n");
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const result = await runRatchet(root);
  const report = formatReport(result);
  if (result.violations.length > 0) {
    console.error(report);
    process.exitCode = 1;
  } else {
    console.log(report);
  }
}
