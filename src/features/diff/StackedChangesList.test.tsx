import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { createRef } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { seedSnapshotOwner } from "../../app/agentDiff.fixture";
import { useWorkbenchStore } from "../../app/store";
import { resourceKey } from "../../domain/resourceIdentity";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import type { ChangesEntry } from "./agentChanges";
import { StackedChangesList } from "./StackedChangesList";

const initial = useWorkbenchStore.getState();

beforeEach(() => {
  seedSnapshotOwner();
  vi.spyOn(getWorkbenchPorts().repository, "getFileDiff").mockImplementation(
    async (resource) => ({
      resource,
      binary: false,
      truncated: false,
      hunks: [
        {
          header: "@@ -1 +1 @@",
          lines: [
            {
              kind: "added",
              oldLine: null,
              newLine: 1,
              text: `diff for ${resource.relativePath}`,
            },
          ],
        },
      ],
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial, true);
});

function makeEntries(count: number): ChangesEntry[] {
  return Array.from({ length: count }, (_, index) => ({
    resource: { rootId: "root-a", relativePath: `src/file-${index}.ts` },
    additions: 12,
    deletions: 4,
    operation: "updated",
    statusBadge: "M",
    source: "unstaged",
    gitScope: "unstaged",
  }));
}

it("mounts live ChangesFileDiff only for cards intersecting the viewport plus overscan", async () => {
  const entries = makeEntries(40);
  const scrollRef = createRef<HTMLDivElement>();
  const { container } = render(
    <div
      ref={scrollRef}
      className="changes-surface"
      style={{ height: 600, overflow: "auto" }}
    >
      <StackedChangesList
        entries={entries}
        activeKey="root-a:src/file-0.ts"
        onSelectKey={vi.fn()}
        diffStyle="unified"
        chatId={null}
        scope="unstaged"
        revision={0}
        scrollContainerRef={scrollRef}
        scrollRequest={0}
      />
    </div>,
  );

  // Wait for visible diffs to load
  expect(await screen.findByText("+diff for src/file-0.ts")).toBeVisible();

  const liveDiffs = container.querySelectorAll("[data-changes-file-diff]");
  const placeholders = container.querySelectorAll("[data-changes-placeholder]");
  expect(liveDiffs.length).toBeGreaterThan(0);
  expect(liveDiffs.length).toBeLessThanOrEqual(6);
  expect(liveDiffs.length + placeholders.length).toBe(40);

  // Scroll deep down the list and verify the mounted window shifts
  await act(async () => {
    const scroller = scrollRef.current!;
    Object.defineProperty(scroller, "clientHeight", {
      value: 600,
      configurable: true,
    });
    scroller.scrollTop = 10_000;
    fireEvent.scroll(scroller);
    await new Promise((resolve) => requestAnimationFrame(resolve));
  });

  const liveAfterScroll = container.querySelectorAll(
    "[data-changes-file-diff]",
  );
  expect(liveAfterScroll.length).toBeGreaterThan(0);
  expect(liveAfterScroll.length).toBeLessThanOrEqual(6);
  const firstKey = resourceKey(entries[0].resource);
  expect(
    container.querySelector(`[data-changes-placeholder="${firstKey}"]`),
  ).not.toBeNull();
});

it("collapses and expands individual cards cleanly", async () => {
  const entries = makeEntries(2);
  const scrollRef = createRef<HTMLDivElement>();
  render(
    <div ref={scrollRef} className="changes-surface">
      <StackedChangesList
        entries={entries}
        activeKey="root-a:src/file-0.ts"
        onSelectKey={vi.fn()}
        diffStyle="unified"
        chatId={null}
        scope="unstaged"
        revision={0}
        scrollContainerRef={scrollRef}
        scrollRequest={0}
      />
    </div>,
  );

  expect(await screen.findByText("+diff for src/file-0.ts")).toBeVisible();
  const toggle = screen.getByRole("button", { name: /src\/file-0\.ts/ });
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("+diff for src/file-0.ts")).toBeNull();
});
