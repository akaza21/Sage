import assert from "node:assert/strict";
import test from "node:test";

import {
  compareCycleBaseline,
  findTwoWayModuleCycles,
} from "./rust-module-cycles.mjs";

function dot(nodes, edges) {
  const nodeLines = nodes.map(
    ([id, label]) =>
      `    "${id}" [label="${label}|${id}", fillcolor="#81c169"]; // "mod" node`,
  );
  const edgeLines = edges.map(
    ([from, to, kind = "uses"]) =>
      `    "${from}" -> "${to}" [label="${kind}", color="#7f7f7f", style="dashed"] [constraint=false]; // "${kind}" edge`,
  );
  return [
    "digraph {",
    '    graph [label="sage_lib", layout=neato];',
    ...nodeLines,
    ...edgeLines,
    "}",
  ].join("\n");
}

const MODULES = [
  ["sage_lib", "crate"],
  ["sage_lib::acp", "pub mod"],
  ["sage_lib::acp::service", "pub(crate) mod"],
  ["sage_lib::acp::registry", "pub(crate) mod"],
  ["sage_lib::chat", "pub mod"],
  ["sage_lib::chat::queue", "mod"],
  ["sage_lib::storage", "pub mod"],
];

test("reports sibling and cross-module two-way pairs once in canonical order", () => {
  const source = dot(MODULES, [
    ["sage_lib::acp::service", "sage_lib::acp::registry"],
    ["sage_lib::acp::registry", "sage_lib::acp::service"],
    ["sage_lib::storage", "sage_lib::chat::queue"],
    ["sage_lib::chat::queue", "sage_lib::storage"],
    ["sage_lib::chat::queue", "sage_lib::storage"],
  ]);
  assert.deepEqual(findTwoWayModuleCycles(source), [
    "sage_lib::acp::registry <-> sage_lib::acp::service",
    "sage_lib::chat::queue <-> sage_lib::storage",
  ]);
});

test("ignores one-way edges, self-loops, and owns edges", () => {
  const source = dot(MODULES, [
    ["sage_lib", "sage_lib::acp", "owns"],
    ["sage_lib::acp", "sage_lib::acp::service", "owns"],
    ["sage_lib::acp::service", "sage_lib::storage"],
    ["sage_lib::chat", "sage_lib::chat"],
    ["sage_lib::chat::queue", "sage_lib::acp::service"],
  ]);
  assert.deepEqual(findTwoWayModuleCycles(source), []);
});

test("ignores ancestor/descendant pairs even when they use each other", () => {
  const source = dot(MODULES, [
    ["sage_lib::acp", "sage_lib::acp::service"],
    ["sage_lib::acp::service", "sage_lib::acp"],
    ["sage_lib", "sage_lib::storage"],
    ["sage_lib::storage", "sage_lib"],
  ]);
  assert.deepEqual(findTwoWayModuleCycles(source), []);
});

test("does not mistake name-prefix siblings for parent-child modules", () => {
  const source = dot(
    [
      ["sage_lib::chat", "pub mod"],
      ["sage_lib::chat_queue", "pub mod"],
    ],
    [
      ["sage_lib::chat", "sage_lib::chat_queue"],
      ["sage_lib::chat_queue", "sage_lib::chat"],
    ],
  );
  assert.deepEqual(findTwoWayModuleCycles(source), [
    "sage_lib::chat <-> sage_lib::chat_queue",
  ]);
});

test("collapses item leaves to their owning declared module", () => {
  const source = dot(MODULES, [
    ["sage_lib::acp::service", "sage_lib::storage::MAX_ROWS"],
    ["sage_lib::storage::open_db", "sage_lib::acp::service::Handle"],
    ["sage_lib::chat::queue::LIMIT", "sage_lib::chat::queue"],
  ]);
  assert.deepEqual(findTwoWayModuleCycles(source), [
    "sage_lib::acp::service <-> sage_lib::storage",
  ]);
});

test("compareCycleBaseline flags regressions and reports reductions", () => {
  const baseline = ["a <-> b", "c <-> d"];
  assert.deepEqual(compareCycleBaseline(["a <-> b", "c <-> d"], baseline), {
    added: [],
    resolved: [],
  });
  assert.deepEqual(compareCycleBaseline(["a <-> b"], baseline), {
    added: [],
    resolved: ["c <-> d"],
  });
  assert.deepEqual(
    compareCycleBaseline(["a <-> b", "c <-> d", "e <-> f"], baseline),
    { added: ["e <-> f"], resolved: [] },
  );
  assert.deepEqual(compareCycleBaseline(["a <-> b", "x <-> y"], baseline), {
    added: ["x <-> y"],
    resolved: ["c <-> d"],
  });
});
