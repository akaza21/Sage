import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import {
  KNOWN_VIOLATIONS_FILE,
  compareKnownViolations,
  describeViolation,
  isSameViolation,
} from "./depcruise-ratchet.mjs";

function cycle(from, to, members, severity = "error") {
  return {
    type: "cycle",
    from,
    to,
    rule: { severity, name: "no-circular" },
    cycle: members.map((name) => ({ name, dependencyTypes: ["local"] })),
  };
}

function edge(from, to, name = "no-feature-to-app", severity = "error") {
  return { type: "dependency", from, to, rule: { severity, name } };
}

test("isSameViolation matches cycles as module sets and edges by endpoints", () => {
  const known = cycle("src/a.ts", "src/b.ts", ["src/b.ts", "src/a.ts"]);
  // The same cycle reported from its other member still matches.
  assert.equal(
    isSameViolation(
      known,
      cycle("src/b.ts", "src/a.ts", ["src/a.ts", "src/b.ts"]),
    ),
    true,
  );
  assert.equal(
    isSameViolation(
      known,
      cycle("src/a.ts", "src/b.ts", ["src/b.ts", "src/a.ts", "src/c.ts"]),
    ),
    false,
  );
  assert.equal(
    isSameViolation(edge("src/a.ts", "src/b.ts"), edge("src/a.ts", "src/b.ts")),
    true,
  );
  assert.equal(
    isSameViolation(edge("src/a.ts", "src/b.ts"), edge("src/a.ts", "src/c.ts")),
    false,
  );
  assert.equal(
    isSameViolation(
      edge("src/a.ts", "src/b.ts"),
      edge("src/a.ts", "src/b.ts", "other-rule"),
    ),
    false,
  );
});

test("compareKnownViolations fails both new errors and stale known entries", () => {
  const ab = cycle("src/a.ts", "src/b.ts", ["src/b.ts", "src/a.ts"]);
  const cd = cycle("src/c.ts", "src/d.ts", ["src/d.ts", "src/c.ts"]);
  const known = [ab, cd];

  assert.deepEqual(compareKnownViolations([ab, cd], known), {
    added: [],
    stale: [],
  });

  // Resolving a known cycle leaves a stale entry to tighten.
  assert.deepEqual(compareKnownViolations([ab], known), {
    added: [],
    stale: [cd],
  });

  // A new error fails even when another known cycle was resolved.
  const fresh = edge("src/features/x.ts", "src/app/y.ts");
  assert.deepEqual(compareKnownViolations([ab, fresh], known), {
    added: [fresh],
    stale: [cd],
  });

  // Warnings are reported by depcruise itself but never gate the ratchet.
  const warning = edge("src/x.ts", "src/y.ts", "no-orphans", "warn");
  assert.deepEqual(compareKnownViolations([ab, cd, warning], known), {
    added: [],
    stale: [],
  });
});

test("describeViolation names the rule, endpoints, and cycle path", () => {
  assert.equal(
    describeViolation(cycle("src/a.ts", "src/b.ts", ["src/b.ts", "src/a.ts"])),
    "no-circular: src/a.ts -> src/b.ts [src/b.ts -> src/a.ts]",
  );
  assert.equal(
    describeViolation(edge("src/a.ts", "src/b.ts")),
    "no-feature-to-app: src/a.ts -> src/b.ts",
  );
});

test("the committed known-violations file is a list of error violations", () => {
  const known = JSON.parse(readFileSync(KNOWN_VIOLATIONS_FILE, "utf8"));
  assert.ok(Array.isArray(known));
  for (const violation of known) {
    assert.equal(
      violation.rule?.severity,
      "error",
      describeViolation(violation),
    );
    assert.equal(typeof violation.from, "string");
    assert.equal(typeof violation.to, "string");
  }
});
