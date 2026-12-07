// Target-specific dependency hygiene (CS-15). `cargo machete` reads only the
// top-level dependency tables, so a `[target.'cfg(..)'.dependencies]` entry
// can go stale unnoticed. Every target-table dependency of a workspace member
// must be named (by its library crate name) in one of that member's Rust
// targets (src/, build.rs, tests/, benches/, examples/; optional normal deps
// may serve feature-gated test targets), unless it is reached only through
// macro expansion and listed below.

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";

import { maskRustLiteralsAndComments } from "./lib/rust-source.mjs";

// [member, dependency] -> why no source token names it.
export const TARGET_DEPENDENCY_ALLOWLIST = new Map([
  [
    "sage-workspace windows-core",
    "#[windows::core::implement] expands to windows_core paths in resource_trash/platform/windows/progress_sink.rs",
  ],
]);

const LIB_KINDS = new Set(["lib", "rlib", "dylib", "proc-macro"]);

function libraryNames(metadata) {
  const names = new Map();
  for (const pkg of metadata.packages ?? []) {
    const lib = (pkg.targets ?? []).find((target) =>
      (target.kind ?? []).some((kind) => LIB_KINDS.has(kind)),
    );
    if (lib && !names.has(pkg.name)) names.set(pkg.name, lib.name);
  }
  return names;
}

function crateToken(name) {
  return name.replaceAll("-", "_");
}

function mentions(sources, token) {
  const pattern = new RegExp(`(?<![\\w])${token}(?![\\w])`, "u");
  return sources.some((source) => pattern.test(source));
}

// `sourcesFor(pkg)` returns the member's Rust sources.
export function targetDependencyErrors(
  metadata,
  sourcesFor,
  allowlist = TARGET_DEPENDENCY_ALLOWLIST,
) {
  const members = new Set(metadata.workspace_members ?? []);
  const libNames = libraryNames(metadata);
  const errors = [];
  const usedAllowlist = new Set();
  const packages = (metadata.packages ?? [])
    .filter((pkg) => members.has(pkg.id))
    .sort((a, b) => a.name.localeCompare(b.name));
  for (const pkg of packages) {
    let masked = null;
    for (const dep of pkg.dependencies ?? []) {
      if (!dep.target || dep.kind === "build") continue;
      const kind = dep.kind === "dev" ? "dev" : "normal";
      const key = `${pkg.name} ${dep.name}`;
      if (allowlist.has(key)) {
        usedAllowlist.add(key);
        continue;
      }
      masked ??= sourcesFor(pkg).map(maskRustLiteralsAndComments);
      const tokens = new Set([
        crateToken(dep.rename ?? dep.name),
        crateToken(libNames.get(dep.name) ?? dep.name),
      ]);
      if (![...tokens].some((token) => mentions(masked, token))) {
        errors.push(
          `${pkg.name} declares ${kind} target dependency ${dep.name} (${dep.target}) but none of its Rust sources names ${[...tokens].join(" or ")}; remove it or add a reviewed TARGET_DEPENDENCY_ALLOWLIST entry.`,
        );
      }
    }
  }
  for (const key of [...allowlist.keys()].sort()) {
    if (!usedAllowlist.has(key)) {
      errors.push(
        `TARGET_DEPENDENCY_ALLOWLIST entry "${key}" no longer matches a target dependency; delete it.`,
      );
    }
  }
  return errors;
}

const SOURCE_ROOTS = ["src", "build.rs", "tests", "benches", "examples"];

function rustFilesBelow(root) {
  if (!existsSync(root)) return [];
  if (statSync(root).isFile()) return root.endsWith(".rs") ? [root] : [];
  return readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".rs"))
    .map((entry) => path.join(entry.parentPath ?? entry.path, entry.name));
}

export function readMemberRustSources(pkg) {
  const dir = path.dirname(pkg.manifest_path);
  return SOURCE_ROOTS.map((root) => path.join(dir, root))
    .flatMap(rustFilesBelow)
    .map((file) => readFileSync(file, "utf8"));
}
