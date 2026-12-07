import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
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
  crateManifestHygieneErrors,
  workspaceLayeringErrors,
} from "./cargo-layering-policy.mjs";
import { validateMainCapabilityPermissions } from "./check-policy-permissions.mjs";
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
  SMALL_TS_FILE_LINE_THRESHOLD,
  SMALL_TS_FILE_MAX_COUNT,
  smallTsFileRatchetErrors,
  sourceSecurityErrors,
  testDoubleStructErrors,
} = await import("./check-policy.mjs");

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
  // cfg(any(test, feature)) still links into feature builds.
  assert.equal(
    testDoubleStructErrors(
      "crates/sage-demo/src/store.rs",
      `#[cfg(any(test, feature = "test-support"))]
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
    "sage-acp-runtime may not depend upward on sage-acp-service.",
    "sage-acp-runtime may not depend upward on sage-browser.",
    "sage-acp-runtime may not depend on binding crate sage-binding-codex.",
    "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
    "sage-binding-acp may not depend upward on sage-acp-store.",
    "sage-binding-acp may not depend upward on sage-workbench-store.",
    "sage-binding-acp may not depend upward on sage-acp-service.",
    "sage-browser may not depend on sage-acp-service.",
    "sage-browser may not depend on the app shell crate sage.",
    "sage-workbench-store may not depend upward on sage-acp-runtime.",
    "sage-workbench-store may not depend upward on sage-acp-service.",
    "sage-workbench-store may not depend upward on sage-browser.",
    "sage-workbench-store may not depend on binding crate sage-binding-acp.",
  ]);

  // Temporary allowlist only exempts named edges, never sibling or shell deps.
  assert.deepEqual(
    workspaceLayeringErrors(
      meta,
      new Set([
        "sage-binding-acp -> sage-acp-store",
        "sage-browser -> sage-acp-service",
      ]),
    ),
    [
      "sage may not take a non-optional normal dependency on sage-test-fixtures.",
      "sage-acp-runtime may not depend upward on sage-acp-service.",
      "sage-acp-runtime may not depend upward on sage-browser.",
      "sage-acp-runtime may not depend on binding crate sage-binding-codex.",
      "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
      "sage-binding-acp may not depend upward on sage-workbench-store.",
      "sage-binding-acp may not depend upward on sage-acp-service.",
      "sage-browser may not depend on the app shell crate sage.",
      "sage-workbench-store may not depend upward on sage-acp-runtime.",
      "sage-workbench-store may not depend upward on sage-acp-service.",
      "sage-workbench-store may not depend upward on sage-browser.",
      "sage-workbench-store may not depend on binding crate sage-binding-acp.",
    ],
  );
});

test("workspaceLayeringErrors rejects direct normal binding deps in sage while permitting dev-deps", () => {
  const meta = layerMetadata([
    {
      name: "sage",
      dependencies: [
        layerDep("sage-acp-service"),
        layerDep("sage-binding-codex"),
        layerDep("sage-binding-acp", { kind: "dev" }),
      ],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not depend directly on binding crate sage-binding-codex (route through sage-acp-service).",
  ]);
});

test("workspaceLayeringErrors rejects non-optional rusqlite in sage, sage-acp-runtime, and sage-acp-service", () => {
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
    {
      name: "sage-workbench-store",
      dependencies: [layerDep("rusqlite")],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-acp-runtime may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
    "sage-acp-service may not take a non-optional normal dependency on rusqlite (route SQL through sage-acp-store or sage-workbench-store).",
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

test("smallTsFileRatchetErrors enforces the <40-line production TS cap and ignores tests, fixtures, and declarations", () => {
  assert.equal(SMALL_TS_FILE_LINE_THRESHOLD, 40);
  assert.ok(
    SMALL_TS_FILE_MAX_COUNT < 150,
    `ratchet limit must stay below 150, got ${SMALL_TS_FILE_MAX_COUNT}`,
  );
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
  assert.deepEqual(smallTsFileRatchetErrors(sample, 2), []);
  assert.deepEqual(smallTsFileRatchetErrors(sample, 1), [
    "Found 2 production TypeScript files with fewer than 40 non-comment lines (ratchet limit 1); fold tiny glue modules into their caller or sibling module.",
  ]);
});
