// Workspace crate layering and member manifest hygiene rules (RS-13, CI-11,
// CI-12). Layering rules read `cargo metadata` (both direct `packages` entries
// and, when present, the resolved dependency graph `resolve.nodes` for
// transitive checks).

const SHELL_CRATE = "sage";
const TEST_FIXTURES_CRATE = "sage-test-fixtures";
const RUNTIME_CRATE = "sage-acp-runtime";
const WORKBENCH_STORE_CRATE = "sage-workbench-store";
const NO_DIRECT_SQL_CRATES = new Set([
  SHELL_CRATE,
  RUNTIME_CRATE,
  "sage-acp-service",
]);
const BINDING_PREFIX = "sage-binding-";
const BINDING_FORBIDDEN_UPWARD = new Set([
  "sage-acp-store",
  "sage-workbench-store",
  "sage-acp-runtime",
  "sage-acp-service",
  "sage-browser",
  "sage-dev-bridge",
]);
const RUNTIME_FORBIDDEN_UPWARD = new Set([
  "sage-acp-service",
  "sage-browser",
  "sage-dev-bridge",
]);
const STORE_FORBIDDEN_UPWARD = new Set([
  "sage-acp-runtime",
  "sage-acp-service",
  "sage-browser",
  "sage-dev-bridge",
]);

export const ALLOWED_TEMPORARY_LAYER_EDGES = new Set();

function isForbiddenTauriStackCrate(name) {
  return (
    name === "tauri" ||
    name.startsWith("tauri-") ||
    name === "wry" ||
    name === "tao"
  );
}

function isNormalDepKind(dep) {
  if (!Array.isArray(dep.dep_kinds) || dep.dep_kinds.length === 0) return true;
  return dep.dep_kinds.some((entry) => entry.kind === null);
}

function findTransitiveTauriPaths(pkgId, resolveById, nameById) {
  const visited = new Set([pkgId]);
  const parent = new Map();
  const queue = [pkgId];
  const hits = new Map();

  while (queue.length > 0) {
    const current = queue.shift();
    const node = resolveById.get(current);
    if (!node) continue;
    for (const dep of node.deps ?? []) {
      if (!isNormalDepKind(dep)) continue;
      if (visited.has(dep.pkg)) continue;
      visited.add(dep.pkg);
      parent.set(dep.pkg, current);
      const targetName = nameById.get(dep.pkg);
      if (targetName && isForbiddenTauriStackCrate(targetName)) {
        const chain = [];
        let cursor = dep.pkg;
        while (cursor !== undefined) {
          chain.push(nameById.get(cursor) ?? cursor);
          cursor = parent.get(cursor);
        }
        chain.reverse();
        if (!hits.has(targetName)) hits.set(targetName, chain);
        continue;
      }
      queue.push(dep.pkg);
    }
  }
  return hits;
}

export function workspaceLayeringErrors(
  metadata,
  allowedTemporaryEdges = ALLOWED_TEMPORARY_LAYER_EDGES,
) {
  const memberIds = new Set(metadata.workspace_members ?? []);
  const packages = metadata.packages ?? [];
  const nameById = new Map(packages.map((pkg) => [pkg.id, pkg.name]));
  const resolveById = new Map(
    (metadata.resolve?.nodes ?? []).map((node) => [node.id, node]),
  );

  const memberPackages = packages
    .filter((pkg) => memberIds.has(pkg.id))
    .sort((a, b) => a.name.localeCompare(b.name));

  const errors = [];

  for (const pkg of memberPackages) {
    const normalDeps = (pkg.dependencies ?? []).filter(
      (dep) => dep.kind === null,
    );
    const directTauriHits = new Set();

    for (const dep of normalDeps) {
      if (dep.name === TEST_FIXTURES_CRATE && !dep.optional) {
        errors.push(
          `${pkg.name} may not take a non-optional normal dependency on ${TEST_FIXTURES_CRATE}.`,
        );
      }

      if (
        NO_DIRECT_SQL_CRATES.has(pkg.name) &&
        dep.name === "rusqlite" &&
        !dep.optional
      ) {
        errors.push(
          `${pkg.name} may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).`,
        );
      }

      if (pkg.name === SHELL_CRATE) {
        if (dep.name.startsWith(BINDING_PREFIX)) {
          errors.push(
            `${pkg.name} may not depend directly on binding crate ${dep.name} (route through sage-acp-service).`,
          );
        }
      } else {
        if (dep.name === SHELL_CRATE) {
          errors.push(
            `${pkg.name} may not depend on the app shell crate ${SHELL_CRATE}.`,
          );
        }
        if (isForbiddenTauriStackCrate(dep.name)) {
          directTauriHits.add(dep.name);
          errors.push(
            `${pkg.name} may not depend on Tauri/webview crate ${dep.name} (only ${SHELL_CRATE} may).`,
          );
        }
      }

      if (pkg.name.startsWith(BINDING_PREFIX)) {
        if (dep.name.startsWith(BINDING_PREFIX) && dep.name !== pkg.name) {
          errors.push(
            `${pkg.name} may not depend on sibling binding crate ${dep.name}.`,
          );
        }
        if (BINDING_FORBIDDEN_UPWARD.has(dep.name)) {
          const edge = `${pkg.name} -> ${dep.name}`;
          if (!allowedTemporaryEdges.has(edge)) {
            errors.push(`${pkg.name} may not depend upward on ${dep.name}.`);
          }
        }
      }

      if (pkg.name === RUNTIME_CRATE) {
        if (dep.name.startsWith(BINDING_PREFIX)) {
          errors.push(
            `${pkg.name} may not depend on binding crate ${dep.name}.`,
          );
        }
        if (RUNTIME_FORBIDDEN_UPWARD.has(dep.name)) {
          errors.push(`${pkg.name} may not depend upward on ${dep.name}.`);
        }
      }

      if (pkg.name === WORKBENCH_STORE_CRATE) {
        if (dep.name.startsWith(BINDING_PREFIX)) {
          errors.push(
            `${pkg.name} may not depend on binding crate ${dep.name}.`,
          );
        }
        if (STORE_FORBIDDEN_UPWARD.has(dep.name)) {
          errors.push(`${pkg.name} may not depend upward on ${dep.name}.`);
        }
      }

      if (pkg.name === "sage-browser" && dep.name === "sage-acp-service") {
        const edge = `${pkg.name} -> ${dep.name}`;
        if (!allowedTemporaryEdges.has(edge)) {
          errors.push("sage-browser may not depend on sage-acp-service.");
        }
      }
    }

    if (pkg.name !== SHELL_CRATE && resolveById.size > 0) {
      const transitiveHits = findTransitiveTauriPaths(
        pkg.id,
        resolveById,
        nameById,
      );
      for (const [targetName, chain] of [...transitiveHits.entries()].sort(
        ([a], [b]) => a.localeCompare(b),
      )) {
        if (directTauriHits.has(targetName)) continue;
        errors.push(
          `${pkg.name} transitively depends on Tauri/webview crate ${targetName} via ${chain.join(" -> ")} (only ${SHELL_CRATE} may).`,
        );
      }
    }
  }

  return errors;
}

function tomlSectionBody(manifest, sectionName) {
  const pattern = new RegExp(
    `^\\[${sectionName}\\]\\r?\\n([\\s\\S]*?)(?=^\\[|(?![\\s\\S]))`,
    "mu",
  );
  return manifest.match(pattern)?.[1] ?? null;
}

function stripTomlComment(line) {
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

function sectionHasKeyValue(body, keyPattern, valuePattern) {
  if (body === null) return false;
  const matcher = new RegExp(
    `^\\s*${keyPattern}\\s*=\\s*${valuePattern}\\s*$`,
    "u",
  );
  return body
    .split(/\r?\n/u)
    .map((line) => stripTomlComment(line).trim())
    .some((line) => matcher.test(line));
}

export function crateManifestHygieneErrors(file, manifest) {
  const errors = [];
  const lintsBody = tomlSectionBody(manifest, "lints");
  const hasWorkspaceLints =
    sectionHasKeyValue(lintsBody, "workspace", "true") ||
    manifest
      .split(/\r?\n/u)
      .map((line) => stripTomlComment(line).trim())
      .some((line) => /^lints\.workspace\s*=\s*true$/u.test(line));
  if (!hasWorkspaceLints) {
    errors.push(
      `${file} must inherit workspace lints ([lints] workspace = true).`,
    );
  }

  const libBody = tomlSectionBody(manifest, "lib");
  const hasDoctestFalse = sectionHasKeyValue(libBody, "doctest", "false");
  if (!hasDoctestFalse) {
    errors.push(
      `${file} must disable library doctests ([lib] doctest = false).`,
    );
  }

  return errors;
}
