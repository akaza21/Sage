import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import {
  seedSnapshotOwner,
  snapshotRef,
} from "../../features/chat/state/agentDiff.fixture";
import { useWorkbenchStore } from "../../app/store";
import { clearAcpProjectionRegistry } from "../../features/chat/acp/state/acpProjectionRegistry";
import { AgentTaskHeader } from "./AgentTaskHeader";
import { AgentToolsContext } from "./AgentToolsProvider";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import { openAgentArtifact } from "../../features/chat/state/openAgentArtifact";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import { useAgentPaneViews } from "../../shared/state/agentPaneViews";
import { useChatArtifactsStore } from "../../shared/state/chatArtifactsStore";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { chatTab, harness } from "../../test/__tests__/factories";

vi.mock("../../features/chat/state/openAgentArtifact", () => ({
  openAgentArtifact: vi.fn(),
}));

const initial = useWorkbenchStore.getState();

it("counts deleted display resources without offering them as file outputs", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing changes");
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    turns: [
      {
        ...page.turns[0],
        items: [
          {
            ...item,
            payload: {
              ...item.payload,
              changes: [
                {
                  ...item.payload.changes[0],
                  pairState: undefined,
                  snapshotRevision: undefined,
                  contentDigest: undefined,
                  oldBytes: undefined,
                  newBytes: undefined,
                  operation: "deleted",
                  resource: {
                    kind: "unavailable",
                    reason: "missing",
                    label: "deleted.ts",
                    displayResource: {
                      rootId: "root-a",
                      relativePath: "deleted.ts",
                    },
                  },
                },
              ],
            },
          },
        ],
      },
    ],
  });
  render(
    <AgentTaskHeader
      tab={chatTab({ id: page.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const changed = await screen.findByRole("region", { name: "Changed files" });
  expect(changed).toHaveTextContent("1");
  expect(screen.queryByRole("button", { name: /Open.*deleted.ts/ })).toBeNull();
});
afterEach(() => {
  useAgentChangesState.getState().close();
  useSubagentPaneStore.getState().clear();
  clearAcpProjectionRegistry();
  useWorkbenchStore.setState(initial, true);
});

it("keeps Outputs from earlier sessions of this chat enabled and disables unregistered foreign sessions", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing changes");
  const createdTurn = {
    ...page.turns[0],
    items: [
      {
        ...item,
        payload: {
          ...item.payload,
          changes: item.payload.changes.map((change) => ({
            ...change,
            operation: "created",
          })),
        },
      } as AcpItem,
    ],
  };
  const nextSession = {
    ...page.sessions[0],
    id: "next-session" as AcpChatPage["sessions"][number]["id"],
    bindingId: "claude-code" as AcpChatPage["sessions"][number]["bindingId"],
    modelId: "claude-opus" as AcpChatPage["sessions"][number]["modelId"],
  };
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    currentSessionId: nextSession.id,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    sessions: [...page.sessions, nextSession],
    turns: [createdTurn],
  } as AcpChatPage);
  render(
    <AgentTaskHeader
      tab={chatTab({ id: snapshotRef.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const sameChatOutput = await screen.findByRole("button", {
    name: "Open output src/a.ts",
  });
  expect(sameChatOutput).toBeEnabled();

  // If a turn belongs to a session not registered on this chat, Overview drops it.
  act(() => {
    projection.getState().applyAuthoritativePage(scope, {
      ...page,
      currentSessionId: nextSession.id,
      projectionRevision: "3" as AcpChatPage["projectionRevision"],
      sessions: [nextSession],
      turns: [createdTurn],
    } as AcpChatPage);
  });
  expect(
    screen.queryByRole("button", { name: "Open output src/a.ts" }),
  ).toBeNull();
});
it("lists edited files through Changes rather than pretending updates are created outputs", async () => {
  seedSnapshotOwner();
  const launch = vi.fn();
  render(
    <AgentToolsContext
      value={{ launch, chatAvailable: true, terminalAvailable: false }}
    >
      <AgentTaskHeader
        tab={chatTab({ id: snapshotRef.chatId })}
        chatCount={1}
        snapshot={null}
      />
    </AgentToolsContext>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const changedSection = await screen.findByRole("region", {
    name: "Changed files",
  });
  expect(changedSection).toHaveTextContent("1");
  // Overview is strictly session status: no launcher Open buttons inside it.
  expect(screen.queryByRole("region", { name: "Open" })).toBeNull();
  expect(screen.queryByRole("region", { name: "Background tasks" })).toBeNull();
  expect(screen.queryByRole("button", { name: /^Open output/ })).toBeNull();
  expect(
    within(changedSection).getByRole("button", { name: "Diff src/a.ts" }),
  ).toBeVisible();
});

it("selects an output instead of leaving Changes in front", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing changes");
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    turns: [
      {
        ...page.turns[0],
        items: [
          {
            ...item,
            payload: {
              ...item.payload,
              changes: item.payload.changes.map((change) => ({
                ...change,
                operation: "created",
              })),
            },
          } as AcpItem,
        ],
      },
    ],
  });
  useAgentChangesState.getState().show(snapshotRef, 1);
  useSubagentPaneStore
    .getState()
    .show({ owner: snapshotRef, itemId: "child", agentKey: "child" });
  vi.mocked(openAgentArtifact).mockResolvedValue(true);
  render(
    <AgentTaskHeader
      tab={chatTab({ id: snapshotRef.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  fireEvent.click(
    await screen.findByRole("button", { name: "Open output src/a.ts" }),
  );
  await screen.findByRole("button", { name: "Overview" });
  expect(openAgentArtifact).toHaveBeenCalledWith(
    expect.objectContaining({ target: "diff" }),
  );
  expect(useAgentChangesState.getState().selected).toBe(false);
  expect(useSubagentPaneStore.getState().selected).toBe(false);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("lists historical browser sources without rebinding them to the current session", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    turns: [
      {
        ...page.turns[0],
        browserOperations: [
          {
            projectId: page.projectId,
            chatId: page.chatId,
            sessionId: page.currentSessionId,
            turnId: page.turns[0].id,
            origin: "https://example.com",
            tabId: "historical-browser",
          },
        ],
      },
    ],
  } as unknown as AcpChatPage);
  const activateTab = vi.fn();
  useWorkbenchStore.setState({ activateTab });
  render(
    <AgentTaskHeader
      tab={chatTab({ id: snapshotRef.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(await screen.findByText("example.com")).toBeVisible();
  expect(
    screen.getByTitle("example.com - Recorded source; not a live browser link"),
  ).toBeVisible();
  expect(
    screen.queryByRole("button", { name: /source example.com/i }),
  ).toBeNull();
  expect(activateTab).not.toHaveBeenCalled();
});

// Background processes render through the transcript's lazy notice and
// conversation chunks; load them once so these tests read content, not the
// first transform of those modules.
beforeAll(async () => {
  await import("../../features/chat/acp/controls/SessionNoticeStrip");
  await import("../../features/chat/conversation/ConversationActions");
});

it("lists the session's background tasks under Background tasks with a count", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const row = (key: string, label: string, state: string) => ({
    key: key.repeat(24),
    kind: "backgroundTask",
    label,
    state,
    progress: null,
    stoppable: true,
  });
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    sessionSurface: {
      activities: [
        row("a", "Serve the docs", "running"),
        row("b", "Run the build", "completed"),
      ],
    },
  });
  render(
    <AgentTaskHeader
      tab={chatTab({ id: page.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const processes = await screen.findByRole("region", {
    name: "Background tasks",
  });
  expect(await within(processes).findByText("Serve the docs")).toBeVisible();
  expect(within(processes).getByText("Run the build")).toBeVisible();
  expect(
    within(processes).getAllByRole("button", { name: "Stop" }),
  ).toHaveLength(1);
  expect(within(processes).queryByText(/No background processes/)).toBeNull();
  expect(processes.querySelector(".agent-overview__badge")).toHaveTextContent(
    "2",
  );
});

it("offers one Stop for a running background subagent and drops it once it ends", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const row = (key: string, label: string, state: string) => ({
    key: key.repeat(24),
    kind: "subagent",
    label,
    state,
    progress: null,
    stoppable: true,
  });
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    sessionSurface: {
      activities: [
        row("a", "Find the model source", "running"),
        row("b", "Read the docs", "completed"),
      ],
    },
  });
  render(
    <AgentTaskHeader
      tab={chatTab({ id: page.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const processes = await screen.findByRole("region", {
    name: "Background tasks",
  });
  expect(
    await within(processes).findByText("Subagent: Find the model source"),
  ).toBeVisible();
  expect(within(processes).queryByText(/Read the docs/)).toBeNull();
  const dialog = screen.getByRole("dialog", { name: "Overview" });
  expect(within(dialog).getAllByRole("button", { name: "Stop" })).toHaveLength(
    1,
  );
});

it("shows live Overview trigger badge, inline changed files + View all, active background chats, and PR links", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing changes");
  const extraChangeItems = Array.from({ length: 10 }, (_, idx) => ({
    ...item,
    id: `item-${idx}` as AcpItem["id"],
    ordinal: idx + 1,
    payload: {
      ...item.payload,
      changes: [
        {
          ...item.payload.changes[0],
          operation: idx === 0 ? ("created" as const) : ("updated" as const),
          additions: idx + 1,
          deletions: idx,
          resource: {
            kind: "resource" as const,
            resource: { rootId: "root-a", relativePath: `src/file-${idx}.ts` },
          },
        },
      ],
    },
  })) as AcpItem[];
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "3" as AcpChatPage["projectionRevision"],
    turns: [
      {
        ...page.turns[0],
        items: [
          ...extraChangeItems,
          {
            id: "pr-msg",
            projectId: page.projectId,
            chatId: page.chatId,
            sessionId: page.currentSessionId,
            turnId: page.turns[0].id,
            runtimeEpoch: "1",
            ordinal: 20,
            origin: "primary",
            activityId: null,
            lifecycle: "completed",
            revision: "1",
            createdAt: 2,
            updatedAt: 2,
            terminalAt: 2,
            kind: "text",
            toolState: null,
            payload: {
              role: "assistant",
              text: "Opened https://github.com/acme/sage/pull/42 and https://github.com/acme/sage/pull/42.",
            },
          } as unknown as AcpItem,
        ],
      },
    ],
  });
  const activateTab = vi.fn().mockResolvedValue(undefined);
  useWorkbenchStore.setState({
    activateTab,
    tabs: [
      chatTab({ id: page.chatId, title: "Current Chat" }),
      chatTab("chat:bg-1", {
        title: "Background Worker",
        position: 1,
        status: "working",
      }),
    ],
  });
  const launch = vi.fn();
  vi.mocked(openAgentArtifact).mockResolvedValue(true);
  render(
    <AgentToolsContext
      value={{ launch, chatAvailable: true, terminalAvailable: false }}
    >
      <AgentTaskHeader
        tab={chatTab({ id: page.chatId, title: "Current Chat" })}
        chatCount={2}
        snapshot={null}
      />
    </AgentToolsContext>,
  );

  const trigger = screen.getByRole("button", { name: "Overview" });
  expect(trigger).toHaveTextContent("11");
  fireEvent.click(trigger);

  const changedSection = await screen.findByRole("region", {
    name: "Changed files",
  });
  expect(
    within(changedSection).getAllByRole("button", { name: /^Diff / }),
  ).toHaveLength(6);
  expect(
    within(changedSection).getByRole("button", { name: "Diff src/file-0.ts" }),
  ).toHaveTextContent("+1 -0");
  fireEvent.click(
    within(changedSection).getByRole("button", {
      name: "View all 10 changes",
    }),
  );
  expect(launch).toHaveBeenCalledWith("changes", page.chatId);

  fireEvent.click(trigger);
  const bgSection = await screen.findByRole("region", {
    name: "Active background chats",
  });
  fireEvent.click(
    within(bgSection).getByRole("button", {
      name: "Jump to Background Worker",
    }),
  );
  expect(activateTab).toHaveBeenCalledWith("chat:bg-1");

  fireEvent.click(trigger);
  const openBrowser = vi
    .spyOn(useWorkbenchStore.getState(), "openBrowser")
    .mockResolvedValue();
  const prSection = await screen.findByRole("region", {
    name: "Pull requests",
  });
  expect(
    within(prSection).getAllByRole("button", { name: /^Open PR / }),
  ).toHaveLength(1);
  fireEvent.click(
    within(prSection).getByRole("button", { name: "Open PR acme/sage#42" }),
  );
  expect(openBrowser).toHaveBeenCalledWith(
    "https://github.com/acme/sage/pull/42",
    "chat-a",
  );
});

it("lists chat artifacts in the Overview popover and opens them in the right pane", async () => {
  const projection = seedSnapshotOwner();
  const { page } = projection.getState();
  if (!page) throw new Error("Missing page");
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
  useChatArtifactsStore.setState({
    artifactsByChat: {
      [page.chatId]: [
        {
          id: "ovr-art-1",
          projectId: page.projectId,
          chatId: page.chatId,
          turnId: "t-1",
          title: "Architecture Spec",
          kind: "markdown",
          summary: "Spec",
          actionable: false,
          version: 2,
          unresolvedAnnotationCount: 1,
          resolvedAnnotationCount: 0,
          createdAt: 100,
          updatedAt: 200,
          filePath: null,
        },
      ],
    },
    autoOpenArtifacts: true,
    preferencesLoaded: true,
  });

  render(
    <AgentTaskHeader
      tab={chatTab({ id: page.chatId, title: "Current Chat" })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const section = await screen.findByRole("region", { name: "Artifacts" });
  const btn = within(section).getByRole("button", {
    name: "Open artifact Architecture Spec",
  });
  expect(btn).toHaveTextContent("v2 · 1 open");
  fireEvent.click(btn);
  expect(useAgentPaneViews.getState().views).toEqual([
    expect.objectContaining({
      chatId: page.chatId,
      kind: "artifact",
      title: "Architecture Spec",
      source: "ovr-art-1",
    }),
  ]);
  useChatArtifactsStore.setState({ artifactsByChat: {} });
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
});

it("shows live Step X of Y header pill, interactive Progress timeline, keyboard nav, turn jump, Ask about step, and Used in this session", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");

  const planItem = (
    revision: string,
    entries: readonly { label: string; state: string }[],
  ) =>
    ({
      id: "plan-item-1",
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: page.currentSessionId,
      turnId: page.turns[0].id,
      runtimeEpoch: "1",
      ordinal: 2,
      origin: "primary",
      activityId: null,
      lifecycle: "completed",
      revision,
      createdAt: 2,
      updatedAt: 3,
      terminalAt: 3,
      kind: "plan",
      toolState: null,
      payload: { entries },
    }) as unknown as AcpItem;

  useWorkbenchStore.setState({
    tabs: [chatTab({ id: page.chatId, title: "Progress Chat" })],
    activeTabId: page.chatId,
    harnesses: [
      harness({
        id: "harness-codex",
        name: "Codex",
        description: "Codex CLI",
        bindingId: "codex",
      }),
    ],
  });

  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    projectionRevision: "4" as AcpChatPage["projectionRevision"],
    sessions: [
      {
        ...page.sessions[0],
        bindingId: "codex" as never,
        modelId: "gpt-5.3-codex" as never,
      },
    ],
    turns: [
      {
        ...page.turns[0],
        items: [
          ...page.turns[0].items,
          planItem("1", [
            { label: "Audit existing files", state: "completed" },
            { label: "Wire Progress timeline", state: "inProgress" },
            { label: "Verify accessibility", state: "pending" },
          ]),
        ],
      },
    ],
  });

  // Render an originating turn element to verify scroll + highlight behavior.
  const turnEl = document.createElement("section");
  turnEl.className = "acp-turn";
  turnEl.setAttribute("data-turn-id", page.turns[0].id);
  const scrollIntoView = vi.fn();
  turnEl.scrollIntoView = scrollIntoView;
  document.body.appendChild(turnEl);

  try {
    render(
      <AgentTaskHeader
        tab={chatTab({ id: page.chatId, title: "Progress Chat" })}
        chatCount={1}
        snapshot={null}
      />,
    );

    const trigger = screen.getByRole("button", { name: "Overview" });
    expect(await within(trigger).findByText("Step 2 of 3")).toBeVisible();

    // Clicking the compact transcript chip dispatches sage:open-overview.
    fireEvent(
      window,
      new CustomEvent("sage:open-overview", { detail: page.chatId }),
    );

    const progressRegion = await screen.findByRole("region", {
      name: "Progress",
    });
    expect(progressRegion).toHaveTextContent("1 of 3 completed");
    expect(
      within(progressRegion).getByRole("progressbar", {
        name: "Task progress",
      }),
    ).toHaveAttribute("aria-valuenow", "1");

    const stepButtons = within(progressRegion)
      .getAllByRole("button")
      .filter((btn) => btn.classList.contains("overview-progress__step-btn"));
    expect(stepButtons).toHaveLength(3);
    expect(stepButtons[1]).toHaveAttribute("aria-current", "step");

    // Keyboard navigation between steps (ArrowDown / Home / End).
    stepButtons[0]!.focus();
    fireEvent.keyDown(stepButtons[0]!, { key: "ArrowDown" });
    expect(stepButtons[1]).toHaveFocus();
    fireEvent.keyDown(stepButtons[1]!, { key: "End" });
    expect(stepButtons[2]).toHaveFocus();
    fireEvent.keyDown(stepButtons[2]!, { key: "Home" });
    expect(stepButtons[0]).toHaveFocus();

    // Session card shows formatted harness/model + workspace folder.
    const sessionRegion = screen.getByRole("region", {
      name: "Session",
    });
    expect(sessionRegion).toHaveTextContent("Codex · GPT-5.3 Codex");

    // Clicking a step scrolls to and highlights the originating turn.
    fireEvent.click(stepButtons[1]!);
    expect(scrollIntoView).toHaveBeenCalledWith({
      behavior: "smooth",
      block: "center",
    });
    expect(turnEl).toHaveAttribute("data-progress-focus", "true");
    expect(screen.queryByRole("dialog", { name: "Overview" })).toBeNull();

    // Reopen and use "Ask about step" to populate the composer.
    fireEvent.click(trigger);
    const askBtn = await screen.findByRole("button", {
      name: "Ask about step: Wire Progress timeline",
    });
    fireEvent.click(askBtn);
    expect(
      useWorkbenchStore.getState().chatUiById[page.chatId]?.composerText,
    ).toBe('Regarding step "Wire Progress timeline": ');

    // Real-time update when all steps complete updates header pill to "3 / 3 done".
    act(() => {
      projection.getState().applyAuthoritativePage(scope, {
        ...projection.getState().page!,
        projectionRevision: "5" as AcpChatPage["projectionRevision"],
        turns: [
          {
            ...page.turns[0],
            items: [
              ...page.turns[0].items,
              planItem("2", [
                { label: "Audit existing files", state: "completed" },
                { label: "Wire Progress timeline", state: "completed" },
                { label: "Verify accessibility", state: "completed" },
              ]),
            ],
          },
        ],
      });
    });
    expect(await within(trigger).findByText("3 / 3 done")).toBeVisible();
  } finally {
    turnEl.remove();
  }
});

it("aggregates subagents and harnesses across multiple sessions in the same chat with top-4 See all collapse", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const spawnItem = (
    id: string,
    sessionId: string,
    key: string,
    label: string,
  ): AcpItem =>
    ({
      id,
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId,
      turnId: `turn-${id}`,
      ordinal: 1,
      kind: "collaboration",
      createdAt: 100,
      updatedAt: 120,
      payload: {
        operation: "spawnAgent",
        agentKeys: [key],
        receiverLabels: [label],
        agentStates: [[key, "completed"]],
      },
    }) as unknown as AcpItem;

  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    currentSessionId: "session-claude" as AcpChatPage["currentSessionId"],
    projectionRevision: "6" as AcpChatPage["projectionRevision"],
    sessions: [
      {
        ...page.sessions[0],
        id: "session-agy" as AcpChatPage["sessions"][number]["id"],
        bindingId:
          "antigravity" as AcpChatPage["sessions"][number]["bindingId"],
        modelId: "gemini-4-neon" as AcpChatPage["sessions"][number]["modelId"],
      },
      {
        ...page.sessions[0],
        id: "session-claude" as AcpChatPage["sessions"][number]["id"],
        bindingId:
          "claude-code" as AcpChatPage["sessions"][number]["bindingId"],
        modelId: "opus-5.5" as AcpChatPage["sessions"][number]["modelId"],
      },
    ],
    turns: [
      {
        ...page.turns[0],
        id: "turn-agy" as AcpChatPage["turns"][number]["id"],
        sessionId: "session-agy" as AcpChatPage["turns"][number]["sessionId"],
        items: [
          spawnItem("s1", "session-agy", "a1", "AGY Auditor 1"),
          spawnItem("s2", "session-agy", "a2", "AGY Auditor 2"),
          spawnItem("s3", "session-agy", "a3", "AGY Auditor 3"),
        ],
      },
      {
        ...page.turns[0],
        id: "turn-claude" as AcpChatPage["turns"][number]["id"],
        sessionId:
          "session-claude" as AcpChatPage["turns"][number]["sessionId"],
        items: [
          spawnItem("s4", "session-claude", "c1", "Claude Reviewer 1"),
          spawnItem("s5", "session-claude", "c2", "Claude Reviewer 2"),
        ],
      },
    ],
  } as AcpChatPage);

  render(
    <AgentTaskHeader
      tab={chatTab({ id: snapshotRef.chatId })}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const subagentsRegion = await screen.findByRole("region", {
    name: "Subagents",
  });
  expect(
    await within(subagentsRegion).findByText("AGY Auditor 1"),
  ).toBeVisible();
  expect(within(subagentsRegion).getByText("Claude Reviewer 1")).toBeVisible();
  expect(within(subagentsRegion).queryByText("Claude Reviewer 2")).toBeNull();
  fireEvent.click(
    within(subagentsRegion).getByRole("button", { name: "See all" }),
  );
  expect(within(subagentsRegion).getByText("Claude Reviewer 2")).toBeVisible();

  const sessionRegion = screen.getByRole("region", {
    name: "Session",
  });
  expect(within(sessionRegion).getByText(/Gemini 4 Neon/)).toBeVisible();
  expect(within(sessionRegion).getByText(/opus-5\.5/)).toBeVisible();
});

it("stops pulsing AgentHeaderProgressPill once the turn settles or fails", async () => {
  const { AgentHeaderProgressPill } = await import("./AgentTaskResources");
  const basePage = {
    projectId: "proj-1",
    chatId: "chat-plan",
    title: "Plan check",
    projectionRevision: "1" as AcpChatPage["projectionRevision"],
    currentSessionId: "s-plan" as NonNullable<AcpChatPage["currentSessionId"]>,
    sessions: [],
    turns: [
      {
        id: "t-1" as AcpChatPage["turns"][number]["id"],
        sessionId: "s-plan" as NonNullable<AcpChatPage["currentSessionId"]>,
        turnIndex: 0,
        state: "running" as const,
        prompt: "Check steps",
        startedAt: "10:00",
        items: [
          {
            id: "plan-1",
            kind: "plan" as const,
            sessionId: "s-plan" as NonNullable<AcpChatPage["currentSessionId"]>,
            payload: {
              entries: [
                { label: "Inspect", state: "inProgress" as const },
                { label: "Verify", state: "pending" as const },
              ],
            },
          },
        ],
      },
    ],
  } as unknown as AcpChatPage;

  const { container, rerender } = render(
    <AgentHeaderProgressPill page={basePage} />,
  );
  const pill = container.querySelector(
    ".agent-task-header__overview-progress",
  )!;
  expect(pill).toHaveAttribute("data-progress-state", "active");
  expect(pill).toHaveAttribute("data-progress-live", "true");
  expect(pill).toHaveTextContent("Step 1 of 2");

  rerender(
    <AgentHeaderProgressPill
      page={{
        ...basePage,
        turns: [
          {
            ...basePage.turns[0],
            state: "completed",
            items: [
              {
                ...basePage.turns[0].items[0],
                kind: "plan" as const,
                toolState: null,
                payload: {
                  entries: [
                    { label: "Inspect", state: "completed" as const },
                    { label: "Verify", state: "failed" as const },
                  ],
                },
              },
            ],
          },
        ],
      }}
    />,
  );
  expect(pill).toHaveAttribute("data-progress-state", "failed");
  expect(pill).toHaveAttribute("data-progress-live", "false");
  expect(pill).toHaveTextContent("1 / 2 · Failed");

  // A failed step while the plan's own turn is still running keeps pulsing.
  rerender(
    <AgentHeaderProgressPill
      page={{
        ...basePage,
        turns: [
          {
            ...basePage.turns[0],
            state: "running",
            items: [
              {
                ...basePage.turns[0].items[0],
                kind: "plan" as const,
                toolState: null,
                payload: {
                  entries: [
                    { label: "Inspect", state: "completed" as const },
                    { label: "Verify", state: "failed" as const },
                  ],
                },
              },
            ],
          },
        ],
      }}
    />,
  );
  expect(pill).toHaveAttribute("data-progress-state", "failed");
  expect(pill).toHaveAttribute("data-progress-live", "true");
  expect(pill).toHaveTextContent("1 / 2 · Failed");

  // A cancelled or failed terminal turn with an inProgress step renders stopped/failed, not active.
  rerender(
    <AgentHeaderProgressPill
      page={{
        ...basePage,
        turns: [
          {
            ...basePage.turns[0],
            state: "cancelled",
          },
        ],
      }}
    />,
  );
  expect(pill).toHaveAttribute("data-progress-state", "stopped");
  expect(pill).toHaveAttribute("data-progress-live", "false");
  expect(pill).toHaveTextContent("0 / 2 · Stopped");

  // Fallback plan from a settled session stays non-live even when the active session is running.
  rerender(
    <AgentHeaderProgressPill
      page={{
        ...basePage,
        currentSessionId: "s-active" as NonNullable<
          AcpChatPage["currentSessionId"]
        >,
        turns: [
          {
            ...basePage.turns[0],
            sessionId: "s-prior" as NonNullable<
              AcpChatPage["currentSessionId"]
            >,
            state: "completed",
          },
          {
            ...basePage.turns[0],
            id: "t-2" as AcpChatPage["turns"][number]["id"],
            sessionId: "s-active" as NonNullable<
              AcpChatPage["currentSessionId"]
            >,
            state: "running",
            items: [],
          },
        ],
      }}
    />,
  );
  expect(pill).toHaveAttribute("data-progress-state", "active");
  expect(pill).toHaveAttribute("data-progress-live", "false");
  expect(pill).toHaveTextContent("Step 1 of 2");
});
