import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";

import {
  declaredCargoFeatures,
  e2eFeatures,
  lintFeatures,
  isolatedDebugFeatures,
  platformFeatures,
  runnerFeatures,
  testFeatures,
} from "./cargo-features.mjs";

const workflowFile = (name) =>
  readFile(path.join(process.cwd(), ".github", name), "utf8");
const ciWorkflow = () => workflowFile("workflows/ci.yml");
const rustWorkflow = () => workflowFile("workflows/rust.yml");
const afterMergeWorkflow = () => workflowFile("workflows/main.yml");
const packagesWorkflow = () => workflowFile("workflows/desktop-packages.yml");

function jobBlock(workflow, jobId) {
  const marker = `  ${jobId}:\n`;
  const start = workflow.indexOf(marker);
  assert.notEqual(start, -1, `the workflow must define the ${jobId} job`);
  const remainder = workflow.slice(start + marker.length);
  const nextJob = remainder.search(/^ {2}[a-z][a-z0-9-]*:\n/m);
  const end =
    nextJob === -1 ? workflow.length : start + marker.length + nextJob;
  return workflow.slice(start, end);
}

function jobIds(workflow) {
  const jobs = workflow.slice(workflow.indexOf("\njobs:\n"));
  return [...jobs.matchAll(/^ {2}([a-z][a-z0-9-]*):\n/gm)].map(
    (match) => match[1],
  );
}

function cargoCommands(block) {
  const lines = block.split("\n");
  const commands = [];
  for (let i = 0; i < lines.length; i += 1) {
    const match = lines[i].match(/^(\s*)(-\s*)?run:\s*(.*)$/u);
    if (!match) continue;
    const keyIndent = match[1].length + (match[2] ? match[2].length : 0);
    const value = match[3].trim();
    if (/^[|>][+-]?$/u.test(value)) {
      for (i += 1; i < lines.length; i += 1) {
        const line = lines[i];
        if (!line.trim()) continue;
        const indent = line.match(/^(\s*)/u)[1].length;
        if (indent <= keyIndent) {
          i -= 1;
          break;
        }
        const trimmed = line.trim();
        if (trimmed.startsWith("cargo ")) commands.push(trimmed);
      }
      continue;
    }
    const unquoted = value.replace(/^(["'])(.*)\1$/u, "$2");
    if (unquoted.startsWith("cargo ")) commands.push(unquoted);
  }
  return commands;
}

function jobIfExpression(block) {
  const lines = block.split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    const match = lines[i].match(/^ {4}if:\s*(.*)$/u);
    if (!match) continue;
    const value = match[1].trim();
    if (/^[|>][+-]?$/u.test(value)) {
      const parts = [];
      for (i += 1; i < lines.length; i += 1) {
        const line = lines[i];
        if (!line.trim()) continue;
        if (!/^ {6}/u.test(line)) break;
        parts.push(line.trim());
      }
      return { folded: true, expression: parts.join(" ") };
    }
    return { folded: false, expression: value };
  }
  return null;
}

const formatCommand = "cargo fmt --all -- --check";
const clippyCommand =
  'cargo clippy --workspace --all-targets --features "${{ matrix.lint-features }}" -- -D warnings';
const clippyLibCommand =
  'cargo clippy --workspace --lib --features "${{ matrix.lint-features }}" -- -D warnings';
const macheteCommand = "cargo machete";
const rustTestPhases = [
  'cargo nextest run --workspace --features "${{ matrix.test-features }}" --no-fail-fast -E "not (test(~commands::git::mutation::tests::) | test(~app_preview))"',
  'cargo nextest run --workspace --features "${{ matrix.test-features }}" --no-fail-fast --test-threads=1 -E "test(~commands::git::mutation::tests::)"',
  'cargo nextest run --workspace --features "${{ matrix.test-features }}" --no-fail-fast --test-threads=1 -E "test(~app_preview)"',
];
const rustJobs = ["rust-lint", "rust", "rust-bridge"];
const runnerPlatforms = {
  "windows-latest": "win32",
  "ubuntu-latest": "linux",
  "macos-latest": "darwin",
};
const releaseCheckCommand = "cargo check -p sage --release --lib";
const bridgeClippyCommand =
  "cargo clippy -p sage --all-targets --features browser-bridge -- -D warnings";
const bridgeTestCommand =
  "cargo test -p sage --features browser-bridge --lib dev_bridge::";

test("Rust CI runs the supported feature phases in strict job order", async () => {
  const workflow = await rustWorkflow();
  const lintBlock = jobBlock(workflow, "rust-lint");
  const testBlock = jobBlock(workflow, "rust");
  const bridgeBlock = jobBlock(workflow, "rust-bridge");

  assert.deepEqual(
    Object.fromEntries(
      rustJobs.map((job) => [job, cargoCommands(jobBlock(workflow, job))]),
    ),
    {
      "rust-lint": [
        formatCommand,
        clippyCommand,
        clippyLibCommand,
        macheteCommand,
      ],
      rust: rustTestPhases,
      // The browser-bridge Clippy pass runs beside the browser-bridge tests,
      // so that feature configuration compiles on one runner per pull
      // request instead of in both the lint and bridge jobs.
      "rust-bridge": [
        bridgeClippyCommand,
        bridgeTestCommand,
        releaseCheckCommand,
      ],
    },
  );
  assert.doesNotMatch(
    lintBlock,
    /--features browser-bridge/,
    "the lint job never compiles the browser-bridge configuration",
  );

  assert.match(lintBlock, /tool: cargo-machete@0\.9\.1/);
  assert.match(
    lintBlock,
    /taiki-e\/install-action@[0-9a-f]{40}[^\n]*\n\s+if: runner\.os == 'Linux'\n\s+with:\n\s+tool: cargo-modules@0\.27\.0/,
  );
  assert.match(
    lintBlock,
    /if: runner\.os == 'Linux'\n\s+run: \|[\s\S]*?node scripts\/rust-module-cycles\.mjs --require-tool/,
  );

  assert.match(testBlock, /tool: cargo-nextest@0\.9\.152/);
  const parallelIndex = testBlock.indexOf(rustTestPhases[0]);
  const utimesIndex = testBlock.indexOf("fs.utimesSync");
  const serialIndex = testBlock.indexOf(rustTestPhases[1]);
  assert.ok(parallelIndex !== -1 && utimesIndex !== -1 && serialIndex !== -1);
  assert.ok(parallelIndex < utimesIndex && utimesIndex < serialIndex);

  assert.match(
    workflow,
    /^ {6}check_release:\n(?: {8}.+\n)+? {8}type: boolean\n {8}required: false\n {8}default: true$/m,
  );
  assert.match(
    bridgeBlock,
    /- run: cargo check -p sage --release --lib\n {8}if: inputs\.check_release/,
  );
});

test("Rust CI derives requested runner features from cargo-features.mjs", async () => {
  const workflow = await rustWorkflow();
  for (const job of rustJobs) {
    assert.match(
      jobBlock(workflow, job),
      /include: \$\{\{ fromJSON\(needs\.features\.outputs\.matrix\) \}\}/,
    );
  }
  const features = jobBlock(workflow, "features");
  assert.match(
    features,
    /JSON\.parse\(process\.argv\[1\]\)\.map\(runnerFeatures\)/,
  );
  assert.match(features, /matrix=\$\(node --input-type=module/);
  for (const [os, platform] of Object.entries(runnerPlatforms)) {
    assert.deepEqual(runnerFeatures(os), {
      os,
      "lint-features": lintFeatures(platform).join(","),
      "test-features": testFeatures(platform).join(","),
    });
  }
  assert.throws(
    () => runnerFeatures("unknown-runner"),
    /unsupported Rust runner/,
  );
});

test("pull requests run Rust on Linux and after merge on Windows and macOS", async () => {
  const runners = (block) => {
    assert.match(block, /uses: \.\/\.github\/workflows\/rust\.yml/);
    return JSON.parse(block.match(/runners: '(\[[^']*\])'/)[1]);
  };
  const ciRust = jobBlock(await ciWorkflow(), "rust");
  const mainRust = jobBlock(await afterMergeWorkflow(), "rust");
  assert.deepEqual(runners(ciRust), ["ubuntu-latest"]);
  assert.match(
    ciRust,
    /check_release: \$\{\{ github\.event_name == 'push' \}\}/,
  );
  assert.deepEqual(runners(mainRust), ["windows-latest", "macos-latest"]);
  assert.match(mainRust, /check_release: true/);
});

test("Clippy covers every declared Cargo feature on some runner", async () => {
  const declared = declaredCargoFeatures();
  for (const feature of [...Object.keys(platformFeatures), ...e2eFeatures]) {
    assert.ok(declared.includes(feature), `${feature} is a declared feature`);
  }
  const linted = new Set(
    Object.values(runnerPlatforms).flatMap((platform) =>
      lintFeatures(platform),
    ),
  );
  const rust = await rustWorkflow();
  const lintCommands = ["rust-lint", "rust-bridge"].flatMap((job) =>
    cargoCommands(jobBlock(rust, job)),
  );
  for (const feature of isolatedDebugFeatures) {
    assert.ok(
      lintCommands.includes(
        `cargo clippy -p sage --all-targets --features ${feature} -- -D warnings`,
      ),
    );
    linted.add(feature);
  }
  assert.deepEqual([...linted].sort(), declared);
});

test("Cargo feature parsing reads only the [features] table", () => {
  const manifest = [
    "[package]",
    'name = "x"',
    "",
    "[features]",
    "default = []",
    "# a comment",
    'b-lane = ["dep:b"]',
    "a = []",
    "",
    "[profile.dev]",
    "incremental = true",
  ].join("\r\n");
  assert.deepEqual(declaredCargoFeatures(manifest), ["a", "b-lane"]);
  for (const platform of Object.values(runnerPlatforms)) {
    assert.deepEqual(lintFeatures(platform, ["browser-bridge", "e2e", "x"]), [
      "e2e",
      "x",
    ]);
    assert.deepEqual(testFeatures(platform, ["browser-bridge", "e2e", "x"]), [
      "x",
    ]);
  }
  assert.deepEqual(lintFeatures("win32", ["cdp-lane", "native-lane", "x"]), [
    "native-lane",
    "x",
  ]);
  assert.deepEqual(lintFeatures("linux", ["cdp-lane", "native-lane", "x"]), [
    "cdp-lane",
    "x",
  ]);
  assert.deepEqual(testFeatures("linux", ["cdp-lane", "native-lane", "x"]), [
    "x",
  ]);
});

test("pull request CI stays on Linux with bounded jobs", async () => {
  const workflow = await ciWorkflow();

  assert.match(
    workflow,
    /^concurrency:\n {2}group: .+\n {2}cancel-in-progress: true$/m,
    "a new push cancels the run in flight for the same branch",
  );
  // A push to main has a group of its own run, so no later push (even of the
  // same commit) cancels or replaces it before it saves caches.
  const group = workflow.match(/^ {2}group: (.+)$/m)[1];
  assert.ok(
    group.includes(
      "github.event_name == 'push' && format('push-{0}', github.run_id)",
    ),
    "each main push runs in its own concurrency group",
  );
  assert.match(
    workflow,
    /^ {2}push:\n {4}branches:\n {6}- main$/m,
    "push runs are limited to main",
  );
  assert.doesNotMatch(workflow, /workflow_dispatch/);
  assert.doesNotMatch(workflow, /macos-latest/);
  const windowsJobs = jobIds(workflow).filter((id) =>
    /^ {4}runs-on: windows-latest$/m.test(jobBlock(workflow, id)),
  );
  assert.deepEqual(windowsJobs, ["windows-check", "perf-budgets"]);
  for (const id of jobIds(workflow)) {
    const block = jobBlock(workflow, id);
    if (/^ {4}uses: /m.test(block) || windowsJobs.includes(id)) continue;
    assert.match(block, /^ {4}runs-on: ubuntu-latest$/m, id);
  }
  const windowsCheck = jobBlock(workflow, "windows-check");
  assert.match(
    windowsCheck,
    /uses: \.\/\.github\/actions\/rust-setup[\s\S]*runnerFeatures\("windows-latest"\)\["lint-features"\][\s\S]*run: cargo check --workspace --all-targets --features "\$\{\{ steps\.features\.outputs\.lint-features \}\}"/,
  );
  assert.match(
    jobBlock(workflow, "perf-budgets"),
    /run: npm run test:budgets:windows/,
  );

  // Every job on a runner has a deadline; a job that calls a workflow takes
  // the called jobs' deadlines.
  for (const file of [
    "ci.yml",
    "rust.yml",
    "main.yml",
    "desktop-packages.yml",
  ]) {
    const text = await workflowFile(`workflows/${file}`);
    for (const jobId of jobIds(text)) {
      const block = jobBlock(text, jobId);
      if (/^ {4}uses: /m.test(block)) continue;
      assert.match(
        block,
        /^ {4}timeout-minutes: \d+$/m,
        `${file} ${jobId} must set timeout-minutes`,
      );
    }
  }
});

test("only the Rust lanes pull requests restore save caches on main", async () => {
  const setup = await workflowFile("actions/rust-setup/action.yml");
  // Saving is opt-in per caller and only ever on main.
  assert.match(setup, /^ {2}save-cache:\n(?: {4}.+\n)+? {4}default: "false"$/m);
  assert.match(
    setup,
    /save-if: \$\{\{ inputs\.save-cache == 'true' && github\.ref == 'refs\/heads\/main' \}\}/,
  );
  assert.doesNotMatch(setup, /runner\.os == '(?:Linux|Windows|macOS)' \)/);

  // Every rust-setup step names its save decision explicitly.
  const setupSaves = (text) =>
    [
      ...text.matchAll(
        /uses: \.\/\.github\/actions\/rust-setup\n(?: {8}with:\n {10}save-cache: (.+)\n)?/g,
      ),
    ].map((match) => match[1] ?? "missing");

  // rust.yml forwards its caller's choice, defaulting to no save.
  const rust = await rustWorkflow();
  assert.match(
    rust,
    /^ {6}save_cache:\n(?: {8}.+\n)+? {8}type: boolean\n {8}required: false\n {8}default: false$/m,
  );
  for (const job of rustJobs) {
    assert.deepEqual(
      setupSaves(jobBlock(rust, job)),
      ["${{ inputs.save_cache }}"],
      job,
    );
  }

  // ci.yml: the Linux rust-lint, rust and rust-bridge jobs (through
  // rust.yml) and the Windows check save; pull requests restore exactly
  // these four.
  const ci = await ciWorkflow();
  assert.match(jobBlock(ci, "rust"), /^ {6}save_cache: true$/m);
  assert.deepEqual(setupSaves(jobBlock(ci, "windows-check")), ['"true"']);
  assert.deepEqual(setupSaves(ci), ['"true"']);

  // main.yml: the Windows/macOS Rust lanes, the Windows budget lane, and the
  // native and CDP lanes never save, so their caches cannot evict the four
  // pull requests read.
  const afterMerge = await afterMergeWorkflow();
  assert.match(jobBlock(afterMerge, "rust"), /^ {6}save_cache: false$/m);
  for (const job of ["windows-budget", "native-lane", "cdp-lane"]) {
    assert.deepEqual(setupSaves(jobBlock(afterMerge, job)), ['"false"'], job);
  }
  assert.deepEqual(setupSaves(afterMerge), ['"false"', '"false"', '"false"']);

  const packages = await packagesWorkflow();
  assert.doesNotMatch(packages, /rust-cache/);
  assert.doesNotMatch(packages, /rust-setup/);
});

test("pull requests rerun on labels and compare ratchet baselines with their base", async () => {
  const workflow = await ciWorkflow();
  const types = workflow
    .match(/^ {2}pull_request:\n {4}types:\n((?: {6}- .+\n)+)/m)[1]
    .split("\n")
    .filter(Boolean)
    .map((line) => line.trim().slice(2));
  assert.deepEqual(types, [
    "opened",
    "synchronize",
    "reopened",
    "ready_for_review",
    "labeled",
  ]);

  // The header describes the triggers as they are: the schedule runs only
  // the security job, and a label takes effect without a push.
  const header = workflow.slice(0, workflow.indexOf("\non:\n"));
  assert.doesNotMatch(header, /schedules run every lane/i);
  assert.match(header, /nightly schedule runs only the security job/);
  assert.doesNotMatch(header, /push again after adding it/);
  assert.equal(
    jobIfExpression(jobBlock(workflow, "security")),
    null,
    "the security job is the one lane schedules run",
  );
  assert.match(jobBlock(workflow, "security"), /- run: npm ci\n/);

  const frontend = jobBlock(workflow, "frontend");
  for (const [variable, label] of [
    ["SAGE_ALLOW_LOC_INCREASE", "loc-increase"],
    ["SAGE_ALLOW_BASELINE_INCREASE", "baseline-increase"],
  ]) {
    assert.ok(
      frontend.includes(
        `${variable}: \${{ contains(github.event.pull_request.labels.*.name, '${label}') && '1' || '0' }}`,
      ),
      variable,
    );
  }
  const step = frontend.slice(
    frontend.indexOf(
      "- name: Ratchet baselines never grow against the pull request base",
    ),
  );
  assert.ok(step.length > 0, "the frontend job runs the baseline comparison");
  assert.match(
    step,
    /BASE_SHA: \$\{\{ github\.event\.pull_request\.base\.sha \}\}/,
  );
  assert.match(
    step,
    /if \[ "\$EVENT_NAME" != "pull_request" \]; then[\s\S]*?exit 0\n\s+fi\n\s+git fetch --no-tags --depth=1 origin "\$BASE_SHA"\n\s+node scripts\/baseline-diff-check\.mjs --base "\$BASE_SHA"/,
  );
  assert.ok(
    step.indexOf("baseline-diff-check") > 0 &&
      frontend.indexOf("npm run check:policy") <
        frontend.indexOf("baseline-diff-check"),
  );
});

test("draft pull requests, schedules, and path filters gate CI jobs", async () => {
  const workflow = await ciWorkflow();
  const notScheduled = "github.event_name != 'schedule'";
  const notDraft =
    "github.event_name != 'pull_request' || !github.event.pull_request.draft";
  assert.equal(jobIfExpression(jobBlock(workflow, "changes")), null);
  assert.equal(jobIfExpression(jobBlock(workflow, "security")), null);
  const expectedGates = {
    frontend: `${notScheduled} && (${notDraft}) && needs.changes.outputs.frontend == 'true'`,
    vitest: `${notScheduled} && (${notDraft}) && needs.changes.outputs.frontend == 'true'`,
    "playwright-smoke": `${notScheduled} && (${notDraft}) && needs.changes.outputs.ui == 'true'`,
    rust: `${notScheduled} && (${notDraft}) && needs.changes.outputs.rust == 'true'`,
    "windows-check": `${notScheduled} && (${notDraft}) && needs.changes.outputs.rust == 'true'`,
    "perf-budgets":
      "github.event_name == 'pull_request' && !github.event.pull_request.draft && contains(github.event.pull_request.labels.*.name, 'perf')",
    "merge-gate": `always() && ${notScheduled} && (${notDraft})`,
  };
  for (const [job, expression] of Object.entries(expectedGates)) {
    assert.deepEqual(
      jobIfExpression(jobBlock(workflow, job)),
      { folded: true, expression },
      job,
    );
  }
});

test("path-filtered pull requests fail closed and the merge gate checks every lane", async () => {
  const workflow = await ciWorkflow();
  const changes = jobBlock(workflow, "changes");
  assert.ok(changes.includes("all() { rust=true frontend=true ui=true; }"));
  assert.match(
    changes,
    /if \[ "\$EVENT_NAME" != "pull_request" \]; then\n\s+all/,
  );
  assert.match(
    changes,
    /src-tauri\/\* \| crates\/\*\)\n[\s\S]*?rust=true frontend=true ;;/,
  );
  assert.match(changes, /\*\)\n[\s\S]*?all ;;/);

  const gate = jobBlock(workflow, "merge-gate");
  const needs = gate
    .match(/^ {4}needs:\n((?: {6}- .+\n)+)/m)[1]
    .split("\n")
    .filter(Boolean)
    .map((line) => line.trim().slice(2));
  assert.deepEqual(
    needs,
    jobIds(workflow).filter((id) => id !== "merge-gate"),
  );
  assert.equal(needs.length, 8);
  assert.ok(gate.includes('[ "$result" = "success" ] || verdict=FAIL'));
  assert.ok(
    gate.includes(
      'case "$result" in success | skipped) ;; *) verdict=FAIL ;; esac',
    ),
  );
  for (const line of [
    'check "Changed areas" true "$CHANGES"',
    'check "Security" true "$SECURITY"',
    'check "Frontend and policy" "$NEED_FRONTEND" "$FRONTEND"',
    'check "Vitest" "$NEED_FRONTEND" "$VITEST"',
    'check "Playwright smoke" "$NEED_UI" "$PLAYWRIGHT_SMOKE"',
    'check "Rust on Linux (lint, tests, bridge)" "$NEED_RUST" "$RUST"',
    'check "Windows check" "$NEED_RUST" "$WINDOWS_CHECK"',
    'check "Windows perf budgets (perf label)" "$NEED_PERF" "$PERF_BUDGETS"',
  ]) {
    assert.ok(gate.includes(line), line);
  }
  assert.doesNotMatch(jobBlock(workflow, "frontend"), /^ {6}- if:|^ {8}if:/m);
});

test("after merge runs on main and nightly, and no push cancels another", async () => {
  const workflow = await afterMergeWorkflow();
  assert.match(workflow, /^ {2}push:\n {4}branches:\n {6}- main$/m);
  assert.match(workflow, /^ {2}schedule:\n {4}- cron: "[^"]+"$/m);
  assert.match(workflow, /^ {2}workflow_dispatch:$/m);
  assert.match(
    workflow,
    /^ {2}group: after-merge-\$\{\{ github\.event_name == 'workflow_dispatch' && github\.ref \|\| github\.run_id \}\}$/m,
    "pushes and nightly runs each get their own group",
  );

  // Packages build nightly and on request only; every push runs the rest.
  const packages = jobBlock(workflow, "packages");
  assert.match(
    packages,
    /uses: \.\/\.github\/workflows\/desktop-packages\.yml/,
  );
  assert.match(
    packages,
    /^ {4}if: github\.event_name == 'schedule' \|\| github\.event_name == 'workflow_dispatch'$/m,
  );
  for (const job of ["rust", "windows-budget"]) {
    assert.doesNotMatch(jobBlock(workflow, job), /^ {4}if:/m, job);
  }
  const windowsBudget = jobBlock(workflow, "windows-budget");
  assert.match(
    windowsBudget,
    /runs-on: windows-latest[\s\S]*run: npm run test:budgets:windows/,
  );
  assert.match(
    windowsBudget,
    /run: node scripts\/collect-app-metrics\.mjs --binary target\/release\/sage\.exe --out work\/perf\/app-metrics\.json/,
  );
  assert.match(
    windowsBudget,
    /run: node scripts\/app-smoke\.mjs --metrics work\/perf\/app-metrics\.json --metrics-only/,
  );
  // Called workflows take their trigger from After merge alone.
  for (const called of [await packagesWorkflow(), await rustWorkflow()]) {
    assert.match(called, /^on:\n {2}workflow_call:/m);
    assert.doesNotMatch(called, /^concurrency:/m);
  }
});

test("after merge reports every other job through one issue each", async () => {
  const workflow = await afterMergeWorkflow();
  const report = jobBlock(workflow, "report");
  const needs = report
    .match(/^ {4}needs:\n((?: {6}- .+\n)+)/m)[1]
    .split("\n")
    .filter(Boolean)
    .map((line) => line.trim().slice(2));
  assert.deepEqual(
    needs,
    jobIds(workflow).filter((id) => id !== "report"),
  );
  assert.match(
    report,
    /if: \$\{\{ !cancelled\(\) && github\.event_name != 'workflow_dispatch' && github\.repository == 'akaza21\/Sage' \}\}/,
  );
  assert.match(report, /^ {6}issues: write$/m);
  assert.match(report, /^ {6}actions: read$/m);
  assert.match(report, /REPORTER_NAME: Report failures/);
  assert.match(report, /^ {4}name: Report failures$/m);
  assert.match(report, /run: node scripts\/ci-failure-issues\.mjs/);
  // Reporters never overlap or cancel each other.
  assert.match(
    report,
    /^ {4}concurrency:\n {6}group: after-merge-report\n {6}cancel-in-progress: false$/m,
  );
  // The workflow writes issues only from this job.
  assert.equal(workflow.match(/issues: write/g).length, 1);
});

test("workflows pin third-party actions to full SHAs and disable checkout credential persistence", async () => {
  const files = [
    "actions/rust-setup/action.yml",
    "workflows/ci.yml",
    "workflows/rust.yml",
    "workflows/main.yml",
    "workflows/desktop-packages.yml",
    "workflows/harness-protocol.yml",
  ];
  for (const file of files) {
    const text = await workflowFile(file);
    for (const match of text.matchAll(/uses:\s*([^\s#]+)/g)) {
      const target = match[1];
      if (target.startsWith("./")) continue;
      assert.match(
        target,
        /@[0-9a-f]{40}$/,
        `${file} must pin external action ${target} to a 40-character commit SHA`,
      );
    }
    const checkouts = [...text.matchAll(/uses:\s*actions\/checkout@[^\n]+/g)];
    for (const checkout of checkouts) {
      const windowText = text.slice(checkout.index, checkout.index + 240);
      assert.match(
        windowText,
        /persist-credentials:\s*false/,
        `${file} checkout step must set persist-credentials: false`,
      );
    }
  }
  const setup = await workflowFile("actions/rust-setup/action.yml");
  assert.doesNotMatch(setup, /dtolnay\/rust-toolchain/);
  assert.match(setup, /rustup toolchain install/);

  const harnessWorkflow = await workflowFile("workflows/harness-protocol.yml");
  const report = jobBlock(harnessWorkflow, "report");
  assert.match(report, /run: node scripts\/ci-failure-issues\.mjs/);
  assert.match(report, /issues: write/);
});
