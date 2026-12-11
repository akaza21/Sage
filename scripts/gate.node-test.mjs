import assert from "node:assert/strict";
import test from "node:test";

import {
  cargoFeatureArgs,
  lintFeatures,
  testFeatures,
} from "./cargo-features.mjs";
import { environmentForGateStep } from "./gate-env.mjs";
import { plans, stepConfiguration, steps } from "./gate-plan.mjs";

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
