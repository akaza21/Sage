// @vitest-environment node

import path from "node:path";
import { ESLint } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

const root = path.resolve(import.meta.dirname, "..");
const linter = new ESLint({
  cwd: root,
  overrideConfigFile: path.join(root, "eslint.config.js"),
});

// Load the real ESLint configuration and TypeScript projectService once,
// outside the per-test assertions' clock.
beforeAll(async () => {
  await linter.calculateConfigForFile(
    path.join(root, "src/react-import-policy-fixture.ts"),
  );
  await linter.lintText("export const _warm = 0;", {
    filePath: path.join(root, "src/domain/guards.ts"),
  });
}, 30_000);

describe("React import policy", () => {
  it.each(["react", "react/jsx-runtime"])(
    "bans namespace imports of %s in JS and TS",
    async (source) => {
      for (const extension of ["js", "ts"]) {
        const [result] = await linter.lintText(
          `import * as Runtime from '${source}'; void Runtime;`,
          {
            filePath: path.join(
              root,
              `src/react-import-policy-fixture.${extension}`,
            ),
          },
        );
        expect(result.messages).toEqual(
          expect.arrayContaining([
            expect.objectContaining({
              ruleId: "no-restricted-syntax",
              severity: 2,
              message: expect.stringMatching(/React namespace imports/),
            }),
          ]),
        );
      }
    },
  );
  it("allows named/default React imports and unrelated namespaces", async () => {
    const [result] = await linter.lintText(
      "import React, {useTransition} from 'react'; import {jsx} from 'react/jsx-runtime'; import * as Path from 'node:path'; void [React,useTransition,jsx,Path];",
      { filePath: path.join(root, "src/react-import-policy-fixture.ts") },
    );
    expect(result.errorCount).toBe(0);
  });
});

describe("Shared helper lint policy", () => {
  it.each([
    [
      "isRecord",
      "function isRecord(v: unknown) { return Boolean(v); } void isRecord;",
      "src/domain/guards.ts",
    ],
    [
      "errorMessage",
      "function errorMessage(e: unknown) { return String(e); } void errorMessage;",
      "src/domain/errors.ts",
    ],
    [
      "boundedError",
      "function boundedError(e: unknown) { return String(e); } void boundedError;",
      "src/domain/errors.ts",
    ],
    [
      "utf8ByteLength",
      "function utf8ByteLength(s: string) { return s.length; } void utf8ByteLength;",
      "src/domain/text.ts",
    ],
    [
      "new TextEncoder()",
      "const enc = new TextEncoder(); void enc;",
      "src/domain/text.ts",
    ],
    [
      "static @tauri-apps/api/core import",
      "import { invoke } from '@tauri-apps/api/core'; void invoke;",
      "src/ports/nativeInvoke.ts",
    ],
    [
      "dynamic @tauri-apps/api/core import",
      "export async function run() { return import('@tauri-apps/api/core'); }",
      "src/ports/nativeInvoke.ts",
    ],
    [
      "isNonArrayRecord",
      "function isNonArrayRecord(v: unknown) { return Boolean(v); } void isNonArrayRecord;",
      "src/features/chatSearch/chatSearchDomain.ts",
    ],
  ])(
    "forbids %s outside its owner module while allowing it in the owner",
    async (_label, code, ownerFile) => {
      const [disallowed] = await linter.lintText(code, {
        filePath: path.join(root, "src/shared-helper-policy-fixture.ts"),
      });
      expect(disallowed.errorCount).toBeGreaterThan(0);

      const [allowed] = await linter.lintText(code, {
        filePath: path.join(root, ownerFile),
      });
      expect(allowed.errorCount).toBe(0);
    },
  );
});
