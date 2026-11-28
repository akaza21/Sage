import assert from "node:assert/strict";
import test from "node:test";

import { privacyFailuresForRecords } from "./check-harness-trace-privacy.mjs";

test("fixture privacy guard rejects a foreign absolute path", () => {
  const failures = privacyFailuresForRecords(
    [{ frame: { params: { cwd: String.raw`D:\private-build\workspace` } } }],
    true,
  );

  assert.deepEqual(failures, ["/0/frame/params/cwd"]);
});

test("fixture privacy guard permits public HTTPS URLs", () => {
  const failures = privacyFailuresForRecords(
    [{ frame: { params: { url: "https://example.test/acp/trace" } } }],
    true,
  );

  assert.deepEqual(failures, []);
});

test("fixture privacy guard rejects profile paths beneath the synthetic root", () => {
  const failures = privacyFailuresForRecords(
    [
      {
        frame: {
          params: { cwd: String.raw`C:\fixture-workspace\Users\alice\project` },
        },
      },
    ],
    true,
  );

  assert.deepEqual(failures, ["/0/frame/params/cwd"]);
});

test("fixture privacy guard rejects traversal beneath the synthetic root", () => {
  const failures = privacyFailuresForRecords(
    [
      {
        frame: {
          params: { cwd: String.raw`C:\fixture-workspace\project\..\private` },
        },
      },
    ],
    true,
  );

  assert.deepEqual(failures, ["/0/frame/params/cwd"]);
});
