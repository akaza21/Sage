import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  BASELINES,
  baselineDiffCheck,
  baselineIncreases,
  evaluateBaselineDiff,
} from "./baseline-diff-check.mjs";
import {
  budgetCapIncreases,
  countEslintDisablesInSource,
  depcruiseRuleRegressions,
  eslintRuleRegressions,
  productionLineExceptionAdditions,
} from "./lib/guardrail-diff.mjs";

const spec = (file) => BASELINES.find((baseline) => baseline.file === file);
const lineCount = spec("scripts/line-count-baseline.json");
const knip = spec("scripts/knip-baseline.json");
const cycles = spec("scripts/rust-module-cycles-baseline.json");
const depcruise = spec(".dependency-cruiser-known-violations.json");
const eslintDisables = spec("scripts/eslint-disable-baseline.json");
const smallTsFiles = spec("scripts/small-ts-files-baseline.json");

function loc(areas) {
  return {
    areas: Object.fromEntries(
      Object.entries(areas).map(([area, production]) => [
        area,
        { production, test: 0 },
      ]),
    ),
    totalProduction: Object.values(areas).reduce((sum, n) => sum + n, 0),
    totalTest: 0,
  };
}

test("every ratchet baseline is compared", () => {
  assert.deepEqual(BASELINES.map((baseline) => baseline.file).sort(), [
    ".dependency-cruiser-known-violations.json",
    "scripts/eslint-disable-baseline.json",
    "scripts/knip-baseline.json",
    "scripts/knip-prod-baseline.json",
    "scripts/line-count-baseline.json",
    "scripts/rust-module-cycles-baseline.json",
    "scripts/small-ts-files-baseline.json",
  ]);
});

test("baselineIncreases reports grown counts per area, crate, and list", () => {
  assert.deepEqual(
    baselineIncreases(
      lineCount,
      loc({ scripts: 100, "rust-app": 50 }),
      loc({ scripts: 120, "rust-app": 10 }),
    ),
    [
      {
        file: "scripts/line-count-baseline.json",
        name: "scripts production lines",
        base: 100,
        head: 120,
        optIn: "SAGE_ALLOW_LOC_INCREASE",
      },
    ],
  );
  // Test-line growth is never debt.
  const withTests = loc({ scripts: 100 });
  withTests.areas.scripts.test = 900;
  withTests.totalTest = 900;
  assert.deepEqual(
    baselineIncreases(lineCount, loc({ scripts: 100 }), withTests),
    [],
  );
  // Moving Rust lines from rust-app into rust-crates with zero net Rust growth is not debt.
  assert.deepEqual(
    baselineIncreases(
      lineCount,
      loc({ "rust-app": 1000, "rust-crates": 2000 }),
      loc({ "rust-app": 500, "rust-crates": 2500 }),
    ),
    [],
  );
  // Swapping one entry for another introduces new debt and must fail without opt-in.
  assert.equal(
    baselineIncreases(
      knip,
      { count: 1, entries: ["file:src/a.ts"] },
      { count: 1, entries: ["file:src/b.ts"] },
    ).length,
    1,
  );
  assert.equal(
    baselineIncreases(
      knip,
      { count: 1, entries: ["file:src/a.ts"] },
      { count: 2, entries: ["file:src/a.ts", "file:src/b.ts"] },
    ).length,
    1,
  );
  // A crate new at head with cycles grows from zero.
  assert.deepEqual(
    baselineIncreases(
      cycles,
      { total: 1, crates: { sage: { count: 1, pairs: ["a <-> b"] } } },
      {
        total: 2,
        crates: {
          sage: { count: 1, pairs: ["a <-> b"] },
          "sage-new": { count: 1, pairs: ["c <-> d"] },
        },
      },
    ).map((increase) => `${increase.name} ${increase.base}->${increase.head}`),
    ["sage-new module cycles 0->1", "total module cycles 1->2"],
  );
  assert.equal(
    baselineIncreases(depcruise, [{}], [{}, {}])[0].name,
    "known dependency violations",
  );
  assert.equal(
    baselineIncreases(eslintDisables, { count: 31 }, { count: 32 })[0].name,
    "eslint-disable comments",
  );
  assert.equal(
    baselineIncreases(
      smallTsFiles,
      { threshold: 40, count: 138 },
      { threshold: 40, count: 139 },
    )[0].name,
    "small production TS files (<40 lines)",
  );
  // A baseline introduced at head has nothing to grow from.
  assert.deepEqual(baselineIncreases(knip, null, { entries: ["x"] }), []);
});

test("evaluateBaselineDiff fails increases unless their own opt-in is set", () => {
  const pairs = [
    {
      spec: lineCount,
      baseJson: loc({ scripts: 1 }),
      headJson: loc({ scripts: 2 }),
    },
    {
      spec: knip,
      baseJson: { entries: [] },
      headJson: { entries: ["file:src/a.ts"] },
    },
  ];
  const strict = evaluateBaselineDiff(pairs, {});
  assert.equal(strict.errors.length, 3);
  assert.match(
    strict.errors[0],
    /scripts production lines grew 1 -> 2 \(\+1\)/u,
  );
  assert.match(
    strict.errors[0],
    /SAGE_ALLOW_LOC_INCREASE=1 \(the loc-increase label\)/u,
  );
  assert.match(
    strict.errors[2],
    /SAGE_ALLOW_BASELINE_INCREASE=1 \(the baseline-increase label\)/u,
  );

  const locOnly = evaluateBaselineDiff(pairs, { SAGE_ALLOW_LOC_INCREASE: "1" });
  assert.equal(locOnly.errors.length, 1);
  assert.equal(locOnly.allowed.length, 2);
  assert.match(locOnly.errors[0], /^scripts\/knip-baseline\.json: /u);

  const all = evaluateBaselineDiff(pairs, {
    SAGE_ALLOW_LOC_INCREASE: "1",
    SAGE_ALLOW_BASELINE_INCREASE: "1",
  });
  assert.deepEqual(all.errors, []);
});

test("baselineDiffCheck reads the base copy from git and the head copy from disk", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-baseline-diff-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, encoding: "utf8" });
  const write = (file, json) => {
    mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    writeFileSync(path.join(dir, file), `${JSON.stringify(json)}\n`);
  };
  try {
    git("init", "--quiet");
    git("config", "user.email", "ratchet@example.invalid");
    git("config", "user.name", "Ratchet Test");
    git("config", "commit.gpgsign", "false");
    write("scripts/knip-baseline.json", { entries: ["file:src/a.ts"] });
    write(".dependency-cruiser-known-violations.json", [{}, {}]);
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    const base = git("rev-parse", "HEAD").trim();

    // Shrinking one baseline and introducing another passes.
    write(".dependency-cruiser-known-violations.json", [{}]);
    write("scripts/knip-prod-baseline.json", { entries: ["file:src/z.ts"] });
    const shrunk = await baselineDiffCheck(dir, base, {});
    assert.deepEqual(shrunk.errors, []);
    assert.deepEqual(shrunk.introduced, ["scripts/knip-prod-baseline.json"]);

    // Regenerating a baseline upward fails without the opt-in.
    write("scripts/knip-baseline.json", {
      entries: ["file:src/a.ts", "file:src/b.ts"],
    });
    const grown = await baselineDiffCheck(dir, base, {});
    assert.equal(grown.errors.length, 1);
    assert.match(
      grown.errors[0],
      /^scripts\/knip-baseline\.json: unused files\/exports\/types grew 1 -> 2/u,
    );

    await assert.rejects(
      baselineDiffCheck(dir, "no-such-ref", {}),
      /base ref no-such-ref is not a commit/u,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("guardrail diff helpers catch budget increases, rule downgrades, line exceptions, and eslint-disable growth", () => {
  const baseBudgets = {
    bundle: {
      webTotalJsGzipBytes: 470000,
      webPathJsGzipBytes: { initial: 99200, agentOneChat: 213500 },
      lazyFeatureChunks: [
        { entry: "src/a.tsx", maxGzipBytes: 1000, maxCssGzipBytes: 300 },
      ],
    },
    runtime: { warmWindowP95Ms: 1500 },
  };
  const headBudgets = {
    bundle: {
      webTotalJsGzipBytes: 471000,
      webPathJsGzipBytes: { initial: 99200, agentOneChat: 214000 },
      lazyFeatureChunks: [
        { entry: "src/a.tsx", maxGzipBytes: 1200, maxCssGzipBytes: 250 },
        { entry: "src/new-lazy.tsx", maxGzipBytes: 900 },
      ],
    },
    runtime: { warmWindowP95Ms: 1600 },
  };
  assert.deepEqual(budgetCapIncreases(baseBudgets, headBudgets), [
    "docs/performance/budgets.json: bundle.webTotalJsGzipBytes grew 470000 -> 471000 (+1000)",
    "docs/performance/budgets.json: bundle.webPathJsGzipBytes.agentOneChat grew 213500 -> 214000 (+500)",
    "docs/performance/budgets.json: bundle.lazyFeatureChunks[src/a.tsx].maxGzipBytes grew 1000 -> 1200 (+200)",
    "docs/performance/budgets.json: runtime.warmWindowP95Ms grew 1500 -> 1600 (+100)",
  ]);

  const baseDepcruise = `module.exports = { forbidden: [
    { name: "domain-is-leaf", severity: "error" },
    { name: "no-circular", severity: "error" },
    { name: "advisory-only", severity: "warn" },
  ] };`;
  const headDepcruise = `module.exports = { forbidden: [
    { name: "domain-is-leaf", severity: "warn" },
  ] };`;
  assert.deepEqual(depcruiseRuleRegressions(baseDepcruise, headDepcruise), [
    '.dependency-cruiser.cjs: error rule "domain-is-leaf" was downgraded ("error" -> "warn")',
    '.dependency-cruiser.cjs: error rule "no-circular" was removed',
  ]);

  const baseEslint = `export default [{ rules: {
    "@typescript-eslint/no-floating-promises": "error",
    "no-restricted-globals": ["error", { name: "alert" }],
    "react-refresh/only-export-components": ["warn"],
  } }];`;
  const headEslint = `export default [{ rules: {
    "@typescript-eslint/no-floating-promises": "warn",
    "react-refresh/only-export-components": ["off"],
  } }];`;
  assert.deepEqual(eslintRuleRegressions(baseEslint, headEslint), [
    'eslint.config.js: error rule "@typescript-eslint/no-floating-promises" was removed or downgraded',
    'eslint.config.js: error rule "no-restricted-globals" was removed or downgraded',
  ]);

  const basePolicy = `const productionLineExceptions = new Map();`;
  const headPolicy = `const productionLineExceptions = new Map([["src/big.ts", { limit: 500, reason: "temp" }]]);`;
  assert.deepEqual(productionLineExceptionAdditions(basePolicy, headPolicy), [
    'scripts/check-policy.mjs: added productionLineExceptions entry "src/big.ts"',
  ]);

  assert.equal(
    countEslintDisablesInSource(`
      /** doc comment */
      const s = "// eslint-disable-next-line";
      // eslint-disable-next-line no-control-regex -- valid
      // eslint-disable-next-line react-refresh/only-export-components -- valid
      /** trailing doc */
      /* eslint-disable @typescript-eslint/no-explicit-any -- valid */
    `),
    3,
  );
});

test("baselineDiffCheck enforces guardrail diffs end-to-end against a git base", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-guardrail-diff-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, encoding: "utf8" });
  const writeText = (file, text) => {
    mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    writeFileSync(path.join(dir, file), text);
  };
  try {
    git("init", "--quiet");
    git("config", "user.email", "ratchet@example.invalid");
    git("config", "user.name", "Ratchet Test");
    git("config", "commit.gpgsign", "false");
    writeText(
      "docs/performance/budgets.json",
      JSON.stringify({
        bundle: { webPathJsGzipBytes: { initial: 1000 } },
      }),
    );
    writeText(
      ".dependency-cruiser.cjs",
      `module.exports = { forbidden: [{ name: "domain-is-leaf", severity: "error" }] };\n`,
    );
    writeText(
      "eslint.config.js",
      `export default [{ rules: { "no-eval": "error" } }];\n`,
    );
    writeText(
      "scripts/check-policy.mjs",
      `const productionLineExceptions = new Map();\n`,
    );
    writeText(
      "src/example.ts",
      `// eslint-disable-next-line no-control-regex -- ok\nexport const x = 1;\n`,
    );
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    const base = git("rev-parse", "HEAD").trim();

    // Unchanged state passes cleanly.
    assert.deepEqual((await baselineDiffCheck(dir, base, {})).errors, []);

    // Introduce one regression of each guardrail kind.
    writeText(
      "docs/performance/budgets.json",
      JSON.stringify({
        bundle: { webPathJsGzipBytes: { initial: 1100 } },
      }),
    );
    writeText(
      ".dependency-cruiser.cjs",
      `module.exports = { forbidden: [{ name: "domain-is-leaf", severity: "warn" }] };\n`,
    );
    writeText(
      "eslint.config.js",
      `export default [{ rules: { "no-eval": "warn" } }];\n`,
    );
    writeText(
      "scripts/check-policy.mjs",
      `const productionLineExceptions = new Map([["src/huge.ts", { limit: 450, reason: "x" }]]);\n`,
    );
    writeText(
      "src/example.ts",
      `// eslint-disable-next-line no-control-regex -- ok\n// eslint-disable-next-line no-console -- added\nexport const x = 1;\n`,
    );

    const strict = await baselineDiffCheck(dir, base, {});
    assert.equal(strict.errors.length, 5);
    assert.match(
      strict.errors[0],
      /budgets\.json: bundle\.webPathJsGzipBytes\.initial grew 1000 -> 1100/u,
    );
    assert.match(strict.errors[1], /domain-is-leaf/u);
    assert.match(strict.errors[2], /no-eval/u);
    assert.match(
      strict.errors[3],
      /productionLineExceptions entry "src\/huge\.ts"/u,
    );
    assert.match(strict.errors[4], /eslint-disable comments grew 1 -> 2/u);

    const optedIn = await baselineDiffCheck(dir, base, {
      SAGE_ALLOW_BASELINE_INCREASE: "1",
    });
    assert.deepEqual(optedIn.errors, []);
    assert.equal(optedIn.allowed.length, 5);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
