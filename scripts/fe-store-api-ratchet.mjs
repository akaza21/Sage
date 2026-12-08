// FE-12 / FE-16 store and native-API ratchet for `src/features/`, `src/shell/`,
// and `src/app/`.
//
// Production code reaches the workbench store only through `src/app/store.ts`,
// `src/app/workbenchReads.ts`, named selector modules under `state/selectors.ts`
// or `state/*Selectors.ts`, or feature slice definitions (`state/*Slice.ts`).
// Generic store alias hooks (`use*Workbench`, `*TransitionStore`, `use*Slice`,
// `get*Slice`) are forbidden everywhere. Desktop IPC (`invokeNative`) is
// permitted only in `src/features/<feature>/api/` (and `src/ports/`/`src/services/`
// outside the scanned layers). Tests are exempt: they fake the native IPC edge
// and seed store state directly.
//
// Self-contained on purpose: no other repo script is imported.

import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

export const FEATURES_ROOT = "src/features";
export const SCANNED_ROOTS = ["src/features", "src/shell", "src/app"];

/** Each rule's allowed count is zero; the ratchet never admits a baseline. */
export const RULES = [
  {
    id: "useWorkbenchStore",
    pattern: /\buseWorkbenchStore\b/u,
    allowed: (rel) =>
      /^(?:src\/app\/(?:store|workbenchReads)\.ts|src\/shell\/state\/(?:selectors|[A-Za-z0-9]*Selectors)\.tsx?|src\/features\/[^/]+\/state\/(?:selectors|[A-Za-z0-9]*Selectors|[A-Za-z0-9]*Slice)\.tsx?)$/u.test(
        rel,
      ),
    hint: "read and write through named selectors in workbenchReads.ts or state/selectors.ts",
  },
  {
    id: "storeAlias",
    pattern:
      /\b(?:use[A-Z][A-Za-z0-9]*Workbench|[a-z][A-Za-z0-9]*TransitionStore|use[A-Z][A-Za-z0-9]*Slice|get[A-Z][A-Za-z0-9]*Slice)\b/u,
    allowed: () => false,
    hint: "export and call concrete named selectors instead of store alias hooks",
  },
  {
    id: "invokeNative",
    pattern: /\binvokeNative\b/u,
    allowed: (rel) => /^src\/features\/[^/]+\/api\//u.test(rel),
    hint: "call the desktop runtime through a typed port or feature api/ module",
  },
];

const SOURCE_FILE = /\.(?:ts|tsx)$/u;
const TEST_FILE = /\.(?:test|spec|fixture)\.tsx?$|\.d\.ts$|\/__tests__\//u;

function toPosix(filePath) {
  return filePath.split(path.sep).join("/");
}

/** True for production TypeScript under `src/features/`, `src/shell/`, or `src/app/`. */
export function isTrackedProductionFile(rel) {
  const posix = toPosix(rel);
  return (
    SCANNED_ROOTS.some((root) => posix.startsWith(`${root}/`)) &&
    SOURCE_FILE.test(posix) &&
    !TEST_FILE.test(posix)
  );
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

/** Every rule violation in one production file under the scanned roots. */
export function scanSource(rel, source) {
  const posix = toPosix(rel);
  if (!isTrackedProductionFile(posix)) return [];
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

/** Scans `src/features/`, `src/shell/`, and `src/app/` under `root`. */
export async function runRatchet(root) {
  const collected = [];
  for (const dir of SCANNED_ROOTS) {
    await walk(path.join(root, dir), root, collected);
  }
  const files = collected.filter(isTrackedProductionFile);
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
    `fe-store-api ratchet: scanned ${scanned} production files in ${SCANNED_ROOTS.map((r) => `${r}/`).join(", ")}`,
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
