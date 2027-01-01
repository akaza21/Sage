import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { changedFiles } from "./touched-crates.mjs";

import {
  CYCLE_SCAN_TARGETS,
  DEFAULT_SCAN_JOBS,
  MAX_SCAN_JOBS,
  buildWorkspaceBaseline,
  cargoModulesArgsForCrate,
  collectWorkspaceCycles,
  collectWorkspaceCyclesAsync,
  compareCycleBaseline,
  compareWorkspaceCycles,
  discoverWorkspaceLibCrates,
  discoverWorkspaceLibCratesWithPaths,
  findTwoWayModuleCycles,
  parseChangedSince,
  parseScanJobs,
  selectChangedLibCrates,
  unionTargetPairs,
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

test("discoverWorkspaceLibCrates selects lib/rlib workspace members and skips bin-only and non-members", () => {
  const metadata = {
    workspace_members: ["id-sage", "id-core", "id-bin", "id-proc"],
    packages: [
      {
        id: "id-core",
        name: "sage-core",
        targets: [{ name: "sage_core", kind: ["lib"] }],
      },
      {
        id: "id-sage",
        name: "sage",
        targets: [
          { name: "sage_lib", kind: ["rlib"] },
          { name: "sage", kind: ["bin"] },
        ],
      },
      {
        id: "id-bin",
        name: "sage-cli-only",
        targets: [{ name: "sage-cli-only", kind: ["bin"] }],
      },
      {
        id: "id-proc",
        name: "sage-macros",
        targets: [{ name: "sage_macros", kind: ["proc-macro"] }],
      },
      {
        id: "id-ext",
        name: "external-dep",
        targets: [{ name: "external_dep", kind: ["lib"] }],
      },
    ],
  };
  assert.deepEqual(discoverWorkspaceLibCrates(metadata), [
    "sage",
    "sage-core",
    "sage-macros",
  ]);
});

test("buildWorkspaceBaseline sorts crates and pairs and totals counts", () => {
  assert.deepEqual(
    buildWorkspaceBaseline({
      "sage-core": [],
      sage: ["b <-> c", "a <-> b", "a <-> b"],
      "sage-acp-service": ["x <-> y"],
    }),
    {
      total: 3,
      crates: {
        sage: { count: 2, pairs: ["a <-> b", "b <-> c"] },
        "sage-acp-service": { count: 1, pairs: ["x <-> y"] },
        "sage-core": { count: 0, pairs: [] },
      },
    },
  );
});

test("compareWorkspaceCycles catches a new pair in any crate even when another crate resolves one", () => {
  const baseline = buildWorkspaceBaseline({
    sage: ["sage::a <-> sage::b", "sage::c <-> sage::d"],
    "sage-acp-service": ["svc::x <-> svc::y"],
    "sage-core": [],
  });

  // Exact match passes.
  const exact = compareWorkspaceCycles(
    {
      sage: ["sage::a <-> sage::b", "sage::c <-> sage::d"],
      "sage-acp-service": ["svc::x <-> svc::y"],
      "sage-core": [],
    },
    baseline,
  );
  assert.equal(exact.failed, false);
  assert.equal(exact.totalCurrent, 3);
  assert.equal(exact.totalBaseline, 3);
  assert.equal(exact.totalAdded, 0);
  assert.equal(exact.totalResolved, 0);

  // A reduction in one crate reports the resolved pair and fails as a stale
  // baseline until it is tightened with --update; it is not a regression.
  const reduced = compareWorkspaceCycles(
    {
      sage: ["sage::a <-> sage::b"],
      "sage-acp-service": ["svc::x <-> svc::y"],
      "sage-core": [],
    },
    baseline,
  );
  assert.equal(reduced.failed, true);
  assert.equal(reduced.totalCurrent, 2);
  assert.equal(reduced.totalResolved, 1);
  assert.equal(reduced.totalAdded, 0);
  assert.equal(reduced.totalExceeded, false);
  assert.equal(reduced.totalStale, true);
  assert.equal(reduced.crateResults.sage.stale, true);
  assert.equal(reduced.crateResults["sage-acp-service"].stale, false);
  assert.deepEqual(reduced.crateResults.sage.resolved, ["sage::c <-> sage::d"]);
  // Tightening the baseline makes the reduced graph pass again.
  assert.equal(
    compareWorkspaceCycles(
      {
        sage: ["sage::a <-> sage::b"],
        "sage-acp-service": ["svc::x <-> svc::y"],
        "sage-core": [],
      },
      buildWorkspaceBaseline({
        sage: ["sage::a <-> sage::b"],
        "sage-acp-service": ["svc::x <-> svc::y"],
        "sage-core": [],
      }),
    ).failed,
    false,
  );

  // Adding a cycle in sage-core fails even when sage resolved one (total stayed equal).
  const shifted = compareWorkspaceCycles(
    {
      sage: ["sage::a <-> sage::b"],
      "sage-acp-service": ["svc::x <-> svc::y"],
      "sage-core": ["core::m <-> core::n"],
    },
    baseline,
  );
  assert.equal(shifted.failed, true);
  assert.equal(shifted.totalExceeded, false);
  assert.equal(shifted.crateResults["sage-core"].exceeded, true);
  assert.deepEqual(shifted.crateResults["sage-core"].added, [
    "core::m <-> core::n",
  ]);
  assert.deepEqual(shifted.crateResults.sage.resolved, ["sage::c <-> sage::d"]);

  // A brand-new crate not yet in the baseline passes at 0 pairs and fails if > 0.
  const newClean = compareWorkspaceCycles(
    {
      sage: ["sage::a <-> sage::b", "sage::c <-> sage::d"],
      "sage-acp-service": ["svc::x <-> svc::y"],
      "sage-core": [],
      "sage-new": [],
    },
    baseline,
  );
  assert.equal(newClean.failed, false);

  const newCyclic = compareWorkspaceCycles(
    {
      sage: ["sage::a <-> sage::b", "sage::c <-> sage::d"],
      "sage-acp-service": ["svc::x <-> svc::y"],
      "sage-core": [],
      "sage-new": ["new::a <-> new::b"],
    },
    baseline,
  );
  assert.equal(newCyclic.failed, true);
  assert.equal(newCyclic.totalExceeded, true);
  assert.equal(newCyclic.crateResults["sage-new"].exceeded, true);
});

test("the default scan covers both shipped Linux and Windows targets", () => {
  assert.deepEqual([...CYCLE_SCAN_TARGETS].sort(), [
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
  ]);
  const args = cargoModulesArgsForCrate("sage-core", "x86_64-pc-windows-msvc");
  const targetIndex = args.indexOf("--target");
  assert.equal(args[targetIndex + 1], "x86_64-pc-windows-msvc");
  assert.equal(args.filter((arg) => arg === "--target").length, 1);
  assert.throws(() => cargoModulesArgsForCrate("sage-core", ""), /--target/u);
});

test("unionTargetPairs merges per-target pairs once in canonical order", () => {
  assert.deepEqual(
    unionTargetPairs({
      "x86_64-unknown-linux-gnu": ["c <-> d", "a <-> b"],
      "x86_64-pc-windows-msvc": ["a <-> b", "w <-> x"],
    }),
    ["a <-> b", "c <-> d", "w <-> x"],
  );
  assert.deepEqual(unionTargetPairs({}), []);
});

const WINDOWS_MODULES = [
  ["sage_core", "crate"],
  ["sage_core::shared", "pub mod"],
  ["sage_core::unix_only", "mod"],
  ["sage_core::windows_only", "mod"],
  ["sage_core::job", "mod"],
];

function targetGraphs() {
  return {
    "sage-core": {
      "x86_64-unknown-linux-gnu": dot(WINDOWS_MODULES, [
        ["sage_core::shared", "sage_core::unix_only"],
        ["sage_core::unix_only", "sage_core::shared"],
      ]),
      "x86_64-pc-windows-msvc": dot(WINDOWS_MODULES, [
        ["sage_core::shared", "sage_core::windows_only"],
        ["sage_core::windows_only", "sage_core::shared"],
        ["sage_core::job", "sage_core::windows_only"],
      ]),
    },
    "sage-db": {
      "x86_64-unknown-linux-gnu": dot([["sage_db", "crate"]], []),
      "x86_64-pc-windows-msvc": dot([["sage_db", "crate"]], []),
    },
  };
}

test("collectWorkspaceCycles unions Linux-only and Windows-only cycles per crate", () => {
  const graphs = targetGraphs();
  const calls = [];
  const current = collectWorkspaceCycles(
    ["sage-core", "sage-db"],
    (crateName, target) => {
      calls.push(`${crateName}@${target}`);
      return graphs[crateName][target];
    },
  );
  assert.deepEqual(current, {
    "sage-core": [
      "sage_core::shared <-> sage_core::unix_only",
      "sage_core::shared <-> sage_core::windows_only",
    ],
    "sage-db": [],
  });
  assert.deepEqual(calls.sort(), [
    "sage-core@x86_64-pc-windows-msvc",
    "sage-core@x86_64-unknown-linux-gnu",
    "sage-db@x86_64-pc-windows-msvc",
    "sage-db@x86_64-unknown-linux-gnu",
  ]);
});

test("collectWorkspaceCycles fails closed when a target scan fails or no target is set", () => {
  assert.throws(
    () =>
      collectWorkspaceCycles(["sage-core"], (_crate, target) => {
        if (target === "x86_64-pc-windows-msvc") {
          throw new Error("cargo modules failed");
        }
        return dot(WINDOWS_MODULES, []);
      }),
    /cargo modules failed/u,
  );
  assert.throws(
    () => collectWorkspaceCycles(["sage-core"], () => "", []),
    /no scan targets/u,
  );
});

test("a Windows-only regression fails the per-crate baseline even when Linux is unchanged", () => {
  const graphs = targetGraphs();
  const baseline = buildWorkspaceBaseline(
    collectWorkspaceCycles(
      ["sage-core", "sage-db"],
      (crateName, target) => graphs[crateName][target],
    ),
  );
  assert.equal(baseline.crates["sage-core"].count, 2);

  graphs["sage-core"]["x86_64-pc-windows-msvc"] = dot(WINDOWS_MODULES, [
    ["sage_core::shared", "sage_core::windows_only"],
    ["sage_core::windows_only", "sage_core::shared"],
    ["sage_core::job", "sage_core::windows_only"],
    ["sage_core::windows_only", "sage_core::job"],
  ]);
  const regressed = compareWorkspaceCycles(
    collectWorkspaceCycles(
      ["sage-core", "sage-db"],
      (crateName, target) => graphs[crateName][target],
    ),
    baseline,
  );
  assert.equal(regressed.failed, true);
  assert.deepEqual(regressed.crateResults["sage-core"].added, [
    "sage_core::job <-> sage_core::windows_only",
  ]);
  assert.equal(regressed.crateResults["sage-core"].exceeded, true);
  assert.equal(regressed.crateResults["sage-db"].exceeded, false);
});

test("a pair present on both targets counts once, so a single-host scan reads as stale", () => {
  const shared = dot(WINDOWS_MODULES, [
    ["sage_core::shared", "sage_core::job"],
    ["sage_core::job", "sage_core::shared"],
  ]);
  const bothTargets = collectWorkspaceCycles(["sage-core"], () => shared);
  assert.deepEqual(bothTargets["sage-core"], [
    "sage_core::job <-> sage_core::shared",
  ]);

  const graphs = targetGraphs();
  const baseline = buildWorkspaceBaseline(
    collectWorkspaceCycles(
      ["sage-core"],
      (crateName, target) => graphs[crateName][target],
    ),
  );
  const linuxOnly = compareWorkspaceCycles(
    collectWorkspaceCycles(
      ["sage-core"],
      (crateName, target) => graphs[crateName][target],
      ["x86_64-unknown-linux-gnu"],
    ),
    baseline,
  );
  assert.equal(linuxOnly.failed, true);
  assert.deepEqual(linuxOnly.crateResults["sage-core"].resolved, [
    "sage_core::shared <-> sage_core::windows_only",
  ]);
});

test("parseChangedSince reads CLI flags and SAGE_CYCLES_CHANGED_BASE and rejects empty values", () => {
  assert.equal(parseChangedSince([], {}), undefined);
  assert.equal(
    parseChangedSince(["--changed-since", "origin/main"], {}),
    "origin/main",
  );
  assert.equal(
    parseChangedSince(["--changed-since=abc123"], {
      SAGE_CYCLES_CHANGED_BASE: "origin/main",
    }),
    "abc123",
  );
  assert.equal(
    parseChangedSince([], { SAGE_CYCLES_CHANGED_BASE: " origin/main " }),
    "origin/main",
  );
  assert.equal(
    parseChangedSince(["--require-tool"], {
      SAGE_CYCLES_CHANGED_BASE: "origin/main",
    }),
    undefined,
  );
  assert.throws(() => parseChangedSince(["--changed-since"], {}), /git ref/u);
  assert.throws(() => parseChangedSince(["--changed-since="], {}), /git ref/u);
});

test("changedFiles + selectChangedLibCrates handle staged, unstaged, untracked, renamed, and non-ASCII paths", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "sage-cycles-"));
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: repo,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  try {
    git("init", "-b", "main");
    git("config", "user.email", "test@example.com");
    git("config", "user.name", "Test");
    for (const dir of ["crates/a/src", "crates/b/src"]) {
      mkdirSync(path.join(repo, dir), { recursive: true });
    }
    writeFileSync(path.join(repo, "crates/a/src/lib.rs"), "pub fn a() {}\n");
    writeFileSync(path.join(repo, "crates/a/src/moved.rs"), "pub fn m() {}\n");
    writeFileSync(path.join(repo, "crates/b/src/lib.rs"), "pub fn b() {}\n");
    git("add", ".");
    git("commit", "-m", "init");

    const entries = [
      { name: "a", dir: "crates/a" },
      { name: "b", dir: "crates/b" },
    ];
    const check = () => selectChangedLibCrates(changedFiles(repo, "main"), entries);

    writeFileSync(path.join(repo, "crates/a/src/lib.rs"), "pub fn a() { let _ = 1; }\n");
    assert.deepEqual(check().crates, ["a"], "unstaged edit in a");

    git("checkout", "--", "crates/a/src/lib.rs");
    writeFileSync(path.join(repo, "crates/b/src/lib.rs"), "pub fn b() { let _ = 1; }\n");
    git("add", "crates/b/src/lib.rs");
    assert.deepEqual(check().crates, ["b"], "staged edit in b");

    git("reset", "--hard", "main");
    writeFileSync(path.join(repo, "crates/a/src/untracked.rs"), "pub fn u() {}\n");
    assert.deepEqual(check().crates, ["a"], "untracked file in a");
    rmSync(path.join(repo, "crates/a/src/untracked.rs"));

    git("mv", "crates/a/src/moved.rs", "crates/b/src/moved.rs");
    assert.deepEqual(check().crates, ["a", "b"], "rename from a to b selects both crates");
    git("reset", "--hard", "main");

    writeFileSync(path.join(repo, "crates/a/src/café.rs"), "pub fn c() {}\n");
    assert.deepEqual(check().crates, ["a"], "non-ASCII filename in a");
    rmSync(path.join(repo, "crates/a/src/café.rs"));

    writeFileSync(path.join(repo, "rust-toolchain.toml"), "[toolchain]\n");
    assert.equal(check().mode, "full", "uncommitted rust-toolchain.toml triggers full scan");
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("selectChangedLibCrates selects only changed lib crates and fails closed on manifests or tooling", () => {
  const entries = discoverWorkspaceLibCratesWithPaths(
    {
      workspace_members: ["id-gpui", "id-core", "id-bin"],
      packages: [
        {
          id: "id-gpui",
          name: "sage-gpui",
          manifest_path: "/repo/apps/sage-gpui/Cargo.toml",
          targets: [{ name: "sage_gpui", kind: ["lib"] }],
        },
        {
          id: "id-core",
          name: "sage-core",
          manifest_path: "/repo/crates/sage-core/Cargo.toml",
          targets: [{ name: "sage_core", kind: ["lib"] }],
        },
        {
          id: "id-bin",
          name: "sage-cli",
          manifest_path: "/repo/apps/sage-cli/Cargo.toml",
          targets: [{ name: "sage-cli", kind: ["bin"] }],
        },
      ],
    },
    "/repo",
  );

  assert.deepEqual(
    selectChangedLibCrates(
      [
        "docs/dev.md",
        "apps/sage-gpui/tests/contracts/main.rs",
        "crates/sage-core/tests/foo.rs",
      ],
      entries,
    ),
    { mode: "changed", reason: null, crates: [] },
  );

  assert.deepEqual(
    selectChangedLibCrates(
      ["apps\\sage-gpui\\src\\lib.rs", "apps/sage-gpui/build.rs"],
      entries,
    ),
    { mode: "changed", reason: null, crates: ["sage-gpui"] },
  );

  for (const trigger of [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "apps/sage-gpui/Cargo.toml",
    "scripts/rust-module-cycles.mjs",
    "scripts/rust-module-cycles-baseline.json",
  ]) {
    const selection = selectChangedLibCrates(
      ["crates/sage-core/src/lib.rs", trigger],
      entries,
    );
    assert.equal(selection.mode, "full", trigger);
    assert.deepEqual(selection.crates, ["sage-core", "sage-gpui"], trigger);
  }
});

test("compareWorkspaceCycles with partial mode checks only scanned crates against baseline", () => {
  const baseline = buildWorkspaceBaseline({
    "sage-gpui": ["gpui::a <-> gpui::b"],
    "sage-core": ["core::x <-> core::y"],
  });

  const ok = compareWorkspaceCycles(
    { "sage-gpui": ["gpui::a <-> gpui::b"] },
    baseline,
    { partial: true },
  );
  assert.equal(ok.failed, false);
  assert.equal(ok.totalCurrent, 1);
  assert.equal(ok.totalBaseline, 1);

  const regressed = compareWorkspaceCycles(
    { "sage-gpui": ["gpui::a <-> gpui::b", "gpui::c <-> gpui::d"] },
    baseline,
    { partial: true },
  );
  assert.equal(regressed.failed, true);
  assert.deepEqual(regressed.crateResults["sage-gpui"].added, [
    "gpui::c <-> gpui::d",
  ]);

  const stale = compareWorkspaceCycles({ "sage-gpui": [] }, baseline, {
    partial: true,
  });
  assert.equal(stale.failed, true);
  assert.equal(stale.crateResults["sage-gpui"].stale, true);
});

test("parseScanJobs reads CLI flags and SAGE_CYCLES_JOBS and rejects out-of-range values", () => {
  assert.equal(parseScanJobs([], {}), DEFAULT_SCAN_JOBS);
  assert.equal(parseScanJobs(["--jobs", "2"], {}), 2);
  assert.equal(
    parseScanJobs(["--jobs=4"], { SAGE_CYCLES_JOBS: "1" }),
    4,
  );
  assert.equal(parseScanJobs([], { SAGE_CYCLES_JOBS: " 2 " }), 2);
  for (const bad of [
    ["--jobs"],
    ["--jobs="],
    ["--jobs", "0"],
    ["--jobs", "-1"],
    ["--jobs", "abc"],
    ["--jobs", String(MAX_SCAN_JOBS + 1)],
  ]) {
    assert.throws(() => parseScanJobs(bad, {}), /--jobs must be an integer/u, bad.join(" "));
  }
});

test("collectWorkspaceCyclesAsync bounds concurrency, matches serial output deterministically, and fails closed", async () => {
  const graphs = targetGraphs();
  const serial = collectWorkspaceCycles(
    ["sage-db", "sage-core"],
    (crateName, target) => graphs[crateName][target],
  );
  const delays = {
    "sage-core@x86_64-unknown-linux-gnu": 30,
    "sage-db@x86_64-unknown-linux-gnu": 5,
    "sage-core@x86_64-pc-windows-msvc": 20,
    "sage-db@x86_64-pc-windows-msvc": 1,
  };
  let inFlight = 0;
  let maxInFlight = 0;
  const parallel = await collectWorkspaceCyclesAsync(
    ["sage-db", "sage-core"],
    async (crateName, target) => {
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      await new Promise((r) => setTimeout(r, delays[`${crateName}@${target}`]));
      inFlight -= 1;
      return graphs[crateName][target];
    },
    { jobs: 2 },
  );
  assert.equal(maxInFlight, 2);
  assert.deepEqual(Object.keys(parallel), ["sage-core", "sage-db"]);
  assert.deepEqual(buildWorkspaceBaseline(parallel), buildWorkspaceBaseline(serial));

  let aborted = false;
  await assert.rejects(
    () =>
      collectWorkspaceCyclesAsync(
        ["sage-core", "sage-db"],
        async (crateName, target, { signal }) => {
          if (crateName === "sage-core" && target === "x86_64-unknown-linux-gnu") {
            throw new Error("worker boom");
          }
          await new Promise((resolve) => {
            signal.addEventListener(
              "abort",
              () => {
                aborted = true;
                resolve();
              },
              { once: true },
            );
            setTimeout(resolve, 100);
          });
          return graphs[crateName][target];
        },
        { jobs: 2 },
      ),
    /worker boom/u,
  );
  assert.equal(aborted, true);
  await assert.rejects(
    () => collectWorkspaceCyclesAsync(["sage-core"], async () => "", { targets: [] }),
    /no scan targets/u,
  );
});
