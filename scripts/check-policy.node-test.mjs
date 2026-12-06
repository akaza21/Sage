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

const { sourceSecurityErrors } = await import("./check-policy.mjs");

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
        layerDep("sage-acp-service"),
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
      name: "sage-browser",
      dependencies: [layerDep("sage-acp-service"), layerDep("sage")],
    },
  ]);

  assert.deepEqual(workspaceLayeringErrors(meta, new Set()), [
    "sage may not take a non-optional normal dependency on sage-test-fixtures.",
    "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
    "sage-binding-acp may not depend upward on sage-acp-store.",
    "sage-binding-acp may not depend upward on sage-acp-service.",
    "sage-browser may not depend on sage-acp-service.",
    "sage-browser may not depend on the app shell crate sage.",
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
      "sage-binding-acp may not depend on sibling binding crate sage-binding-pi.",
      "sage-binding-acp may not depend upward on sage-acp-service.",
      "sage-browser may not depend on the app shell crate sage.",
    ],
  );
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
