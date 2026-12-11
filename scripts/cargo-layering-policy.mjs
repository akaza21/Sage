// Workspace crate layering and member manifest hygiene rules (RS-13, CI-11,
// CI-12). Layering rules read `cargo metadata` (both direct `packages` entries
// and, when present, the resolved dependency graph `resolve.nodes` for
// transitive checks).

const SHELL_CRATE = "sage";
const TEST_FIXTURES_CRATE = "sage-test-fixtures";
const TEST_SUPPORT_CRATE = "sage-test-support";
const NO_DIRECT_SQL_CRATES = new Set([
  SHELL_CRATE,
  "sage-acp-runtime",
  "sage-acp-service",
  "sage-editor",
  "sage-harness-catalog",
  "sage-terminal",
  "sage-ui-model",
]);
const BINDING_PREFIX = "sage-binding-";
const STORE_CRATES = new Set(["sage-acp-store", "sage-workbench-store"]);
const STORE_SQL_FEATURE = "store-sql";
const ENABLES_STORE_SQL = /(?:^|\/)store-sql$/u;

// The docs/architecture.md section 7 layer table. Every workspace member must
// be listed here; a normal dependency may only point to the same or a lower
// layer, minus the sideways and downward edges in forbiddenLayerEdgeError.
export const CRATE_LAYERS = Object.freeze({
  "sage-core": 0,
  "sage-process": 0,
  "sage-acp-protocol": 1,
  "sage-db": 1,
  "sage-domain": 1,
  "sage-workspace": 1,
  "sage-workspace-notify": 1,
  "sage-git": 1,
  "sage-images": 1,
  "sage-voice": 1,
  "sage-project": 1,
  "sage-resource-monitor": 1,
  "sage-acp-core": 2,
  "sage-editor": 2,
  "sage-terminal": 2,
  "sage-acp-store": 3,
  "sage-workbench-store": 3,
  "sage-binding-claude": 3,
  "sage-binding-pi": 3,
  "sage-binding-acp": 3,
  "sage-binding-codex": 3,
  "sage-acp-runtime": 4,
  "sage-ui-model": 4,
  "sage-acp-service": 5,
  "sage-browser": 5,
  "sage-dev-bridge": 5,
  "sage-harness-catalog": 5,
  sage: 6,
});

// Dev / feature-gated crates sit outside the layer stack. Each entry is the
// highest layer its own normal dependencies may reach; edges into them are
// admitted only as optional dependencies (see devCrateEdgeError).
export const DEV_CRATE_CEILINGS = Object.freeze({
  [TEST_SUPPORT_CRATE]: 0,
  [TEST_FIXTURES_CRATE]: 2,
});

// Documented exceptions: crates whose own optional `test-support` feature
// owns TestTempDir fixtures (never enabled in default/release builds).
const OPTIONAL_TEST_SUPPORT_DEPENDENTS = new Set([
  "sage-git",
  "sage-binding-codex",
]);

const BROWSER_FORBIDDEN = new Set([
  "sage-acp-runtime",
  "sage-acp-store",
  "sage-acp-service",
]);

function isBinding(name) {
  return name.startsWith(BINDING_PREFIX);
}

// Same-layer or downward edges that the layer order alone would admit.
function forbiddenLayerEdgeError(from, to) {
  if (
    (from === SHELL_CRATE || from === "sage-harness-catalog") &&
    isBinding(to)
  ) {
    return `${from} may not depend directly on binding crate ${to} (route through sage-acp-service).`;
  }
  if (isBinding(from) && isBinding(to)) {
    return `${from} may not depend on sibling binding crate ${to}.`;
  }
  if (isBinding(from) && STORE_CRATES.has(to)) {
    return `${from} may not depend sideways on store crate ${to}.`;
  }
  if (from === "sage-acp-runtime" && isBinding(to)) {
    return `${from} may not depend on binding crate ${to}.`;
  }
  if (
    from === "sage-ui-model" &&
    (isBinding(to) || to === "sage-acp-runtime")
  ) {
    return `${from} may not depend on ${to}.`;
  }
  if (STORE_CRATES.has(from) && isBinding(to)) {
    return `${from} may not depend on binding crate ${to}.`;
  }
  if (from === "sage-acp-store" && to === "sage-workbench-store") {
    return `${from} may not depend on ${to} (sage-workbench-store depends on sage-acp-store).`;
  }
  if (from === "sage-browser" && (isBinding(to) || BROWSER_FORBIDDEN.has(to))) {
    return `sage-browser may not depend on ${to}.`;
  }
  return null;
}

function devCrateEdgeError(from, dep) {
  if (dep.name === TEST_FIXTURES_CRATE && !dep.optional) {
    return `${from} may not take a non-optional normal dependency on ${TEST_FIXTURES_CRATE}.`;
  }
  if (
    dep.name === TEST_SUPPORT_CRATE &&
    !(dep.optional && OPTIONAL_TEST_SUPPORT_DEPENDENTS.has(from))
  ) {
    return `${from} may not take a normal dependency on ${TEST_SUPPORT_CRATE} (only documented optional test-support features may).`;
  }
  return null;
}

function layerOf(name) {
  if (Object.hasOwn(CRATE_LAYERS, name)) return CRATE_LAYERS[name];
  if (Object.hasOwn(DEV_CRATE_CEILINGS, name)) return DEV_CRATE_CEILINGS[name];
  return null;
}

function isListed(name) {
  return (
    Object.hasOwn(CRATE_LAYERS, name) || Object.hasOwn(DEV_CRATE_CEILINGS, name)
  );
}

function layerEdgeErrors(pkgName, dep, allowedTemporaryEdges) {
  if (dep.name === pkgName || !isListed(pkgName) || !isListed(dep.name)) {
    return [];
  }
  const devError = devCrateEdgeError(pkgName, dep);
  if (devError) return [devError];
  if (Object.hasOwn(DEV_CRATE_CEILINGS, dep.name)) return [];
  const edge = `${pkgName} -> ${dep.name}`;
  if (allowedTemporaryEdges.has(edge)) return [];
  const fromLayer = layerOf(pkgName);
  const toLayer = layerOf(dep.name);
  if (toLayer > fromLayer) {
    if (dep.name === SHELL_CRATE) {
      return [
        `${pkgName} may not depend on the app shell crate ${SHELL_CRATE}.`,
      ];
    }
    return [
      `${pkgName} (L${fromLayer}) may not depend upward on ${dep.name} (L${toLayer}).`,
    ];
  }
  const forbidden = forbiddenLayerEdgeError(pkgName, dep.name);
  return forbidden ? [forbidden] : [];
}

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
    if (!isListed(pkg.name)) {
      errors.push(
        `${pkg.name} is not listed in the docs/architecture.md section 7 layer table (add it to CRATE_LAYERS in scripts/cargo-layering-policy.mjs).`,
      );
    }
    const allDeps = pkg.dependencies ?? [];
    for (const dep of allDeps) {
      if (
        dep.name === "sage-db" &&
        (dep.features ?? []).includes(STORE_SQL_FEATURE) &&
        !(dep.kind === null && STORE_CRATES.has(pkg.name))
      ) {
        errors.push(
          `${pkg.name} may not enable sage-db's ${STORE_SQL_FEATURE} feature (only sage-acp-store and sage-workbench-store may).`,
        );
      }
    }
    for (const [feature, values] of Object.entries(pkg.features ?? {})) {
      if (pkg.name === "sage-db" && feature === STORE_SQL_FEATURE) continue;
      for (const value of values) {
        if (ENABLES_STORE_SQL.test(value)) {
          errors.push(
            `${pkg.name}'s ${feature} feature may not enable ${value} (only sage-acp-store and sage-workbench-store may depend on sage-db/${STORE_SQL_FEATURE}).`,
          );
        }
      }
    }

    const normalDeps = allDeps.filter((dep) => dep.kind === null);
    const directTauriHits = new Set();

    for (const dep of normalDeps) {
      errors.push(...layerEdgeErrors(pkg.name, dep, allowedTemporaryEdges));

      if (
        NO_DIRECT_SQL_CRATES.has(pkg.name) &&
        dep.name === "rusqlite" &&
        !dep.optional
      ) {
        errors.push(
          `${pkg.name} may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).`,
        );
      }

      if (pkg.name !== SHELL_CRATE && isForbiddenTauriStackCrate(dep.name)) {
        directTauriHits.add(dep.name);
        errors.push(
          `${pkg.name} may not depend on Tauri/webview crate ${dep.name} (only ${SHELL_CRATE} may).`,
        );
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
