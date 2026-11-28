import assert from "node:assert/strict";
import test from "node:test";
import { bypassErrors } from "./browser-test-policy.mjs";

const spec = "tests/journeys/browser.journey.ts";

test("browser tests may not be skipped, narrowed, inverted, disabled or retried", () => {
  for (const line of [
    'test.skip("x", () => {});',
    'test.only("x", () => {});',
    'test.fixme("x", () => {});',
    "test.fail();",
    'it.fails("x", () => {});',
    'test.skipIf(true)("x", () => {});',
    'test.describe.skip("x", () => {});',
    'context.skip("unavailable");',
    "testInfo.skip();",
    'xit("x", () => {});',
    'xdescribe("x", () => {});',
    "test.describe.configure({ retries });",
    'const url = "http://x"; test.skip();',
  ])
    assert.equal(bypassErrors(spec, line).length, 1, line);
  for (const line of [
    "#[ignore]",
    '#[ignore = "manual"]',
    "#[cfg_attr(not(windows), ignore)]",
  ])
    assert.equal(
      bypassErrors("src-tauri/src/browser/tests.rs", line).length,
      1,
      line,
    );
  assert.deepEqual(
    bypassErrors(
      spec,
      '// test.skip is forbidden\n * test.only too\ntest("x", () => {});',
    ),
    [],
  );
  assert.deepEqual(
    bypassErrors(
      "src-tauri/src/browser/downloads.rs",
      "struct Policy { retries: u32 }",
    ),
    [],
  );
});
