import { describe, expect, it } from "vitest";
import type { FileDiff } from "../../domain/workbench";
import { alignSplitDiff } from "./alignSplitDiff";

const resource = { rootId: "root-a", relativePath: "src/example.ts" };

function makeDiff(hunks: FileDiff["hunks"], truncated = false): FileDiff {
  return { resource, hunks, binary: false, truncated };
}

describe("alignSplitDiff", () => {
  it("pairs contiguous removed and added blocks side-by-side with empty padding for uneven lengths", () => {
    const diff = makeDiff([
      {
        header: "@@ -1,3 +1,4 @@",
        lines: [
          { kind: "context", oldLine: 1, newLine: 1, text: "const a = 1;" },
          { kind: "removed", oldLine: 2, newLine: null, text: "const b = 2;" },
          { kind: "added", oldLine: null, newLine: 2, text: "const b = 20;" },
          { kind: "added", oldLine: null, newLine: 3, text: "const c = 30;" },
          { kind: "context", oldLine: 3, newLine: 4, text: "export { a };" },
        ],
      },
    ]);

    const { rows, clipped } = alignSplitDiff(diff);
    expect(clipped).toBe(false);
    expect(rows).toHaveLength(5);
    expect(rows[0]).toEqual({ kind: "header", header: "@@ -1,3 +1,4 @@" });
    expect(rows[1]).toMatchObject({
      kind: "pair",
      changed: false,
      left: { oldLine: 1, text: "const a = 1;" },
      right: { newLine: 1, text: "const a = 1;" },
    });
    expect(rows[2]).toMatchObject({
      kind: "pair",
      changed: true,
      left: { oldLine: 2, text: "const b = 2;" },
      right: { newLine: 2, text: "const b = 20;" },
    });
    expect(rows[3]).toMatchObject({
      kind: "pair",
      changed: true,
      left: null,
      right: { newLine: 3, text: "const c = 30;" },
    });
    expect(rows[4]).toMatchObject({
      kind: "pair",
      changed: false,
      left: { oldLine: 3 },
      right: { newLine: 4 },
    });
  });

  it("handles pure additions, pure deletions, and meta lines", () => {
    const diff = makeDiff([
      {
        header: "@@ -1,2 +0,0 @@",
        lines: [
          { kind: "removed", oldLine: 1, newLine: null, text: "gone 1" },
          { kind: "meta", oldLine: null, newLine: null, text: "No newline" },
        ],
      },
      {
        header: "@@ -0,0 +1,1 @@",
        lines: [{ kind: "added", oldLine: null, newLine: 1, text: "added 1" }],
      },
    ]);

    const { rows } = alignSplitDiff(diff);
    expect(rows).toHaveLength(5);
    expect(rows[1]).toMatchObject({
      kind: "pair",
      left: { text: "gone 1" },
      right: null,
    });
    expect(rows[2]).toMatchObject({
      kind: "pair",
      left: { kind: "meta", text: "No newline" },
      right: null,
    });
    expect(rows[4]).toMatchObject({
      kind: "pair",
      left: null,
      right: { text: "added 1" },
    });
  });

  it("caps emitted lines at maxLines and marks clipped", () => {
    const lines = Array.from({ length: 20 }, (_, i) => ({
      kind: "added" as const,
      oldLine: null,
      newLine: i + 1,
      text: `line ${i + 1}`,
    }));
    const { rows, clipped } = alignSplitDiff(
      makeDiff([{ header: "@@ -0,0 +1,20 @@", lines }]),
      5,
    );
    expect(clipped).toBe(true);
    // 1 header + 5 lines
    expect(rows).toHaveLength(6);
  });
});
