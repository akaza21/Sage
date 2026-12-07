// Production Rust source rules that read masked, cfg(test)-stripped code:
// unbounded std MPSC channels (CS-9, NEW-IS-2), single-String error newtypes
// (NEW-IS-3), and direct SQLite access outside the store crates (NEW-RS-1).

import path from "node:path";

import { isRustTestPath, rustProductionCode } from "./lib/rust-source.mjs";

function relativePath(file) {
  return file.split(path.sep).join("/").replace(/^\.\//u, "");
}

const RUST_SOURCE = /^(?:src-tauri\/src|crates\/[^/]+\/src)\/.+\.rs$/u;
const RUST_TEST_FILE = /(?:^|\/)tests(?:\/|\.rs$)|_tests\.rs$/u;

const ANY_RUST_SOURCE = /^(?:src-tauri|crates\/[^/]+)\/.+\.rs$/u;

// `fixtureTrees` keeps the fixture and test-support trees (and cfg(test)-
// declared modules) in scope; cfg(test) items are always stripped.
function productionRustSource(file, source, testOnly, fixtureTrees = false) {
  const rel = relativePath(file);
  const scope = fixtureTrees ? ANY_RUST_SOURCE : RUST_SOURCE;
  if (!scope.test(rel) || RUST_TEST_FILE.test(rel)) return null;
  if (!fixtureTrees && (isRustTestPath(rel) || testOnly.has(rel))) return null;
  return { rel, code: rustProductionCode(source) };
}

function splitTopLevel(text) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    if (text[i] === "{") depth += 1;
    else if (text[i] === "}") depth -= 1;
    else if (text[i] === "," && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts.map((part) => part.trim()).filter(Boolean);
}

// Expands one `use` tree (the text between `use` and `;`) into its leaf
// paths, each with the local name it binds: `std::sync::{mpsc::{channel as
// ch, Sender}, Arc}` yields `std::sync::mpsc::channel` bound to `ch`, and so on.
export function expandRustUseTree(tree, prefix = "") {
  const text = tree.replace(/\s+/gu, " ").trim().replace(/^::/u, "");
  const brace = text.indexOf("{");
  if (brace >= 0 && text.endsWith("}")) {
    const head = text
      .slice(0, brace)
      .replace(/::\s*$/u, "")
      .trim();
    const base = head ? `${prefix}${head}::` : prefix;
    return splitTopLevel(text.slice(brace + 1, -1)).flatMap((part) =>
      expandRustUseTree(part, base),
    );
  }
  const alias = /^(.*?)\s+as\s+(\w+)$/u.exec(text);
  const leaf = (alias ? alias[1] : text).replace(/\s+/gu, "");
  const full = leaf === "self" ? prefix.replace(/::$/u, "") : prefix + leaf;
  const local = alias ? alias[2] : full.split("::").at(-1);
  return [{ path: full, local }];
}

const USE_STATEMENT = /(?<![\w:])(?:pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+);/gu;

function importedPaths(code) {
  return [...code.matchAll(USE_STATEMENT)].flatMap((match) =>
    expandRustUseTree(match[1]),
  );
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

const TURBOFISH = String.raw`(?:\s*::\s*<[^;{}]*?>)?`;
const QUALIFIED_STD_CHANNEL = new RegExp(
  String.raw`\bmpsc\s*::\s*channel${TURBOFISH}\s*\(\s*\)`,
  "u",
);

// CS-9 / NEW-IS-2: `mpsc::channel()`, `mpsc::channel::<T>()`, and a bare
// `channel()` / `channel::<T>()` bound by `use std::sync::mpsc::channel`
// (or a grouped / aliased import of it) are unbounded std channels.
// Fixture trees stay in scope, as they were before cfg(feature) splitting.
export function unboundedStdChannelErrors(file, source) {
  const production = productionRustSource(file, source, new Set(), true);
  if (!production) return [];
  const { rel, code } = production;
  const message = `${rel} contains forbidden unbounded std MPSC channel (use mpsc::sync_channel).`;
  if (QUALIFIED_STD_CHANNEL.test(code)) return [message];
  const localNames = importedPaths(code)
    .filter((entry) => entry.path === "std::sync::mpsc::channel")
    .map((entry) => entry.local);
  for (const name of new Set(localNames)) {
    const call = new RegExp(
      String.raw`(?<![\w:.])${escapeRegExp(name)}${TURBOFISH}\s*\(\s*\)`,
      "u",
    );
    if (call.test(code)) return [message];
  }
  return [];
}

const CRATE_SOURCE = /^crates\/[^/]+\/src\/.+\.rs$/u;
const STRING_ERROR_NEWTYPE =
  /\bstruct\s+(\w*Error)\s*\(\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:(?:::)?(?:std|alloc)::string::)?String\s*,?\s*\)\s*;/gu;

// NEW-IS-3: `struct FooError(String)` / `pub struct FooError(pub String)` is an
// untyped error in disguise; give the error typed variants instead.
export function stringErrorNewtypeErrors(file, source, testOnly = new Set()) {
  const production = productionRustSource(file, source, testOnly);
  if (!production || !CRATE_SOURCE.test(production.rel)) return [];
  return [...production.code.matchAll(STRING_ERROR_NEWTYPE)].map(
    (match) =>
      `${production.rel} declares single-String error newtype ${match[1]}; give it typed variants instead of wrapping a String.`,
  );
}

// Crates that own SQLite access; every other production module goes through
// their typed store APIs.
export const SQLITE_OWNER_CRATES = new Set([
  "crates/sage-db",
  "crates/sage-acp-store",
  "crates/sage-workbench-store",
]);

const DIRECT_SQLITE_PATH =
  /(?<![\w:])(?:::)?rusqlite\b|\bsage_db\s*::\s*(?:rusqlite\b|Connection\b)/u;

function isSqlitePath(usePath) {
  return (
    usePath === "rusqlite" ||
    usePath.startsWith("rusqlite::") ||
    usePath === "sage_db::rusqlite" ||
    usePath.startsWith("sage_db::rusqlite::") ||
    usePath === "sage_db::Connection"
  );
}

// NEW-RS-1: production Rust outside the SQLite owner crates may not name
// `rusqlite`, `sage_db::rusqlite`, or `sage_db::Connection`.
export function directSqliteErrors(file, source, testOnly = new Set()) {
  const production = productionRustSource(file, source, testOnly);
  if (!production) return [];
  const crateRoot = /^crates\/[^/]+/u.exec(production.rel)?.[0];
  if (crateRoot && SQLITE_OWNER_CRATES.has(crateRoot)) return [];
  const viaUse = importedPaths(production.code).some((entry) =>
    isSqlitePath(entry.path),
  );
  if (!viaUse && !DIRECT_SQLITE_PATH.test(production.code)) return [];
  return [
    `${production.rel} uses rusqlite or sage_db::Connection directly; route SQL through sage-acp-store or sage-workbench-store.`,
  ];
}

// Production sites another Wave 1 change is removing (W1-C: error newtypes;
// W1-B: direct SQLite). Each list may only shrink: a listed file that no
// longer hits fails as stale, so it must be deleted here when the fix lands.
export const PENDING_STRING_ERROR_NEWTYPE_FILES = new Set([
  "crates/sage-acp-service/src/error.rs",
  "crates/sage-browser/src/error.rs",
]);

export const PENDING_DIRECT_SQLITE_FILES = new Set([
  "crates/sage-acp-runtime/src/turn_workspace/edit_scope.rs",
  "crates/sage-acp-runtime/src/turn_workspace/ledger.rs",
  "crates/sage-acp-runtime/src/turn_workspace/terminal_capture.rs",
  "crates/sage-acp-service/src/service/child_transcript.rs",
  "crates/sage-acp-service/src/service/file_snapshot.rs",
  "crates/sage-acp-service/src/service/handoff_context.rs",
  "crates/sage-acp-service/src/service/project_roots.rs",
  "crates/sage-acp-service/src/service/renderer_recreation.rs",
  "crates/sage-acp-service/src/transcript_quote.rs",
  "crates/sage-browser/src/browsing_history.rs",
  "crates/sage-browser/src/browsing_history/store.rs",
  "crates/sage-browser/src/browsing_history/writer.rs",
  "crates/sage-browser/src/error.rs",
  "crates/sage-browser/src/passwords.rs",
  "crates/sage-browser/src/passwords/store.rs",
  "crates/sage-browser/src/pinned_apps/store.rs",
  "crates/sage-images/src/gc.rs",
  "crates/sage-images/src/sent.rs",
  "crates/sage-images/src/store.rs",
  "src-tauri/src/acp/renderer_recreation/lifecycle.rs",
  "src-tauri/src/commands/acp/background_output.rs",
]);

// Runs `rule` over every source and returns its errors, minus files in
// `pending`; pending files that no longer hit are reported as stale.
export function pendingRuleErrors(sources, rule, pending, label, testOnly) {
  const errors = [];
  const hitFiles = new Set();
  for (const [file, source] of sources) {
    const hits = rule(file, source, testOnly);
    if (hits.length === 0) continue;
    const rel = relativePath(file);
    hitFiles.add(rel);
    if (!pending.has(rel)) errors.push(...hits);
  }
  for (const file of [...pending].sort()) {
    if (!hitFiles.has(file)) {
      errors.push(
        `${file} no longer has a pending ${label} site; delete it from the pending list in scripts/rust-source-policy.mjs.`,
      );
    }
  }
  return errors;
}
