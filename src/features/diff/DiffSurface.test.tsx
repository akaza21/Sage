import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import { diffCacheKey } from "../../domain/diffIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import { DiffSurface } from "./DiffSurface";
import { tab as makeTab } from "../../test/__tests__/factories";

const resource = { rootId: "root-a", relativePath: "src/app.ts" };
const tab: WorkbenchTab = makeTab({
  id: "diff:src/app.ts",
  kind: "diff",
  title: "app.ts",
  position: 1,
  resource,
});
const cacheKey = diffCacheKey(undefined, resource);
const initialState = useWorkbenchStore.getState();

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
});

describe("DiffSurface resource states", () => {
  it("virtualizes large diffs past 1,200 lines and updates visible rows on scroll", async () => {
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      loadDiff: vi.fn(async () => undefined),
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: {
            resource,
            binary: false,
            truncated: false,
            hunks: [
              {
                header: "@@",
                lines: Array.from({ length: 3000 }, (_, index) => ({
                  kind: "added" as const,
                  oldLine: null,
                  newLine: index + 1,
                  text: "bounded line " + (index + 1),
                })),
              },
            ],
          },
        },
      },
    });
    const { container } = render(<DiffSurface tab={tab} />);
    const editor = container.querySelector<HTMLElement>(".diff-editor")!;
    expect(editor).toHaveAttribute("aria-rowcount", "3001");
    const initialLines = container.querySelectorAll(".diff-line");
    expect(initialLines.length).toBeGreaterThan(10);
    expect(initialLines.length).toBeLessThan(120);
    expect(initialLines[0]).toHaveTextContent(/bounded line 1$/);
    expect(container.querySelector(".diff-limit")).toBeNull();

    Object.defineProperty(editor, "clientHeight", {
      value: 480,
      configurable: true,
    });
    editor.scrollTop = 2500 * 24;
    await act(async () => {
      fireEvent.scroll(editor);
      await new Promise((resolve) => setTimeout(resolve, 40));
    });

    const scrolledLines = container.querySelectorAll(".diff-line");
    expect(scrolledLines.length).toBeLessThan(120);
    expect(
      [...scrolledLines].some((line) =>
        /bounded line 2500$/.test(line.textContent ?? ""),
      ),
    ).toBe(true);
  });

  it("lazily highlights source lines with Lezer tokens", async () => {
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      loadDiff: vi.fn(async () => undefined),
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: {
            resource,
            binary: false,
            truncated: false,
            hunks: [
              {
                header: "@@ -1 +1 @@",
                lines: [
                  {
                    kind: "removed",
                    oldLine: 1,
                    newLine: null,
                    text: "const prior = 'old';",
                  },
                  {
                    kind: "added",
                    oldLine: null,
                    newLine: 1,
                    text: "export const answer = 42;",
                  },
                ],
              },
            ],
          },
        },
      },
    });
    const { container } = render(<DiffSurface tab={tab} />);
    await vi.waitFor(() => {
      const highlighted = container.querySelectorAll(
        ".diff-line code span[class]",
      );
      expect(highlighted.length).toBeGreaterThanOrEqual(4);
    });
    const removedCode = container.querySelector(".diff-line--removed code");
    expect(removedCode?.querySelectorAll("span[class]").length).toBeGreaterThan(
      0,
    );
  });
  it("refreshes the current diff and opens its file from the review toolbar", () => {
    const loadDiff = vi.fn(async () => undefined);
    const openFile = vi.fn(async () => undefined);
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      repositories: { roots: [], truncated: false, elapsedMs: 0 },
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: { resource, binary: false, truncated: false, hunks: [] },
        },
      },
      loadDiff,
      openFile,
    });

    render(<DiffSurface tab={tab} />);
    expect(
      screen.getByText("Changes since HEAD (or initial tree)"),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "Unstaged" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Refresh diff" }));
    expect(loadDiff).toHaveBeenCalledTimes(2);
    expect(useWorkbenchStore.getState().diffs[cacheKey]).toBeUndefined();
    fireEvent.click(screen.getByRole("button", { name: "Open file" }));
    expect(openFile).toHaveBeenCalledWith(resource);
  });
  it.each([
    ["created", ["added", "added"], "+2", "-0"],
    ["deleted", ["removed", "removed"], "+0", "-2"],
  ] as const)(
    "shows %s file counts from a complete saved diff",
    (_, kinds, additions, deletions) => {
      useWorkbenchStore.setState({
        tabs: [tab],
        activeTabId: tab.id,
        repositories: { roots: [], truncated: false, elapsedMs: 0 },
        diffs: {
          [cacheKey]: {
            phase: "ready",
            value: {
              resource,
              binary: false,
              truncated: false,
              hunks: [
                {
                  header: "@@",
                  lines: kinds.map((kind, index) => ({
                    kind,
                    oldLine: kind === "removed" ? index + 1 : null,
                    newLine: kind === "added" ? index + 1 : null,
                    text: `line ${index + 1}`,
                  })),
                },
              ],
            },
          },
        },
        loadDiff: vi.fn(async () => undefined),
      });

      const { container } = render(<DiffSurface tab={tab} />);
      expect(container.querySelector(".diff-header__counts")).toHaveTextContent(
        `${additions}${deletions}`,
      );
    },
  );
  it("counts what the body shows when Git status disagrees with a complete diff", () => {
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource,
                indexStatus: "unchanged",
                worktreeStatus: "modified",
                additions: 38,
                deletions: 14,
              },
            ],
            truncated: false,
            elapsedMs: 0,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 0,
      },
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: { resource, binary: false, truncated: false, hunks: [] },
        },
      },
      loadDiff: vi.fn(async () => undefined),
    });

    const { container } = render(<DiffSurface tab={tab} />);
    expect(screen.getByText("No textual changes for this file.")).toBeVisible();
    expect(container.querySelector(".diff-header__counts")).toHaveTextContent(
      "+0-0",
    );
  });
  it("keeps Git status counts while the diff is still loading", () => {
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource,
                indexStatus: "unchanged",
                worktreeStatus: "modified",
                additions: 38,
                deletions: 14,
              },
            ],
            truncated: false,
            elapsedMs: 0,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 0,
      },
      diffs: { [cacheKey]: { phase: "loading" } },
      loadDiff: vi.fn(async () => undefined),
    });

    const { container } = render(<DiffSurface tab={tab} />);
    expect(container.querySelector(".diff-header__counts")).toHaveTextContent(
      "+38-14",
    );
  });
  it("moves from an announced load through an alert to a ready read-only diff", () => {
    const gitFailure =
      "Git operation failed: fatal: bad object deadbeef\nerror: could not read the index " +
      "diagnostic ".repeat(200);
    const loadDiff = vi.fn(async () => undefined);
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      repositories: { roots: [], truncated: false, elapsedMs: 0 },
      diffs: { [cacheKey]: { phase: "loading" } },
      loadDiff,
    });

    render(<DiffSurface tab={tab} />);

    expect(screen.getByRole("status")).toHaveTextContent("Loading diff…");
    expect(screen.getByText("Read-only")).toBeVisible();
    expect(screen.queryByText(/Explorer focused/i)).toBeNull();

    act(() => {
      useWorkbenchStore.setState({
        diffs: {
          [cacheKey]: { phase: "error", message: gitFailure },
        },
      });
    });
    expect(screen.queryByRole("status")).toBeNull();
    // Native failure text is a diagnostic, never the sentence.
    const failure = screen.getByRole("alert");
    expect(failure).toHaveTextContent("Could not load this diff.");
    expect(failure).not.toHaveTextContent("Git operation failed");
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(failure).toHaveTextContent("fatal: bad object deadbeef");
    expect(failure.querySelector(".notice__details")?.textContent).toBe(
      gitFailure.slice(0, 1024),
    );

    act(() => {
      useWorkbenchStore.setState({
        diffs: {
          [cacheKey]: {
            phase: "ready",
            value: {
              resource,
              binary: false,
              truncated: false,
              hunks: [
                {
                  header: "@@ -1 +1 @@",
                  lines: [
                    { kind: "removed", oldLine: 1, newLine: null, text: "old" },
                    { kind: "added", oldLine: null, newLine: 1, text: "new" },
                  ],
                },
              ],
            },
          },
        },
      });
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(
      screen.getByRole("table", { name: "Unified file diff" }),
    ).toBeVisible();
    expect(loadDiff).toHaveBeenCalledOnce();
  });
});
