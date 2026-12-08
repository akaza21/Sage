import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";

import { afterEach, beforeAll, beforeEach, vi } from "vitest";

import { resetHarnessModelCache } from "../features/harness/state/harnessModelCache";

// Register workbench slots inside beforeAll so every test file's hoisted
// vi.mock() runs before feature barrels are evaluated, then wait for any
// module-level lazy loads to settle before the first test runs.
beforeAll(async () => {
  const [{ registerShellWorkbenchSlots }, { registerAgentWorkbenchSlots }] =
    await Promise.all([
      import("../shell/registerShellWorkbenchSlots"),
      import("../shell/registerAgentWorkbenchSlots"),
    ]);
  registerShellWorkbenchSlots();
  registerAgentWorkbenchSlots();
  await vi.dynamicImportSettled();
});

beforeEach(() => {
  resetHarnessModelCache();
});

// Unmount first: vite.config.ts sets `sequence.hooks: "list"`, so this runs
// before each test file's own top-level afterEach resets stores or globals.
afterEach(() => {
  cleanup();
});

// jsdom does not implement Range geometry, but CodeMirror schedules layout
// measurements through these APIs after editor updates. Keep the shared test
// environment deterministic so a late animation-frame measurement cannot
// surface as an unhandled exception after an otherwise-passing test.
if (typeof Range !== "undefined") {
  Object.defineProperties(Range.prototype, {
    getBoundingClientRect: {
      configurable: true,
      value: () => new DOMRect(),
    },
    getClientRects: {
      configurable: true,
      value: () => [] as unknown as DOMRectList,
    },
  });
}

// jsdom does not implement SVG layout geometry required by Mermaid diagram layout.
if (typeof SVGElement !== "undefined") {
  const proto = SVGElement.prototype as SVGElement & {
    getBBox?: () => DOMRect;
    getComputedTextLength?: () => number;
    getNumberOfChars?: () => number;
    getSubStringLength?: (charnum: number, nchars: number) => number;
  };
  if (typeof proto.getBBox !== "function") {
    proto.getBBox = function () {
      const len = (this.textContent ?? "").trim().length;
      return new DOMRect(0, 0, Math.max(24, len * 8), 20);
    };
  }
  if (typeof proto.getComputedTextLength !== "function") {
    proto.getComputedTextLength = function () {
      return Math.max(8, (this.textContent ?? "").length * 8);
    };
  }
  if (typeof proto.getNumberOfChars !== "function") {
    proto.getNumberOfChars = function () {
      return (this.textContent ?? "").length;
    };
  }
  if (typeof proto.getSubStringLength !== "function") {
    proto.getSubStringLength = function (_charnum: number, nchars: number) {
      return Math.max(0, nchars * 8);
    };
  }
}
