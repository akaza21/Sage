#!/usr/bin/env node
// Sage local validation gate. Runs natively on Windows, macOS, and Linux.
//
//   node scripts/gate.mjs fast     policy, layering, rustfmt, and Clippy
//   node scripts/gate.mjs changed  fast, plus `cargo test --workspace`
//   node scripts/gate.mjs full     changed, plus `cargo check --release -p sage-gpui`
//   node scripts/gate.mjs touched  only the crates changed since --base <branch>
//   node scripts/gate.mjs focused  changed test targets first, then conservative checks (--base <branch>)
//
// Every step writes its output to work/gate-logs/<step>.log (gitignored) and
// prints one PASS/FAIL line with timing. The process exits non-zero if any
// step failed. Steps keep running after a failure so one run reports all of
// them; pass --stop-on-fail to change that.

import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import {
  formatFocusedDryRun,
  hasMatchedTests,
  planFocused,
} from "./focused-plan.mjs";
import { environmentForGateStep } from "./gate-env.mjs";
import { plans, stepConfiguration } from "./gate-plan.mjs";
import {
  changedFiles,
  changedFilesWithStatus,
  selectCrates,
  touchedSteps,
  workspaceCrates,
} from "./touched-crates.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const logDir = resolve(repo, "work", "gate-logs");
mkdirSync(logDir, { recursive: true });

const { values: options, positionals } = parseCommandLine();
const stopOnFail = options["stop-on-fail"];
const mode = positionals[0] ?? "fast";
const plan =
  mode === "touched"
    ? touchedPlan()
    : mode === "focused"
      ? focusedPlan()
      : fixedPlan();

function usageError(message) {
  console.error(message);
  process.exit(2);
}

function parseCommandLine() {
  try {
    return parseArgs({
      allowPositionals: true,
      options: {
        "stop-on-fail": { type: "boolean", default: false },
        base: { type: "string" },
        list: { type: "boolean", default: false },
      },
    });
  } catch (error) {
    return usageError(error.message);
  }
}

function fixedPlan() {
  if (options.base || options.list)
    usageError("--base and --list only go with touched or focused");
  if (!Object.hasOwn(plans, mode))
    usageError(
      `unknown mode "${mode}"; expected one of ${[...Object.keys(plans), "touched", "focused"].join(", ")}`,
    );
  return plans[mode].map((name) => ({ name, ...stepConfiguration(name) }));
}

function touchedPlan() {
  if (!options.base)
    usageError("touched needs --base <branch>, the branch to compare with");
  let selected;
  let steps;
  try {
    const crates = workspaceCrates(repo);
    selected = selectCrates(changedFiles(repo, options.base), crates);
    steps = touchedSteps(selected, crates);
  } catch (error) {
    return usageError(error.message);
  }
  for (const { name, command } of steps)
    console.log(`${name}: ${command.join(" ")}`);
  if (selected.dependents.length > 0)
    console.log(`compiled, not tested: ${selected.dependents.join(", ")}`);
  if (options.list) process.exit(0);
  return steps.map((step) => ({
    ...step,
    env: environmentForGateStep(step.name),
  }));
}

function focusedPlan() {
  if (!options.base)
    usageError("focused needs --base <branch>, the branch to compare with");
  let focused;
  try {
    const crates = workspaceCrates(repo);
    const diff = changedFilesWithStatus(repo, options.base);
    focused = planFocused(diff.files, crates, { deleted: diff.deleted });
  } catch (error) {
    return usageError(error.message);
  }
  for (const line of formatFocusedDryRun(
    focused,
    (name) => stepConfiguration(name).command,
  )) {
    console.log(line);
  }
  if (options.list) process.exit(0);
  return focused.steps.map((step) =>
    step.gateStep
      ? { name: step.name, ...stepConfiguration(step.gateStep) }
      : { ...step, env: environmentForGateStep(step.name) },
  );
}

const shell = process.platform === "win32";
let failed = 0;
const started = Date.now();
console.log(
  `gate ${mode}: ${plan.map(({ name }) => name).join(", ") || "nothing to check"}; logs in ${logDir}`,
);

for (const { name, command, env, requireMatchedTests } of plan) {
  const [cmd, ...cmdArgs] = command;
  // npm and npx are .cmd shims on Windows, which only a shell starts.
  const t0 = Date.now();
  const result = spawnSync(cmd, cmdArgs, {
    cwd: repo,
    shell: shell && (cmd === "npm" || cmd === "npx"),
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    env,
  });
  const seconds = ((Date.now() - t0) / 1000).toFixed(0);
  const zeroMatch =
    requireMatchedTests &&
    result.status === 0 &&
    !hasMatchedTests(result.stdout ?? "");
  const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}${
    zeroMatch ? "\ngate: focused filter matched 0 tests\n" : ""
  }`;
  writeFileSync(resolve(logDir, `${name}.log`), output);
  const ok = result.status === 0 && !zeroMatch;
  if (!ok) failed += 1;
  console.log(
    `${name.padEnd(16)} ${ok ? "PASS" : "FAIL"}  ${seconds.padStart(5)}s${
      ok
        ? ""
        : `   (${zeroMatch ? "0 tests matched; " : ""}work/gate-logs/${name}.log)`
    }`,
  );
  if (!ok && stopOnFail) break;
}

const total = ((Date.now() - started) / 1000).toFixed(0);
console.log(
  `gate ${mode}: ${failed === 0 ? "PASS" : `${failed} FAILED`} in ${total}s`,
);
process.exit(failed === 0 ? 0 : 1);
