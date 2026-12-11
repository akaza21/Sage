import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { seedSnapshotOwner, snapshotPage } from "../../state/agentDiff.fixture";
import { useWorkbenchStore } from "../../../../app/store";
import { resourceKey } from "../../../../domain/resourceIdentity";
import { useAgentChangesState } from "../../../../shared/state/agentChangesState";
import { TurnEditSummary } from "./TurnEditSummary";

const initial = useWorkbenchStore.getState();

beforeEach(() => {
  seedSnapshotOwner();
  useAgentChangesState.getState().close();
});

afterEach(() => {
  useAgentChangesState.getState().close();
  useWorkbenchStore.setState(initial, true);
});

it("routes Review to Agent right-pane Changes with thisTurn scope without calling onOpenResource", () => {
  const page = snapshotPage();
  const onOpenResource = vi.fn();
  render(
    <TurnEditSummary
      page={page}
      rootLabels={{ "root-a": "Root" }}
      countIncomplete={false}
      onOpenResource={onOpenResource}
    />,
  );

  fireEvent.click(screen.getByRole("button", { name: "Review" }));

  expect(onOpenResource).not.toHaveBeenCalled();
  expect(useAgentChangesState.getState()).toMatchObject({
    selected: true,
    options: {
      scope: "thisTurn",
      focusResourceKey: null,
    },
    owner: {
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: page.currentSessionId,
    },
  });
});

it("uses thisChat scope when changed files span multiple turns", () => {
  const page = snapshotPage();
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing fixture");
  const multiTurnPage = {
    ...page,
    turns: [
      page.turns[0],
      {
        ...page.turns[0],
        id: "turn-2" as never,
        ordinal: 2,
        items: [
          {
            ...item,
            id: "item-2" as never,
            turnId: "turn-2" as never,
            payload: {
              ...item.payload,
              changes: [
                {
                  ...item.payload.changes[0],
                  resource: {
                    kind: "resource" as const,
                    resource: { rootId: "root-a", relativePath: "src/b.ts" },
                  },
                },
              ],
            },
          },
        ],
      },
    ],
  };

  render(
    <TurnEditSummary
      page={multiTurnPage}
      rootLabels={{ "root-a": "Root" }}
      countIncomplete={false}
      onOpenResource={vi.fn()}
    />,
  );

  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  expect(useAgentChangesState.getState().options?.scope).toBe("thisChat");
});

it("focuses the clicked file in Changes pane while preserving explicit Open in Editor", () => {
  const page = snapshotPage();
  const onOpenResource = vi.fn();
  render(
    <TurnEditSummary
      page={page}
      rootLabels={{ "root-a": "Root" }}
      countIncomplete={false}
      onOpenResource={onOpenResource}
    />,
  );

  fireEvent.click(screen.getByRole("button", { name: /1 file changed/ }));
  fireEvent.click(
    screen.getByRole("button", { name: "Review Root / src/a.ts in Changes" }),
  );
  expect(onOpenResource).not.toHaveBeenCalled();
  expect(useAgentChangesState.getState()).toMatchObject({
    selected: true,
    options: {
      scope: "thisTurn",
      focusResourceKey: resourceKey({
        rootId: "root-a",
        relativePath: "src/a.ts",
      }),
    },
  });

  fireEvent.click(
    screen.getByRole("button", { name: "Open diff Root / src/a.ts" }),
  );
  expect(onOpenResource).toHaveBeenCalledOnce();
});

it("scopes per-turn Review to thisChat focused on that turn's file when a later read-only turn exists", () => {
  const page = snapshotPage();
  const followUp = {
    ...page.turns[0],
    id: "turn-2" as never,
    ordinal: 2,
    state: "running" as const,
    terminalAt: null,
    items: [],
  };
  const multiTurnPage = { ...page, turns: [page.turns[0], followUp] };
  const onOpenResource = vi.fn();

  render(
    <TurnEditSummary
      page={multiTurnPage}
      turn={page.turns[0]}
      rootLabels={{ "root-a": "Root" }}
      countIncomplete={false}
      onOpenResource={onOpenResource}
    />,
  );

  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  expect(onOpenResource).not.toHaveBeenCalled();
  expect(useAgentChangesState.getState()).toMatchObject({
    selected: true,
    options: {
      scope: "thisChat",
      focusResourceKey: resourceKey({
        rootId: "root-a",
        relativePath: "src/a.ts",
      }),
    },
  });
});

it("scrolls an expanded card into view so its actions aren't left under the composer", () => {
  render(<TurnEditSummary page={snapshotPage()} />);
  const reveal = vi.fn();
  screen.getByRole("region").scrollIntoView = reveal;
  fireEvent.click(screen.getByRole("button", { name: /1 file changed/ }));
  expect(reveal).toHaveBeenCalledWith({ block: "nearest" });
});
