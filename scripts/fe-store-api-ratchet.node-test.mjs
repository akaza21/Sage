import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import {
  formatReport,
  isFeatureProductionFile,
  runRatchet,
  scanSource,
  stripCommentsAndStrings,
} from "./fe-store-api-ratchet.mjs";

const STORE_IMPORT = 'import { useWorkbenchStore } from "../../app/store";\n';
const NATIVE_IMPORT =
  'import { invokeNative } from "../../ports/nativeInvoke";\n';

test("classifies only production TypeScript under src/features", () => {
  assert.equal(isFeatureProductionFile("src/features/chat/Chat.tsx"), true);
  assert.equal(
    isFeatureProductionFile("src/features/chat/api/chatApi.ts"),
    true,
  );
  assert.equal(
    isFeatureProductionFile("src/features/chat/Chat.test.tsx"),
    false,
  );
  assert.equal(
    isFeatureProductionFile("src/features/chat/a.fixture.ts"),
    false,
  );
  assert.equal(isFeatureProductionFile("src/features/chat/types.d.ts"), false);
  assert.equal(isFeatureProductionFile("src/app/store.ts"), false);
  assert.equal(isFeatureProductionFile("src/features/chat/chat.css"), false);
});

test("admits the store only in state/selectors.ts and state/*Slice.ts", () => {
  const source = `${STORE_IMPORT}export const x = useWorkbenchStore.getState();\n`;
  assert.deepEqual(
    scanSource("src/features/git/state/selectors.ts", source),
    [],
  );
  assert.deepEqual(
    scanSource("src/features/git/state/repositorySlice.ts", source),
    [],
  );
  assert.deepEqual(
    scanSource("src/features/git/state/gitActions.ts", source).map(
      (v) => v.line,
    ),
    [1, 2],
  );
  assert.deepEqual(
    scanSource("src/features/git/api/gitApi.ts", source).map((v) => v.rule),
    ["useWorkbenchStore", "useWorkbenchStore"],
  );
  assert.deepEqual(
    scanSource("src/features/git/GitPanel.tsx", source).map((v) => v.file),
    ["src/features/git/GitPanel.tsx", "src/features/git/GitPanel.tsx"],
  );
});

test("admits invokeNative only in state/ and api/ modules", () => {
  const source = `${NATIVE_IMPORT}export const read = () => invokeNative("read");\n`;
  assert.deepEqual(
    scanSource("src/features/files/api/filesApi.ts", source),
    [],
  );
  assert.deepEqual(
    scanSource("src/features/files/state/fileSlice.ts", source),
    [],
  );
  assert.deepEqual(
    scanSource("src/features/files/state/fileActions.ts", source),
    [],
  );
  const violations = scanSource(
    "src/features/files/ImageFileSurface.tsx",
    source,
  );
  assert.deepEqual(
    violations.map((v) => [v.rule, v.line]),
    [
      ["invokeNative", 1],
      ["invokeNative", 2],
    ],
  );
});

test("catches aliased and namespace access, not lookalike names", () => {
  const aliased =
    'import { useWorkbenchStore as store } from "../../app/store";\n' +
    'import * as native from "../../ports/nativeInvoke";\n' +
    'void native.invokeNative("x");\n' +
    "const useWorkbenchStoreLike = 1;\n" +
    "const myinvokeNative = 2;\n";
  assert.deepEqual(
    scanSource("src/features/search/Search.tsx", aliased).map((v) => [
      v.rule,
      v.line,
    ]),
    [
      ["useWorkbenchStore", 1],
      ["invokeNative", 3],
    ],
  );
});

test("ignores names in comments and strings but not in template expressions", () => {
  const source = [
    "// useWorkbenchStore is not read here",
    "/* invokeNative",
    "   stays in api/ */",
    'const label = "invokeNative";',
    "const quoted = 'useWorkbenchStore';",
    "const plain = `invokeNative ${1}`;",
    "const live = `${invokeNative.name}`;",
  ].join("\n");
  assert.deepEqual(
    scanSource("src/features/chat/Chat.tsx", source).map((v) => [
      v.rule,
      v.line,
    ]),
    [["invokeNative", 7]],
  );
  const stripped = stripCommentsAndStrings(source);
  assert.equal(stripped.split("\n").length, source.split("\n").length);
});

test("exempts tests, which fake the native edge and seed store state", () => {
  const source = `${STORE_IMPORT}${NATIVE_IMPORT}useWorkbenchStore.setState({});\n`;
  assert.deepEqual(scanSource("src/features/chat/Chat.test.tsx", source), []);
});

test("runRatchet counts violations across a feature tree and reports each", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "fe-store-api-"));
  try {
    const write = async (rel, text) => {
      await mkdir(path.dirname(path.join(root, rel)), { recursive: true });
      await writeFile(path.join(root, rel), text);
    };
    await write("src/features/a/state/selectors.ts", `${STORE_IMPORT}`);
    await write("src/features/a/api/aApi.ts", `${NATIVE_IMPORT}`);
    await write("src/features/a/Panel.tsx", `${STORE_IMPORT}${NATIVE_IMPORT}`);
    await write("src/features/a/Panel.test.tsx", `${STORE_IMPORT}`);
    await write("src/app/store.ts", `${STORE_IMPORT}`);

    const result = await runRatchet(root);
    assert.equal(result.scanned, 3);
    assert.deepEqual(result.counts, { useWorkbenchStore: 1, invokeNative: 1 });
    const report = formatReport(result);
    assert.match(report, /useWorkbenchStore: 1 direct reference/u);
    assert.match(report, /src\/features\/a\/Panel\.tsx:2 names invokeNative/u);

    await rm(path.join(root, "src/features/a/Panel.tsx"));
    const clean = await runRatchet(root);
    assert.deepEqual(clean.counts, { useWorkbenchStore: 0, invokeNative: 0 });
    assert.deepEqual(clean.violations, []);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("the CLI fails closed on a violation and passes on a clean tree", async () => {
  const script = fileURLToPath(
    new URL("./fe-store-api-ratchet.mjs", import.meta.url),
  );
  const root = await mkdtemp(path.join(tmpdir(), "fe-store-api-cli-"));
  try {
    await mkdir(path.join(root, "scripts"), { recursive: true });
    await mkdir(path.join(root, "src/features/a"), { recursive: true });
    const copy = path.join(root, "scripts/fe-store-api-ratchet.mjs");
    await writeFile(copy, await readFile(script));
    await writeFile(path.join(root, "src/features/a/Panel.tsx"), STORE_IMPORT);
    assert.throws(
      () => execFileSync(process.execPath, [copy], { stdio: "pipe" }),
      (error) =>
        error.status === 1 &&
        /Panel\.tsx:1 names useWorkbenchStore/u.test(String(error.stderr)),
    );
    await writeFile(
      path.join(root, "src/features/a/Panel.tsx"),
      "export {};\n",
    );
    const out = execFileSync(process.execPath, [copy], { encoding: "utf8" });
    assert.match(out, /useWorkbenchStore: 0 direct reference/u);
    assert.match(out, /invokeNative: 0 direct reference/u);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
