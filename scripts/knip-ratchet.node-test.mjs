import assert from "node:assert/strict";
import test from "node:test";

import {
  KNIP_PASSES,
  compareKnipBaseline,
  extractKnipKeys,
  knipPassErrors,
} from "./knip-ratchet.mjs";

test("extractKnipKeys normalizes unused files (top-level and knip v6 per-issue), exports, and types", () => {
  const keys = extractKnipKeys({
    files: ["src\\dead\\legacy.ts"],
    issues: [
      {
        file: "src\\workbench\\agentRailNavigation.ts",
        files: [{ name: "src\\workbench\\agentRailNavigation.ts" }],
        exports: [],
        types: [],
      },
      {
        file: "src\\features\\a.ts",
        files: [],
        exports: [{ name: "unusedFn" }],
        types: [{ name: "UnusedType" }],
      },
    ],
  });
  assert.deepEqual(keys, [
    "export:src/features/a.ts:unusedFn",
    "file:src/dead/legacy.ts",
    "file:src/workbench/agentRailNavigation.ts",
    "type:src/features/a.ts:UnusedType",
  ]);
});

test("compareKnipBaseline reports newly introduced and resolved items", () => {
  const baseline = ["file:src/a.ts", "export:src/b.ts:old"];
  assert.deepEqual(compareKnipBaseline(["file:src/a.ts"], baseline), {
    added: [],
    resolved: ["export:src/b.ts:old"],
  });
  assert.deepEqual(
    compareKnipBaseline(["file:src/a.ts", "file:src/new.ts"], baseline),
    {
      added: ["file:src/new.ts"],
      resolved: ["export:src/b.ts:old"],
    },
  );
});

test("knipPassErrors fails new items and stale baseline entries in either pass", () => {
  const [full, production] = KNIP_PASSES;
  const baseline = ["file:src/a.ts", "export:src/b.ts:old"];
  assert.deepEqual(knipPassErrors(full, [...baseline].reverse(), baseline), []);

  const stale = knipPassErrors(production, ["file:src/a.ts"], baseline);
  assert.equal(stale.length, 1);
  assert.deepEqual(stale, [
    [
      "production pass: 1 stale scripts/knip-prod-baseline.json entry no longer reported; tighten with: node scripts/knip-ratchet.mjs --update",
      "  - export:src/b.ts:old",
    ].join("\n"),
  ]);

  const both = knipPassErrors(
    full,
    ["file:src/a.ts", "file:src/new.ts"],
    baseline,
  );
  assert.deepEqual(both, [
    [
      "full pass: 1 new unused file/export issue(s) not in scripts/knip-baseline.json:",
      "  + file:src/new.ts",
    ].join("\n"),
    [
      "full pass: 1 stale scripts/knip-baseline.json entry no longer reported; tighten with: node scripts/knip-ratchet.mjs --update",
      "  - export:src/b.ts:old",
    ].join("\n"),
  ]);
});

test("the production pass excludes tests from its entries and project", async () => {
  const { readFile } = await import("node:fs/promises");
  const [full, production] = await Promise.all(
    KNIP_PASSES.map(async (pass) =>
      JSON.parse(await readFile(pass.config, "utf8")),
    ),
  );
  assert.ok(full.entry.includes("src/**/*.test.{ts,tsx}"));
  assert.deepEqual(production.entry, [
    "src/main.tsx",
    "src/devBridge/bridgeEntry.ts",
  ]);
  assert.ok(production.project.includes("!src/**/*.test.{ts,tsx}"));
  // Test-runner, Node.js, and GitHub Actions plugins would add test files back as entries.
  for (const plugin of [
    "vite",
    "vitest",
    "playwright",
    "node",
    "github-actions",
  ]) {
    assert.equal(production[plugin], false, plugin);
  }
});
