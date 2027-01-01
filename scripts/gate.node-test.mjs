import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  cargoFeatureArgs,
  lintFeatures,
  testFeatures,
} from "./cargo-features.mjs";
import {
  formatFocusedDryRun,
  hasMatchedTests,
  planFocused,
} from "./focused-plan.mjs";
import { environmentForGateStep } from "./gate-env.mjs";
import { plans, stepConfiguration, steps } from "./gate-plan.mjs";
import {
  changedFilesWithStatus,
  partitionTrackedRustFiles,
  selectCrates,
  touchedSteps,
} from "./touched-crates.mjs";

test("the local tiers follow the pure-Rust GPUI pull-request and release split", () => {
  assert.deepEqual(Object.keys(plans), ["fast", "changed", "full"]);
  assert.deepEqual(plans.fast, [
    "policy",
    "layering",
    "rustfmt",
    "clippy",
    "clippy-lib",
  ]);
  assert.deepEqual(plans.changed, [...plans.fast, "rust-test"]);
  assert.deepEqual(plans.full, [...plans.changed, "rust-release"]);

  assert.deepEqual(stepConfiguration("policy").command, [
    "npm",
    "run",
    "check:policy",
  ]);
  assert.deepEqual(stepConfiguration("layering").command, [
    "node",
    "scripts/cargo-layering-policy.mjs",
  ]);
  assert.deepEqual(stepConfiguration("rustfmt").command, [
    "cargo",
    "fmt",
    "--all",
    "--",
    "--check",
  ]);
  assert.deepEqual(stepConfiguration("rust-release").command, [
    "cargo",
    "check",
    "--release",
    "-p",
    "sage-gpui",
  ]);
});

test("Clippy and cargo test omit --features when the feature list is empty", () => {
  const clippy = stepConfiguration("clippy").command;
  const clippyLib = stepConfiguration("clippy-lib").command;
  const rustTest = stepConfiguration("rust-test").command;

  assert.ok(!clippy.includes("--all-features"));
  assert.deepEqual(clippy, [
    "cargo",
    "clippy",
    "--workspace",
    "--all-targets",
    ...cargoFeatureArgs(lintFeatures()),
    "--",
    "-D",
    "warnings",
  ]);
  assert.deepEqual(clippyLib, [
    "cargo",
    "clippy",
    "--workspace",
    "--lib",
    ...cargoFeatureArgs(lintFeatures()),
    "--",
    "-D",
    "warnings",
  ]);
  assert.deepEqual(rustTest, [
    "cargo",
    "test",
    "--workspace",
    ...cargoFeatureArgs(testFeatures()),
    "--no-fail-fast",
  ]);
  assert.deepEqual(cargoFeatureArgs([]), []);
  assert.deepEqual(cargoFeatureArgs(["a", "b"]), ["--features", "a,b"]);
});

test("gate passes the ambient environment through unchanged", () => {
  const environment = { KEEP: "value" };
  assert.equal(environmentForGateStep("clippy", environment), environment);
  const clippy = stepConfiguration("clippy");
  assert.equal(clippy.env, process.env);
  assert.deepEqual(clippy.command, steps.clippy);
});

const crate = (name, dependencies = [], extra = {}) => ({
  name,
  dir: name === "app" ? "apps/app" : `crates/${name}`,
  features: [],
  dependencies,
  includes: [],
  findsCheckout: false,
  testTargets: [],
  ...extra,
});
const crates = [
  crate("app", ["service"], {
    testTargets: [
      {
        name: "contracts",
        srcPath: "apps/app/tests/contracts/main.rs",
        requiredFeatures: [],
        submodules: ["chat_transcript_contracts", "surface_level_contracts"],
      },
      {
        name: "diagram_fit_contracts",
        srcPath: "apps/app/tests/diagram_fit_contracts.rs",
        requiredFeatures: [],
      },
      {
        name: "ui_a11y_contracts",
        srcPath: "apps/app/tests/ui_a11y_contracts.rs",
        requiredFeatures: [],
      },
    ],
  }),
  crate("db", [], {
    features: ["test-support"],
    testTargets: [
      {
        name: "database_pool_contracts",
        srcPath: "crates/db/tests/database_pool_contracts.rs",
        requiredFeatures: ["test-support"],
      },
    ],
  }),
  crate("db-tools", [], { findsCheckout: true }),
  crate("service", ["store"], { includes: ["crates/db-tools/src/job.rs"] }),
  crate("store", ["db"], {
    features: ["fixture", "test-support"],
    testTargets: [
      {
        name: "contracts",
        srcPath: "crates/store/tests/contracts/main.rs",
        requiredFeatures: [],
        submodules: ["layout_contracts"],
      },
    ],
  }),
];
const everyone = crates.map(({ name }) => name);

test("a changed file selects the crates that own or read it", () => {
  for (const [files, touched, dependents] of [
    [["docs/architecture.md", "scripts/gate.mjs"], [], []],
    [["crates/db/src/lib.rs"], ["db"], ["app", "service", "store"]],
    [["crates/db-tools/src/lib.rs"], ["db-tools"], []],
    [["crates/db-tools/src/job.rs"], ["db-tools", "service"], ["app"]],
    [["tests/fixtures/trace.json"], ["db-tools"], []],
    [["docs/performance/budgets.json"], ["db-tools"], []],
    [["Cargo.lock"], everyone, []],
    [["crates/removed/src/lib.rs"], everyone, []],
  ]) {
    assert.deepEqual(
      selectCrates(files, crates),
      { touched, dependents },
      files.join(),
    );
  }
});

test("dependents are checked but not tested, with their workspace features", () => {
  const selected = selectCrates(["crates/store/src/lib.rs"], crates);
  const features = ["--features", "store/fixture,store/test-support"];
  const reached = ["-p", "app", "-p", "service", "-p", "store", ...features];
  assert.deepEqual(touchedSteps(selected, crates), [
    {
      name: "rust-check",
      command: ["cargo", "check", ...reached, "--all-targets", "--keep-going"],
    },
    {
      name: "rust-test",
      command: ["cargo", "test", "-p", "store", ...features, "--no-fail-fast"],
    },
  ]);
  assert.deepEqual(
    touchedSteps(selectCrates(["README.md"], crates), crates),
    [],
  );
});

test("partitionTrackedRustFiles isolates sibling prefixes and includes nested crates", () => {
  const root = path.resolve("/repo");
  const byDir = partitionTrackedRustFiles(
    root,
    [
      "crates/db/src/lib.rs",
      "crates/db-tools/src/lib.rs",
      "crates/db/sub/src/lib.rs",
      "crates/db/src/café.rs",
      "build.rs",
    ],
    ["crates/db", "crates/db-tools", "crates/db/sub", ""],
  );
  assert.deepEqual(byDir.get("crates/db"), [
    path.join(root, "crates/db/src/lib.rs"),
    path.join(root, "crates/db/sub/src/lib.rs"),
    path.join(root, "crates/db/src/café.rs"),
  ]);
  assert.deepEqual(byDir.get("crates/db-tools"), [
    path.join(root, "crates/db-tools/src/lib.rs"),
  ]);
  assert.deepEqual(byDir.get("crates/db/sub"), [
    path.join(root, "crates/db/sub/src/lib.rs"),
  ]);
  assert.equal(byDir.get("").length, 5);
});

test("changedFilesWithStatus captures staged, unstaged, untracked, renamed, deleted, and non-ASCII files", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "sage-gate-diff-"));
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: repo,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  try {
    git("init", "-b", "main");
    git("config", "user.email", "test@example.com");
    git("config", "user.name", "Test");
    mkdirSync(path.join(repo, "crates/a/tests"), { recursive: true });
    writeFileSync(path.join(repo, "crates/a/tests/old.rs"), "#[test] fn a() {}\n");
    writeFileSync(path.join(repo, "crates/a/tests/keep.rs"), "#[test] fn k() {}\n");
    git("add", ".");
    git("commit", "-m", "init");

    git("mv", "crates/a/tests/old.rs", "crates/a/tests/renamed.rs");
    writeFileSync(path.join(repo, "crates/a/tests/café.rs"), "#[test] fn c() {}\n");
    const status = changedFilesWithStatus(repo, "main");
    assert.deepEqual(status.files, [
      "crates/a/tests/café.rs",
      "crates/a/tests/old.rs",
      "crates/a/tests/renamed.rs",
    ]);
    assert.deepEqual(status.deleted, ["crates/a/tests/old.rs"]);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("planFocused narrows purely test-only edits, runs focused targets before fallbacks, and checks dependents after tests", () => {
  // 1. Purely test-only edit on consolidated contracts + standalone target
  const testOnly = planFocused(
    [
      "apps/app/tests/contracts/surface_level_contracts.rs",
      "apps/app/tests/diagram_fit_contracts.rs",
    ],
    crates,
  );
  assert.deepEqual(
    testOnly.steps.map((s) => [s.name, s.command, Boolean(s.requireMatchedTests)]),
    [
      [
        "focused-app-contracts",
        [
          "cargo",
          "test",
          "-p",
          "app",
          "--test",
          "contracts",
          "--no-fail-fast",
          "--",
          "surface_level_contracts::",
        ],
        true,
      ],
      [
        "focused-app-tests",
        ["cargo", "test", "-p", "app", "--test", "diagram_fit_contracts", "--no-fail-fast"],
        false,
      ],
    ],
  );
  assert.deepEqual(testOnly.fallbackReasons, []);
  assert.ok(testOnly.skippedWork.some((s) => s.includes("2 of 3 test targets")));

  // 2. Preserves feature-gated test-support and isolated standalone harnesses
  const featureTest = planFocused(["crates/db/tests/database_pool_contracts.rs"], crates);
  assert.deepEqual(featureTest.steps, [
    {
      name: "focused-db-tests",
      command: [
        "cargo",
        "test",
        "-p",
        "db",
        "--features",
        "db/test-support",
        "--test",
        "database_pool_contracts",
        "--no-fail-fast",
      ],
    },
  ]);

  // 3. Mixed src + mapped tests (PR #1458 shape): changed tests run FIRST, then full crate tests
  const mixed = planFocused(
    [
      "apps/app/src/shell/titlebar.rs",
      "apps/app/tests/contracts/chat_transcript_contracts.rs",
      "apps/app/tests/contracts/surface_level_contracts.rs",
      "apps/app/tests/diagram_fit_contracts.rs",
    ],
    crates,
  );
  assert.deepEqual(
    mixed.steps.map((s) => s.name),
    ["focused-app-contracts", "focused-app-tests", "rust-test"],
  );
  assert.deepEqual(mixed.steps[0].command.slice(-2), [
    "chat_transcript_contracts::",
    "surface_level_contracts::",
  ]);
  assert.ok(mixed.fallbackReasons.some((r) => r.includes("production or non-test source")));

  // 4. Model/source-only edit with dependents: touched tests run BEFORE downstream check
  const modelEdit = planFocused(["crates/store/src/lib.rs"], crates);
  assert.deepEqual(
    modelEdit.steps.map((s) => s.name),
    ["rust-test", "rust-check"],
  );
  assert.deepEqual(modelEdit.steps[0].command, [
    "cargo",
    "test",
    "-p",
    "store",
    "--features",
    "store/fixture,store/test-support",
    "--no-fail-fast",
  ]);

  // 5. Dry-run summary explains files, packages, targets, features, fallbacks, and skipped work
  const dryRun = formatFocusedDryRun(modelEdit, (name) => stepConfiguration(name).command);
  assert.ok(dryRun.some((l) => l.startsWith("changed files (1): crates/store/src/lib.rs")));
  assert.ok(dryRun.some((l) => l.startsWith("selected packages: store (dependents: app, service)")));
  assert.ok(dryRun.some((l) => l.includes("store/test-support")));
  assert.ok(dryRun.some((l) => l.startsWith("fallback reasons:")));
  assert.ok(dryRun.some((l) => l.startsWith("skipped work:")));

  // 6. Upstream src + downstream test-only edit still checks the downstream crate's all-targets
  const crossLayer = planFocused(
    ["crates/db/src/lib.rs", "apps/app/tests/diagram_fit_contracts.rs"],
    crates,
  );
  assert.deepEqual(
    crossLayer.steps.map((s) => s.name),
    ["focused-app-tests", "rust-test", "rust-check"],
  );
  const crossCheck = crossLayer.steps.at(-1).command;
  for (const pkg of ["app", "db", "service", "store"]) {
    assert.ok(crossCheck.includes(pkg), `rust-check must include ${pkg}`);
  }

  // Sole downstream dependent has a test-only edit (selected.dependents is empty)
  const soleDependent = planFocused(
    ["crates/service/src/lib.rs", "apps/app/tests/diagram_fit_contracts.rs"],
    crates,
  );
  assert.deepEqual(
    soleDependent.steps.map((s) => s.name),
    ["focused-app-tests", "rust-test", "rust-check"],
  );
  assert.ok(soleDependent.steps.at(-1).command.includes("app"));

  // 7. Target requiredFeatures apply even when crate.features is empty (e.g. sage-terminal/failure_lifecycle)
  const optInFeatureCrates = [
    crate("terminal", [], {
      testTargets: [
        {
          name: "failure_lifecycle",
          srcPath: "crates/terminal/tests/failure_lifecycle.rs",
          requiredFeatures: ["test-support"],
        },
      ],
    }),
  ];
  const reqFeaturePlan = planFocused(
    ["crates/terminal/tests/failure_lifecycle.rs"],
    optInFeatureCrates,
  );
  assert.deepEqual(reqFeaturePlan.featureFlags, ["terminal/test-support"]);
  assert.deepEqual(reqFeaturePlan.steps, [
    {
      name: "focused-terminal-tests",
      command: [
        "cargo",
        "test",
        "-p",
        "terminal",
        "--features",
        "terminal/test-support",
        "--test",
        "failure_lifecycle",
        "--no-fail-fast",
      ],
    },
  ]);
});

test("planFocused falls back conservatively on helpers, manifests, fixtures, deletions, scripts, and unknown paths", () => {
  for (const [label, files, options, expectedSteps] of [
    [
      "shared test helper",
      ["crates/store/tests/contracts/common/mod.rs"],
      {},
      ["rust-test", "rust-check"],
    ],
    [
      "unmapped contracts helper",
      ["apps/app/tests/chat_turns/mod.rs"],
      {},
      ["rust-test"],
    ],
    [
      "crate manifest",
      ["apps/app/Cargo.toml", "apps/app/tests/diagram_fit_contracts.rs"],
      {},
      ["rust-test"],
    ],
    [
      "crate build script",
      ["apps/app/build.rs", "apps/app/tests/diagram_fit_contracts.rs"],
      {},
      ["rust-test"],
    ],
    [
      "shared fixture",
      ["tests/fixtures/trace.json"],
      {},
      ["rust-test"],
    ],
    [
      "deleted or renamed test target",
      ["apps/app/tests/diagram_fit_contracts.rs"],
      { deleted: ["apps/app/tests/old_contracts.rs"] },
      ["rust-test"],
    ],
    [
      "script/policy edit",
      ["scripts/gate.mjs", "apps/app/tests/diagram_fit_contracts.rs"],
      {},
      ["policy", "layering", "rust-test"],
    ],
    [
      "unknown root path",
      ["mystery.cfg"],
      {},
      ["policy", "layering", "rust-test"],
    ],
  ]) {
    const plan = planFocused(files, crates, options);
    assert.deepEqual(
      plan.steps.map((s) => s.name),
      expectedSteps,
      `${label}: steps`,
    );
    assert.ok(plan.fallbackReasons.length > 0, `${label}: fallback reason`);
  }
});

test("hasMatchedTests fails closed on zero-match filter output and gate CLI rejects invalid usage", () => {
  assert.equal(hasMatchedTests("running 0 tests\ntest result: ok. 0 passed;"), false);
  assert.equal(hasMatchedTests("running 1 test\ntest foo ... ok"), true);
  assert.equal(hasMatchedTests("running 0 tests\nrunning 4 tests\n"), true);

  const missingBase = spawnSync(process.execPath, ["scripts/gate.mjs", "focused", "--list"], {
    encoding: "utf8",
  });
  assert.equal(missingBase.status, 2);
  assert.match(missingBase.stderr, /focused needs --base/u);

  const badRef = spawnSync(
    process.execPath,
    ["scripts/gate.mjs", "focused", "--base", "refs/heads/does-not-exist-99999", "--list"],
    { encoding: "utf8" },
  );
  assert.equal(badRef.status, 2);
});
