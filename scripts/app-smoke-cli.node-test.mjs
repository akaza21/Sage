import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { basename, resolve, dirname } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  RUNTIME_BUDGET_KEYS,
  evaluateRuntimeBudgets,
  loadRuntimeBudgets,
  percentile,
} from "./app-smoke.mjs";
import { killProcessTree, portAccepts } from "./lib/app-smoke-server.mjs";
import { processAlive } from "./lib/process-liveness.mjs";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const smokeEntry = resolve(repositoryRoot, "scripts", "app-smoke.mjs");
const CHILD_TIMEOUT_MS = 240_000;
const STDOUT_TAIL_LIMIT = 8_000;
const WATCHDOG_GRACE_MS = 5_000;
const runRoot = resolve(repositoryRoot, "work", "app-smoke");
const RUN_DIRECTORY =
  /^test-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u;

function removeRun(directory) {
  const target = resolve(directory);
  if (dirname(target) !== runRoot) return false;
  if (!RUN_DIRECTORY.test(basename(target))) return false;
  rmSync(target, { recursive: true, force: true });
  return true;
}

function reserveFreePort() {
  return new Promise((done, fail) => {
    const probe = createServer();
    probe.once("error", fail);
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => done(port));
    });
  });
}

function servePage(t, body) {
  const site = createHttpServer((request, response) => {
    response.setHeader("content-type", "text/html");
    response.end(`<!doctype html><title>fixture</title>${body}`);
  });
  return new Promise((done) => {
    site.listen(0, "127.0.0.1", () => {
      t.after(
        () =>
          new Promise((closed) => {
            site.closeAllConnections();
            site.close(closed);
          }),
      );
      done({ port: site.address().port });
    });
  });
}

function inertControls(labels) {
  return labels
    .map((label) => {
      if (["Agent", "Editor"].includes(label)) {
        return `<label><input type="radio" name="mode" style="position:absolute;width:1px;height:1px;opacity:0;pointer-events:none">${label}</label>`;
      }
      if (label === "Open file README.md") {
        return `<button role="treeitem" aria-label="${label}">README.md</button>`;
      }
      return `<button type="button">${label}</button>`;
    })
    .join("");
}

const requiredControls = [
  "Open file README.md",
  "Search",
  "Search files",
  "Settings",
  "Agent",
  "New chat",
];

function serveUnready(t) {
  const site = createHttpServer((request, response) => {
    response.statusCode = 503;
    response.end();
  });
  return new Promise((done) => {
    site.listen(0, "127.0.0.1", () => {
      t.after(
        () =>
          new Promise((closed) => {
            site.closeAllConnections();
            site.close(closed);
          }),
      );
      done({ port: site.address().port });
    });
  });
}

function runSmoke(
  t,
  args,
  environment = {},
  {
    timeoutMs = CHILD_TIMEOUT_MS,
    entry = smokeEntry,
    armWatchdogOnOutput = false,
  } = {},
) {
  const directory = resolve(runRoot, `test-${randomUUID()}`);
  t.after(() => removeRun(directory));
  return new Promise((done, fail) => {
    const child = spawn(
      process.execPath,
      [entry, `--out=${directory}`, ...args],
      {
        cwd: repositoryRoot,
        env: { ...process.env, ...environment },
        stdio: ["ignore", "pipe", "pipe"],
        windowsHide: true,
      },
    );
    let surrender;
    let watchdog;
    const reap = async () => {
      const reaped = await killProcessTree(child.pid);
      if (!reaped) child.kill("SIGKILL");
      surrender = setTimeout(() => {
        fail(
          new Error(
            `smoke run pid ${child.pid} survived the watchdog; stdout tail: ${stdout}`,
          ),
        );
      }, WATCHDOG_GRACE_MS);
    };
    // A run's start-up time varies by machine, so a watchdog meant to cut a
    // run short mid-flight starts counting once the run has made its output
    // directory, within the normal child budget.
    const armedAt = Date.now();
    const arm = () => {
      if (!armWatchdogOnOutput || existsSync(directory)) {
        watchdog = setTimeout(reap, timeoutMs);
      } else if (Date.now() - armedAt >= CHILD_TIMEOUT_MS) {
        reap();
      } else {
        watchdog = setTimeout(arm, 25);
      }
    };
    arm();
    t.after(() => {
      clearTimeout(watchdog);
      clearTimeout(surrender);
      if (child.exitCode === null && child.signalCode === null) {
        return killProcessTree(child.pid);
      }
      return undefined;
    });
    let stdout = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout = (stdout + chunk).slice(-STDOUT_TAIL_LIMIT);
    });
    child.stderr.resume();
    child.once("error", (error) => {
      clearTimeout(watchdog);
      clearTimeout(surrender);
      fail(error);
    });
    child.once("close", (code) => {
      clearTimeout(watchdog);
      clearTimeout(surrender);
      const file = resolve(directory, "summary.json");
      const summary = existsSync(file)
        ? JSON.parse(readFileSync(file, "utf8"))
        : undefined;
      done({ code, stdout, summary, directory });
    });
  });
}

test(
  "a smoke run whose browser cannot launch still reports failure and releases its dev server",
  { timeout: 180_000 },
  async (t) => {
    const port = await reserveFreePort();
    const browsers = mkdtempSync(resolve(tmpdir(), "sage-smoke-browsers-"));
    t.after(() => rmSync(browsers, { recursive: true, force: true }));
    const run = await runSmoke(t, [`--port=${port}`], {
      PLAYWRIGHT_BROWSERS_PATH: browsers,
    });

    assert.equal(run.code, 1);
    assert.equal(typeof run.summary.fatal, "string");
    assert.equal(run.summary.settled, true);
    assert.equal(typeof run.summary.devServerPid, "number");
    assert.equal(processAlive(run.summary.devServerPid), false);
    assert.equal(await portAccepts("127.0.0.1", port), false);
  },
);

test(
  "a smoke run that never reaches a required surface fails the verdict",
  { timeout: 180_000 },
  async (t) => {
    const site = await servePage(t, "<main></main>");
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.ok(run.summary.requiredMisses.length > 0);
    assert.equal(run.code, 1);
  },
);

test(
  "a smoke run whose dev server never starts still reports and settles",
  { timeout: 180_000 },
  async (t) => {
    const blocked = await serveUnready(t);
    const run = await runSmoke(t, [`--port=${blocked.port}`]);

    assert.equal(typeof run.summary.fatal, "string");
    assert.equal(typeof run.summary.devServerPid, "number");
    assert.equal(processAlive(run.summary.devServerPid), false);
    assert.equal(run.code, 1);
  },
);

test(
  "a smoke run whose required control is inert fails the verdict",
  { timeout: 180_000 },
  async (t) => {
    const site = await servePage(
      t,
      inertControls(["Editor", ...requiredControls]),
    );
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.deepEqual(
      run.summary.misses.filter((entry) => requiredControls.includes(entry)),
      [],
    );
    assert.deepEqual(
      run.summary.requiredMisses.map((entry) => entry.split(" -> ")[0]),
      requiredControls,
    );
    assert.equal(run.code, 1);
  },
);

test(
  "a smoke run whose Settings entry is inert fails the required surface verdict",
  { timeout: 180_000 },
  async (t) => {
    const site = await servePage(t, inertControls(["Settings"]));
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.ok(!run.summary.misses.includes("Settings"));
    assert.ok(
      run.summary.requiredMisses.some((entry) =>
        entry.startsWith("Settings -> "),
      ),
    );
    assert.equal(run.code, 1);
  },
);

test(
  "a required control that leaves an already-visible surface unchanged fails the verdict",
  { timeout: 180_000 },
  async (t) => {
    const site = await servePage(
      t,
      `${inertControls(["Editor", ...requiredControls])}<section aria-label="Chat pane Existing" class="agent-chat-pane--focused"><textarea role="combobox" aria-expanded="false" aria-label="Message agent"></textarea></section>`,
    );
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.ok(
      run.summary.requiredMisses.some((entry) =>
        entry.startsWith("New chat -> "),
      ),
    );
    assert.equal(run.code, 1);
  },
);

test(
  "a smoke run types in the unsaved draft after leaving the previous Chat",
  { timeout: 180_000 },
  async (t) => {
    const site = await servePage(
      t,
      `${inertControls(["Editor", ...requiredControls.filter((label) => label !== "New chat")])}
      <button onclick="document.getElementById('existing').hidden = true; document.getElementById('next').hidden = false">New chat</button>
      <section id="existing" aria-label="Chat pane Existing" class="agent-chat-pane--focused"><textarea id="old-composer" role="combobox" aria-expanded="false" aria-label="Message agent"></textarea></section>
      <section id="next" aria-label="New chat draft" data-new-chat-draft hidden><textarea role="combobox" aria-expanded="false" aria-label="Message agent"></textarea></section>`,
    );
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.ok(!run.summary.misses.includes("composer"));
    assert.ok(
      !run.summary.requiredMisses.some((entry) => entry.startsWith("New chat")),
    );
    assert.ok(run.summary.shots.includes("22-agent-composer-typed"));
  },
);

test(
  "a page dense with matching controls still reaches a bounded verdict",
  { timeout: 180_000 },
  async (t) => {
    const decoys =
      '<textarea role="combobox" aria-expanded="false" aria-label="Message agent" style="display:none"></textarea>'.repeat(
        3_000,
      );
    const site = await servePage(
      t,
      `${inertControls(["Editor", ...requiredControls])}${decoys}`,
    );
    const started = Date.now();
    const run = await runSmoke(t, [`--url=http://127.0.0.1:${site.port}/`]);

    assert.equal(run.summary.fatal, null);
    assert.ok(
      run.summary.requiredMisses.some((entry) =>
        entry.startsWith("New chat -> "),
      ),
    );
    assert.equal(run.code, 1);
    assert.ok(Date.now() - started < 150_000);
  },
);

test("run cleanup refuses targets outside the smoke output subtree", (t) => {
  const outside = mkdtempSync(resolve(tmpdir(), "sage-smoke-outside-"));
  t.after(() => rmSync(outside, { recursive: true, force: true }));

  assert.equal(removeRun(outside), false);
  assert.equal(existsSync(outside), true);
  assert.equal(removeRun(resolve(runRoot, "..", "..", "src")), false);
  assert.equal(removeRun(runRoot), false);
  assert.equal(existsSync(resolve(repositoryRoot, "src")), true);

  const owned = resolve(runRoot, `test-${randomUUID()}`);
  const nested = resolve(owned, "nested");
  mkdirSync(nested, { recursive: true });
  t.after(() => rmSync(owned, { recursive: true, force: true }));

  assert.equal(removeRun(nested), false);
  assert.equal(existsSync(nested), true);
  assert.equal(removeRun(resolve(runRoot, "evil")), false);
  assert.equal(removeRun(resolve(runRoot, "test-not-a-uuid")), false);
  assert.equal(removeRun(owned), true);
  assert.equal(existsSync(owned), false);
});

test(
  "a smoke run that overruns its watchdog is reaped within a bounded wait",
  { timeout: 120_000 },
  async (t) => {
    const site = await servePage(t, "<main></main>");
    const started = Date.now();
    const run = await runSmoke(
      t,
      [`--url=http://127.0.0.1:${site.port}/`],
      {},
      { timeoutMs: 500, armWatchdogOnOutput: true },
    ).catch((error) => error);

    assert.ok(Date.now() - started < 60_000);
    assert.equal(run instanceof Error, false);
    assert.equal(existsSync(run.directory), true);
  },
);

test(
  "a smoke run whose leader exits while a descendant holds its pipes still rejects",
  { timeout: 120_000 },
  async (t) => {
    const scratch = mkdtempSync(resolve(tmpdir(), "sage-smoke-leaky-"));
    const leaky = resolve(scratch, "leaky.mjs");
    const pidFile = resolve(scratch, "grandchild.pid");
    writeFileSync(
      leaky,
      [
        'import { spawn } from "node:child_process";',
        'import { writeFileSync } from "node:fs";',
        'const held = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], {',
        "  detached: true,",
        '  stdio: ["ignore", 1, "ignore"],',
        "});",
        `writeFileSync(${JSON.stringify(pidFile)}, String(held.pid));`,
        "held.unref();",
      ].join("\n"),
    );
    t.after(async () => {
      if (existsSync(pidFile)) {
        await killProcessTree(Number(readFileSync(pidFile, "utf8").trim()));
      }
      rmSync(scratch, { recursive: true, force: true });
    });

    const started = Date.now();
    const run = await runSmoke(
      t,
      [],
      {},
      {
        timeoutMs: 500,
        entry: leaky,
      },
    ).catch((error) => error);

    assert.equal(run instanceof Error, true);
    assert.match(run.message, /^smoke run pid \d+ survived the watchdog/u);
    assert.ok(Date.now() - started < 30_000);
  },
);

test("killing a smoke run reaps the whole owned process tree", async () => {
  const parent = spawn(
    process.execPath,
    [
      "-e",
      "const { spawn } = require('node:child_process');" +
        "const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });" +
        "console.log(child.pid);" +
        "setInterval(() => {}, 1000);",
    ],
    { stdio: ["ignore", "pipe", "ignore"], windowsHide: true },
  );
  const grandchild = await new Promise((done) => {
    parent.stdout.setEncoding("utf8");
    parent.stdout.once("data", (chunk) => done(Number(chunk.trim())));
  });

  assert.equal(processAlive(grandchild), true);
  await killProcessTree(parent.pid);
  await new Promise((done) => setTimeout(done, 1_000));

  assert.equal(processAlive(parent.pid), false);
  assert.equal(processAlive(grandchild), false);
});

test(
  "a self-hosted smoke run reaches every required surface and leaves no dev server behind",
  { timeout: 300_000 },
  async (t) => {
    const port = await reserveFreePort();
    const run = await runSmoke(t, [`--port=${port}`, "--strict"]);

    assert.deepEqual(run.summary.misses, []);
    assert.deepEqual(run.summary.requiredMisses, []);
    assert.deepEqual(run.summary.shots, [
      "10-editor-welcome",
      "11-editor-file-open",
      "12-search",
      "12-quick-open",
      "13-settings",
      "20-agent-panel",
      "21-agent-new-chat",
      "22-agent-composer-typed",
    ]);
    assert.equal(run.summary.settled, true);
    assert.equal(processAlive(run.summary.devServerPid), false);
    assert.equal(await portAccepts("127.0.0.1", port), false);
    assert.equal(run.code, 0);
  },
);

test("loadRuntimeBudgets reads all six smoke-enforced runtime keys from docs/performance/budgets.json", () => {
  const raw = JSON.parse(
    readFileSync(
      resolve(repositoryRoot, "docs", "performance", "budgets.json"),
      "utf8",
    ),
  );
  const budgets = loadRuntimeBudgets();

  assert.deepEqual(
    Object.keys(budgets).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );
  for (const key of RUNTIME_BUDGET_KEYS) {
    assert.equal(budgets[key], raw.runtime[key]);
    assert.ok(typeof budgets[key] === "number" && budgets[key] > 0);
  }
});

test("evaluateRuntimeBudgets passes within budget and fails over budget for every enforced key", () => {
  const budgets = loadRuntimeBudgets();
  const passing = {
    backgroundHostRssSamplesMb: [30, 38, budgets.backgroundHostRssP95Mb],
    idleWorkbenchRssSamplesMb: [120, 150, budgets.idleWorkbenchRssP95Mb],
    activeLargeChatRssSamplesMb: [160, 200, budgets.activeLargeChatRssP95Mb],
    idleCpuSamplesPercent: [0.1, 0.25, budgets.idleCpuSingleCorePercent],
    warmWindowSamplesMs: [
      400,
      500,
      budgets.warmWindowP50Ms,
      1100,
      budgets.warmWindowP95Ms,
    ],
  };

  const passResult = evaluateRuntimeBudgets(passing, budgets, {
    requireAll: true,
  });
  assert.equal(passResult.ok, true);
  assert.deepEqual(passResult.violations, []);
  assert.deepEqual(
    Object.keys(passResult.checked).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );
  assert.equal(percentile([10, 20, 30, 40, 50], 0.5), 30);
  assert.equal(percentile([10, 20, 30, 40, 50], 0.95), 50);

  for (const key of RUNTIME_BUDGET_KEYS) {
    const overBudget = {
      backgroundHostRssP95Mb: budgets.backgroundHostRssP95Mb,
      idleWorkbenchRssP95Mb: budgets.idleWorkbenchRssP95Mb,
      activeLargeChatRssP95Mb: budgets.activeLargeChatRssP95Mb,
      idleCpuSingleCorePercent: budgets.idleCpuSingleCorePercent,
      warmWindowP50Ms: budgets.warmWindowP50Ms,
      warmWindowP95Ms: budgets.warmWindowP95Ms,
      [key]: Number((budgets[key] + 0.1).toFixed(2)),
    };
    const failResult = evaluateRuntimeBudgets(overBudget, budgets, {
      requireAll: true,
    });
    assert.equal(failResult.ok, false, `expected ${key} over budget to fail`);
    assert.equal(failResult.violations.length, 1);
    assert.equal(failResult.violations[0].key, key);
  }
});

test("app-smoke CLI exits 0 on within-budget metrics and 1 on over-budget metrics", async (t) => {
  const budgets = loadRuntimeBudgets();
  const scratch = mkdtempSync(resolve(tmpdir(), "sage-smoke-metrics-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  const passingPath = resolve(scratch, "passing-metrics.json");
  writeFileSync(
    passingPath,
    JSON.stringify({
      backgroundHostRssP95Mb: budgets.backgroundHostRssP95Mb - 1,
      idleWorkbenchRssP95Mb: budgets.idleWorkbenchRssP95Mb - 1,
      activeLargeChatRssP95Mb: budgets.activeLargeChatRssP95Mb - 1,
      idleCpuSingleCorePercent: budgets.idleCpuSingleCorePercent / 2,
      warmWindowP50Ms: budgets.warmWindowP50Ms - 10,
      warmWindowP95Ms: budgets.warmWindowP95Ms - 10,
    }),
  );
  const passingRun = await runSmoke(t, [
    `--metrics=${passingPath}`,
    "--metrics-only",
  ]);
  assert.equal(passingRun.code, 0);
  assert.equal(passingRun.summary.fatal, null);
  assert.deepEqual(passingRun.summary.budgetViolations, []);

  const failingPath = resolve(scratch, "failing-metrics.json");
  writeFileSync(
    failingPath,
    JSON.stringify({
      backgroundHostRssP95Mb: budgets.backgroundHostRssP95Mb + 5,
      idleWorkbenchRssP95Mb: budgets.idleWorkbenchRssP95Mb + 10,
      activeLargeChatRssP95Mb: budgets.activeLargeChatRssP95Mb + 15,
      idleCpuSingleCorePercent: budgets.idleCpuSingleCorePercent + 0.5,
      warmWindowP50Ms: budgets.warmWindowP50Ms + 50,
      warmWindowP95Ms: budgets.warmWindowP95Ms + 100,
    }),
  );
  const failingRun = await runSmoke(t, [
    `--metrics=${failingPath}`,
    "--metrics-only",
  ]);
  assert.equal(failingRun.code, 1);
  assert.equal(failingRun.summary.fatal, null);
  assert.deepEqual(
    failingRun.summary.budgetViolations.map((entry) => entry.key).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );
});

test("app-smoke CLI fails closed on malformed, empty, partial, missing, or omitted --metrics", async (t) => {
  const budgets = loadRuntimeBudgets();
  const scratch = mkdtempSync(resolve(tmpdir(), "sage-smoke-metrics-fail-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  const noMetricsRun = await runSmoke(t, ["--metrics-only"]);
  assert.equal(noMetricsRun.code, 1);
  assert.match(
    noMetricsRun.summary.fatal,
    /--metrics-only requires --metrics/u,
  );

  const emptyFlagRun = await runSmoke(t, ["--metrics=", "--metrics-only"]);
  assert.equal(emptyFlagRun.code, 1);
  assert.match(emptyFlagRun.summary.fatal, /--metrics requires/u);

  const missingFileRun = await runSmoke(t, [
    `--metrics=${resolve(scratch, "does-not-exist.json")}`,
    "--metrics-only",
  ]);
  assert.equal(missingFileRun.code, 1);
  assert.equal(typeof missingFileRun.summary.fatal, "string");

  const emptyFilePath = resolve(scratch, "empty-file.json");
  writeFileSync(emptyFilePath, "   \n");
  const emptyFileRun = await runSmoke(t, [
    `--metrics=${emptyFilePath}`,
    "--metrics-only",
  ]);
  assert.equal(emptyFileRun.code, 1);
  assert.match(emptyFileRun.summary.fatal, /metrics file is empty/u);

  const malformedPath = resolve(scratch, "malformed.json");
  writeFileSync(malformedPath, "{not valid json");
  const malformedRun = await runSmoke(t, [
    `--metrics=${malformedPath}`,
    "--metrics-only",
  ]);
  assert.equal(malformedRun.code, 1);
  assert.equal(typeof malformedRun.summary.fatal, "string");

  const arrayPath = resolve(scratch, "array.json");
  writeFileSync(arrayPath, "[]");
  const arrayRun = await runSmoke(t, [
    `--metrics=${arrayPath}`,
    "--metrics-only",
  ]);
  assert.equal(arrayRun.code, 1);
  assert.match(arrayRun.summary.fatal, /non-null JSON object/u);

  const emptyObjectPath = resolve(scratch, "empty-object.json");
  writeFileSync(emptyObjectPath, "{}");
  const emptyObjectRun = await runSmoke(t, [
    `--metrics=${emptyObjectPath}`,
    "--metrics-only",
  ]);
  assert.equal(emptyObjectRun.code, 1);
  assert.equal(emptyObjectRun.summary.fatal, null);
  assert.deepEqual(
    emptyObjectRun.summary.budgetViolations.map((entry) => entry.key).sort(),
    [...RUNTIME_BUDGET_KEYS].sort(),
  );

  const partialPath = resolve(scratch, "partial.json");
  writeFileSync(
    partialPath,
    JSON.stringify({
      backgroundHostRssP95Mb: budgets.backgroundHostRssP95Mb - 1,
      warmWindowP50Ms: budgets.warmWindowP50Ms - 10,
    }),
  );
  const partialRun = await runSmoke(t, [
    `--metrics=${partialPath}`,
    "--metrics-only",
  ]);
  assert.equal(partialRun.code, 1);
  assert.equal(partialRun.summary.fatal, null);
  assert.deepEqual(
    partialRun.summary.budgetViolations.map((entry) => entry.key).sort(),
    RUNTIME_BUDGET_KEYS.filter(
      (key) => key !== "backgroundHostRssP95Mb" && key !== "warmWindowP50Ms",
    ).sort(),
  );
});

test("NEW-0812-4: app-smoke defaults to strict runtime caps even for windowsWebView2 metrics and requires explicit --allow-platform-override", async (t) => {
  const strictBudgets = loadRuntimeBudgets();
  assert.equal(strictBudgets.idleWorkbenchRssP95Mb, 180);
  assert.equal(strictBudgets.activeLargeChatRssP95Mb, 230);

  // Passing { platform: "windowsWebView2" } without allowPlatformOverride MUST NOT loosen caps.
  const ignoredPlatform = loadRuntimeBudgets(undefined, {
    platform: "windowsWebView2",
  });
  assert.deepEqual(ignoredPlatform, strictBudgets);

  const wvBudgets = loadRuntimeBudgets(undefined, {
    allowPlatformOverride: "windowsWebView2",
  });
  assert.ok(
    wvBudgets.idleWorkbenchRssP95Mb > strictBudgets.idleWorkbenchRssP95Mb,
  );
  assert.ok(
    wvBudgets.activeLargeChatRssP95Mb > strictBudgets.activeLargeChatRssP95Mb,
  );

  const scratch = mkdtempSync(resolve(tmpdir(), "sage-smoke-wv-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));

  // Values above strict defaults (180/230) but within windowsWebView2 override (240/253).
  const wvMetricsPath = resolve(scratch, "wv-metrics.json");
  writeFileSync(
    wvMetricsPath,
    JSON.stringify({
      platform: "windowsWebView2",
      backgroundHostRssP95Mb: strictBudgets.backgroundHostRssP95Mb - 1,
      idleWorkbenchRssP95Mb: strictBudgets.idleWorkbenchRssP95Mb + 20,
      activeLargeChatRssP95Mb: strictBudgets.activeLargeChatRssP95Mb + 15,
      idleCpuSingleCorePercent: strictBudgets.idleCpuSingleCorePercent / 2,
      warmWindowP50Ms: strictBudgets.warmWindowP50Ms - 10,
      warmWindowP95Ms: strictBudgets.warmWindowP95Ms - 10,
    }),
  );

  // Without --allow-platform-override, strict default caps (180/230) MUST fail!
  const defaultStrictRun = await runSmoke(t, [
    "--metrics",
    wvMetricsPath,
    "--metrics-only",
  ]);
  assert.equal(defaultStrictRun.code, 1);
  assert.equal(defaultStrictRun.summary.fatal, null);
  assert.equal(defaultStrictRun.summary.appliedPlatformOverride, null);
  assert.deepEqual(
    defaultStrictRun.summary.budgetViolations.map((entry) => entry.key).sort(),
    ["activeLargeChatRssP95Mb", "idleWorkbenchRssP95Mb"],
  );

  // Only with explicit --allow-platform-override windowsWebView2 does it pass.
  const optedInRun = await runSmoke(t, [
    "--metrics",
    wvMetricsPath,
    "--metrics-only",
    "--allow-platform-override",
    "windowsWebView2",
  ]);
  assert.equal(optedInRun.code, 0);
  assert.equal(optedInRun.summary.fatal, null);
  assert.equal(optedInRun.summary.appliedPlatformOverride, "windowsWebView2");
  assert.deepEqual(optedInRun.summary.budgetViolations, []);

  // Empty or unsupported --allow-platform-override fails closed.
  const emptyOverrideRun = await runSmoke(t, [
    "--metrics",
    wvMetricsPath,
    "--metrics-only",
    "--allow-platform-override=",
  ]);
  assert.equal(emptyOverrideRun.code, 1);
  assert.match(
    emptyOverrideRun.summary.fatal,
    /--allow-platform-override requires/u,
  );

  const badOverrideRun = await runSmoke(t, [
    "--metrics",
    wvMetricsPath,
    "--metrics-only",
    "--allow-platform-override=unsupportedPlatform",
  ]);
  assert.equal(badOverrideRun.code, 1);
  assert.match(
    badOverrideRun.summary.fatal,
    /does not match metrics platform|unsupported runtime budget platform override/u,
  );

  assert.throws(
    () =>
      loadRuntimeBudgets(undefined, {
        allowPlatformOverride: "unsupportedPlatform",
      }),
    /unsupported runtime budget platform override/u,
  );
});
