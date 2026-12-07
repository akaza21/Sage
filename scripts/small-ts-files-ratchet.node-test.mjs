import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  SMALL_TS_FILES_BASELINE_FILE,
  SMALL_TS_FILE_LINE_THRESHOLD,
  collectSmallTsFiles,
  evaluateSmallTsFileRatchet,
  measureSmallTsFiles,
  smallTsFileRatchetErrors,
} from "./small-ts-files-ratchet.mjs";

test("collectSmallTsFiles counts only <40-line production TS files", () => {
  assert.equal(SMALL_TS_FILE_LINE_THRESHOLD, 40);
  const sample = new Map([
    ["src/app/b.tsx", 39],
    ["src/app/a.ts", 12],
    ["src/app/exact.ts", 40],
    ["src/app/large.ts", 120],
    ["src/app/a.test.ts", 5],
    ["src/app/a.fixture.ts", 8],
    ["src/app/types.d.ts", 4],
    ["src/test/helper.ts", 10],
    ["scripts/tool.ts", 6],
  ]);
  assert.deepEqual(collectSmallTsFiles(sample), {
    threshold: 40,
    count: 2,
    files: ["src/app/a.ts", "src/app/b.tsx"],
  });
});

test("evaluateSmallTsFileRatchet enforces bidirectional count equality", () => {
  const baseline = {
    threshold: 40,
    count: 2,
    files: ["src/app/a.ts", "src/app/b.tsx"],
  };

  assert.deepEqual(
    evaluateSmallTsFileRatchet(
      { threshold: 40, count: 2, files: ["src/app/a.ts", "src/app/b.tsx"] },
      baseline,
    ),
    [],
  );

  const grown = evaluateSmallTsFileRatchet(
    {
      threshold: 40,
      count: 3,
      files: ["src/app/a.ts", "src/app/b.tsx", "src/app/c.ts"],
    },
    baseline,
  );
  assert.equal(grown.length, 1);
  assert.match(grown[0], /baseline 2, \+1/u);
  assert.match(grown[0], /src\/app\/c\.ts/u);

  const shrunk = evaluateSmallTsFileRatchet(
    { threshold: 40, count: 1, files: ["src/app/a.ts"] },
    baseline,
  );
  assert.equal(shrunk.length, 1);
  assert.match(shrunk[0], /below baseline 2 \(-1\)/u);
  assert.match(
    shrunk[0],
    /node scripts\/small-ts-files-ratchet\.mjs --update/u,
  );

  const badThreshold = evaluateSmallTsFileRatchet(
    { threshold: 40, count: 2, files: ["src/app/a.ts", "src/app/b.tsx"] },
    { threshold: 50, count: 2, files: [] },
  );
  assert.equal(badThreshold.length, 1);
});

test("smallTsFileRatchetErrors reads baseline from disk and checks both directions", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-small-ts-ratchet-"));
  const write = (rel, content) => {
    const full = path.join(dir, rel);
    mkdirSync(path.dirname(full), { recursive: true });
    writeFileSync(full, content, "utf8");
  };
  try {
    write("src/tiny.ts", "export const x = 1;\n");
    write(
      "src/big.ts",
      Array.from({ length: 45 }, (_, i) => `export const v${i} = ${i};`).join(
        "\n",
      ),
    );
    write("src/tiny.test.ts", "export const t = 1;\n");

    const measured = await measureSmallTsFiles(dir);
    assert.deepEqual(measured, {
      threshold: 40,
      count: 1,
      files: ["src/tiny.ts"],
    });

    write(SMALL_TS_FILES_BASELINE_FILE, `${JSON.stringify(measured)}\n`);
    assert.deepEqual(await smallTsFileRatchetErrors(dir), []);

    write(
      SMALL_TS_FILES_BASELINE_FILE,
      `${JSON.stringify({ threshold: 40, count: 2, files: ["src/tiny.ts", "src/gone.ts"] })}\n`,
    );
    const stale = await smallTsFileRatchetErrors(dir);
    assert.equal(stale.length, 1);
    assert.match(stale[0], /below baseline 2/u);

    write(
      SMALL_TS_FILES_BASELINE_FILE,
      `${JSON.stringify({ threshold: 40, count: 0, files: [] })}\n`,
    );
    const regressed = await smallTsFileRatchetErrors(dir);
    assert.equal(regressed.length, 1);
    assert.match(regressed[0], /baseline 0, \+1/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
