import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { AcpItem, TurnProjection } from "../../../domain/acp";
import { snapshotPage } from "../../../app/agentDiff.fixture";
import { acpBackgroundTerminals } from "../../../services/acpBackgroundTerminals";
import { acpDesktop } from "../../../services/acpDesktop";
import { resourceKey } from "../../../domain/resourceIdentity";
import { useAgentChangesState } from "../../../workbench/agentChangesState";
import { AcpChatPresentation } from "./AcpChatPresentation";
import * as fileChip from "./chatFileChip";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it.each([
  [7, 4, "+11-5", "+7", "+4"],
  [800000, 800000, "+1600000-5", "+999+", "+999+"],
] as const)(
  "sums latest-revision row totals (%s, %s) in the pill and opens those same diffs",
  async (
    firstAdditions,
    secondAdditions,
    totalLabel,
    firstLabel,
    secondLabel,
  ) => {
    const page = snapshotPage();
    const original = page.turns[0];
    const saved = original.items[0];
    if (saved.kind !== "fileChangeDiff") throw new Error("Expected edit");
    const latest = {
      ...original,
      id: "latest" as never,
      ordinal: 2,
      items: [
        {
          ...saved,
          turnId: "latest" as never,
          payload: {
            ...saved.payload,
            changes: [
              {
                ...saved.payload.changes[0],
                additions: firstAdditions,
                deletions: 2,
              },
            ],
          },
        },
        {
          ...saved,
          id: "second" as never,
          turnId: "latest" as never,
          ordinal: 2,
          payload: {
            ...saved.payload,
            changes: [
              {
                ...saved.payload.changes[0],
                additions: secondAdditions,
                deletions: 3,
                resource: {
                  kind: "resource" as const,
                  resource: { rootId: "root-a", relativePath: "src/b.ts" },
                },
              },
            ],
          },
        },
      ],
    };
    page.turns = [original, latest];
    const open = vi.fn();
    render(
      <AcpChatPresentation
        page={page}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
        editSummaryContainer={document.body}
        onOpenResource={open}
      />,
    );
    const pill = await screen.findByRole("button", { name: /2 files changed/ });
    expect(within(pill).getByLabelText("Line changes")).toHaveTextContent(
      totalLabel,
    );
    fireEvent.click(pill);
    for (const [name, additions, deletions, itemId] of [
      ["a.ts", firstLabel, 2, saved.id],
      ["b.ts", secondLabel, 3, "second"],
    ] as const) {
      const row = screen.getByText(name).closest("li")!;
      expect(row).toHaveTextContent(additions);
      expect(row).toHaveTextContent(`-${deletions}`);
      fireEvent.click(within(row).getByRole("button", { name: /Open diff/ }));
      expect(open).toHaveBeenLastCalledWith(
        expect.anything(),
        "diff",
        expect.anything(),
        expect.objectContaining({ turnId: "latest", itemId }),
      );
    }
  },
);

it("keeps the real expanded summary asleep on unrelated presentation renders", async () => {
  const props = {
    page: snapshotPage(),
    hasEarlier: false,
    loadingEarlier: false,
    historyError: null,
    projectRoots: [],
    retentionIncomplete: false,
    onOpenResource: vi.fn(),
    editSummaryContainer: document.body,
  };
  const { rerender } = render(<AcpChatPresentation {...props} />);
  fireEvent.click(
    await screen.findByRole("button", { name: /1 file changed/ }),
  );
  const names = vi.spyOn(fileChip, "chatFileChipBasename");
  rerender(
    <AcpChatPresentation
      {...props}
      projectRoots={[]}
      historyError="History refresh failed"
    />,
  );
  expect(names).not.toHaveBeenCalled();
  expect(screen.getByText("a.ts")).toBeVisible();
  rerender(
    <AcpChatPresentation
      {...props}
      page={{ ...props.page, turns: [{ ...props.page.turns[0] }] }}
    />,
  );
  expect(names).toHaveBeenCalled();
});

it.each([
  [null, null],
  [null, 0],
  [0, null],
] as const)(
  "renders unknown totals independently without placeholders (%s, %s)",
  async (additions, deletions) => {
    const page = snapshotPage();
    const edit = page.turns[0].items[0];
    if (edit.kind !== "fileChangeDiff") throw new Error("Expected edit");
    edit.payload = {
      ...edit.payload,
      changes: [{ ...edit.payload.changes[0], additions, deletions }],
    };
    render(
      <AcpChatPresentation
        page={page}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
        editSummaryContainer={document.body}
      />,
    );
    const header = await screen.findByRole("button", {
      name: /1 file changed/,
    });
    const totals = within(header).queryByLabelText("Line changes");
    if (additions === null && deletions === null) expect(totals).toBeNull();
    else {
      expect(totals).toHaveTextContent(additions === null ? "-0" : "+0");
      expect(totals?.children).toHaveLength(1);
    }
  },
);

it("keeps prior-session rows visible but entirely noninteractive", async () => {
  const page = snapshotPage();
  const current = page.turns[0];
  const saved = current.items[0];
  if (saved.kind !== "fileChangeDiff") throw new Error("Expected saved edit");
  page.sessions = [
    ...page.sessions,
    { ...page.sessions[0], id: "previous" as never },
  ];
  page.turns = [
    {
      ...current,
      id: "archived" as never,
      sessionId: "previous" as never,
      items: [
        {
          ...saved,
          turnId: "archived" as never,
          sessionId: "previous" as never,
          payload: {
            ...saved.payload,
            changes: [
              {
                ...saved.payload.changes[0],
                resource: {
                  kind: "resource",
                  resource: {
                    rootId: "root-a",
                    relativePath: "src/archived.ts",
                  },
                },
              },
            ],
          },
        },
      ],
    },
    current,
  ];
  render(
    <AcpChatPresentation
      page={page}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
      editSummaryContainer={document.body}
      onOpenResource={vi.fn()}
    />,
  );
  const turn1 = screen.getByRole("region", { name: "Turn 1" });
  const turn2 = screen.getByRole("region", { name: "Turn 2" });
  fireEvent.click(
    await within(turn1).findByRole("button", { name: /1 file changed/ }),
  );
  fireEvent.click(
    await within(turn2).findByRole("button", { name: /1 file changed/ }),
  );
  expect(within(turn1).queryByRole("button", { name: "Review" })).toBeNull();
  const archived = within(turn1).getByText("archived.ts").closest("li")!;
  expect(within(archived).queryAllByRole("button")).toHaveLength(0);
  const active = within(turn2).getByText("a.ts").closest("li")!;
  expect(
    within(active).getByRole("button", { name: /Open diff/ }),
  ).toBeEnabled();
});

it("renders the chat's file summary in the transcript once a dock exists, never in the dock", async () => {
  const props = {
    page: snapshotPage(),
    hasEarlier: false,
    loadingEarlier: false,
    historyError: null,
    projectRoots: [],
    retentionIncomplete: false,
  };
  const { container, rerender } = render(<AcpChatPresentation {...props} />);
  expect(
    screen.queryByRole("region", { name: "Files edited in this chat" }),
  ).toBeNull();
  const anchor = document.createElement("div");
  container.append(anchor);
  rerender(<AcpChatPresentation {...props} editSummaryContainer={anchor} />);
  const card = await screen.findByRole("region", {
    name: "Files edited in this chat",
  });
  expect(card).toBeVisible();
  expect(anchor).not.toContainElement(card);
  rerender(<AcpChatPresentation {...props} />);
  expect(
    screen.queryByRole("region", { name: "Files edited in this chat" }),
  ).toBeNull();
});

it("opens the originating saved Diff and records only the chosen retained Turn review", async () => {
  const page = snapshotPage();
  const original = page.turns[0];
  const saved = original.items[0];
  if (saved.kind !== "fileChangeDiff")
    throw new Error("Expected a saved edit fixture");
  page.turns = [
    original,
    {
      ...original,
      id: "turn-b" as TurnProjection["id"],
      ordinal: 2,
      items: [
        {
          ...saved,
          id: "item-b" as AcpItem["id"],
          turnId: "turn-b" as AcpItem["turnId"],
          payload: {
            ...saved.payload,
            changes: [
              {
                ...saved.payload.changes[0],
                resource: {
                  kind: "resource",
                  resource: { rootId: "root-a", relativePath: "src/b.ts" },
                },
              },
            ],
          },
        } as AcpItem,
      ],
    } as TurnProjection,
  ];
  const open = vi.fn();
  const record = vi
    .spyOn(acpDesktop, "recordAgentEditDisposition")
    .mockResolvedValue({} as never);
  render(
    <AcpChatPresentation
      page={page}
      editSummaryContainer={document.body}
      onOpenResource={open}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[{ id: "root-a", name: "Root", ordinal: 0 }]}
      retentionIncomplete={false}
    />,
  );
  const turn1 = screen.getByRole("region", { name: "Turn 1" });
  const turn2 = screen.getByRole("region", { name: "Turn 2" });
  fireEvent.click(
    await within(turn1).findByRole("button", { name: /1 file changed/ }),
  );
  expect(
    await within(turn2).findByRole("button", { name: /1 file changed/ }),
  ).toBeVisible();
  fireEvent.click(
    within(turn1).getByRole("button", { name: "Open diff Root / src/a.ts" }),
  );
  expect(open).toHaveBeenCalledWith(
    { rootId: "root-a", relativePath: "src/a.ts" },
    "diff",
    { projectId: "project-a", chatId: "chat-a", sessionId: "session-a" },
    expect.objectContaining({ turnId: "turn-a", itemId: "item-a" }),
  );
  fireEvent.click(
    within(within(turn1).getByLabelText("Review turn 1")).getByRole("button", {
      name: "Mark reviewed",
    }),
  );
  await waitFor(() =>
    expect(record).toHaveBeenCalledExactlyOnceWith({
      projectId: "project-a",
      chatId: "chat-a",
      sessionId: "session-a",
      turnId: "turn-a",
      expectedRevision: "1",
      state: "accepted",
    }),
  );
});

it("shows the chat's changed files as a transcript card whose Review opens the Changes pane", async () => {
  useAgentChangesState.getState().close();
  const open = vi.fn();
  const dock = document.createElement("div");
  document.body.append(dock);
  const page = snapshotPage();
  const { container } = render(
    <AcpChatPresentation
      page={page}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
      editSummaryContainer={dock}
      onOpenResource={open}
    />,
  );
  const card = await within(container).findByRole("region", {
    name: "Files edited in this chat",
  });
  expect(dock).not.toContainElement(card);
  expect(
    within(card).getByRole("button", { name: /1 file changed/ }),
  ).toBeVisible();
  fireEvent.click(within(card).getByRole("button", { name: "Review" }));
  expect(open).not.toHaveBeenCalled();
  expect(useAgentChangesState.getState()).toMatchObject({
    selected: true,
    options: { scope: "thisTurn", focusResourceKey: null },
    owner: {
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: page.currentSessionId,
    },
  });
  useAgentChangesState.getState().close();
  dock.remove();
});

it("anchors changed-files card inside Turn 1 above a read-only follow-up Turn 2 (streaming and completed) and keeps DockTerminals in the dock", async () => {
  useAgentChangesState.getState().close();
  const page = snapshotPage();
  page.sessions = [
    {
      ...page.sessions[0],
      runtimeEpoch: "1" as never,
      capabilities: {
        ...page.sessions[0].capabilities,
        nativeBackgroundTerminals: true,
      },
    },
  ];
  vi.spyOn(acpBackgroundTerminals, "list").mockResolvedValue([
    {
      handle: "7",
      command: "npm run dev",
      cwd: {
        kind: "resource",
        resource: { rootId: "root-a" as never, relativePath: "web" },
      },
    },
  ]);

  const turn1 = page.turns[0];
  const makeFollowUp = (state: "running" | "completed"): TurnProjection => ({
    ...turn1,
    id: "turn-2" as TurnProjection["id"],
    ordinal: 2,
    state,
    terminalAt: state === "completed" ? 2_000 : null,
    items: [
      {
        id: "prompt-2" as AcpItem["id"],
        projectId: page.projectId,
        chatId: page.chatId,
        sessionId: turn1.sessionId,
        turnId: "turn-2" as AcpItem["turnId"],
        runtimeEpoch: turn1.runtimeEpoch,
        ordinal: 1,
        origin: "primary",
        activityId: null,
        revision: "1" as AcpItem["revision"],
        lifecycle: "completed",
        toolState: null,
        createdAt: 1_500,
        updatedAt: 1_500,
        terminalAt: 1_500,
        kind: "text",
        payload: { role: "user", text: "Explain what changed" },
      },
      {
        id: "answer-2" as AcpItem["id"],
        projectId: page.projectId,
        chatId: page.chatId,
        sessionId: turn1.sessionId,
        turnId: "turn-2" as AcpItem["turnId"],
        runtimeEpoch: turn1.runtimeEpoch,
        ordinal: 2,
        origin: "primary",
        activityId: null,
        revision: "1" as AcpItem["revision"],
        lifecycle: state === "completed" ? "completed" : "streaming",
        toolState: null,
        createdAt: 1_600,
        updatedAt: 1_700,
        terminalAt: state === "completed" ? 1_700 : null,
        kind: "text",
        payload: { role: "assistant", text: "Turn 1 updated src/a.ts." },
      },
    ],
  });

  const dock = document.createElement("div");
  document.body.append(dock);
  const open = vi.fn();
  const streamingPage = { ...page, turns: [turn1, makeFollowUp("running")] };
  const { rerender } = render(
    <AcpChatPresentation
      page={streamingPage}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[{ id: "root-a", name: "Root", ordinal: 0 }]}
      retentionIncomplete={false}
      editSummaryContainer={dock}
      onOpenResource={open}
    />,
  );

  const assertAnchoredAboveTurn2 = async () => {
    const turn1El = screen.getByRole("region", { name: "Turn 1" });
    const turn2El = screen.getByRole("region", { name: "Turn 2" });
    const cards = await screen.findAllByRole("region", {
      name: "Files edited in this chat",
    });
    expect(cards).toHaveLength(1);
    const card = cards[0]!;
    expect(turn1El).toContainElement(card);
    expect(turn2El).not.toContainElement(card);
    expect(dock).not.toContainElement(card);
    // Turn 2 MUST come AFTER Turn 1's changed-files card in DOM order.
    expect(
      card.compareDocumentPosition(turn2El) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    return card;
  };

  await assertAnchoredAboveTurn2();

  // DockTerminals still portals background terminals into editSummaryContainer.
  expect(
    await within(dock).findByText("Background terminals (1)"),
  ).toBeInTheDocument();

  // Complete Turn 2 (still read-only) and re-verify DOM order + single card.
  const completedPage = {
    ...page,
    turns: [turn1, makeFollowUp("completed")],
  };
  rerender(
    <AcpChatPresentation
      page={completedPage}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[{ id: "root-a", name: "Root", ordinal: 0 }]}
      retentionIncomplete={false}
      editSummaryContainer={dock}
      onOpenResource={open}
    />,
  );

  const card = await assertAnchoredAboveTurn2();
  fireEvent.click(within(card).getByRole("button", { name: "Review" }));
  expect(open).not.toHaveBeenCalled();
  expect(useAgentChangesState.getState()).toMatchObject({
    selected: true,
    options: {
      scope: "thisChat",
      focusResourceKey: resourceKey({
        rootId: "root-a",
        relativePath: "src/a.ts",
      }),
    },
    owner: {
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: page.currentSessionId,
    },
  });
  useAgentChangesState.getState().close();
  dock.remove();
});
