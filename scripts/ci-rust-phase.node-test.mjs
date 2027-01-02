import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";

import {
  cargoFeatureArgs,
  declaredCargoFeatures,
  lintFeatures,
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

const rustJobs = ["rust-lint", "rust", "rust-release"];
const runnerPlatforms = {
  "windows-latest": "win32",
  "ubuntu-latest": "linux",
  "macos-latest": "darwin",
};

test("Rust CI runs pure-Rust GPUI fmt, clippy, test, and release jobs", async () => {
  const workflow = await rustWorkflow();
  const featuresBlock = jobBlock(workflow, "features");
  const lintBlock = jobBlock(workflow, "rust-lint");
  const testBlock = jobBlock(workflow, "rust");
  const releaseBlock = jobBlock(workflow, "rust-release");

  assert.match(featuresBlock, /apps\/sage-gpui\/Cargo\.toml/);
  assert.doesNotMatch(workflow, /src-tauri|browser-bridge|utimesSync/);

  assert.match(lintBlock, /cargo fmt --all -- --check/);
  assert.match(
    lintBlock,
    /cargo clippy --workspace --all-targets -- -D warnings/,
  );
  assert.match(lintBlock, /cargo clippy --workspace --lib -- -D warnings/);
  assert.match(lintBlock, /if \[ -n "\$LINT_FEATURES" \]/);
  assert.match(lintBlock, /cargo machete/);
  assert.match(lintBlock, /tool: cargo-machete@0\.9\.1/);
  assert.match(
    lintBlock,
    /taiki-e\/install-action@[0-9a-f]{40}[^\n]*\n\s+if: runner\.os == 'Linux'\n\s+with:\n\s+tool: cargo-modules@0\.27\.0/,
  );
  assert.match(
    lintBlock,
    /if: runner\.os == 'Linux'\n\s+run: \|[\s\S]*?node scripts\/rust-module-cycles\.mjs --require-tool --jobs 2/,
  );

  assert.match(testBlock, /if \[ -n "\$TEST_FEATURES" \]/);
  assert.match(testBlock, /cargo test --workspace --no-fail-fast/);

  assert.match(
    workflow,
    /^ {6}check_release:\n(?: {8}.+\n)+? {8}type: boolean\n {8}required: false\n {8}default: true$/m,
  );
  assert.deepEqual(jobIfExpression(releaseBlock), {
    folded: false,
    expression: "inputs.check_release",
  });
  assert.match(releaseBlock, /RUSTFLAGS: -D warnings/);
  assert.match(releaseBlock, /run: cargo check --release -p sage-gpui/);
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

test("Cargo feature parsing handles absent and populated [features] tables cleanly", () => {
  assert.deepEqual(declaredCargoFeatures(), []);
  assert.deepEqual(
    declaredCargoFeatures('[package]\nname = "sage-gpui"\n'),
    [],
  );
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
  assert.deepEqual(lintFeatures("linux", ["e2e", "x"]), ["e2e", "x"]);
  assert.deepEqual(testFeatures("linux", ["e2e", "x"]), ["x"]);
  assert.deepEqual(cargoFeatureArgs([]), []);
  assert.deepEqual(cargoFeatureArgs(["a", "b"]), ["--features", "a,b"]);
});

test("pull requests run pure-Rust GPUI CI on Linux + Windows check with zero stale frontend/Tauri lanes", async () => {
  const workflow = await ciWorkflow();
  assert.doesNotMatch(
    workflow,
    /src-tauri|vitest|playwright|vite\.config|eslint|knip/i,
  );

  assert.match(
    workflow,
    /^concurrency:\n {2}group: .+\n {2}cancel-in-progress: true$/m,
  );
  const group = workflow.match(/^ {2}group: (.+)$/m)[1];
  assert.ok(
    group.includes(
      "github.event_name == 'push' && format('push-{0}', github.run_id)",
    ),
  );
  assert.match(workflow, /^ {2}push:\n {4}branches:\n {6}- main$/m);
  assert.doesNotMatch(workflow, /workflow_dispatch/);
  assert.doesNotMatch(workflow, /macos-latest/);

  const changes = jobBlock(workflow, "changes");
  assert.ok(changes.includes("all() { rust=true policy=true; }"));
  assert.match(
    changes,
    /apps\/sage-gpui\/\* \| crates\/\* \| tests\/fixtures\/\*\)/,
  );
  assert.match(changes, /\*\)\n[\s\S]*?all ;;/);

  const policy = jobBlock(workflow, "policy");
  assert.match(policy, /run: npm run check:policy/);
  assert.match(policy, /run: node scripts\/cargo-layering-policy\.mjs/);

  const ciRust = jobBlock(workflow, "rust");
  assert.match(ciRust, /uses: \.\/\.github\/workflows\/rust\.yml/);
  assert.deepEqual(
    JSON.parse(ciRust.match(/runners: '(\[[^']*\])'/)[1]),
    ["ubuntu-latest"],
  );
  assert.match(
    ciRust,
    /check_release: \$\{\{ github\.event_name == 'push' \}\}/,
  );

  const windowsCheck = jobBlock(workflow, "windows-check");
  assert.match(windowsCheck, /^ {4}runs-on: windows-latest$/m);
  assert.match(windowsCheck, /if \[ -n "\$LINT_FEATURES" \]/);
  assert.match(windowsCheck, /cargo check --workspace --all-targets/);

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
  assert.deepEqual(needs, [
    "changes",
    "security",
    "policy",
    "rust",
    "windows-check",
  ]);
});

test("security runs policy and layering only when the policy job is skipped (schedules and drafts)", async () => {
  const workflow = await ciWorkflow();
  const security = jobBlock(workflow, "security");
  const policy = jobBlock(workflow, "policy");

  assert.doesNotMatch(security, /^ {4}needs:/m);
  for (const labelEnv of [
    "SAGE_ALLOW_LOC_INCREASE: ${{ contains(github.event.pull_request.labels.*.name, 'loc-increase') && '1' || '0' }}",
    "SAGE_ALLOW_BASELINE_INCREASE: ${{ contains(github.event.pull_request.labels.*.name, 'baseline-increase') && '1' || '0' }}",
  ]) {
    assert.ok(security.includes(labelEnv), `security missing ${labelEnv}`);
    assert.ok(policy.includes(labelEnv), `policy missing ${labelEnv}`);
  }

  assert.match(security, /run: cargo deny check/);
  assert.match(security, /run: npm audit --omit=dev --audit-level=moderate/);
  assert.match(security, /run: npm audit --audit-level=critical/);

  const fallbackGuard =
    /if: >-\n\s+github\.event_name == 'schedule' \|\|\n\s+\(github\.event_name == 'pull_request' && github\.event\.pull_request\.draft\)/u;
  assert.match(
    security,
    new RegExp(`${fallbackGuard.source}\\n\\s+run: npm ci`, "u"),
  );
  assert.match(
    security,
    new RegExp(
      `${fallbackGuard.source}\\n\\s+run: npm run check:policy && node scripts\\/cargo-layering-policy\\.mjs`,
      "u",
    ),
  );

  // Evaluate the exact workflow trigger matrix: policy+layering runs once on
  // every eligible trigger and never duplicates on normal PRs or main.
  const policyIf = jobIfExpression(policy)?.expression ?? "";
  assert.equal(
    policyIf,
    "github.event_name != 'schedule' && (github.event_name != 'pull_request' || !github.event.pull_request.draft) && needs.changes.outputs.policy == 'true'",
  );
  for (const [label, eventName, draft, needPolicy, expectedCount] of [
    ["schedule", "schedule", false, true, 1],
    ["draft PR", "pull_request", true, true, 1],
    ["normal code PR", "pull_request", false, true, 1],
    ["docs-only PR", "pull_request", false, false, 0],
    ["push to main", "push", false, true, 1],
  ]) {
    const securityRunsPolicy =
      eventName === "schedule" || (eventName === "pull_request" && draft);
    const policyJobRuns =
      eventName !== "schedule" &&
      (eventName !== "pull_request" || !draft) &&
      needPolicy;
    assert.equal(
      Number(securityRunsPolicy) + Number(policyJobRuns),
      expectedCount,
      `${label}: policy+layering invocation count`,
    );
  }
});

test("only the Rust lanes pull requests restore save caches on main", async () => {
  const setup = await workflowFile("actions/rust-setup/action.yml");
  assert.doesNotMatch(setup, /libwebkit2gtk|tauri|mkdirSync\('dist'/i);
  assert.match(setup, /libvulkan-dev/);
  assert.match(setup, /libxkbcommon-dev/);
  assert.match(setup, /^ {2}save-cache:\n(?: {4}.+\n)+? {4}default: "false"$/m);
  assert.match(
    setup,
    /save-if: \$\{\{ inputs\.save-cache == 'true' && github\.ref == 'refs\/heads\/main' \}\}/,
  );

  const setupSaves = (text) =>
    [
      ...text.matchAll(
        /uses: \.\/\.github\/actions\/rust-setup\n(?: {8}with:\n {10}save-cache: (.+)\n)?/g,
      ),
    ].map((match) => match[1] ?? "missing");

  const rust = await rustWorkflow();
  for (const job of rustJobs) {
    assert.deepEqual(
      setupSaves(jobBlock(rust, job)),
      ["${{ inputs.save_cache }}"],
      job,
    );
  }

  const ci = await ciWorkflow();
  assert.match(jobBlock(ci, "rust"), /^ {6}save_cache: true$/m);
  assert.deepEqual(setupSaves(jobBlock(ci, "windows-check")), ['"true"']);

  const afterMerge = await afterMergeWorkflow();
  assert.match(jobBlock(afterMerge, "rust"), /^ {6}save_cache: false$/m);
  assert.deepEqual(setupSaves(afterMerge), []);

  const packages = await packagesWorkflow();
  assert.doesNotMatch(packages, /rust-cache|rust-setup|tauri|npm/i);
});

test("after merge and desktop packages build pure-Rust GPUI binaries cleanly", async () => {
  const main = await afterMergeWorkflow();
  assert.doesNotMatch(main, /src-tauri|playwright|tauri|custom-protocol|webview2/i);
  const mainRust = jobBlock(main, "rust");
  assert.deepEqual(
    JSON.parse(mainRust.match(/runners: '(\[[^']*\])'/)[1]),
    ["windows-latest", "macos-latest"],
  );
  assert.match(mainRust, /check_release: true/);

  const packages = jobBlock(main, "packages");
  assert.match(packages, /uses: \.\/\.github\/workflows\/desktop-packages\.yml/);

  const report = jobBlock(main, "report");
  const needs = report
    .match(/^ {4}needs:\n((?: {6}- .+\n)+)/m)[1]
    .split("\n")
    .filter(Boolean)
    .map((line) => line.trim().slice(2));
  assert.deepEqual(needs, ["rust", "packages"]);

  const pkgWorkflow = await packagesWorkflow();
  assert.deepEqual(jobIds(pkgWorkflow), [
    "helpers",
    "macos",
    "windows",
    "linux",
  ]);
  const helpers = jobBlock(pkgWorkflow, "helpers");
  assert.match(
    helpers,
    /cargo build --release -p sage-host --bin sage-host --locked/,
  );
  assert.deepEqual(
    [...helpers.matchAll(/- target: (\S+)/g)].map((match) => match[1]),
    [
      "linux-x86_64",
      "linux-aarch64",
      "macos-aarch64",
      "macos-x86_64",
      "windows-x86_64",
    ],
  );
  for (const osJob of ["macos", "windows", "linux"]) {
    assert.match(
      jobBlock(pkgWorkflow, osJob),
      /cargo build --release -p sage-gpui --bin sage-gpui --locked/,
    );
    assert.match(
      jobBlock(pkgWorkflow, osJob),
      /needs: helpers\n[\s\S]*path: work\/helpers\n/,
    );
  }
});

test("workflows pin third-party actions, disable checkout credentials, and bound job timeouts", async () => {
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
    if (file.startsWith("workflows/")) {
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
  }
});
