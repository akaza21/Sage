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
  bundleGuardConstantRegressions,
  countEslintDisablesInSource,
  depcruiseRuleRegressions,
  eslintRuleRegressions,
  feStoreApiRatchetRegressions,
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
    'docs/performance/budgets.json: bundle.lazyFeatureChunks entry "src/new-lazy.tsx" was added (lowers core total)',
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

test("NEW-FE-4: depcruise rule body widenings (pathNot, dependencyTypesNot, path narrowing, options.exclude) fail closed while tightenings pass", () => {
  const base = `module.exports = {
    forbidden: [
      {
        name: "no-shell-app-feature-deep",
        severity: "error",
        from: {
          path: "^src/(?:shell|app)/",
          pathNot: "^src/app/(?:store\\\\.ts|mountApp\\\\.tsx)$|\\\\.test\\\\.ts$",
        },
        to: {
          path: "^src/features/[^/]+/.+/",
          pathNot: "\\\\.test\\\\.ts$",
          dependencyTypesNot: ["dynamic-import"],
        },
      },
    ],
    options: {
      exclude: { path: "\\\\.test\\\\.ts$|^src/test/" },
    },
  };`;

  // Tightening: removing mountApp.tsx from pathNot, removing dynamic-import
  // from dependencyTypesNot, widening positive from.path, and removing a branch
  // from options.exclude all pass without opt-in.
  const tightened = `module.exports = {
    forbidden: [
      {
        name: "no-shell-app-feature-deep",
        severity: "error",
        from: {
          path: "^src/(?:shell|app|shared)/",
          pathNot: "^src/app/store\\\\.ts$|\\\\.test\\\\.ts$",
        },
        to: {
          path: "^src/features/[^/]+/.+/",
          pathNot: "\\\\.test\\\\.ts$",
          dependencyTypesNot: [],
        },
      },
    ],
    options: {
      exclude: { path: "\\\\.test\\\\.ts$" },
    },
  };`;
  assert.deepEqual(depcruiseRuleRegressions(base, tightened), []);

  // Widening from.pathNot fails.
  const widenedPathNot = base.replace(
    "store\\\\.ts|mountApp\\\\.tsx",
    "store\\\\.ts|mountApp\\\\.tsx|sneaky\\\\.ts",
  );
  assert.deepEqual(depcruiseRuleRegressions(base, widenedPathNot), [
    '.dependency-cruiser.cjs: error rule "no-shell-app-feature-deep" widened from.pathNot',
  ]);

  // Widening to.dependencyTypesNot fails.
  const widenedDepTypes = base.replace(
    '["dynamic-import"]',
    '["dynamic-import", "type-only"]',
  );
  assert.deepEqual(depcruiseRuleRegressions(base, widenedDepTypes), [
    '.dependency-cruiser.cjs: error rule "no-shell-app-feature-deep" widened to.dependencyTypesNot (added type-only)',
  ]);

  // Narrowing positive from.path fails.
  const narrowedFromPath = base.replace("^src/(?:shell|app)/", "^src/shell/");
  assert.deepEqual(depcruiseRuleRegressions(base, narrowedFromPath), [
    '.dependency-cruiser.cjs: error rule "no-shell-app-feature-deep" narrowed from.path',
  ]);

  // Widening options.exclude fails.
  const widenedExclude = base.replace(
    "\\\\.test\\\\.ts$|^src/test/",
    "\\\\.test\\\\.ts$|^src/test/|^src/legacy/",
  );
  assert.deepEqual(depcruiseRuleRegressions(base, widenedExclude), [
    ".dependency-cruiser.cjs: options.exclude was widened",
  ]);
});

test("NEW-FE-4: deleting optional budget caps or adding/deleting lazyFeatureChunks entries fails", () => {
  const base = {
    bundle: {
      webTotalJsGzipBytes: 470000,
      webMarkdownLazyJsGzipBytes: 46600,
      webMermaidLazyJsGzipBytes: 1600000,
      lazyFeatureChunks: [
        { entry: "src/a.tsx", maxGzipBytes: 1000, maxCssGzipBytes: 300 },
        { entry: "src/b.tsx", maxGzipBytes: 2000 },
      ],
    },
  };

  // Tightening a cap passes cleanly.
  const tightened = {
    bundle: {
      webTotalJsGzipBytes: 465000,
      webMarkdownLazyJsGzipBytes: 46000,
      webMermaidLazyJsGzipBytes: 1500000,
      lazyFeatureChunks: [
        { entry: "src/a.tsx", maxGzipBytes: 950, maxCssGzipBytes: 280 },
        { entry: "src/b.tsx", maxGzipBytes: 1900 },
      ],
    },
  };
  assert.deepEqual(budgetCapIncreases(base, tightened), []);

  // Deleting an optional lazy cap + deleting maxCssGzipBytes + deleting a lazy
  // entry + adding a new lazy entry are ALL caught.
  const bypassed = {
    bundle: {
      webTotalJsGzipBytes: 465000,
      webMermaidLazyJsGzipBytes: 1600000,
      lazyFeatureChunks: [
        { entry: "src/a.tsx", maxGzipBytes: 1000 },
        { entry: "src/c.tsx", maxGzipBytes: 800 },
      ],
    },
  };
  assert.deepEqual(budgetCapIncreases(base, bypassed), [
    "docs/performance/budgets.json: bundle.webMarkdownLazyJsGzipBytes cap was removed (was 46600)",
    "docs/performance/budgets.json: bundle.lazyFeatureChunks[src/a.tsx].maxCssGzipBytes cap was removed (was 300)",
    'docs/performance/budgets.json: bundle.lazyFeatureChunks entry "src/b.tsx" was removed',
    'docs/performance/budgets.json: bundle.lazyFeatureChunks entry "src/c.tsx" was added (lowers core total)',
  ]);
});

test("NEW-FE-4: raising MAX_LAZY_FEATURES and widening fe-store-api-ratchet allow-lists are caught while tightenings pass", () => {
  const baseBundle = `const MAX_LAZY_FEATURES = 139;\nconst MAX_EDITOR_PACK_GZIP_BYTES = 40 * 1024;\n`;
  assert.deepEqual(
    bundleGuardConstantRegressions(
      baseBundle,
      `const MAX_LAZY_FEATURES = 135;\nconst MAX_EDITOR_PACK_GZIP_BYTES = 40 * 1024;\n`,
      "scripts/web-bundle-lazy-features.mjs",
    ),
    [],
  );
  assert.deepEqual(
    bundleGuardConstantRegressions(
      baseBundle,
      `const MAX_LAZY_FEATURES = 141;\nconst MAX_EDITOR_PACK_GZIP_BYTES = 45 * 1024;\n`,
      "scripts/web-bundle-lazy-features.mjs",
    ),
    [
      "scripts/web-bundle-lazy-features.mjs: MAX_LAZY_FEATURES grew 139 -> 141 (+2)",
      "scripts/web-bundle-lazy-features.mjs: MAX_EDITOR_PACK_GZIP_BYTES grew 40960 -> 46080 (+5120)",
    ],
  );
  assert.deepEqual(
    bundleGuardConstantRegressions(
      baseBundle,
      `const MAX_EDITOR_PACK_GZIP_BYTES = 40 * 1024;\n`,
      "scripts/verify-web-bundle.mjs",
    ),
    [
      "scripts/verify-web-bundle.mjs: MAX_LAZY_FEATURES was removed or made non-constant (was 139)",
    ],
  );

  const baseRatchet = `
    export const FEATURES_ROOT = "src/features";
    export const RULES = [
      {
        id: "useWorkbenchStore",
        pattern: /\\buseWorkbenchStore\\b/u,
        allowed: (rel) => /\\/state\\/(?:selectors|[A-Za-z0-9]*Slice)\\.tsx?$/u.test(rel),
      },
      {
        id: "invokeNative",
        pattern: /\\binvokeNative\\b/u,
        allowed: (rel) => /\\/(?:state|api)\\//u.test(rel),
      },
    ];
    const SOURCE_FILE = /\\.(?:ts|tsx)$/u;
    const TEST_FILE = /\\.(?:test|spec|fixture)\\.tsx?$/u;
  `;

  // Tightening invokeNative allowed from state|api -> api only passes!
  const tightenedRatchet = baseRatchet.replace(
    "/\\/(?:state|api)\\//u",
    "/\\/api\\//u",
  );
  assert.deepEqual(
    feStoreApiRatchetRegressions(baseRatchet, tightenedRatchet),
    [],
  );

  // Widening invokeNative allowed to include components/ fails!
  const widenedAllowed = baseRatchet.replace(
    "/\\/(?:state|api)\\//u",
    "/\\/(?:state|api|components)\\//u",
  );
  assert.deepEqual(feStoreApiRatchetRegressions(baseRatchet, widenedAllowed), [
    'scripts/fe-store-api-ratchet.mjs: rule "invokeNative" allow-list was widened',
  ]);

  // Adding a sneaky file exception via || fails!
  const widenedOr = baseRatchet.replace(
    "/\\/(?:state|api)\\//u.test(rel)",
    '/\\/api\\//u.test(rel) || rel === "src/features/chat/Sneaky.tsx"',
  );
  assert.deepEqual(feStoreApiRatchetRegressions(baseRatchet, widenedOr), [
    'scripts/fe-store-api-ratchet.mjs: rule "invokeNative" allow-list was widened',
  ]);

  // Widening TEST_FILE exclusion pattern fails!
  const widenedTestFile = baseRatchet.replace(
    "/\\.(?:test|spec|fixture)\\.tsx?$/u",
    "/\\.(?:test|spec|fixture|legacy)\\.tsx?$/u",
  );
  assert.deepEqual(feStoreApiRatchetRegressions(baseRatchet, widenedTestFile), [
    "scripts/fe-store-api-ratchet.mjs: TEST_FILE exclusion pattern was widened",
  ]);
});

test("NEW-FE-4 & NEW-DD-6: baselineDiffCheck enforces every bypass end-to-end and passes with explicit opt-in", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-new-fe4-dd6-"));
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
        bundle: {
          webTotalJsGzipBytes: 470000,
          webMarkdownLazyJsGzipBytes: 46600,
          lazyFeatureChunks: [{ entry: "src/a.tsx", maxGzipBytes: 1000 }],
        },
      }),
    );
    writeText(
      ".dependency-cruiser.cjs",
      `module.exports = { forbidden: [{ name: "r1", severity: "error", from: { path: "^src/", pathNot: "\\\\.test\\\\.ts$" }, to: { path: "^src/shell/", dependencyTypesNot: ["dynamic-import"] } }], options: { exclude: { path: "\\\\.test\\\\.ts$" } } };\n`,
    );
    writeText(
      "scripts/verify-web-bundle.mjs",
      `const MAX_LAZY_FEATURES = 139;\n`,
    );
    writeText(
      "scripts/web-bundle-lazy-features.mjs",
      `const MAX_LAZY_FEATURES = 139;\n`,
    );
    writeText(
      "scripts/fe-store-api-ratchet.mjs",
      `export const FEATURES_ROOT = "src/features";\nexport const RULES = [{ id: "invokeNative", pattern: /\\binvokeNative\\b/u, allowed: (rel) => /\\/api\\//u.test(rel) }];\nconst TEST_FILE = /\\.test\\.ts$/u;\n`,
    );
    writeText("src/app.ts", "export const a = 1;\n");
    writeText(
      "scripts/line-count-baseline.json",
      JSON.stringify({
        areas: { "frontend-src": { production: 500, test: 0 } },
        totalProduction: 500,
        totalTest: 0,
      }),
    );
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    const base = git("rev-parse", "HEAD").trim();

    // Introduce every bypass without opt-in:
    // 1. Delete optional cap + delete lazy entry + add lazy entry
    writeText(
      "docs/performance/budgets.json",
      JSON.stringify({
        bundle: {
          webTotalJsGzipBytes: 470000,
          lazyFeatureChunks: [{ entry: "src/new.tsx", maxGzipBytes: 500 }],
        },
      }),
    );
    // 2. Widen pathNot, dependencyTypesNot, options.exclude
    writeText(
      ".dependency-cruiser.cjs",
      `module.exports = { forbidden: [{ name: "r1", severity: "error", from: { path: "^src/", pathNot: "\\\\.test\\\\.ts$|^src/bypass\\\\.ts$" }, to: { path: "^src/shell/", dependencyTypesNot: ["dynamic-import", "type-only"] } }], options: { exclude: { path: "\\\\.test\\\\.ts$|^src/ignored/" } } };\n`,
    );
    // 3. Raise MAX_LAZY_FEATURES in both bundle scripts
    writeText(
      "scripts/verify-web-bundle.mjs",
      `const MAX_LAZY_FEATURES = 145;\n`,
    );
    writeText(
      "scripts/web-bundle-lazy-features.mjs",
      `const MAX_LAZY_FEATURES = 142;\n`,
    );
    // 4. Widen fe-store-api-ratchet allow-list
    writeText(
      "scripts/fe-store-api-ratchet.mjs",
      `export const FEATURES_ROOT = "src/features";\nexport const RULES = [{ id: "invokeNative", pattern: /\\binvokeNative\\b/u, allowed: (rel) => /\\/(?:api|state)\\//u.test(rel) }];\nconst TEST_FILE = /\\.test\\.ts$/u;\n`,
    );
    // 5. NEW-DD-6: baseline looks lowered (500 -> 10) after classifier change,
    //    yet single-classifier base had 1 line and regenerated baseline is 10 (+9)!
    writeText(
      "src/app.ts",
      Array.from({ length: 10 }, (_, i) => `export const v${i} = ${i};`).join(
        "\n",
      ) + "\n",
    );
    writeText(
      "scripts/line-count-baseline.json",
      JSON.stringify({
        areas: { "frontend-src": { production: 10, test: 0 } },
        totalProduction: 10,
        totalTest: 0,
      }),
    );

    const strict = await baselineDiffCheck(dir, base, {});
    assert.ok(
      strict.errors.some((e) =>
        e.includes("webMarkdownLazyJsGzipBytes cap was removed"),
      ),
    );
    assert.ok(
      strict.errors.some((e) => e.includes('entry "src/a.tsx" was removed')),
    );
    assert.ok(
      strict.errors.some((e) => e.includes('entry "src/new.tsx" was added')),
    );
    assert.ok(strict.errors.some((e) => e.includes("widened from.pathNot")));
    assert.ok(
      strict.errors.some((e) => e.includes("widened to.dependencyTypesNot")),
    );
    assert.ok(
      strict.errors.some((e) => e.includes("options.exclude was widened")),
    );
    assert.ok(
      strict.errors.some((e) =>
        e.includes("scripts/verify-web-bundle.mjs: MAX_LAZY_FEATURES grew"),
      ),
    );
    assert.ok(
      strict.errors.some((e) =>
        e.includes(
          "scripts/web-bundle-lazy-features.mjs: MAX_LAZY_FEATURES grew",
        ),
      ),
    );
    assert.ok(
      strict.errors.some((e) =>
        e.includes('rule "invokeNative" allow-list was widened'),
      ),
    );
    assert.ok(strict.errors.some((e) => e.includes("single-classifier vs")));

    const optedIn = await baselineDiffCheck(dir, base, {
      SAGE_ALLOW_BASELINE_INCREASE: "1",
      SAGE_ALLOW_LOC_INCREASE: "1",
    });
    assert.deepEqual(optedIn.errors, []);
    assert.ok(optedIn.allowed.length >= 10);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("NEW-DD-6: untouched pre-existing shrink headroom in line-count-baseline.json does not fail PRs without loc-increase", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-loc-headroom-"));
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
    // Base repo has 2 measured lines in frontend-src and 10 in scripts,
    // while committed line-count-baseline.json has +18 shrink headroom on frontend-src (20).
    writeText("src/app.ts", "export const a = 1;\nexport const b = 2;\n");
    writeText(
      "scripts/helper.mjs",
      Array.from({ length: 10 }, (_, i) => `export const s${i} = ${i};`).join(
        "\n",
      ) + "\n",
    );
    writeText(
      "scripts/line-count-baseline.json",
      JSON.stringify({
        areas: {
          "frontend-src": { production: 20, test: 0 },
          scripts: { production: 10, test: 0 },
        },
        totalProduction: 30,
        totalTest: 0,
      }),
    );
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    const base = git("rev-parse", "HEAD").trim();

    // Case 1: PR edits src/app.ts (+1 line, well under +200) and does NOT touch
    // line-count-baseline.json -> must pass with 0 errors without SAGE_ALLOW_LOC_INCREASE.
    writeText(
      "src/app.ts",
      "export const a = 1;\nexport const b = 2;\nexport const c = 3;\n",
    );
    const untouched = await baselineDiffCheck(dir, base, {});
    assert.deepEqual(untouched.errors, []);

    // Case 2: PR tightens scripts baseline (10 -> 8) while leaving frontend-src
    // untouched at 20 (+18 pre-existing headroom) -> total becomes 28 (<= 12 + 18 = 30),
    // must still pass with 0 false positives.
    writeText(
      "scripts/line-count-baseline.json",
      JSON.stringify({
        areas: {
          "frontend-src": { production: 20, test: 0 },
          scripts: { production: 8, test: 0 },
        },
        totalProduction: 28,
        totalTest: 0,
      }),
    );
    const tightenedOtherArea = await baselineDiffCheck(dir, base, {});
    assert.deepEqual(tightenedOtherArea.errors, []);

    // Case 3: PR edits frontend-src baseline (20 -> 15, lower than 20 but still
    // above single-classifier base 2!) -> edited count exceeds single-classifier base, MUST fail!
    writeText(
      "scripts/line-count-baseline.json",
      JSON.stringify({
        areas: {
          "frontend-src": { production: 15, test: 0 },
          scripts: { production: 10, test: 0 },
        },
        totalProduction: 25,
        totalTest: 0,
      }),
    );
    const editedAboveSingleClassifier = await baselineDiffCheck(dir, base, {});
    assert.ok(
      editedAboveSingleClassifier.errors.some((e) =>
        e.includes("frontend-src production lines grew 2 -> 15"),
      ),
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
