import assert from "node:assert/strict";
import test from "node:test";

import { compareKnipBaseline, extractKnipKeys } from "./knip-ratchet.mjs";

test("extractKnipKeys normalizes unused files, exports, and types", () => {
  const keys = extractKnipKeys({
    files: ["src\\dead\\orphan.ts"],
    issues: [
      {
        file: "src\\features\\a.ts",
        exports: [{ name: "unusedFn" }],
        types: [{ name: "UnusedType" }],
      },
    ],
  });
  assert.deepEqual(keys, [
    "export:src/features/a.ts:unusedFn",
    "file:src/dead/orphan.ts",
    "type:src/features/a.ts:UnusedType",
  ]);
});

test("compareKnipBaseline flags newly introduced items and allows reductions", () => {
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
