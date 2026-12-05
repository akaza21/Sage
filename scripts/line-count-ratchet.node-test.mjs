import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  classifyFile,
  evaluateRatchet,
  formatDeltaReport,
  measureAreas,
  splitRustInlineTests,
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
