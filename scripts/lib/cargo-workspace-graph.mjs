// Pure-Node reader for Cargo workspace member manifests (`apps/*/Cargo.toml`,
// `crates/*/Cargo.toml`) and `Cargo.lock`, producing the subset of
// `cargo metadata` consumed by `workspaceLayeringErrors`.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";

export function tomlSectionBody(manifest, sectionName) {
  const pattern = new RegExp(
    `^\\[${sectionName}\\]\\r?\\n([\\s\\S]*?)(?=^\\[|(?![\\s\\S]))`,
    "mu",
  );
  return manifest.match(pattern)?.[1] ?? null;
}

export function stripTomlComment(line) {
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle && line[i - 1] !== "\\")
      inDouble = !inDouble;
    else if (ch === "#" && !inSingle && !inDouble) return line.slice(0, i);
  }
  return line;
}

function parseDepTable(body, kind) {
  const deps = [];
  let buf = "";
  let depth = 0;
  for (const rawLine of body.split(/\r?\n/u)) {
    const line = stripTomlComment(rawLine).trim();
    if (!line) continue;
    buf = buf ? `${buf} ${line}` : line;
    for (const ch of line) {
      if (ch === "{" || ch === "[") depth += 1;
      else if (ch === "}" || ch === "]") depth -= 1;
    }
    if (depth > 0) continue;
    const entry = buf;
    buf = "";
    const match = /^([A-Za-z0-9_-]+)(?:\.workspace)?\s*=\s*(.+)$/u.exec(entry);
    if (!match) continue;
    const rhs = match[2];
    const pkgRename = /\bpackage\s*=\s*"([^"]+)"/u.exec(rhs)?.[1];
    const featuresRaw = /\bfeatures\s*=\s*\[([^\]]*)\]/u.exec(rhs)?.[1] ?? "";
    deps.push({
      name: pkgRename ?? match[1],
      kind,
      optional: /\boptional\s*=\s*true\b/u.test(rhs),
      features: [...featuresRaw.matchAll(/"([^"]+)"/gu)].map((m) => m[1]),
    });
  }
  return deps;
}

function parseMemberManifest(manifest) {
  const pkgBody = tomlSectionBody(manifest, "package") ?? "";
  const name = /^\s*name\s*=\s*"([^"]+)"/mu.exec(pkgBody)?.[1];
  const dependencies = [];
  const tableRe =
    /^\[(?:target\.[^\]]+\.)?(build-|dev-)?dependencies\]\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/gmu;
  for (const [, rawKind, body] of manifest.matchAll(tableRe)) {
    const kind =
      rawKind === "dev-" ? "dev" : rawKind === "build-" ? "build" : null;
    dependencies.push(...parseDepTable(body, kind));
  }
  const features = {};
  const featBody = tomlSectionBody(manifest, "features");
  if (featBody) {
    for (const rawLine of featBody.split(/\r?\n/u)) {
      const m = /^([A-Za-z0-9_-]+)\s*=\s*\[([^\]]*)\]/u.exec(
        stripTomlComment(rawLine).trim(),
      );
      if (m) {
        features[m[1]] = [...m[2].matchAll(/"([^"]+)"/gu)].map((x) => x[1]);
      }
    }
  }
  return { name, dependencies, features };
}

function parseLockfileGraph(lockText, memberNames) {
  const packages = [];
  const idByKey = new Map();
  const rawNodes = [];
  for (const block of lockText.split(/\r?\n\[\[package\]\]\r?\n/u).slice(1)) {
    const name = /^name\s*=\s*"([^"]+)"/mu.exec(block)?.[1];
    const ver = /^version\s*=\s*"([^"]+)"/mu.exec(block)?.[1];
    if (!name || !ver) continue;
    const id = memberNames.has(name) ? name : `${name} ${ver}`;
    idByKey.set(`${name} ${ver}`, id);
    if (!idByKey.has(name)) idByKey.set(name, id);
    if (!memberNames.has(name)) packages.push({ id, name });
    const depsBody =
      /^dependencies\s*=\s*\[\r?\n([\s\S]*?)^\]/mu.exec(block)?.[1] ?? "";
    const deps = [...depsBody.matchAll(/"([^"]+)"/gu)].map((m) => m[1]);
    rawNodes.push({ id, deps });
  }
  const nodes = rawNodes.map(({ id, deps }) => ({
    id,
    deps: deps
      .map((ref) => idByKey.get(ref) ?? idByKey.get(ref.split(" ")[0]))
      .filter(Boolean)
      .map((pkg) => ({ pkg, dep_kinds: [{ kind: null }] })),
  }));
  return { packages, nodes };
}

export function loadWorkspaceGraph(rootDir = process.cwd()) {
  const manifests = [];
  const memberPackages = [];
  const memberIds = [];
  const errors = [];
  for (const parent of ["apps", "crates"]) {
    const parentDir = path.join(rootDir, parent);
    if (!existsSync(parentDir)) continue;
    for (const entry of readdirSync(parentDir, { withFileTypes: true }).sort(
      (a, b) => a.name.localeCompare(b.name),
    )) {
      if (!entry.isDirectory()) continue;
      const rel = `${parent}/${entry.name}/Cargo.toml`;
      const full = path.join(rootDir, rel);
      if (!existsSync(full)) continue;
      const manifest = readFileSync(full, "utf8");
      manifests.push([rel, manifest]);
      const parsed = parseMemberManifest(manifest);
      if (!parsed.name) {
        errors.push(`${rel} is missing [package] name.`);
        continue;
      }
      memberIds.push(parsed.name);
      memberPackages.push({ id: parsed.name, ...parsed });
    }
  }
  const lockPath = path.join(rootDir, "Cargo.lock");
  const lockGraph = existsSync(lockPath)
    ? parseLockfileGraph(readFileSync(lockPath, "utf8"), new Set(memberIds))
    : { packages: [], nodes: [] };
  return {
    manifests,
    errors,
    metadata: {
      workspace_members: memberIds,
      packages: [...memberPackages, ...lockGraph.packages],
      resolve: { nodes: lockGraph.nodes },
    },
  };
}
