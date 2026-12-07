import { afterEach, describe, expect, it } from "vitest";

import type { FileDiff } from "../../domain/workbench";
import {
  clearChangesFileDiffCacheForTest,
  readCachedDiff,
  writeCachedDiff,
} from "./changesFileDiffCache";

function makeDiff(path: string, lineText: string, lines = 4): FileDiff {
  return {
    resource: { rootId: "root-1", relativePath: path },
    binary: false,
    truncated: false,
    hunks: [
      {
        header: "@@ -1,4 +1,4 @@",
        lines: Array.from({ length: lines }, (_, i) => ({
          kind: "added" as const,
          oldLine: null,
          newLine: i + 1,
          text: lineText,
        })),
      },
    ],
  };
}

afterEach(() => {
  clearChangesFileDiffCacheForTest();
});

describe("changesFileDiffCache", () => {
  it("evicts oldest LRU entries to stay within the byte budget", () => {
    // Each diff has 4 lines * (200 chars * 2 + 48) ~= 1792 B + headers ~= 1960 B.
    const d1 = makeDiff("a.ts", "x".repeat(200));
    const d2 = makeDiff("b.ts", "y".repeat(200));
    const d3 = makeDiff("c.ts", "z".repeat(200));
    const limits = { maxEntries: 64, maxBytes: 4_500 };

    writeCachedDiff("k1", d1, limits);
    writeCachedDiff("k2", d2, limits);
    expect(readCachedDiff("k1")).toBe(d1);

    writeCachedDiff("k3", d3, limits);
    expect(readCachedDiff("k2")).toBeUndefined();
    expect(readCachedDiff("k1")).toBe(d1);
    expect(readCachedDiff("k3")).toBe(d3);
  });

  it("drops entries exceeding maxEntryBytes without evicting existing entries", () => {
    const small = makeDiff("small.ts", "a".repeat(20), 2);
    const huge = makeDiff("huge.ts", "b".repeat(500), 10);
    const limits = {
      maxEntries: 64,
      maxBytes: 20_000,
      maxEntryBytes: 1_500,
    };

    writeCachedDiff("small", small, limits);
    writeCachedDiff("huge", huge, limits);

    expect(readCachedDiff("small")).toBe(small);
    expect(readCachedDiff("huge")).toBeUndefined();
  });

  it("reconciles bytes when overwriting an existing key", () => {
    const v1 = makeDiff("a.ts", "a".repeat(200), 4);
    const v2 = makeDiff("a.ts", "a".repeat(10), 1);
    const other = makeDiff("b.ts", "b".repeat(200), 4);
    const limits = { maxEntries: 64, maxBytes: 3_000 };

    writeCachedDiff("k1", v1, limits);
    // Shrinking k1 frees enough byte budget for `other` without evicting k1.
    writeCachedDiff("k1", v2, limits);
    writeCachedDiff("k2", other, limits);

    expect(readCachedDiff("k1")).toBe(v2);
    expect(readCachedDiff("k2")).toBe(other);
  });
});
