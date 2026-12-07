import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import {
  ESLINT_DISABLE_BASELINE_FILE,
  eslintDisableRatchetErrors,
  evaluateEslintDisableRatchet,
  measureEslintDisables,
} from "./eslint-disable-ratchet.mjs";

test("evaluateEslintDisableRatchet enforces bidirectional count equality", () => {
  const baseline = { count: 3, files: { "src/a.ts": 2, "src/b.ts": 1 } };

  assert.deepEqual(
    evaluateEslintDisableRatchet(
      { count: 3, files: { "src/a.ts": 2, "src/b.ts": 1 } },
      baseline,
    ),
    [],
  );

  const grown = evaluateEslintDisableRatchet(
    { count: 4, files: { "src/a.ts": 2, "src/b.ts": 2 } },
    baseline,
  );
  assert.equal(grown.length, 1);
  assert.match(grown[0], /baseline 3, \+1/u);
  assert.match(grown[0], /src\/b\.ts \(1 -> 2\)/u);

  const shrunk = evaluateEslintDisableRatchet(
    { count: 2, files: { "src/a.ts": 1, "src/b.ts": 1 } },
    baseline,
  );
  assert.equal(shrunk.length, 1);
  assert.match(shrunk[0], /below baseline 3 \(-1\)/u);
  assert.match(
    shrunk[0],
    /node scripts\/eslint-disable-ratchet\.mjs --update/u,
  );

  assert.equal(
    evaluateEslintDisableRatchet({ count: 0, files: {} }, {}).length,
    1,
  );
});

test("measureEslintDisables counts accurately across JSDoc and string literals", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "sage-eslint-disable-ratchet-"));
  const write = (rel, content) => {
    const full = path.join(dir, rel);
    mkdirSync(path.dirname(full), { recursive: true });
    writeFileSync(full, content, "utf8");
  };
  try {
    write(
      "src/a.tsx",
      [
        "/** doc comment before disable */",
        "// eslint-disable-next-line react-refresh/only-export-components -- one",
        "export const a = 1;",
        "// eslint-disable-next-line react-refresh/only-export-components -- two",
        "export const b = 2;",
        "/** doc comment after disable */",
        'const text = "// eslint-disable-next-line not-a-comment";',
      ].join("\n"),
    );
    write(
      "src/b.ts",
      "/* eslint-disable-next-line no-control-regex -- block */\nexport const c = 1;\n",
    );
    write("src/ignore.css", "/* eslint-disable-next-line ignored-non-js */\n");

    const measured = await measureEslintDisables(dir);
    assert.deepEqual(measured, {
      count: 3,
      files: {
        "src/a.tsx": 2,
        "src/b.ts": 1,
      },
    });

    write(ESLINT_DISABLE_BASELINE_FILE, `${JSON.stringify(measured)}\n`);
    assert.deepEqual(await eslintDisableRatchetErrors(dir), []);

    write(
      ESLINT_DISABLE_BASELINE_FILE,
      `${JSON.stringify({ count: 4, files: measured.files })}\n`,
    );
    const stale = await eslintDisableRatchetErrors(dir);
    assert.equal(stale.length, 1);
    assert.match(stale[0], /below baseline 4/u);

    write(
      ESLINT_DISABLE_BASELINE_FILE,
      `${JSON.stringify({ count: 2, files: { "src/a.tsx": 2 } })}\n`,
    );
    const regressed = await eslintDisableRatchetErrors(dir);
    assert.equal(regressed.length, 1);
    assert.match(regressed[0], /baseline 2, \+1/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
