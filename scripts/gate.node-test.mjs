import assert from "node:assert/strict";
import test from "node:test";

import {
  cargoFeatureArgs,
  lintFeatures,
  testFeatures,
} from "./cargo-features.mjs";
import { environmentForGateStep } from "./gate-env.mjs";
import { plans, stepConfiguration, steps } from "./gate-plan.mjs";
import { selectCrates, touchedSteps } from "./touched-crates.mjs";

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
  ...extra,
});
const crates = [
  crate("app", ["service"]),
  crate("db", [], { features: ["test-support"] }),
  crate("db-tools", [], { findsCheckout: true }),
  crate("service", ["store"], { includes: ["crates/db-tools/src/job.rs"] }),
  crate("store", ["db"], { features: ["fixture", "test-support"] }),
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
