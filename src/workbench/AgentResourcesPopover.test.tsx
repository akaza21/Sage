import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { seedSnapshotOwner, snapshotRef } from "../app/agentDiff.fixture";
import { useWorkbenchStore } from "../app/store";
import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import { AgentTaskHeader } from "./AgentTaskHeader";
import { AgentToolsContext } from "./AgentToolsProvider";
import { useAgentChangesState } from "./agentChangesState";
import { openAgentArtifact } from "../app/openAgentArtifact";
import { useSubagentPaneStore } from "../app/subagentPaneStore";
import { useAgentPaneViews } from "./agentPaneViews";
import { useChatArtifactsStore } from "./chatArtifactsStore";
import type { AcpChatPage, AcpItem } from "../domain/acp";

vi.mock("../app/openAgentArtifact", () => ({ openAgentArtifact: vi.fn() }));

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
      tab={{
        id: page.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(
    await screen.findByRole("button", { name: "Changes" }),
  ).toHaveTextContent("1");
  expect(screen.queryByRole("button", { name: /Open.*deleted.ts/ })).toBeNull();
});
afterEach(() => {
  cleanup();
  useAgentChangesState.getState().close();
  useSubagentPaneStore.getState().clear();
  clearAcpProjectionRegistry();
  useWorkbenchStore.setState(initial, true);
});

it("disables retained Outputs from an earlier session with an explanation", async () => {
  const projection = seedSnapshotOwner();
  const { page, scope } = projection.getState();
  if (!page || !scope) throw new Error("Missing page");
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing changes");
  projection.getState().applyAuthoritativePage(scope, {
    ...page,
    currentSessionId: "next-session" as AcpChatPage["currentSessionId"],
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    sessions: [
      ...page.sessions,
      {
        ...page.sessions[0],
        id: "next-session" as AcpChatPage["sessions"][number]["id"],
      },
    ],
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
  } as AcpChatPage);
  render(
    <AgentTaskHeader
      tab={{
        id: snapshotRef.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
      chatCount={1}
      snapshot={null}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  const output = await screen.findByRole("button", {
    name: "Open output src/a.ts",
  });
  expect(output).toBeDisabled();
  expect(output).toHaveAttribute(
    "title",
    "This output belongs to an earlier session and cannot be opened here.",
  );
});
it("lists edited files through Changes rather than pretending updates are created outputs", async () => {
  seedSnapshotOwner();
  const launch = vi.fn();
  render(
    <AgentToolsContext
      value={{ launch, chatAvailable: true, terminalAvailable: false }}
    >
      <AgentTaskHeader
        tab={{
          id: snapshotRef.chatId,
          kind: "chat",
          title: "Chat",
          position: 0,
          pinned: false,
          dirty: false,
        }}
        chatCount={1}
        snapshot={null}
      />
    </AgentToolsContext>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Overview" }));
  expect(
    await screen.findByRole("button", { name: "Changes" }),
  ).toHaveTextContent("1");
  expect(screen.queryByRole("region", { name: "Background tasks" })).toBeNull();
  expect(screen.queryByRole("button", { name: /^Open output/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(launch).toHaveBeenCalledWith("changes", snapshotRef.chatId);
  expect(screen.queryByRole("dialog")).toBeNull();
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
      tab={{
        id: snapshotRef.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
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
      tab={{
        id: snapshotRef.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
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
  await import("../features/chat/acp/SessionNoticeStrip");
  await import("../features/chat/ConversationActions");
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
      tab={{
        id: page.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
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
      tab={{
        id: page.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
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
      {
        id: page.chatId,
        kind: "chat",
        title: "Current Chat",
        position: 0,
        pinned: false,
        dirty: false,
      },
      {
        id: "chat:bg-1",
        kind: "chat",
        title: "Background Worker",
        position: 1,
        pinned: false,
        dirty: false,
        status: "working",
      },
    ],
  });
  const launch = vi.fn();
  vi.mocked(openAgentArtifact).mockResolvedValue(true);
  render(
    <AgentToolsContext
      value={{ launch, chatAvailable: true, terminalAvailable: false }}
    >
      <AgentTaskHeader
        tab={{
          id: page.chatId,
          kind: "chat",
          title: "Current Chat",
          position: 0,
          pinned: false,
          dirty: false,
        }}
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
  ).toHaveLength(8);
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
      tab={{
        id: page.chatId,
        kind: "chat",
        title: "Current Chat",
        position: 0,
        pinned: false,
        dirty: false,
      }}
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
