import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { cargoFeaturePolicyErrors } from "./cargo-feature-policy.mjs";
import {
  CRATE_LAYERS,
  DEV_CRATE_CEILINGS,
  crateManifestHygieneErrors,
  workspaceLayeringErrors,
} from "./cargo-layering-policy.mjs";
import {
  readMemberRustSources,
  targetDependencyErrors,
} from "./cargo-target-deps-policy.mjs";
import { validateMainCapabilityPermissions } from "./check-policy-permissions.mjs";
import {
  PENDING_DIRECT_SQLITE_FILES,
  PENDING_STRING_ERROR_NEWTYPE_FILES,
  SQLITE_OWNER_CRATES,
  directSqliteErrors,
  expandRustUseTree,
  pendingRuleErrors,
  rustSrcIncludeTargetErrors,
  rustSrcIncludeTargets,
  stringErrorNewtypeErrors,
  unboundedStdChannelErrors,
} from "./rust-source-policy.mjs";
import {
  curatedPackageResources,
  packageResourcePolicyErrors,
} from "./package-resource-policy.mjs";

test("app commands are allowed only in the exact main webview capability", () => {
  const main = {
    identifier: "main",
    webviews: ["main"],
    permissions: [
      "core:event:allow-listen",
      "core:event:allow-unlisten",
      "main-commands",
    ],
  };
  assert.doesNotThrow(() => validateMainCapabilityPermissions(main));
  for (const capability of [
    { ...main, webviews: ["main", "browser-1"] },
    { ...main, webviews: ["browser-1"] },
    { ...main, windows: ["main"] },
    { ...main, remote: { urls: ["https://example.com"] } },
    { ...main, identifier: "other" },
    { ...main, permissions: ["core:event:allow-listen", "other-command-set"] },
    { ...main, permissions: ["core:default", "main-commands"] },
    { ...main, permissions: ["core:event:allow-emit", "main-commands"] },
  ]) {
    assert.throws(() => validateMainCapabilityPermissions(capability));
  }
});

test("reviewed Windows API features include only ConPTY and existing containment needs", () => {
  const policy = readFileSync(
    new URL("./check-policy.mjs", import.meta.url),
    "utf8",
  );
  const list = policy.match(/const windowsFeatures = \[([\s\S]*?)\];/u)?.[1];
  assert.ok(list, "Windows feature allowlist must exist");
  const features = [...list.matchAll(/"([^"]+)"/gu)].map((match) => match[1]);
  assert.deepEqual(features, [
    "Win32_Foundation",
    "Win32_Security",
    "Win32_Storage_FileSystem",
    "Win32_System_Console",
    "Win32_System_JobObjects",
    "Win32_System_Pipes",
    "Win32_System_Performance",
    "Win32_System_SystemInformation",
    "Win32_System_Threading",
  ]);
});

test("package resources admit only the pinned Pi bridge bytes", async () => {
  const tauriRoot = path.resolve("src-tauri");
  const config = JSON.parse(
    readFileSync(path.join(tauriRoot, "tauri.conf.json"), "utf8"),
  );
  const windows = JSON.parse(
    readFileSync(path.join(tauriRoot, "tauri.windows.conf.json"), "utf8"),
  );
  const check = (overrides) =>
    packageResourcePolicyErrors({
      tauriRoot,
      bundle: config.bundle,
      windowsBundle: windows.bundle,
      ...overrides,
    });
  assert.deepEqual(await check({}), []);

  const [bridge] = curatedPackageResources;
  const resources = [bridge.path];
  for (const bundle of [
    { resources: [...resources, "src/other.mjs"] },
    { resources: [] },
    { resources: { [bridge.path]: "bridge.mjs" } },
    { resources, externalBin: ["bin/helper"] },
  ]) {
    assert.notDeepEqual(await check({ bundle }), [], JSON.stringify(bundle));
  }
  assert.notDeepEqual(
    await check({ windowsBundle: { ...windows.bundle, resources: [] } }),
    [],
  );

  const changed = mkdtempSync(path.join(tmpdir(), "sage-resource-policy-"));
  try {
    const changedRoot = path.join(changed, "src-tauri");
    const target = path.join(changedRoot, bridge.path);
    mkdirSync(path.dirname(target), { recursive: true });
    const bytes = readFileSync(path.join(tauriRoot, bridge.path));
    bytes[bytes.length - 1] ^= 1;
    writeFileSync(target, bytes);
    assert.deepEqual(await check({ tauriRoot: changedRoot }), [
      `Curated package resource drifted: ${bridge.path}`,
    ]);
    rmSync(target);
    assert.deepEqual(await check({ tauriRoot: changedRoot }), [
      `Curated package resource is missing: ${bridge.path}`,
    ]);
  } finally {
    rmSync(changed, { recursive: true, force: true });
  }
});

const {
  crateUntypedResultErrors,
  isPureDataModule,
  rustProductionCapLineCount,
  SMALL_TS_FILE_LINE_THRESHOLD,
  sourceSecurityErrors,
  testDoubleStructErrors,
} = await import("./check-policy.mjs");
import {
  collectSmallTsFiles,
  evaluateSmallTsFileRatchet,
} from "./small-ts-files-ratchet.mjs";

for (const [description, source] of [
  [
    "dangerouslySetInnerHTML",
    "<div dangerouslySetInnerHTML={{ __html: input }} />",
  ],
  ["innerHTML assignment", "element.innerHTML = input;"],
  ["eval", "eval (input);"],
  ["Function constructor", "new Function (input);"],
]) {
  test(`source security rejects ${description}`, () => {
    assert.equal(sourceSecurityErrors("src/example.tsx", source).length, 1);
  });
}

test("production Cargo defaults cannot admit the characterization fixture", () => {
  const valid =
    '[features]\ndefault = []\nacp-fixture = []\ncustom-protocol = ["tauri/custom-protocol"]\ndiagnostics = []\n';
  assert.deepEqual(cargoFeaturePolicyErrors(valid), []);
  assert.deepEqual(
    cargoFeaturePolicyErrors(
      valid.replace(
        "acp-fixture = []",
        'acp-fixture = ["dep:sage-test-fixtures", "sage-acp-protocol/fixture", "sage-test-fixtures/fixture"]',
      ),
    ),
    [],
  );
  for (const broken of [
    valid.replace("default = []", 'default = ["acp-fixture"]'),
    valid.replace("acp-fixture = []", 'acp-fixture = ["serde/std"]'),
    valid.replace("acp-fixture = []", 'acp-fixture = ["dep:sage-core"]'),
    valid.replace(
      'custom-protocol = ["tauri/custom-protocol"]',
      "custom-protocol = []",
    ),
  ])
    assert.equal(cargoFeaturePolicyErrors(broken).length, 1, broken);
});

test("source security accepts safe rendering and test fixtures", () => {
  assert.deepEqual(
    sourceSecurityErrors("src/example.tsx", "element.textContent = input;"),
    [],
  );
  assert.deepEqual(
    sourceSecurityErrors("src/example.test.tsx", 'element.innerHTML = "";'),
    [],
  );
});

test("process creation requires an exact reviewed module", () => {
  for (const source of [
    'Command::new("git")',
    'std::process::Command::new("git")',
    "use std::process::Command;",
  ]) {
    assert.equal(
      sourceSecurityErrors("src-tauri/src/unreviewed.rs", source).length,
      1,
    );
    assert.deepEqual(
      sourceSecurityErrors("crates/sage-git/src/process.rs", source),
      [],
    );
    assert.equal(
      sourceSecurityErrors("crates/sage-git/src/process/unreviewed.rs", source)
        .length,
      1,
    );
  }
});

test("Rust test modules do not hide later production process creation", () => {
  const tests =
    '#[cfg(test)]\nmod arbitrary_name { fn check() { let text = "}"; Command::new("git"); } }';
  assert.deepEqual(sourceSecurityErrors("src-tauri/src/example.rs", tests), []);
  assert.equal(
    sourceSecurityErrors(
      "src-tauri/src/example.rs",
      `${tests}\nfn run() { Command::new("git"); }`,
    ).length,
    1,
  );
  for (const file of ["example_tests.rs", "tests.rs", "tests/example.rs"]) {
    assert.deepEqual(
      sourceSecurityErrors(`src-tauri/src/${file}`, 'Command::new("git")'),
      [],
    );
  }
});

test("nested block comments do not hide later production process creation", () => {
  const tests = "#[cfg(test)]\nmod tests { /* outer /* inner */ { */ }";
  assert.deepEqual(sourceSecurityErrors("src-tauri/src/example.rs", tests), []);
  assert.deepEqual(
    sourceSecurityErrors(
      "src-tauri/src/example.rs",
      `${tests}\nfn run() { Command::new("git"); }`,
    ),
    [
      "src-tauri/src/example.rs creates processes outside a reviewed spawn module.",
    ],
  );
  assert.deepEqual(
    sourceSecurityErrors(
      "src-tauri/src/example.rs",
      '/* outer /* inner */ Command::new("git"); */\nfn run() {}',
    ),
    [],
  );
});

test("source security accepts the current source tree", () => {
  const errors = [];
  for (const directory of ["src", "src-tauri/src", "crates"]) {
    for (const file of readdirSync(directory, { recursive: true })) {
      if (!/\.(?:[cm]?[jt]sx?|rs)$/.test(file)) continue;
      const relative = path.join(directory, file);
      errors.push(
        ...sourceSecurityErrors(relative, readFileSync(relative, "utf8")),
      );
    }
  }
  assert.deepEqual(errors, []);
});

test("pure data TS modules qualify for the line-cap exemption; logic does not", () => {
  const table = [
    'import type { Icon } from "./icon";',
    "export type Row = { readonly id: string; readonly icon: Icon };",
    "export interface Lookup { find(id: string): Row | undefined }",
    "const rows = [",
    '  { id: "a", icon: "x", note: "() => not code" },',
    '  { id: "b", icon: "y", note: `function ${"literal"}` },',
    "] as const satisfies readonly Row[];",
    "export const ROWS: readonly Row[] = rows;",
    "export const BY_ID = new Map(ROWS.map((row) => [row.id, row]));",
    'export { ROWS as DEFAULT_ROWS } from "./self";',
  ].join("\n");
  // The Map built with an arrow is logic, so the whole file is not data.
  assert.equal(isPureDataModule("src/table.ts", table), false);
  const data = table.replace(
    "export const BY_ID = new Map(ROWS.map((row) => [row.id, row]));",
    'export const BY_ID = new Map([["a", 1]]);',
  );
  assert.equal(isPureDataModule("src/table.ts", data), true);
  for (const [description, line] of [
    ["function declaration", "export function lookup() {}"],
    ["arrow function", "export const lookup = () => ROWS[0];"],
    ["function expression", "export const lookup = function () {};"],
    ["object method", "export const api = { lookup() { return 1; } };"],
    ["accessor", "export const api = { get first() { return 1; } };"],
    ["class", "export class Table {}"],
    ["let binding", "export let mutable = 1;"],
    ["top-level statement", "console.log(ROWS);"],
    ["control flow", "if (ROWS.length === 0) throw new Error();"],
  ]) {
    assert.equal(
      isPureDataModule("src/table.ts", `${data}\n${line}`),
      false,
      description,
    );
  }
  assert.equal(
    isPureDataModule("src/table.tsx", 'export const view = <div id="a" />;'),
    false,
  );
  assert.equal(isPureDataModule("src/table.tsx", data), false);
  assert.equal(isPureDataModule("src/types.d.ts", data), false);
  assert.equal(
    isPureDataModule("src/broken.ts", "export const rows = [ ;"),
    false,
  );
});

test("test double structs are rejected in production Rust only", () => {
  const fake = "pub(crate) struct FakeStore { rows: Vec<u8> }";
  for (const name of ["FakeStore", "MockClock", "StubTransport"]) {
    assert.deepEqual(
      testDoubleStructErrors(
        "crates/sage-demo/src/store.rs",
        `pub fn run() {}\nstruct ${name};`,
      ),
      [
        `crates/sage-demo/src/store.rs declares test double struct ${name} in production code; gate it behind cfg(test) or move it to test_support or a fixture module.`,
      ],
    );
  }
  assert.equal(
    testDoubleStructErrors("src-tauri/src/state.rs", fake).length,
    1,
  );
  for (const source of [
    `#[cfg(test)]\nmod tests {\n    ${fake}\n}`,
    `#[cfg(test)]\n#[derive(Default)]\n${fake}`,
    `#[cfg(all(test, feature = "fixture"))]\n${fake}`,
    `// ${fake}`,
    `const DOC: &str = "${fake}";`,
    "pub struct NotFakeStore;",
    "pub struct RealStore;",
  ]) {
    assert.deepEqual(
      testDoubleStructErrors("crates/sage-demo/src/store.rs", source),
      [],
      source,
    );
  }
  for (const file of [
    "crates/sage-demo/src/store_tests.rs",
    "crates/sage-demo/src/tests/store.rs",
    "crates/sage-demo/src/test_support/store.rs",
    "crates/sage-demo/src/test_support.rs",
    "crates/sage-demo/src/fixture/host.rs",
    "crates/sage-test-support/src/store.rs",
    "crates/sage-demo/tests/store.rs",
  ]) {
    assert.deepEqual(testDoubleStructErrors(file, fake), [], file);
  }
  // A module declared behind cfg(test) in its parent is test-only.
  assert.deepEqual(
    testDoubleStructErrors(
      "crates/sage-demo/src/browser/fake.rs",
      fake,
      new Set(["crates/sage-demo/src/browser/fake.rs"]),
    ),
    [],
  );
  // test-support and fixture features never reach release builds
  // (cargo-test-support-policy, cargo-feature-policy), so those gates are
  // test-only too; a gate any release build can satisfy stays production.
  assert.equal(
    testDoubleStructErrors(
      "crates/sage-demo/src/store.rs",
      `#[cfg(any(test, feature = "test-support"))]
${fake}`,
    ).length,
    0,
  );
  assert.equal(
    testDoubleStructErrors(
      "crates/sage-demo/src/store.rs",
      `#[cfg(any(test, debug_assertions))]
${fake}`,
    ).length,
    1,
  );
  assert.equal(
    testDoubleStructErrors(
      "crates/sage-demo/src/store.rs",
      `#[cfg(any(test, feature = "diagnostics"))]
${fake}`,
    ).length,
    1,
  );
});

function layerDep(name, overrides = {}) {
  return { name, kind: null, optional: false, ...overrides };
}

function layerMetadata(packages, resolveNodes = []) {
  return {
    workspace_members: packages
      .filter((pkg) => pkg.member !== false)
      .map((pkg) => pkg.id ?? pkg.name),
    packages: packages.map((pkg) => ({
      id: pkg.id ?? pkg.name,
      name: pkg.name,
      dependencies: pkg.dependencies ?? [],
      features: pkg.features ?? {},
    })),
    resolve: { nodes: resolveNodes },
  };
}

test("workspaceLayeringErrors rejects direct and transitive Tauri/wry/tao outside sage", () => {
  const meta = layerMetadata(
    [
      {
        name: "sage",
        dependencies: [
          layerDep("tauri"),
          layerDep("tauri-plugin-dialog"),
          layerDep("sage-core"),
        ],
      },
      {
        name: "sage-core",
        dependencies: [layerDep("wry")],
      },
      {
        name: "sage-browser",
        dependencies: [layerDep("helper-ext")],
      },
      { name: "helper-ext", member: false, dependencies: [] },
      { name: "tao", member: false, dependencies: [] },
    ],
    [
      {
        id: "sage",
        deps: [{ pkg: "sage-core", dep_kinds: [{ kind: null }] }],
      },
      {
        id: "sage-core",
        deps: [],
      },
      {
        id: "sage-browser",
        deps: [{ pkg: "helper-ext", dep_kinds: [{ kind: null }] }],
      },
      {
        id: "helper-ext",
        deps: [{ pkg: "tao", dep_kinds: [{ kind: null }] }],
      },
    ],
  );
  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-browser transitively depends on Tauri/webview crate tao via sage-browser -> helper-ext -> tao (only sage may).",
    "sage-core may not depend on Tauri/webview crate wry (only sage may).",
  ]);
});

test("workspaceLayeringErrors enforces binding isolation, upward layering, and optional sage-test-fixtures", () => {
  const meta = layerMetadata([
    {
      name: "sage",
      dependencies: [layerDep("sage-test-fixtures")],
    },
    {
      name: "sage-binding-acp",
      dependencies: [
        layerDep("sage-binding-pi"),
        layerDep("sage-acp-store"),
        layerDep("sage-workbench-store"),
        layerDep("sage-acp-service"),
      ],
    },
    {
      name: "sage-workbench-store",
      dependencies: [
        layerDep("sage-acp-runtime"),
        layerDep("sage-acp-service"),
        layerDep("sage-browser"),
        layerDep("sage-binding-acp"),
      ],
    },
    {
      name: "sage-binding-pi",
      dependencies: [
        layerDep("sage-acp-core"),
        layerDep("sage-test-fixtures", { optional: true }),
      ],
    },
    {
      name: "sage-acp-runtime",
      dependencies: [
        layerDep("sage-acp-service"),
        layerDep("sage-browser"),
        layerDep("sage-binding-codex"),
      ],
    },
    {
      name: "sage-browser",
      dependencies: [layerDep("sage-acp-service"), layerDep("sage")],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not take a non-optional normal dependency on sage-test-fixtures.",
    "sage-acp-runtime (L4) may not depend upward on sage-acp-service (L5).",
    "sage-acp-runtime (L4) may not depend upward on sage-browser (L5).",
    "sage-acp-runtime may not depend on binding crate sage-binding-codex.",
    "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
    "sage-binding-acp may not depend sideways on store crate sage-acp-store.",
    "sage-binding-acp may not depend sideways on store crate sage-workbench-store.",
    "sage-binding-acp (L3) may not depend upward on sage-acp-service (L5).",
    "sage-browser may not depend on sage-acp-service.",
    "sage-browser may not depend on the app shell crate sage.",
    "sage-workbench-store (L3) may not depend upward on sage-acp-runtime (L4).",
    "sage-workbench-store (L3) may not depend upward on sage-acp-service (L5).",
    "sage-workbench-store (L3) may not depend upward on sage-browser (L5).",
    "sage-workbench-store may not depend on binding crate sage-binding-acp.",
  ]);

  // Temporary allowlist only exempts named layer edges, never fixture deps.
  assert.deepEqual(
    workspaceLayeringErrors(
      meta,
      new Set([
        "sage-binding-acp -> sage-acp-store",
        "sage-browser -> sage-acp-service",
        "sage -> sage-test-fixtures",
      ]),
    ),
    [
      "sage may not take a non-optional normal dependency on sage-test-fixtures.",
      "sage-acp-runtime (L4) may not depend upward on sage-acp-service (L5).",
      "sage-acp-runtime (L4) may not depend upward on sage-browser (L5).",
      "sage-acp-runtime may not depend on binding crate sage-binding-codex.",
      "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
      "sage-binding-acp may not depend sideways on store crate sage-workbench-store.",
      "sage-binding-acp (L3) may not depend upward on sage-acp-service (L5).",
      "sage-browser may not depend on the app shell crate sage.",
      "sage-workbench-store (L3) may not depend upward on sage-acp-runtime (L4).",
      "sage-workbench-store (L3) may not depend upward on sage-acp-service (L5).",
      "sage-workbench-store (L3) may not depend upward on sage-browser (L5).",
      "sage-workbench-store may not depend on binding crate sage-binding-acp.",
    ],
  );
});

test("workspaceLayeringErrors rejects every upward edge in the section 7 layer table", () => {
  const meta = layerMetadata([
    { name: "sage-core", dependencies: [layerDep("sage-domain")] },
    {
      name: "sage-process",
      dependencies: [layerDep("sage-acp-core"), layerDep("sage-core")],
    },
    {
      name: "sage-db",
      dependencies: [
        layerDep("sage-acp-core"),
        layerDep("sage-core"),
        layerDep("sage-images"),
      ],
    },
    {
      name: "sage-acp-core",
      dependencies: [
        layerDep("sage-acp-store"),
        layerDep("sage-binding-claude"),
        layerDep("sage-acp-runtime"),
        layerDep("sage-workspace"),
      ],
    },
    {
      name: "sage-acp-runtime",
      dependencies: [layerDep("sage-dev-bridge"), layerDep("sage-acp-store")],
    },
    { name: "sage-acp-service", dependencies: [layerDep("sage")] },
    {
      name: "sage-editor",
      dependencies: [
        layerDep("sage-workspace"),
        layerDep("sage-workbench-store"),
      ],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-acp-core (L2) may not depend upward on sage-acp-store (L3).",
    "sage-acp-core (L2) may not depend upward on sage-binding-claude (L3).",
    "sage-acp-core (L2) may not depend upward on sage-acp-runtime (L4).",
    "sage-acp-runtime (L4) may not depend upward on sage-dev-bridge (L5).",
    "sage-acp-service may not depend on the app shell crate sage.",
    "sage-core (L0) may not depend upward on sage-domain (L1).",
    "sage-db (L1) may not depend upward on sage-acp-core (L2).",
    "sage-editor (L2) may not depend upward on sage-workbench-store (L3).",
    "sage-process (L0) may not depend upward on sage-acp-core (L2).",
  ]);
});

test("workspaceLayeringErrors applies the store upward and sideways ban to both stores", () => {
  const meta = layerMetadata([
    {
      name: "sage-acp-store",
      dependencies: [
        layerDep("sage-acp-runtime"),
        layerDep("sage-acp-service"),
        layerDep("sage-browser"),
        layerDep("sage-dev-bridge"),
        layerDep("sage-binding-codex"),
        layerDep("sage-workbench-store"),
        layerDep("sage-db"),
      ],
    },
    {
      name: "sage-workbench-store",
      dependencies: [layerDep("sage-acp-store"), layerDep("sage-binding-pi")],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-acp-store (L3) may not depend upward on sage-acp-runtime (L4).",
    "sage-acp-store (L3) may not depend upward on sage-acp-service (L5).",
    "sage-acp-store (L3) may not depend upward on sage-browser (L5).",
    "sage-acp-store (L3) may not depend upward on sage-dev-bridge (L5).",
    "sage-acp-store may not depend on binding crate sage-binding-codex.",
    "sage-acp-store may not depend on sage-workbench-store (sage-workbench-store depends on sage-acp-store).",
    "sage-workbench-store may not depend on binding crate sage-binding-pi.",
  ]);
});

test("workspaceLayeringErrors keeps sage-browser off bindings, runtime, ACP store, and service", () => {
  const meta = layerMetadata([
    {
      name: "sage-browser",
      dependencies: [
        layerDep("sage-binding-codex"),
        layerDep("sage-acp-runtime"),
        layerDep("sage-acp-store"),
        layerDep("sage-acp-service"),
        layerDep("sage-acp-core"),
        layerDep("sage-acp-protocol"),
        layerDep("sage-core"),
      ],
    },
    { name: "sage-acp-service", dependencies: [layerDep("sage-browser")] },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-browser may not depend on sage-binding-codex.",
    "sage-browser may not depend on sage-acp-runtime.",
    "sage-browser may not depend on sage-acp-store.",
    "sage-browser may not depend on sage-acp-service.",
  ]);
});

test("workspaceLayeringErrors rejects workspace members missing from the layer table", () => {
  const meta = layerMetadata([
    { name: "sage-new-thing", dependencies: [layerDep("sage-core")] },
    { name: "sage-core", dependencies: [layerDep("sage-new-thing")] },
    { name: "helper-ext", member: false, dependencies: [] },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-new-thing is not listed in the docs/architecture.md section 7 layer table (add it to CRATE_LAYERS in scripts/cargo-layering-policy.mjs).",
  ]);
});

test("workspaceLayeringErrors admits only the documented dev-crate exceptions", () => {
  const meta = layerMetadata([
    {
      name: "sage-git",
      dependencies: [layerDep("sage-test-support", { optional: true })],
    },
    {
      name: "sage-workspace",
      dependencies: [
        layerDep("sage-test-support", { optional: true }),
        layerDep("sage-test-support", { kind: "dev" }),
      ],
    },
    {
      name: "sage-binding-codex",
      dependencies: [layerDep("sage-test-fixtures", { optional: true })],
    },
    {
      name: "sage-acp-service",
      dependencies: [
        layerDep("sage-test-fixtures"),
        layerDep("sage-test-support"),
      ],
    },
    {
      name: "sage-test-fixtures",
      dependencies: [
        layerDep("sage-acp-core"),
        layerDep("sage-acp-runtime"),
        layerDep("sage-acp-service", { kind: "dev" }),
      ],
    },
    { name: "sage-test-support", dependencies: [layerDep("sage-domain")] },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage-acp-service may not take a non-optional normal dependency on sage-test-fixtures.",
    "sage-acp-service may not take a normal dependency on sage-test-support (only documented optional test-support features may).",
    "sage-test-fixtures (L2) may not depend upward on sage-acp-runtime (L4).",
    "sage-test-support (L0) may not depend upward on sage-domain (L1).",
    "sage-workspace may not take a normal dependency on sage-test-support (only documented optional test-support features may).",
  ]);
});

test("the layer table lists every workspace crate directory and the shell", () => {
  const crateDirs = readdirSync(path.join(process.cwd(), "crates"), {
    withFileTypes: true,
  })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name);
  const listed = new Set([
    ...Object.keys(CRATE_LAYERS),
    ...Object.keys(DEV_CRATE_CEILINGS),
  ]);
  assert.deepEqual(
    crateDirs.filter((name) => !listed.has(name)),
    [],
  );
  assert.equal(listed.size, crateDirs.length + 1);
  assert.equal(CRATE_LAYERS.sage, 6);
});

test("workspaceLayeringErrors rejects direct normal binding deps in sage and sage-harness-catalog while permitting dev-deps", () => {
  const meta = layerMetadata([
    {
      name: "sage",
      dependencies: [
        layerDep("sage-acp-service"),
        layerDep("sage-binding-codex"),
        layerDep("sage-binding-acp", { kind: "dev" }),
      ],
    },
    {
      name: "sage-harness-catalog",
      dependencies: [
        layerDep("sage-acp-service"),
        layerDep("sage-binding-claude"),
        layerDep("sage-binding-codex", { kind: "dev" }),
      ],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not depend directly on binding crate sage-binding-codex (route through sage-acp-service).",
    "sage-harness-catalog may not depend directly on binding crate sage-binding-claude (route through sage-acp-service).",
  ]);
});

test("workspaceLayeringErrors rejects non-optional rusqlite in non-store crates", () => {
  const meta = layerMetadata([
    {
      name: "sage",
      dependencies: [layerDep("rusqlite")],
    },
    {
      name: "sage-acp-runtime",
      dependencies: [
        layerDep("rusqlite"),
        layerDep("rusqlite", { kind: "dev" }),
      ],
    },
    {
      name: "sage-acp-service",
      dependencies: [layerDep("rusqlite")],
    },
    { name: "sage-editor", dependencies: [layerDep("rusqlite")] },
    { name: "sage-harness-catalog", dependencies: [layerDep("rusqlite")] },
    { name: "sage-terminal", dependencies: [layerDep("rusqlite")] },
    { name: "sage-ui-model", dependencies: [layerDep("rusqlite")] },
    {
      name: "sage-workbench-store",
      dependencies: [layerDep("rusqlite")],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-acp-runtime may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-acp-service may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-editor may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-harness-catalog may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-terminal may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-ui-model may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
  ]);

  const optionalMeta = layerMetadata([
    {
      name: "sage-acp-service",
      dependencies: [
        layerDep("rusqlite", { optional: true }),
        layerDep("rusqlite", { kind: "dev" }),
      ],
    },
  ]);
  assert.deepEqual(workspaceLayeringErrors(optionalMeta, new Set()), []);
});

test("workspaceLayeringErrors restricts sage-db/store-sql strictly to sage-acp-store and sage-workbench-store", () => {
  const allowed = layerMetadata([
    {
      name: "sage-db",
      features: { "store-sql": [] },
    },
    {
      name: "sage-acp-store",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
    {
      name: "sage-workbench-store",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
  ]);
  assert.deepEqual(workspaceLayeringErrors(allowed, new Set()), []);

  const forbidden = layerMetadata([
    {
      name: "sage",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
    {
      name: "sage-acp-runtime",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
    {
      name: "sage-acp-service",
      dependencies: [
        layerDep("sage-db", { kind: "dev", features: ["store-sql"] }),
      ],
      features: { custom: ["sage-db/store-sql"] },
    },
    {
      name: "sage-browser",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
    {
      name: "sage-images",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
    {
      name: "sage-binding-codex",
      dependencies: [layerDep("sage-db", { features: ["store-sql"] })],
    },
  ]);
  assert.deepEqual(workspaceLayeringErrors(forbidden, new Set()), [
    "sage may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
    "sage-acp-runtime may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
    "sage-acp-service may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
    "sage-acp-service's custom feature may not enable sage-db/store-sql (only sage-acp-store and sage-workbench-store may depend on sage-db/store-sql).",
    "sage-binding-codex may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
    "sage-browser may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
    "sage-images may not enable sage-db's store-sql feature (only sage-acp-store and sage-workbench-store may).",
  ]);
});

test("workspaceLayeringErrors accepts the current workspace cargo metadata", () => {
  const resolved = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--format-version", "1", "--all-features", "--locked"],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    ),
  );
  assert.deepEqual(workspaceLayeringErrors(resolved), []);
});

test("crateManifestHygieneErrors requires workspace lints and doctest = false", () => {
  const clean = [
    "[package]",
    'name = "sage-example"',
    "",
    "[lib]",
    "doctest = false",
    "",
    "[lints]",
    "workspace = true",
    "",
  ].join("\n");
  assert.deepEqual(
    crateManifestHygieneErrors("crates/sage-example/Cargo.toml", clean),
    [],
  );

  const dottedLints = clean.replace(
    "[lints]\nworkspace = true",
    "lints.workspace = true",
  );
  assert.deepEqual(
    crateManifestHygieneErrors("crates/sage-example/Cargo.toml", dottedLints),
    [],
  );

  const missingBoth = '[package]\nname = "sage-example"\n';
  assert.deepEqual(
    crateManifestHygieneErrors("crates/sage-example/Cargo.toml", missingBoth),
    [
      "crates/sage-example/Cargo.toml must inherit workspace lints ([lints] workspace = true).",
      "crates/sage-example/Cargo.toml must disable library doctests ([lib] doctest = false).",
    ],
  );

  const commentedOut = [
    "[lib]",
    "# doctest = false",
    "",
    "[lints]",
    "# workspace = true",
  ].join("\n");
  assert.equal(
    crateManifestHygieneErrors("crates/sage-example/Cargo.toml", commentedOut)
      .length,
    2,
  );
});

test("crateUntypedResultErrors rejects untyped Result<_, String> and Result<_, ()> on crate public APIs", () => {
  assert.deepEqual(
    crateUntypedResultErrors(
      "crates/sage-demo/src/api.rs",
      "pub fn open() -> Result<u32, String> { Ok(1) }\npub async fn close() -> Result<Vec<Option<u32>>, ()> { Ok(vec![]) }\npub fn std_err() -> Result<(), std::string::String> { Ok(()) }",
    ),
    [
      "crates/sage-demo/src/api.rs exposes untyped Result<_, String> on pub fn open; return a typed crate error instead.",
      "crates/sage-demo/src/api.rs exposes untyped Result<_, ()> on pub fn close; return a typed crate error instead.",
      "crates/sage-demo/src/api.rs exposes untyped Result<_, std::string::String> on pub fn std_err; return a typed crate error instead.",
    ],
  );
  assert.deepEqual(
    crateUntypedResultErrors(
      "crates/sage-demo/src/host.rs",
      "pub trait Host {\n  fn link(&self, url: &str) -> Result<(), String>;\n  fn close(&self) -> HostFuture<Result<(), String>>;\n  fn ping(&self) -> Result<(), ()>;\n}",
    ),
    [
      "crates/sage-demo/src/host.rs exposes untyped Result<_, String> on pub trait fn link; return a typed crate error instead.",
      "crates/sage-demo/src/host.rs exposes untyped Result<_, String> on pub trait fn close; return a typed crate error instead.",
      "crates/sage-demo/src/host.rs exposes untyped Result<_, ()> on pub trait fn ping; return a typed crate error instead.",
    ],
  );
  for (const source of [
    "pub fn open() -> Result<u32, ApiError> { Ok(1) }",
    "pub trait Host { fn link(&self) -> Result<(), HostError>; }",
    "pub(crate) fn internal() -> Result<(), String> { Ok(()) }",
    "fn private_helper() -> Result<(), ()> { Ok(()) }",
    "trait PrivateTrait { fn run(&self) -> Result<(), String>; }",
    "pub fn callback<F: FnOnce() -> Result<(), String>>(_f: F) -> Result<(), ApiError> { Ok(()) }",
    "pub fn tuple_ret() -> Vec<(&'static str, u32)> { vec![] }\nfn priv_err() -> Result<(), String> { Ok(()) }",
    "#[cfg(test)]\nmod tests { pub fn helper() -> Result<(), String> { Ok(()) } }",
    "#[cfg(test)]\npub fn helper() -> Result<(), ()> { Ok(()) }",
    "// pub fn commented() -> Result<(), String>",
    'const DOC: &str = "pub fn quoted() -> Result<(), ()>";',
  ]) {
    assert.deepEqual(
      crateUntypedResultErrors("crates/sage-demo/src/api.rs", source),
      [],
      source,
    );
  }
  for (const file of [
    "src-tauri/src/commands/ipc.rs",
    "crates/sage-demo/src/api_tests.rs",
    "crates/sage-demo/src/tests/api.rs",
    "crates/sage-demo/src/test_support/api.rs",
    "crates/sage-test-support/src/api.rs",
    "crates/sage-demo/tests/api.rs",
  ]) {
    assert.deepEqual(
      crateUntypedResultErrors(
        file,
        "pub fn open() -> Result<(), String> { Ok(()) }",
      ),
      [],
      file,
    );
  }
  assert.deepEqual(
    crateUntypedResultErrors(
      "crates/sage-demo/src/api.rs",
      [
        "pub fn multiline_string() -> Result<",
        "  u32,",
        "  String,",
        "> { Ok(1) }",
        "pub fn multiline_unit() -> Result<",
        "  u32,",
        "  (),",
        "> { Ok(1) }",
        "pub fn alloc_err() -> Result<(), ::alloc::string::String> { Ok(()) }",
        "pub fn fn_ptr_ok() -> Result<fn() -> u32, String> { Err(String::new()) }",
      ].join("\n"),
    ),
    [
      "crates/sage-demo/src/api.rs exposes untyped Result<_, String> on pub fn multiline_string; return a typed crate error instead.",
      "crates/sage-demo/src/api.rs exposes untyped Result<_, ()> on pub fn multiline_unit; return a typed crate error instead.",
      "crates/sage-demo/src/api.rs exposes untyped Result<_, alloc::string::String> on pub fn alloc_err; return a typed crate error instead.",
      "crates/sage-demo/src/api.rs exposes untyped Result<_, String> on pub fn fn_ptr_ok; return a typed crate error instead.",
    ],
  );
  assert.deepEqual(
    crateUntypedResultErrors(
      "crates/sage-demo/src/test_only.rs",
      "pub fn open() -> Result<(), String> { Ok(()) }",
      new Set(["crates/sage-demo/src/test_only.rs"]),
    ),
    [],
  );
});

test("smallTsFileRatchetErrors enforces the <40-line production TS cap bidirectionally and ignores tests, fixtures, and declarations", () => {
  assert.equal(SMALL_TS_FILE_LINE_THRESHOLD, 40);
  const sample = new Map([
    ["src/app/a.ts", 12],
    ["src/app/b.tsx", 39],
    ["src/app/exact.ts", 40],
    ["src/app/large.ts", 120],
    ["src/app/a.test.ts", 5],
    ["src/app/a.fixture.ts", 8],
    ["src/app/types.d.ts", 4],
    ["src/test/helper.ts", 10],
    ["scripts/tool.ts", 6],
  ]);
  const measured = collectSmallTsFiles(sample);
  assert.equal(measured.count, 2);
  assert.deepEqual(
    evaluateSmallTsFileRatchet(measured, {
      threshold: 40,
      count: 2,
      files: ["src/app/a.ts", "src/app/b.tsx"],
    }),
    [],
  );
  const grown = evaluateSmallTsFileRatchet(measured, {
    threshold: 40,
    count: 1,
    files: ["src/app/a.ts"],
  });
  assert.equal(grown.length, 1);
  assert.match(grown[0], /baseline 1, \+1/u);
  const shrunk = evaluateSmallTsFileRatchet(measured, {
    threshold: 40,
    count: 3,
    files: ["src/app/a.ts", "src/app/b.tsx", "src/app/c.ts"],
  });
  assert.equal(shrunk.length, 1);
  assert.match(shrunk[0], /below baseline 3 \(-1\)/u);
});

test("expandRustUseTree expands grouped, nested, self, and aliased imports", () => {
  assert.deepEqual(
    expandRustUseTree("std::sync::{mpsc::{self, channel as ch, Sender}, Arc}"),
    [
      { path: "std::sync::mpsc", local: "mpsc" },
      { path: "std::sync::mpsc::channel", local: "ch" },
      { path: "std::sync::mpsc::Sender", local: "Sender" },
      { path: "std::sync::Arc", local: "Arc" },
    ],
  );
  assert.deepEqual(expandRustUseTree("::rusqlite::params"), [
    { path: "rusqlite::params", local: "params" },
  ]);
});

test("unboundedStdChannelErrors catches qualified, turbofish, and imported bare std channels", () => {
  const file = "crates/sage-demo/src/pump.rs";
  const message = `${file} contains forbidden unbounded std MPSC channel (use mpsc::sync_channel).`;
  for (const source of [
    "fn a() { let (tx, rx) = std::sync::mpsc::channel(); }",
    "use std::sync::mpsc;\nfn a() { let (tx, rx) = mpsc::channel::<u8>(); }",
    "fn a() { let (tx, rx) = mpsc :: channel :: < Vec<u8> > ( ); }",
    "use std::sync::mpsc::channel;\nfn a() { let (tx, rx) = channel(); }",
    "use std::sync::mpsc::{channel, Sender};\nfn a() { let (tx, rx) = channel::<u8>(); }",
    "use std::sync::{mpsc::{channel as unbounded}, Arc};\nfn a() { let p = unbounded::<()>(); }",
  ]) {
    assert.deepEqual(
      unboundedStdChannelErrors(file, source),
      [message],
      source,
    );
  }
  for (const source of [
    "use tokio::sync::mpsc;\nfn a() { let (tx, rx) = mpsc::channel::<u8>(16); }",
    "use std::sync::mpsc::sync_channel;\nfn a() { let p = sync_channel::<u8>(4); }",
    "use crossbeam::channel;\nfn a() { let p = channel(); }",
    "fn a() { let p = self.channel(); let q = other::channel(); }",
    "use std::sync::mpsc::channel;\nfn a() { let p = mpsc::sync_channel(1); }",
    '// mpsc::channel()\nfn a() { let s = "mpsc::channel()"; }',
    "#[cfg(test)]\nmod tests { fn a() { let p = std::sync::mpsc::channel(); } }",
  ]) {
    assert.deepEqual(unboundedStdChannelErrors(file, source), [], source);
  }
  assert.deepEqual(
    unboundedStdChannelErrors(
      "crates/sage-demo/src/pump_tests.rs",
      "fn a() { let p = std::sync::mpsc::channel(); }",
    ),
    [],
  );
  assert.equal(
    unboundedStdChannelErrors(
      "crates/sage-demo/src/fixture/host.rs",
      "fn a() { let p = std::sync::mpsc::channel(); }",
    ).length,
    1,
  );
});

test("stringErrorNewtypeErrors rejects single-String error newtypes in crate production code", () => {
  const file = "crates/sage-demo/src/error.rs";
  const source = [
    "pub struct BrowserTabQueryError(pub String);",
    "struct PopupSettleError(String);",
    "pub(crate) struct LaneError(pub(crate) std::string::String,);",
    "pub struct TypedError(pub ErrorKind);",
    "pub struct PairError(pub String, pub u16);",
    "pub struct Label(pub String);",
    "pub enum StoreError { Message(String) }",
    "#[cfg(test)]",
    "struct FakeError(String);",
  ].join("\n");
  assert.deepEqual(stringErrorNewtypeErrors(file, source), [
    `${file} declares single-String error newtype BrowserTabQueryError; give it typed variants instead of wrapping a String.`,
    `${file} declares single-String error newtype PopupSettleError; give it typed variants instead of wrapping a String.`,
    `${file} declares single-String error newtype LaneError; give it typed variants instead of wrapping a String.`,
  ]);
  for (const ignored of [
    "crates/sage-demo/src/error_tests.rs",
    "crates/sage-demo/tests/error.rs",
    "crates/sage-demo/src/fixture/error.rs",
    "src-tauri/src/error.rs",
  ]) {
    assert.deepEqual(stringErrorNewtypeErrors(ignored, source), [], ignored);
  }
  assert.deepEqual(
    stringErrorNewtypeErrors(
      file,
      source,
      new Set(["crates/sage-demo/src/error.rs"]),
    ),
    [],
  );
});

test("directSqliteErrors rejects rusqlite and sage_db::Connection outside the SQLite owner crates", () => {
  const message = (file) =>
    `${file} uses rusqlite or sage_db::Connection directly; route SQL through sage-acp-store or sage-workbench-store.`;
  for (const source of [
    "use rusqlite::params;",
    "use ::rusqlite::{Connection, OptionalExtension};",
    "use sage_db::rusqlite::params;",
    "use sage_db::{open_store, Connection};",
    "use sage_db::{self as db, rusqlite::OptionalExtension};",
    "use sage_db::error::SqliteResultExt;",
    "use sage_db::database::PinnedReader;",
    "fn open(conn: &sage_db::Connection) {}",
    "fn read(conn: &rusqlite::Connection) {}",
    "fn raw(db: &Database) { let _ = db.connection(); }",
    "fn raw_w(db: &Database) { let _ = db.write_connection(); }",
    "fn raw_r(db: &Database) { let _ = db.read_connection(); }",
    "fn raw_p(db: &Database) { let _ = db.try_pooled_read_connection(); }",
    "fn raw_pin(db: &Database) { let _ = db.pinned_reader(); }",
    "fn raw_s(db: &Database) { let _ = db.chat_search_reader(); }",
    "fn raw_open() { let _ = Database::open(p, c, a, o); }",
    "fn guard(_: WriteConnection<'_>) {}",
  ]) {
    for (const file of [
      "crates/sage-acp-runtime/src/ledger.rs",
      "src-tauri/src/commands/acp/background_output.rs",
    ]) {
      assert.deepEqual(
        directSqliteErrors(file, source),
        [message(file)],
        source,
      );
    }
  }
  const store = "use sage_db::{Connection, rusqlite::params};";
  for (const owner of [
    "crates/sage-db/src/lib.rs",
    "crates/sage-acp-store/src/store/chats.rs",
    "crates/sage-workbench-store/src/layout.rs",
  ]) {
    assert.deepEqual(directSqliteErrors(owner, store), [], owner);
  }
  for (const [file, source] of [
    [
      "crates/sage-acp-runtime/src/ledger.rs",
      "use sage_db::open_store;\nfn a(s: &Store) {}",
    ],
    [
      "crates/sage-acp-runtime/src/ledger.rs",
      '// rusqlite::Connection\nconst S: &str = "sage_db::Connection";',
    ],
    [
      "crates/sage-acp-runtime/src/ledger.rs",
      "#[cfg(test)]\nmod tests { use rusqlite::params; }",
    ],
    [
      "crates/sage-acp-runtime/src/ledger.rs",
      '#[cfg(any(test, feature = "test-support"))]\nuse sage_db::Connection;',
    ],
    ["crates/sage-acp-runtime/src/ledger_tests.rs", "use rusqlite::params;"],
    ["crates/sage-acp-runtime/src/store_fixtures.rs", "use rusqlite::params;"],
    [
      "crates/sage-acp-runtime/src/my_rusqlite_shim.rs",
      "fn not_sqlite_rusqlite_suffix() {}",
    ],
  ]) {
    assert.deepEqual(
      directSqliteErrors(file, source),
      [],
      `${file}: ${source}`,
    );
  }
});

test("pendingRuleErrors exempts listed hits, rejects new ones, and fails stale entries", () => {
  const sources = [
    ["crates/sage-a/src/error.rs", "pub struct AError(pub String);"],
    ["crates/sage-b/src/error.rs", "pub struct BError(pub String);"],
    ["crates/sage-c/src/error.rs", "pub enum CError { Io }"],
  ];
  assert.deepEqual(
    pendingRuleErrors(
      sources,
      stringErrorNewtypeErrors,
      new Set(["crates/sage-a/src/error.rs", "crates/sage-c/src/error.rs"]),
      "single-String error newtype",
      new Set(),
    ),
    [
      "crates/sage-b/src/error.rs declares single-String error newtype BError; give it typed variants instead of wrapping a String.",
      "crates/sage-c/src/error.rs no longer has a pending single-String error newtype site; delete it from the pending list in scripts/rust-source-policy.mjs.",
    ],
  );
});

test("the pending direct-SQLite and error-newtype lists name only non-owner production files", () => {
  for (const file of PENDING_DIRECT_SQLITE_FILES) {
    assert.ok(
      ![...SQLITE_OWNER_CRATES].some((owner) => file.startsWith(`${owner}/`)),
      file,
    );
  }
  assert.ok(PENDING_DIRECT_SQLITE_FILES.size <= 21);
  assert.equal(PENDING_STRING_ERROR_NEWTYPE_FILES.size, 0);
});

function targetMetadata(packages) {
  return {
    workspace_members: packages
      .filter((pkg) => pkg.member !== false)
      .map((pkg) => pkg.name),
    packages: packages.map((pkg) => ({
      id: pkg.name,
      name: pkg.name,
      manifest_path: `/repo/crates/${pkg.name}/Cargo.toml`,
      targets: [
        { name: pkg.lib ?? pkg.name.replaceAll("-", "_"), kind: ["lib"] },
      ],
      dependencies: pkg.dependencies ?? [],
    })),
  };
}

function targetDep(name, target, extra = {}) {
  return { name, target, kind: null, optional: false, rename: null, ...extra };
}

test("targetDependencyErrors requires every target-table dependency to be named in member sources", () => {
  const meta = targetMetadata([
    {
      name: "sage-demo",
      dependencies: [
        targetDep("libc", "cfg(unix)"),
        targetDep("windows-sys", "cfg(windows)"),
        targetDep("gdkwayland-sys", 'cfg(target_os = "linux")'),
        targetDep("objc2", 'cfg(target_os = "macos")'),
        targetDep("uuid", "cfg(windows)", { kind: "dev" }),
        targetDep("cc", "cfg(windows)", { kind: "build" }),
        targetDep("serde", null),
        targetDep("windows-core", "cfg(windows)"),
      ],
    },
    { name: "libc", member: false },
    { name: "windows-sys", member: false },
    { name: "gdkwayland-sys", member: false, lib: "gdk_wayland_sys" },
    { name: "objc2", member: false },
    { name: "uuid", member: false },
    { name: "windows-core", member: false },
  ]);
  const sources = [
    "use libc::pid_t;",
    "fn a() { gdk_wayland_sys::gdk_wayland_display_get_type(); }",
    '// objc2::rc::Retained is unused\nconst S: &str = "uuid::Uuid";',
    "fn b() { windows_sys::Win32::Foundation::CloseHandle(0); }",
  ];
  const allowlist = new Map([
    ["sage-demo windows-core", "macro expansion"],
    ["sage-gone windows-core", "stale"],
  ]);
  assert.deepEqual(
    targetDependencyErrors(meta, () => sources, allowlist),
    [
      'sage-demo declares normal target dependency objc2 (cfg(target_os = "macos")) but none of its Rust sources names objc2; remove it or add a reviewed TARGET_DEPENDENCY_ALLOWLIST entry.',
      "sage-demo declares dev target dependency uuid (cfg(windows)) but none of its Rust sources names uuid; remove it or add a reviewed TARGET_DEPENDENCY_ALLOWLIST entry.",
      'TARGET_DEPENDENCY_ALLOWLIST entry "sage-gone windows-core" no longer matches a target dependency; delete it.',
    ],
  );
});

test("targetDependencyErrors accepts the current workspace manifests", () => {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--format-version", "1", "--all-features", "--locked"],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    ),
  );
  assert.deepEqual(targetDependencyErrors(metadata, readMemberRustSources), []);
});

test("NEW-0812-1: 400-line production cap strips only strict #[cfg(test)] items and keeps feature-gated code counted", () => {
  const source = [
    "pub fn prod_fn() {",
    "    let x = 1;",
    "}",
    '#[cfg(feature = "test-support")]',
    "pub fn test_support_fn() {",
    "    let a = 1;",
    "    let b = 2;",
    "}",
    '#[cfg(feature = "fixture")]',
    "pub fn fixture_fn() {",
    "    let c = 3;",
    "}",
    '#[cfg(any(test, feature = "test-support"))]',
    "pub fn shared_fn() {",
    "    let d = 4;",
    "}",
    '#[cfg(all(windows, feature = "acp-fixture"))]',
    "pub fn acp_fixture_fn() {",
    "    let e = 5;",
    "}",
    "#[cfg(test)]",
    "mod unit_tests {",
    "    #[test]",
    "    fn stripped_unit_test() {",
    "        assert_eq!(1, 1);",
    "    }",
    "}",
    '#[cfg(all(test, feature = "fixture"))]',
    "fn stripped_test_only_helper() {",
    "    let f = 6;",
    "}",
  ].join("\n");

  // prod_fn (3) + test_support_fn (5) + fixture_fn (4) + shared_fn (4) + acp_fixture_fn (4) = 20 lines.
  // unit_tests (7 lines) and all(test, feature="fixture") (4 lines) are stripped.
  assert.equal(rustProductionCapLineCount(source), 20);
});

test("REG-1b: rustSrcIncludeTargetErrors catches missing src/ include_str! and include_bytes! targets", () => {
  const existing = new Set([
    "src/ports/promptAttachments.ts",
    "src/features/chat/acp/harnessRenderParity.fixture.json",
  ]);
  const sources = [
    [
      "crates/sage-acp-service/src/service/prompt_files/tests.rs",
      [
        'let ok = include_str!("../../../../../src/ports/promptAttachments.ts");',
        'let moved = include_str!("../../../../../src/features/chat/composerPasteText.ts");',
        'let raw = include_bytes!(r#"../../../../../src/features/missing.bin"#);',
        '// include_str!("../../../../../src/ignored-comment.ts")',
        'const DOC: &str = "include_str!(\\"../../../../../src/ignored-literal.ts\\")";',
        'let local = include_str!("sibling-not-under-src.json");',
      ].join("\n"),
    ],
    [
      "crates/sage-acp-service/src/tests/render_parity.rs",
      [
        "const OK: &str = include_str!(concat!(",
        '    env!("CARGO_MANIFEST_DIR"),',
        '    "/../../src/features/chat/acp/harnessRenderParity.fixture.json"',
        "));",
        "const MISSING: &[u8] = include_bytes!(concat!(",
        '    env!("CARGO_MANIFEST_DIR"),',
        '    "/../../src/features/chat/acp/missing.fixture.json"',
        "));",
      ].join("\n"),
    ],
    [
      "src-tauri/src/commands/project/workspace/replace/tests.rs",
      'let limits = include_str!("../../../../../../src/features/search/workspaceSearchLimits.ts");',
    ],
  ];

  assert.deepEqual(
    rustSrcIncludeTargetErrors(sources, (target) => existing.has(target)),
    [
      "crates/sage-acp-service/src/service/prompt_files/tests.rs references missing frontend file src/features/chat/composerPasteText.ts via include_str!; update the Rust include path or restore the file.",
      "crates/sage-acp-service/src/service/prompt_files/tests.rs references missing frontend file src/features/missing.bin via include_bytes!; update the Rust include path or restore the file.",
      "crates/sage-acp-service/src/tests/render_parity.rs references missing frontend file src/features/chat/acp/missing.fixture.json via include_bytes!; update the Rust include path or restore the file.",
      "src-tauri/src/commands/project/workspace/replace/tests.rs references missing frontend file src/features/search/workspaceSearchLimits.ts via include_str!; update the Rust include path or restore the file.",
    ],
  );
});

test("REG-1b: every workspace Rust include_str!/include_bytes! target under src/ exists", () => {
  const walkRs = (dir) => {
    const out = [];
    if (!existsSync(dir)) return out;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) out.push(...walkRs(full));
      else if (entry.name.endsWith(".rs")) out.push(full);
    }
    return out;
  };
  const files = [
    ...walkRs("crates"),
    ...walkRs("src-tauri/src"),
    ...walkRs("src-tauri/tests"),
  ];
  const sources = files.map((file) => [
    file.split(path.sep).join("/"),
    readFileSync(file, "utf8"),
  ]);
  const foundTargets = new Set(
    sources.flatMap(([file, source]) =>
      rustSrcIncludeTargets(file, source).map((entry) => entry.target),
    ),
  );
  for (const expected of [
    "src/domain/attachedContext.ts",
    "src/ports/promptAttachments.ts",
    "src/features/chat/composer/composerPasteText.ts",
    "src/features/search/workspaceSearchLimits.ts",
  ]) {
    assert.ok(
      foundTargets.has(expected),
      `Expected workspace scan to discover Rust include target ${expected}`,
    );
  }
  assert.deepEqual(
    rustSrcIncludeTargetErrors(sources, (target) => existsSync(target)),
    [],
  );
});
