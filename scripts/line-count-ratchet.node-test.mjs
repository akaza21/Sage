import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  classifyFile,
  compareBase,
  evaluateBaseDelta,
  evaluateRatchet,
  formatDeltaReport,
  measureAreas,
  measureAreasAtRef,
  splitRustInlineTests,
  tightenBaseline,
} from "./line-count-ratchet.mjs";

test("classifyFile separates production, test, and excluded files without dropping nested output dirs", () => {
  assert.deepEqual(classifyFile("src-tauri/src/lib.rs"), {
    area: "rust-app",
    kind: "production",
  });
  assert.deepEqual(classifyFile("src-tauri/src/foo_tests.rs"), {
    area: "rust-app",
    kind: "test",
  });
  assert.deepEqual(classifyFile("crates/sage-git/src/lib.rs"), {
    area: "rust-crates",
    kind: "production",
  });
  assert.deepEqual(classifyFile("src/features/terminal/output/format.ts"), {
    area: "frontend-src",
    kind: "production",
  });
  assert.deepEqual(classifyFile("src/features/chat/Chat.test.tsx"), {
    area: "frontend-src",
    kind: "test",
  });
  assert.deepEqual(classifyFile("src/styles/app.css"), {
    area: "frontend-css",
    kind: "production",
  });
  assert.deepEqual(classifyFile("tests/ui/smoke.spec.ts"), {
    area: "playwright",
    kind: "test",
  });
  assert.equal(classifyFile("output/generated.ts"), null);
  assert.equal(classifyFile("tests/ui/fixtures/mock.ts"), null);
  assert.equal(classifyFile("src-tauri/testdata/acp/sample.rs"), null);
  assert.equal(classifyFile("package-lock.json"), null);
  assert.equal(classifyFile("Cargo.lock"), null);
});

test("splitRustInlineTests preserves production code after cfg(test) modules and handles intermediate attributes", () => {
  const source = [
    "pub fn add(a: i32, b: i32) -> i32 { a + b }",
    "#[cfg(test)]",
    '#[allow(dead_code, reason = "test helper")]',
    "mod unit_tests {",
    '    fn works() { let s = "}"; }',
    "}",
    "pub fn after_tests() -> i32 { 42 }",
  ].join("\n");
  const { production, test: testPart } = splitRustInlineTests(source);
  assert.equal(production.includes("pub fn add"), true);
  assert.equal(production.includes("pub fn after_tests"), true);
  assert.equal(production.includes("fn works"), false);
  assert.equal(testPart.includes("fn works"), true);
  assert.equal(testPart.includes("after_tests"), false);
});

test("evaluateRatchet rejects growth over budget and requires tightening stale baselines after large deletions", () => {
  const baseline = {
    areas: { "rust-app": { production: 1000, test: 500 } },
    totalProduction: 1000,
    totalTest: 500,
  };
  const within = {
    areas: { "rust-app": { production: 1200, test: 900 } },
    totalProduction: 1200,
    totalTest: 900,
  };
  const over = {
    areas: { "rust-app": { production: 1201, test: 500 } },
    totalProduction: 1201,
    totalTest: 500,
  };
  const stale = {
    areas: { "rust-app": { production: 799, test: 500 } },
    totalProduction: 799,
    totalTest: 500,
  };
  assert.deepEqual(evaluateRatchet(within, baseline).errors, []);
  assert.equal(evaluateRatchet(over, baseline).errors.length, 1);
  assert.deepEqual(
    evaluateRatchet(over, baseline, { allowIncrease: true }).errors,
    [],
  );
  assert.equal(evaluateRatchet(stale, baseline).errors.length, 1);
});

test("measureAreas counts files in a workspace tree and formats delta report", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-loc-ratchet-"));
  try {
    mkdirSync(path.join(dir, "src/features"), { recursive: true });
    mkdirSync(path.join(dir, "src-tauri/src"), { recursive: true });
    mkdirSync(path.join(dir, "tests/ui/fixtures"), { recursive: true });
    writeFileSync(
      path.join(dir, "src/features/a.ts"),
      "export const a = 1;\nexport const b = 2;\n",
    );
    writeFileSync(
      path.join(dir, "src/features/a.test.ts"),
      "test('a', () => {});\n",
    );
    writeFileSync(
      path.join(dir, "src-tauri/src/lib.rs"),
      "pub fn x() {}\n#[cfg(test)]\nmod tests {\n  fn t() {}\n}\n",
    );
    writeFileSync(
      path.join(dir, "tests/ui/fixtures/ignored.ts"),
      "export const ignored = 1;\n",
    );
    const measured = await measureAreas(dir);
    assert.equal(measured.areas["frontend-src"].production, 2);
    assert.equal(measured.areas["frontend-src"].test, 1);
    assert.equal(measured.areas["rust-app"].production, 1);
    assert.equal(measured.areas["rust-app"].test, 4);
    assert.equal(measured.areas.playwright.test, 0);
    const report = formatDeltaReport(measured, measured);
    assert.match(report, /TOTAL/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("evaluateRatchet caps growth per area even when the total stays within budget", () => {
  const baseline = {
    areas: {
      "rust-app": { production: 1000, test: 0 },
      scripts: { production: 1000, test: 0 },
    },
    totalProduction: 2000,
    totalTest: 0,
  };
  const shifted = {
    areas: {
      "rust-app": { production: 1201, test: 0 },
      scripts: { production: 799, test: 0 },
    },
    totalProduction: 2000,
    totalTest: 0,
  };
  const errors = evaluateRatchet(shifted, baseline).errors;
  assert.equal(errors.length, 2);
  assert.match(errors[0], /^rust-app production lines grew by \+201 /u);
  assert.match(errors[1], /^scripts production lines shrank by -201 /u);
  // The opt-in admits growth but never a stale (shrunken) area baseline.
  const allowed = evaluateRatchet(shifted, baseline, { allowIncrease: true });
  assert.equal(allowed.errors.length, 1);
  assert.match(allowed.errors[0], /^scripts production lines shrank/u);
  // Moving Rust lines between rust-app and rust-crates without net Rust growth stays within budget.
  assert.deepEqual(
    evaluateRatchet(
      {
        areas: {
          "rust-app": { production: 500, test: 0 },
          "rust-crates": { production: 2500, test: 0 },
        },
        totalProduction: 3000,
        totalTest: 0,
      },
      {
        areas: {
          "rust-app": { production: 1000, test: 0 },
          "rust-crates": { production: 2000, test: 0 },
        },
        totalProduction: 3000,
        totalTest: 0,
      },
    ).errors,
    [],
  );
  // Exactly -200 stays within the tolerance.
  assert.deepEqual(
    evaluateRatchet(
      {
        areas: {
          "rust-app": { production: 1000, test: 0 },
          scripts: { production: 800, test: 0 },
        },
        totalProduction: 1800,
        totalTest: 0,
      },
      baseline,
    ).errors,
    [],
  );
  const spread = {
    areas: {
      "rust-app": { production: 1150, test: 0 },
      scripts: { production: 1150, test: 0 },
    },
    totalProduction: 2300,
    totalTest: 0,
  };
  const spreadErrors = evaluateRatchet(spread, baseline).errors;
  assert.equal(spreadErrors.length, 1);
  assert.match(spreadErrors[0], /^Total production lines grew by \+300/u);
});

test("splitRustInlineTests moves individually cfg(test)-gated items to test lines", () => {
  const source = [
    "pub fn production() {}",
    "#[cfg(test)]",
    "use std::fmt;",
    "#[cfg(test)]",
    "pub(crate) fn only_for_tests() -> [u8; 2] {",
    "    [1, 2]",
    "}",
    '#[cfg(all(test, feature = "fixture"))]',
    "static TABLE: Table = Table { rows: &[] };",
    '#[cfg(any(test, feature = "test-support"))]',
    "pub fn shared_with_feature() {}",
    "pub struct After;",
  ].join("\n");
  const { production, test: testPart } = splitRustInlineTests(source);
  assert.match(production, /pub fn production/u);
  assert.match(production, /pub struct After;/u);
  assert.doesNotMatch(
    production,
    /only_for_tests|TABLE|use std::fmt|shared_with_feature/u,
  );
  assert.match(testPart, /only_for_tests/u);
  assert.match(testPart, /shared_with_feature/u);
  assert.match(testPart, /static TABLE: Table = Table \{ rows: &\[\] \};/u);
});

test("classifyFile counts Rust fixture, test-support, and wire replay trees as test", () => {
  for (const file of [
    "crates/sage-acp-service/src/fixture/host/store_bounds.rs",
    "crates/sage-acp-service/src/test_support/runtime.rs",
    "crates/sage-binding-pi/src/test_support.rs",
    "crates/sage-acp-service/src/wire_replay/cases.rs",
    "crates/sage-acp-service/src/wire_contract_cases.rs",
    "crates/sage-acp-store/src/store_fixtures.rs",
    "crates/sage-test-support/src/lib.rs",
  ]) {
    assert.deepEqual(
      classifyFile(file),
      { area: "rust-crates", kind: "test" },
      file,
    );
  }
  assert.deepEqual(classifyFile("crates/sage-acp-service/src/fixtureless.rs"), {
    area: "rust-crates",
    kind: "production",
  });
});

test("measureAreas skips generated files and counts cfg(test)-declared Rust modules as test", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-loc-ratchet-"));
  try {
    const crate = path.join(dir, "crates/sage-demo/src");
    mkdirSync(path.join(crate, "store"), { recursive: true });
    mkdirSync(path.join(dir, "src"), { recursive: true });
    writeFileSync(
      path.join(crate, "lib.rs"),
      ["pub mod store;", "#[cfg(test)]", "mod fake;", "pub fn run() {}"].join(
        "\n",
      ),
    );
    writeFileSync(
      path.join(crate, "store.rs"),
      [
        "pub fn open() {}",
        "#[cfg(test)]",
        '#[path = "store/cases.rs"]',
        "mod cases;",
      ].join("\n"),
    );
    // Declared below a cfg(test) module: test-only too.
    writeFileSync(
      path.join(crate, "fake.rs"),
      "mod nested;\npub struct FakeStore;\n",
    );
    mkdirSync(path.join(crate, "fake"), { recursive: true });
    writeFileSync(path.join(crate, "fake/nested.rs"), "pub fn helper() {}\n");
    writeFileSync(
      path.join(crate, "store/cases.rs"),
      "pub fn case_one() {}\npub fn case_two() {}\n",
    );
    // Every item is cfg(test): no production code remains.
    writeFileSync(
      path.join(crate, "gated.rs"),
      "#[cfg(test)]\nuse super::run;\n\n#[cfg(test)]\npub fn only() { run(); }\n",
    );
    writeFileSync(
      path.join(crate, "wire.rs"),
      "// @generated by scripts/harness-wire/codegen.mjs\npub const A: u8 = 1;\npub const B: u8 = 2;\n",
    );
    writeFileSync(
      path.join(dir, "src/table.ts"),
      "// @generated by a codegen script\nexport const a = 1;\n",
    );
    const measured = await measureAreas(dir);
    // lib.rs: `pub mod store;` + `pub fn run() {}`; store.rs: `pub fn open() {}`.
    assert.equal(measured.areas["rust-crates"].production, 3);
    // lib.rs 2 + store.rs 3 + fake.rs 2 + nested 1 + cases 2 + gated 4.
    assert.equal(measured.areas["rust-crates"].test, 14);
    assert.equal(measured.areas["frontend-src"].production, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("tightenBaseline monotonically lowers shrunken areas without ever raising baselines", () => {
  const baseline = {
    areas: {
      "rust-app": { production: 1000, test: 100 },
      "rust-crates": { production: 2000, test: 200 },
      "frontend-src": { production: 3000, test: 300 },
    },
    totalProduction: 6000,
    totalTest: 600,
  };
  const current = {
    areas: {
      "rust-app": { production: 880, test: 110 },
      "rust-crates": { production: 1880, test: 210 },
      "frontend-src": { production: 3050, test: 350 },
    },
    totalProduction: 5810,
    totalTest: 670,
  };
  // Combined Rust shrank by -240 (exceeding maxGrowth) even though neither
  // individual Rust area shrank by > 200.
  assert.equal(evaluateRatchet(current, baseline).errors.length, 1);
  const tightened = tightenBaseline(current, baseline);
  assert.equal(tightened.areas["rust-app"].production, 880);
  assert.equal(tightened.areas["rust-crates"].production, 1880);
  assert.equal(tightened.areas["frontend-src"].production, 3000);
  assert.equal(tightened.totalProduction, 5760);
  assert.equal(tightened.totalTest, 670);
  assert.deepEqual(evaluateRatchet(current, tightened).errors, []);
  // Moving lines between rust-app and rust-crates without net Rust shrink keeps both Rust baselines intact.
  const rustShift = tightenBaseline(
    {
      areas: {
        "rust-app": { production: 1120, test: 100 },
        "rust-crates": { production: 1980, test: 200 },
        "frontend-src": { production: 2500, test: 300 },
      },
      totalProduction: 5600,
      totalTest: 600,
    },
    baseline,
  );
  assert.equal(rustShift.areas["rust-app"].production, 1000);
  assert.equal(rustShift.areas["rust-crates"].production, 2000);
  assert.equal(rustShift.areas["frontend-src"].production, 2500);
});

test("splitRustInlineTests classifies test-support and fixture cfg gates as test", () => {
  const source = [
    "pub fn production() {}",
    '#[cfg(any(test, feature = "test-support"))]',
    "pub mod characterization {",
    "    pub fn helper() {}",
    "}",
    '#[cfg(feature = "fixture")]',
    "pub fn fixture_only() {}",
    '#[cfg(any(test, feature = "fixture"))]',
    "pub struct FixtureOrTest;",
    "#[derive(Debug)]",
    '#[cfg(all(windows, feature = "fixture", debug_assertions))]',
    "pub struct WindowsFixture;",
    '#[cfg(all(any(test, feature = "test-support"), windows))]',
    "impl Drop for Lane { fn drop(&mut self) {} }",
    '#[cfg(not(any(test, feature = "test-support")))]',
    "pub fn release_path() {}",
    '#[cfg(any(target_os = "linux", test))]',
    "pub fn linux_or_test() {}",
    '#[cfg(any(debug_assertions, feature = "fixture"))]',
    "pub fn debug_or_fixture() {}",
    "#[cfg_attr(test, derive(Clone))]",
    "pub struct Attr;",
    '#[cfg(feature = "e2e")]',
    "pub fn e2e_only() {}",
  ].join("\n");
  const { production, test: testPart } = splitRustInlineTests(source);
  for (const kept of [
    "pub fn production",
    "release_path",
    "linux_or_test",
    "debug_or_fixture",
    "pub struct Attr",
    "e2e_only",
  ]) {
    assert.ok(production.includes(kept), kept);
  }
  for (const moved of [
    "characterization",
    "fixture_only",
    "FixtureOrTest",
    "WindowsFixture",
    "impl Drop for Lane",
  ]) {
    assert.ok(!production.includes(moved), moved);
    assert.ok(testPart.includes(moved), moved);
  }
});

test("measureAreas counts modules declared behind test-support or fixture cfgs as test", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-loc-ratchet-gated-"));
  try {
    const crate = path.join(dir, "crates/sage-demo/src");
    mkdirSync(path.join(crate, "devtools"), { recursive: true });
    writeFileSync(
      path.join(crate, "lib.rs"),
      [
        "pub mod devtools;",
        '#[cfg(any(test, feature = "test-support"))]',
        "pub mod characterization;",
        '#[cfg(feature = "fixture")]',
        "pub mod native_cases;",
        "pub fn run() {}",
      ].join("\n"),
    );
    writeFileSync(
      path.join(crate, "devtools.rs"),
      [
        "pub fn open() {}",
        '#[cfg(any(test, feature = "test-support"))]',
        "mod cdp_lane;",
      ].join("\n"),
    );
    writeFileSync(
      path.join(crate, "devtools/cdp_lane.rs"),
      "pub fn lane_one() {}\npub fn lane_two() {}\n",
    );
    writeFileSync(
      path.join(crate, "characterization.rs"),
      "mod nested;\npub fn characterize() {}\n",
    );
    mkdirSync(path.join(crate, "characterization"), { recursive: true });
    writeFileSync(
      path.join(crate, "characterization/nested.rs"),
      "pub fn deep() {}\n",
    );
    writeFileSync(
      path.join(crate, "native_cases.rs"),
      "pub const CASES: usize = 3;\n",
    );
    writeFileSync(
      path.join(crate, "inner_gated.rs"),
      '#![cfg(any(test, feature = "fixture"))]\npub fn gated() {}\n',
    );
    const measured = await measureAreas(dir);
    // lib.rs: `pub mod devtools;` + `pub fn run() {}`; devtools.rs: `pub fn open() {}`.
    assert.equal(measured.areas["rust-crates"].production, 3);
    // lib.rs 4 + devtools.rs 2 + cdp_lane 2 + characterization 2 + nested 1
    // + native_cases 1 + inner_gated 2.
    assert.equal(measured.areas["rust-crates"].test, 14);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("NEW-DD-6: compareBase measures both base ref and HEAD with the HEAD classifier", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-loc-compare-base-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, encoding: "utf8" });
  const write = (rel, text) => {
    mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    writeFileSync(path.join(dir, rel), text);
  };
  try {
    git("init", "--quiet");
    git("config", "user.email", "ratchet@example.invalid");
    git("config", "user.name", "Ratchet Test");
    git("config", "commit.gpgsign", "false");
    write(
      "crates/sage-demo/src/lib.rs",
      [
        "pub fn prod() {}",
        '#[cfg(any(test, feature = "test-support"))]',
        "pub fn helper() {",
        "    let x = 1;",
        "}",
      ].join("\n") + "\n",
    );
    write("src/app.ts", "export const x = 1;\n");
    git("add", ".");
    git("commit", "--quiet", "-m", "base");
    const base = git("rev-parse", "HEAD").trim();

    // Even though base commit has feature="test-support" lines, HEAD classifier
    // classifies them identically at base and HEAD -> true delta is 0!
    const baseMeasured = measureAreasAtRef(dir, base);
    assert.equal(baseMeasured.areas["rust-crates"].production, 1);
    assert.equal(baseMeasured.areas["rust-crates"].test, 4);
    assert.equal(baseMeasured.areas["frontend-src"].production, 1);

    const same = await compareBase(dir, base);
    assert.equal(same.prodDelta, 0);
    assert.deepEqual(same.errors, []);

    // Shrinking below base by >200 lines is NOT an error in compareBase.
    assert.deepEqual(
      evaluateBaseDelta(
        {
          areas: { "frontend-src": { production: 100, test: 0 } },
          totalProduction: 100,
          totalTest: 0,
        },
        {
          areas: { "frontend-src": { production: 600, test: 0 } },
          totalProduction: 600,
          totalTest: 0,
        },
      ).errors,
      [],
    );

    // Growing true production code by +205 lines fails without opt-in and passes with allowIncrease.
    write(
      "src/app.ts",
      Array.from({ length: 206 }, (_, i) => `export const v${i} = ${i};`).join(
        "\n",
      ) + "\n",
    );
    const grown = await compareBase(dir, base, { allowIncrease: false });
    assert.equal(grown.prodDelta, 205);
    assert.equal(grown.errors.length, 1);
    assert.match(
      grown.errors[0],
      /frontend-src true production lines grew by \+205/u,
    );

    const allowed = await compareBase(dir, base, { allowIncrease: true });
    assert.deepEqual(allowed.errors, []);

    // CLI --compare-base <ref> works end-to-end.
    const cliOut = execFileSync(
      process.execPath,
      [
        path.resolve("scripts/line-count-ratchet.mjs"),
        "--compare-base",
        base,
        "--max-growth",
        "250",
      ],
      { cwd: dir, encoding: "utf8" },
    );
    assert.match(cliOut, /line-ratchet \(--compare-base /u);
    assert.match(cliOut, /true delta \+205/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
