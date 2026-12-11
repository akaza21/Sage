import {
  cargoFeatureArgs,
  lintFeatures,
  testFeatures,
} from "./cargo-features.mjs";
import { environmentForGateStep } from "./gate-env.mjs";

const lintFeatureArgs = cargoFeatureArgs(lintFeatures());
const testFeatureArgs = cargoFeatureArgs(testFeatures());

export const steps = {
  policy: ["npm", "run", "check:policy"],
  layering: ["node", "scripts/cargo-layering-policy.mjs"],
  rustfmt: ["cargo", "fmt", "--all", "--", "--check"],
  clippy: [
    "cargo",
    "clippy",
    "--workspace",
    "--all-targets",
    ...lintFeatureArgs,
    "--",
    "-D",
    "warnings",
  ],
  // The library targets alone, so no dev-dependency turns on a crate's
  // `test-support` feature and the production configuration is linted too.
  "clippy-lib": [
    "cargo",
    "clippy",
    "--workspace",
    "--lib",
    ...lintFeatureArgs,
    "--",
    "-D",
    "warnings",
  ],
  "rust-test": [
    "cargo",
    "test",
    "--workspace",
    ...testFeatureArgs,
    "--no-fail-fast",
  ],
  "rust-release": ["cargo", "check", "--release", "-p", "sage-gpui"],
};

const policySteps = ["policy", "layering"];
const rustLintSteps = ["rustfmt", "clippy", "clippy-lib"];
const rustTestSteps = ["rust-test"];

export const plans = {
  fast: [...policySteps, ...rustLintSteps],
  changed: [...policySteps, ...rustLintSteps, ...rustTestSteps],
  full: [...policySteps, ...rustLintSteps, ...rustTestSteps, "rust-release"],
};

export function stepConfiguration(name) {
  const configured = steps[name];
  if (Array.isArray(configured)) {
    return { command: configured, env: environmentForGateStep(name) };
  }
  return configured;
}
