import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FileDiff } from "../../domain/workbench";
import { DiffHunksSplit } from "./DiffHunksSplit";

afterEach(cleanup);

const sampleDiff: FileDiff = {
  resource: { rootId: "root-a", relativePath: "src/app.ts" },
  binary: false,
  truncated: false,
  hunks: [
    {
      header: "@@ -1,2 +1,2 @@",
      lines: [
        { kind: "context", oldLine: 1, newLine: 1, text: "const x = 1;" },
        { kind: "removed", oldLine: 2, newLine: null, text: "const y = 2;" },
        { kind: "added", oldLine: null, newLine: 2, text: "const y = 3;" },
      ],
    },
  ],
};

it("renders paired left and right code columns with inline comment triggers on both sides", () => {
  const onComment = vi.fn();
  render(
    <DiffHunksSplit
      diff={sampleDiff}
      renderComment={(line, side) => (
        <button
          type="button"
          onClick={() =>
            onComment(side, side === "old" ? line.oldLine : line.newLine)
          }
        >
          Comment {side} {side === "old" ? line.oldLine : line.newLine}
        </button>
      )}
    />,
  );

  expect(screen.getByRole("table", { name: "Split file diff" })).toBeVisible();
  expect(screen.getByText("const y = 2;")).toBeVisible();
  expect(screen.getByText("const y = 3;")).toBeVisible();

  fireEvent.click(screen.getByRole("button", { name: "Comment old 2" }));
  fireEvent.click(screen.getByRole("button", { name: "Comment new 2" }));
  expect(onComment).toHaveBeenNthCalledWith(1, "old", 2);
  expect(onComment).toHaveBeenNthCalledWith(2, "new", 2);
});

it("renders honest notices for binary and empty diffs and respects maxLines cap", () => {
  const { rerender } = render(
    <DiffHunksSplit diff={{ ...sampleDiff, binary: true, hunks: [] }} />,
  );
  expect(screen.getByText("Binary file changed.")).toBeVisible();

  rerender(<DiffHunksSplit diff={{ ...sampleDiff, hunks: [] }} />);
  expect(screen.getByText("No textual changes for this file.")).toBeVisible();

  rerender(<DiffHunksSplit diff={sampleDiff} maxLines={1} />);
  expect(screen.getByText(/Diff capped at 16,000 lines/)).toBeVisible();
});
