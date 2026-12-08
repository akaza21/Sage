import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentChangesState } from "../../shared/state/agentChangesState";

const previewBridge = vi.hoisted(() => ({
  discover: vi.fn(),
  health: vi.fn(),
  start: vi.fn(),
  stop: vi.fn(),
  subscribe: vi.fn(),
  available: vi.fn(),
}));

const childBridge = vi.hoisted(() => ({ read: vi.fn() }));

vi.mock("../../services/acpChildTranscript", () => ({
  getAcpChildTranscript: childBridge.read,
  subscribeChildProjectionChanges: async () => () => undefined,
}));

vi.mock("../../features/preview/api/previewDesktop", () => ({
  discoverPreviewTargets: previewBridge.discover,
  getPreviewHealth: previewBridge.health,
  previewDesktopAvailable: previewBridge.available,
  startPreviewTarget: previewBridge.start,
  stopPreviewTarget: previewBridge.stop,
}));

const nativeBrowser = vi.hoisted(() => ({
  open: vi.fn(),
  control: vi.fn(),
  popupPending: vi.fn(),
  popupOpen: vi.fn(),
  popupAck: vi.fn(),
}));
const browserEvents = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeEventMock(),
);

vi.mock("@tauri-apps/api/event", () => ({ listen: browserEvents.listen }));

vi.mock("../../ports/nativeBrowserPort", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  openBrowser: nativeBrowser.open,
  browserAgentControl: nativeBrowser.control,
  browserPopupPending: nativeBrowser.popupPending,
  browserOpenPopup: nativeBrowser.popupOpen,
  browserPopupAck: nativeBrowser.popupAck,
  closeBrowser: async () => undefined,
}));

vi.mock("../../services/acpDesktop", () => ({
  acpDesktop: { subscribePreviewProjectionChanges: previewBridge.subscribe },
}));

import { useState, type ComponentProps } from "react";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
  pinAcpProjectionIds,
} from "../../features/chat/acp/state/acpProjectionRegistry";
import { useAgentArtifactAdmissionStore } from "../../shared/state/agentArtifactAdmissionStore";
import {
  agentArtifactFollowRecordFor,
  useAgentArtifactFollowStore,
} from "../../shared/state/agentArtifactFollowStore";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useWorkbenchStore } from "../../app/store";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import type {
  AcpChatPage,
  AcpItem,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import type { PreviewProjectionChangedEvent } from "../../domain/previewProjection";
import { CollaborationItem } from "../../features/chat/acp/activity/CollaborationItem";
import { AgentTaskSubagentSummary } from "../agent/AgentTaskSubagentSummary";
import {
  applyBrowseIntent,
  clearBrowseSessions,
  setHarnessBrowseOwner,
  type HarnessBrowseOwner,
} from "../../shared/state/harnessBrowse";
import { usePreviewTargetLifetime } from "../../features/preview/usePreviewTargetLifetime";
import { settleLazyModules } from "../../test/settleLazyModules";
import { AgentArtifactPane as Pane } from "./AgentArtifactPane";
import { useAgentPaneViews } from "../../shared/state/agentPaneViews";
import { tab as makeTab, chatTab } from "../../test/__tests__/factories";
function AgentArtifactPane(props: ComponentProps<typeof Pane>) {
  const publish = usePreviewTargetLifetime();
  return <Pane {...props} onPreviewTargetChange={publish} />;
}

/** The "+" launcher's New page entry, which opens a browser tab. */
async function launcherBrowser() {
  fireEvent.click(screen.getByRole("button", { name: "New tab" }));
  return within(
    await screen.findByRole("region", { name: "New tab" }),
  ).findByRole("button", { name: "Browser tab" });
}

function mountArtifactHeader() {
  return render(<div />).container.firstElementChild as HTMLElement;
}

it("disables browser creation at capacity and explains it inside the pane", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  useWorkbenchStore.setState({
    tabs: Array.from({ length: 64 }, (_, position) =>
      makeTab({
        id: `browser-${position}`,
        kind: "browser",
        title: `Page ${position}`,
        position,
      }),
    ),
  });
  render(<AgentArtifactPane />);
  await settleLazyModules();
  expect(await launcherBrowser()).toBeDisabled();
  expect(
    within(screen.getByLabelText("Files & preview")).getByRole("status"),
  ).toHaveTextContent("Browser tab limit reached");
  expect(useWorkbenchStore.getState().error).toBeNull();
  act(() =>
    useWorkbenchStore.setState((state) => ({ tabs: state.tabs.slice(1) })),
  );
  expect(await launcherBrowser()).toBeEnabled();
  expect(screen.queryByText(/Browser tab limit reached/)).toBeNull();
});

const initialState = useWorkbenchStore.getState();
const focusedOwner = {
  projectId: "project-a",
  chatId: "chat-focused",
  sessionId: "session-a",
} as AgentArtifactOwner;
const previewOwner = {
  projectId: "project-a",
  projectGeneration: "0",
  transitionEpoch: 0,
  chatId: "chat-focused",
  sessionId: "session-a",
  runtimeEpoch: "3",
} as HarnessBrowseOwner;

function admit(tabId: string): void {
  useAgentArtifactAdmissionStore.getState().admit({
    owner: focusedOwner,
    tabId,
  });
}

function openPreviewSession(): void {
  applyBrowseIntent({
    owner: previewOwner,
    url: "http://127.0.0.1:5173/native",
  });
}

function pageWithEdit(): AcpChatPage {
  const item = {
    id: "item-a",
    projectId: "project-a",
    chatId: "chat-focused",
    sessionId: "session-a",
    turnId: "turn-a",
    runtimeEpoch: "3",
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 1,
    updatedAt: 1,
    terminalAt: 1,
    kind: "fileChangeDiff",
    toolState: null,
    payload: {
      changes: [
        {
          resource: {
            kind: "resource",
            resource: { rootId: "root-a", relativePath: "src/app.ts" },
          },
          operation: "updated",
          originalResource: null,
          summary: "edited",
          additions: 3,
          deletions: 1,
        },
      ],
      truncated: false,
    },
  } as unknown as AcpItem;
  return {
    projectId: "project-a",
    chatId: "chat-focused",
    title: "Focused",
    projectionRevision: "8",
    currentSessionId: "session-a",
    sessions: [{ id: "session-a", ordinal: 1, runtimeEpoch: "3" }],
    turns: [
      {
        id: "turn-a",
        sessionId: "session-a",
        runtimeEpoch: "3",
        ordinal: 2,
        state: "completed",
        revision: "1",
        createdAt: 1,
        updatedAt: 2,
        terminalAt: 2,
        items: [item],
        activities: [],
      },
    ],
    nextCursor: null,
  } as unknown as AcpChatPage;
}

function seedFocusedPage(): void {
  pinAcpProjectionIds(["chat-focused"]);
  const store = acpProjectionStoreFor("chat-focused");
  const scope = {
    projectId: "project-a" as SageProjectId,
    projectGeneration: "0" as ProjectGeneration,
    chatId: "chat-focused" as SageChatId,
  };
  store.getState().activateScope(scope);
  expect(store.getState().applyAuthoritativePage(scope, pageWithEdit())).toBe(
    "accepted",
  );
}

beforeEach(() => {
  nativeBrowser.open.mockReset();
  nativeBrowser.control.mockReset().mockResolvedValue(null);
  nativeBrowser.popupPending.mockReset().mockResolvedValue([]);
  nativeBrowser.popupOpen.mockReset();
  nativeBrowser.popupAck.mockReset().mockResolvedValue(undefined);
  childBridge.read.mockReset();
  childBridge.read.mockResolvedValue({
    kind: "current",
    retentionLimited: false,
    turns: [],
  });
  previewBridge.discover.mockReset();
  previewBridge.health.mockReset();
  previewBridge.start.mockReset();
  previewBridge.stop.mockReset();
  previewBridge.subscribe.mockReset();
  previewBridge.available.mockReset();
  previewBridge.discover.mockResolvedValue({ targets: [], truncated: false });
  previewBridge.health.mockResolvedValue({ healthy: true, origin: null });
  previewBridge.start.mockResolvedValue(undefined);
  previewBridge.stop.mockResolvedValue(undefined);
  previewBridge.subscribe.mockResolvedValue(vi.fn());
  previewBridge.available.mockReturnValue(true);
  useAgentArtifactFollowStore.getState().clear();
  useSubagentPaneStore.getState().clear();
  seedFocusedPage();
  pinAgentChatOwner(focusedOwner.chatId);
  setHarnessBrowseOwner(previewOwner, ["chat-focused", "chat-second"]);
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "Project A", roots: [] },
    projectGeneration: 0,
    projectTransitioning: false,
    tabs: [
      chatTab("chat-focused", { title: "Focused" }),
      makeTab({
        id: "file:app",
        title: "app.ts",
        position: 1,
        resource: { rootId: "root-a", relativePath: "src/app.ts" },
      }),
      makeTab({
        id: "diff:other",
        kind: "diff",
        title: "other.ts",
        position: 2,
        resource: { rootId: "root-a", relativePath: "src/other.ts" },
      }),
    ],
    activeTabId: "chat-focused",
  });
});

afterEach(() => {
  window.dispatchEvent(new Event("pagehide"));
  clearBrowseSessions();
  useAgentChangesState.getState().close();
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  useAgentArtifactAdmissionStore.getState().clear();
  useAgentArtifactFollowStore.getState().clear();
  useSubagentPaneStore.getState().clear();
  useAgentPaneViews.setState({ views: [], selected: null, opened: 0 });
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
});

describe("Agent artifact file chips", () => {
  it("unmounts Changes when selecting a normal file tab", async () => {
    admit("file:app");
    render(<AgentArtifactPane expanded onExpandedChange={vi.fn()} />);
    act(() => useAgentChangesState.getState().show(focusedOwner, 0));
    expect(await screen.findByRole("tab", { name: /Changes/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(
      await screen.findByRole("region", { name: "Chat changes" }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("tab", { name: /app.ts/ }));
    expect(useAgentChangesState.getState().selected).toBe(false);
    expect(screen.queryByRole("region", { name: "Chat changes" })).toBeNull();
  });
  it.each([
    "dismissal",
    "Chat focus round-trip",
    "project-transition round-trip",
  ])(
    "keeps an explicitly selected child collapsed after %s until another explicit open",
    (transition) => {
      const onExpandedChange = vi.fn();
      const base = pageWithEdit();
      const child = {
        ...base.turns[0].items[0],
        id: "selected-child",
        kind: "collaboration",
        payload: {
          activityId: null,
          label: "spawnAgent",
          summary: "",
          receiverLabels: ["Reviewer"],
          operation: "spawnAgent",
          agentKeys: ["child-a"],
          agentStates: [["child-a", "running"]],
        },
      } as unknown as AcpItem;
      const store = acpProjectionStoreFor("chat-focused");
      const scope = store.getState().scope;
      if (!scope) throw new Error("Missing focused scope");
      store.getState().applyAuthoritativePage(scope, {
        ...base,
        turns: [{ ...base.turns[0], items: [child] }],
      });
      const target = {
        owner: focusedOwner,
        itemId: child.id,
        agentKey: "child-a",
      };
      useSubagentPaneStore.getState().show(target);
      const view = render(
        <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
      );
      view.rerender(
        <AgentArtifactPane
          expanded={false}
          headerNode={mountArtifactHeader()}
          onExpandedChange={onExpandedChange}
        />,
      );
      expect(onExpandedChange).not.toHaveBeenCalled();
      if (transition === "Chat focus round-trip") {
        act(() => pinAgentChatOwner("chat-second"));
        expect(onExpandedChange).not.toHaveBeenCalled();
        act(() => pinAgentChatOwner(focusedOwner.chatId));
      } else if (transition === "project-transition round-trip") {
        act(() => useWorkbenchStore.setState({ projectTransitioning: true }));
        expect(onExpandedChange).not.toHaveBeenCalled();
        act(() => useWorkbenchStore.setState({ projectTransitioning: false }));
      }
      expect(onExpandedChange).not.toHaveBeenCalled();
      act(() =>
        store.getState().applyAuthoritativePage(scope, {
          ...base,
          turns: [
            {
              ...base.turns[0],
              items: [child, { ...child, id: "passive-new" } as AcpItem],
            },
          ],
        }),
      );
      expect(onExpandedChange).not.toHaveBeenCalled();
      expect(screen.queryByRole("tab", { name: "Subagents" })).toBeNull();
      act(() => useSubagentPaneStore.getState().show(target));
      expect(onExpandedChange).toHaveBeenCalledWith(true);
    },
  );
  it("counts distinct grouped subagents in the collapsed header, not the single Subagents tab", () => {
    const base = pageWithEdit();
    const child = {
      ...base.turns[0].items[0],
      id: "grouped",
      kind: "collaboration",
      payload: {
        label: "spawnAgent",
        summary: "",
        activityId: null,
        operation: "spawnAgent",
        agentKeys: ["child-a", "child-b"],
        receiverLabels: ["Reviewer", "Builder"],
        agentStates: [
          ["child-a", "completed"],
          ["child-b", "completed"],
        ],
      },
    } as unknown as AcpItem;
    const native = {
      ...child,
      id: "native",
      payload: {
        ...child.payload,
        label: "Reviewer",
        operation: "completed",
        agentKey: "child-a",
        agentKeys: [],
        receiverLabels: [],
        agentStates: [],
      },
    } as unknown as AcpItem;
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope!;
    store.getState().applyAuthoritativePage(scope, {
      ...base,
      turns: [
        { ...base.turns[0], items: [child, native] },
        {
          ...base.turns[0],
          id: "later-turn",
          ordinal: 3,
          items: [],
        } as unknown as AcpChatPage["turns"][number],
      ],
    });
    render(
      <AgentArtifactPane expanded={false} headerNode={mountArtifactHeader()} />,
    );
    expect(
      screen.getByRole("button", {
        name: "Show files & preview \u00b7 Ready \u00b7 2 resources",
      }),
    ).toBeVisible();
  });

  it("keeps passive child arrivals collapsed and expands only for explicit selection", async () => {
    const onExpandedChange = vi.fn();
    const base = pageWithEdit();
    const child = {
      ...base.turns[0].items[0],
      id: "passive-child",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "spawnAgent",
        summary: "",
        receiverLabels: ["Reviewer"],
        operation: "spawnAgent",
        agentKeys: ["child-a"],
        agentStates: [["child-a", "running"]],
      },
    } as unknown as AcpItem;
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope;
    if (!scope) throw new Error("Missing focused scope");
    store.getState().applyAuthoritativePage(scope, {
      ...base,
      turns: [{ ...base.turns[0], items: [] }],
    });
    const view = render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );
    act(() => {
      store.getState().applyAuthoritativePage(scope, {
        ...base,
        turns: [{ ...base.turns[0], items: [child] }],
      });
    });
    expect(onExpandedChange).not.toHaveBeenCalled();
    expect(screen.queryByRole("tab", { name: "Subagents" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "Reviewer" })).toBeNull();
    act(() => {
      useSubagentPaneStore.getState().show({
        owner: focusedOwner,
        itemId: child.id,
        agentKey: "child-a",
        label: "Reviewer",
      });
    });
    expect(onExpandedChange).toHaveBeenCalledWith(true);
    view.rerender(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    expect(screen.getByRole("tab", { name: "Reviewer" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(
      await screen.findByRole("heading", { name: "Reviewer" }),
    ).toBeVisible();
  });
  it("reads a child with the live native epoch when projection generation has drifted", async () => {
    const base = pageWithEdit();
    const child = {
      ...base.turns[0].items[0],
      id: "native-child",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "Reviewer",
        summary: "",
        receiverLabels: ["Reviewer"],
        operation: "started",
        agentKey: "child-a",
        agentKeys: ["child-a"],
        agentStates: [["child-a", "running"]],
      },
    } as unknown as AcpItem;
    useWorkbenchStore.setState({
      projectGeneration: 3,
      nativeTransitionEpoch: 2,
    });
    const store = acpProjectionStoreFor("chat-focused");
    const scope = {
      projectId: "project-a" as SageProjectId,
      projectGeneration: "3" as ProjectGeneration,
      chatId: "chat-focused" as SageChatId,
    };
    store.getState().activateScope(scope);
    expect(
      store.getState().applyAuthoritativePage(scope, {
        ...base,
        sessions: [
          {
            ...base.sessions[0],
            capabilities: {
              ...base.sessions[0].capabilities,
              childTranscriptRead: true,
            },
          },
        ],
        turns: [{ ...base.turns[0], items: [child] }],
      } as AcpChatPage),
    ).toBe("accepted");
    useSubagentPaneStore.getState().show({
      owner: focusedOwner,
      itemId: child.id,
      agentKey: "child-a",
    });

    render(<AgentArtifactPane expanded />);

    await waitFor(() =>
      expect(childBridge.read).toHaveBeenCalledWith({
        projectId: "project-a",
        projectGeneration: "2",
        chatId: "chat-focused",
        sessionId: "session-a",
        runtimeEpoch: "3",
        itemId: "native-child",
        agentKey: "child-a",
      }),
    );
    expect(store.getState().scope?.projectGeneration).toBe("3");
    act(() => useWorkbenchStore.setState({ nativeTransitionEpoch: 4 }));
    await waitFor(() =>
      expect(childBridge.read).toHaveBeenLastCalledWith(
        expect.objectContaining({ projectGeneration: "4" }),
      ),
    );
  });
  it("does not expose Subagents for conflicting child identities", () => {
    const base = pageWithEdit();
    const child = {
      ...base.turns[0].items[0],
      id: "conflict-child",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "Reviewer",
        summary: "",
        receiverLabels: ["Reviewer"],
        operation: "started",
        agentKey: "child-a",
        agentKeys: ["child-b"],
        agentStates: [["child-b", "running"]],
      },
    } as unknown as AcpItem;
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope;
    if (!scope) throw new Error("Missing focused scope");
    expect(
      store.getState().applyAuthoritativePage(scope, {
        ...base,
        turns: [{ ...base.turns[0], items: [child] }],
      } as AcpChatPage),
    ).toBe("accepted");
    render(<AgentArtifactPane />);
    expect(screen.queryByRole("tab", { name: "Subagents" })).toBeNull();
  });
  it("opens multiple subagents as independent named tabs beside resources and supports Full View", async () => {
    const base = pageWithEdit();
    const spawnChild = (id: string, key: string, name: string) =>
      ({
        ...base.turns[0].items[0],
        id,
        kind: "collaboration",
        payload: {
          activityId: null,
          label: "spawnAgent",
          summary: "",
          receiverLabels: [name],
          operation: "spawnAgent",
          agentKeys: [key],
          agentStates: [[key, "running"]],
        },
      }) as unknown as AcpItem;
    const reviewer = spawnChild("spawn-reviewer", "child-a", "Reviewer");
    const builder = spawnChild("spawn-builder", "child-b", "Builder");
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope;
    if (!scope) throw new Error("Missing focused scope");
    expect(
      store.getState().applyAuthoritativePage(scope, {
        ...base,
        turns: [
          {
            ...base.turns[0],
            items: [base.turns[0].items[0], reviewer, builder],
          },
        ],
      } as AcpChatPage),
    ).toBe("accepted");
    admit("file:app");
    render(<AgentArtifactPane />);
    // Never manufactures a generic "Subagents" list tab before explicit click.
    expect(screen.queryByRole("tab", { name: "Subagents" })).toBeNull();

    act(() => {
      useSubagentPaneStore.getState().show({
        owner: focusedOwner,
        itemId: "spawn-reviewer",
        agentKey: "child-a",
        label: "Reviewer",
      });
      useSubagentPaneStore.getState().show({
        owner: focusedOwner,
        itemId: "spawn-builder",
        agentKey: "child-b",
        label: "Builder",
      });
    });

    const reviewerTab = screen.getByRole("tab", { name: "Reviewer" });
    const builderTab = screen.getByRole("tab", { name: "Builder" });
    expect(reviewerTab.querySelector(".tab__person")).not.toBeNull();
    expect(builderTab).toHaveAttribute("aria-selected", "true");
    expect(reviewerTab).toHaveAttribute("aria-selected", "false");
    expect(
      await screen.findByRole("heading", { name: "Builder" }),
    ).toBeVisible();

    // Single expand toggle lives in the tab strip (no duplicate Full View inside SubagentSurface).
    expect(screen.queryByRole("button", { name: "Full View" })).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "Expand resource pane" }),
    );
    expect(screen.getByLabelText("Files & preview")).toHaveClass(
      "agent-artifact-pane--maximized",
    );
    expect(
      screen.getByRole("button", { name: "Restore resource pane" }),
    ).toBeVisible();

    fireEvent.click(screen.getByRole("tab", { name: /File src\/app.ts/ }));
    expect(builderTab).toHaveAttribute("aria-selected", "false");
    expect(reviewerTab).toBeVisible();

    // Closing one subagent tab removes only that tab.
    fireEvent.click(screen.getByRole("button", { name: "Close Reviewer" }));
    expect(screen.queryByRole("tab", { name: "Reviewer" })).toBeNull();
    expect(screen.getByRole("tab", { name: "Builder" })).toBeVisible();
  });

  it("clicks a subagent row in Overview/Launcher to expand collapsed right pane and open its named tab", async () => {
    const base = pageWithEdit();
    const reviewer = {
      ...base.turns[0].items[0],
      id: "spawn-reviewer",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "spawnAgent",
        summary: "",
        receiverLabels: ["Code Summarizer"],
        operation: "spawnAgent",
        agentKeys: ["child-a"],
        agentStates: [["child-a", "completed"]],
      },
    } as unknown as AcpItem;
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope;
    if (!scope) throw new Error("Missing focused scope");
    store.getState().applyAuthoritativePage(scope, {
      ...base,
      turns: [{ ...base.turns[0], items: [reviewer] }],
    } as AcpChatPage);
    const onSelect = vi.fn();
    function Harness() {
      const [expanded, setExpanded] = useState(false);
      return (
        <>
          <AgentTaskSubagentSummary
            recentAgents={[
              {
                id: "child-a",
                agentKey: "child-a",
                label: "Code Summarizer",
                status: "done",
                target: {
                  owner: focusedOwner,
                  itemId: "spawn-reviewer",
                  agentKey: "child-a",
                },
              },
            ]}
            onSelect={onSelect}
          />
          <AgentArtifactPane
            expanded={expanded}
            onExpandedChange={setExpanded}
          />
        </>
      );
    }
    render(<Harness />);
    expect(screen.queryByRole("tab", { name: "Code Summarizer" })).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "Open subagent Code Summarizer" }),
    );
    expect(onSelect).toHaveBeenCalledOnce();
    expect(
      await screen.findByRole("tab", { name: "Code Summarizer" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(
      await screen.findByRole("heading", { name: "Code Summarizer" }),
    ).toBeVisible();
  });
  it("navigates from Changes to a child selected by its transcript name", async () => {
    const base = pageWithEdit();
    const child = {
      ...base.turns[0].items[0],
      id: "spawn-child",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "spawnAgent",
        summary: "",
        receiverLabels: ["Reviewer"],
        operation: "spawnAgent",
        agentKeys: ["child-a"],
        agentStates: [["child-a", "running"]],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    const store = acpProjectionStoreFor("chat-focused");
    const scope = store.getState().scope;
    if (!scope) throw new Error("Missing scope");
    store.getState().applyAuthoritativePage(scope, {
      ...base,
      turns: [{ ...base.turns[0], items: [child] }],
    });
    render(
      <>
        <CollaborationItem item={child} />
        <AgentArtifactPane />
      </>,
    );
    act(() => useAgentChangesState.getState().show(focusedOwner, 0));
    expect(
      await screen.findByRole("region", { name: "Chat changes" }),
    ).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", { name: "Open Subagent: Reviewer" }),
    );
    expect(screen.queryByRole("region", { name: "Chat changes" })).toBeNull();
    expect(
      await screen.findByRole("heading", { name: "Reviewer" }),
    ).toBeVisible();
  });
  it("opens a historical-session Subagent row in the focused Chat", async () => {
    const base = pageWithEdit();
    const older = {
      ...base.turns[0].items[0],
      id: "older-spawn",
      sessionId: "session-older",
      turnId: "turn-older",
      kind: "collaboration",
      payload: {
        activityId: null,
        label: "spawnAgent",
        summary: "",
        receiverLabels: ["Historian"],
        operation: "spawnAgent",
        agentKeys: ["hidden-child"],
        agentStates: [["hidden-child", "completed"]],
      },
    } as unknown as AcpItem;
    const page = {
      ...base,
      currentSessionId: null,
      turns: [
        {
          ...base.turns[0],
          id: "turn-older",
          sessionId: "session-older",
          items: [older],
        },
        ...base.turns,
      ],
    } as unknown as AcpChatPage;
    clearAcpProjectionRegistry();
    pinAcpProjectionIds(["chat-focused"]);
    const store = acpProjectionStoreFor("chat-focused");
    store.getState().activateScope({
      projectId: focusedOwner.projectId,
      projectGeneration: "0" as ProjectGeneration,
      chatId: focusedOwner.chatId,
    });
    expect(
      store.getState().applyAuthoritativePage(
        {
          projectId: focusedOwner.projectId,
          projectGeneration: "0" as ProjectGeneration,
          chatId: focusedOwner.chatId,
        },
        page,
      ),
    ).toBe("accepted");
    useSubagentPaneStore.getState().show({
      owner: {
        ...focusedOwner,
        sessionId: "session-older" as AgentArtifactOwner["sessionId"],
      },
      itemId: "older-spawn",
      agentKey: "hidden-child",
    });
    render(<AgentArtifactPane />);
    expect(screen.getByRole("tab", { name: "Historian" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(
      await screen.findByRole("heading", { name: "Historian" }),
    ).toBeVisible();
    act(() => useWorkbenchStore.setState({ projectTransitioning: true }));
    expect(screen.queryByRole("tab", { name: "Historian" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "Historian" })).toBeNull();
  });
  it("starts empty with a collapsed header resource affordance", async () => {
    const onExpandedChange = vi.fn();
    pinAgentChatOwner(null);
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-focused", { title: "Focused" })],
      activeTabId: "chat-focused",
    });

    const { rerender } = render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );

    const expand = screen.getByRole("button", {
      name: "Show files & preview · Waiting",
    });
    expect(expand).toBeVisible();
    expect(within(expand).queryByText("Files")).toBeNull();
    expect(within(expand).queryByText("Changes")).toBeNull();
    expect(within(expand).queryByText("Preview")).toBeNull();
    expect(screen.queryByRole("region", { name: "New tab" })).toBeNull();

    fireEvent.click(expand);
    expect(onExpandedChange).toHaveBeenLastCalledWith(true);

    rerender(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeVisible();
    expect(
      screen.getByRole("textbox", { name: "Search or enter a URL" }),
    ).toBeVisible();
    fireEvent.keyDown(screen.getByLabelText("Files & preview"), {
      key: "Escape",
    });
    expect(onExpandedChange).toHaveBeenLastCalledWith(false);

    rerender(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );
    expect(
      screen.getByRole("button", {
        name: "Show files & preview · Waiting",
      }),
    ).toHaveFocus();
  });

  it("requests expansion when a new Agent file becomes available", () => {
    const onExpandedChange = vi.fn();
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-focused", { title: "Focused" })],
      activeTabId: "chat-focused",
    });
    render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );

    act(() => {
      useWorkbenchStore.setState((state) => ({
        tabs: [
          ...state.tabs,
          makeTab({
            id: "file:new",
            title: "new.ts",
            position: 1,
            resource: { rootId: "root-a", relativePath: "src/new.ts" },
          }),
        ],
      }));
      admit("file:new");
    });

    expect(onExpandedChange).toHaveBeenCalledWith(true);
  });

  it("does not append Preview before it is open and keeps File kind in accessible metadata", () => {
    render(<AgentArtifactPane />);

    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
    const fileTab = screen.getByRole("tab", { name: "File src/app.ts" });
    expect(fileTab).toHaveAttribute("title", "File src/app.ts");
    expect(within(fileTab).queryByText("File")).toBeNull();
    expect(fileTab).toHaveAttribute("aria-selected", "true");
    expect(
      screen.queryByText(/Open a file or change from the conversation/),
    ).toBeNull();
    expect(screen.queryByTitle("Sage browser")).toBeNull();
  });

  it("shows +3 −1 on a matched file tab and hides an Editor-only unmatched tab", () => {
    render(<AgentArtifactPane />);

    const matched = screen.getByRole("tab", { name: /app\.ts/ });
    expect(matched).toHaveAttribute("aria-label", "File src/app.ts");
    expect(within(matched).getByText("+3")).toBeInTheDocument();
    expect(within(matched).getByText("-1")).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: /other\.ts$/ })).toBeNull();

    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
  });

  it("renders a slim artifact header and pins navigation through its ordered targets", () => {
    admit("file:app");
    openPreviewSession();
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    expect(screen.getByLabelText("Read-only preview")).toBeVisible();
    expect(screen.getByText("src/app.ts")).toBeVisible();
    expect(screen.getByText("1/2")).toHaveAttribute("aria-live", "polite");
    expect(
      screen.getByRole("button", { name: "Previous artifact" }),
    ).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Next artifact" }));
    expect(screen.queryByText("2/2")).toBeNull();
    expect(screen.queryByLabelText("Read-only preview")).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy path" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Open in Editor" })).toBeNull();
    expect(
      agentArtifactFollowRecordFor(
        useAgentArtifactFollowStore.getState().records,
        focusedOwner,
      ),
    ).toMatchObject({
      mode: "pinned",
      selected: { kind: "preview" },
    });
  });

  it("does not claim Sage opened an edit-summary-visible tab", () => {
    render(<AgentArtifactPane />);

    expect(screen.queryByText("Opened by Sage")).toBeNull();
  });

  it("copies the repository-relative path", async () => {
    openPreviewSession();
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", {
      ...navigator,
      clipboard: { writeText },
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    fireEvent.click(screen.getByRole("button", { name: "Copy path" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("src/app.ts"));
    expect(screen.getByRole("button", { name: "Path copied" })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Next artifact" }));
    expect(screen.queryByRole("button", { name: "Copy path" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Open in Editor" })).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));
    expect(screen.getByRole("button", { name: "Copy path" })).toBeVisible();
  });

  it("opens an Agent file directly in Editor in one click", async () => {
    const onOpenInEditor = vi.fn();
    admit("file:app");
    render(<AgentArtifactPane onOpenInEditor={onOpenInEditor} />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    expect(screen.queryByRole("button", { name: "Open choices" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open in Editor" }));

    expect(onOpenInEditor).toHaveBeenCalledExactlyOnceWith("file:app");
  });

  it("opens Agent Preview as a loopback browser without the app-script starter", async () => {
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/",
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    expect(screen.getByLabelText("Sage browser")).toBeInTheDocument();
    expect(screen.getByLabelText("Preview address")).toBeInTheDocument();
    expect(
      screen.queryByText("No dev or start scripts were found."),
    ).toBeNull();
    expect(screen.queryByRole("button", { name: "Refresh" })).toBeNull();
  });

  it("keeps the same Preview frame asleep across collapse and expand", async () => {
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/",
    });
    const view = render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    const frame = screen.getByTitle("Sage browser");

    view.rerender(<AgentArtifactPane expanded={false} />);
    await settleLazyModules();
    expect(frame.isConnected).toBe(true);
    expect(frame).not.toBeVisible();

    view.rerender(<AgentArtifactPane expanded />);
    await settleLazyModules();
    expect(screen.getByTitle("Sage browser")).toBe(frame);
    expect(frame).toBeVisible();
  });

  it("keeps the collapsed header waiting without a Preview session", () => {
    const onExpandedChange = vi.fn();
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-focused", { title: "Focused" })],
      activeTabId: "chat-focused",
    });

    render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );

    expect(
      screen.getByRole("button", {
        name: "Show files & preview · Waiting",
      }),
    ).not.toHaveTextContent("1");
  });

  it("counts a live Preview on the collapsed header without File or Diff tabs", () => {
    const onExpandedChange = vi.fn();
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-focused", { title: "Focused" })],
      activeTabId: "chat-focused",
    });
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/preview",
    });

    render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );

    const toggle = screen.getByRole("button", {
      name: "Show files & preview · Ready · 1 resource",
    });
    expect(toggle.querySelector(".agent-artifact-pane__count")).toBeNull();
    expect(toggle.querySelector(".agent-artifact-pane__edge-dot")).toBeNull();
    expect(toggle).toHaveTextContent("");
  });

  it("keeps a standalone manual browser quiet when native Preview is unavailable", async () => {
    previewBridge.available.mockReturnValue(false);
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/manual",
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/manual",
    );
    expect(previewBridge.discover).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("surfaces a desktop Preview subscription failure without replacing manual browsing", async () => {
    previewBridge.subscribe.mockRejectedValue(
      new Error("Preview listener registration failed"),
    );
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/manual",
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(
        "Preview listener registration failed",
      ),
    );
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/manual",
    );
    expect(previewBridge.discover).not.toHaveBeenCalled();
  });

  it("clears a rejected discovery notice once native Preview reports an active origin", async () => {
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
    previewBridge.discover.mockRejectedValue(
      new Error("Preview request identity is invalid."),
    );
    const target = {
      projectId: "project-a",
      projectGeneration: "0",
      expectedTransitionEpoch: 0,
      chatId: "chat-focused",
      sessionId: "session-a",
      runtimeEpoch: "3",
      rootId: "root-a",
      scriptName: "dev",
    } as const;
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/manual",
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(
        "Preview request identity is invalid.",
      ),
    );

    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "2",
          phase: "active",
          failure: null,
          target,
          origin: "http://127.0.0.1:5173/native",
        },
      } as PreviewProjectionChangedEvent),
    );

    await waitFor(() =>
      expect(screen.queryByText("Preview is unavailable")).toBeNull(),
    );
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/native",
    );
  });

  it("keeps the native controller through File, tab, and collapse sleep-resume", async () => {
    openPreviewSession();
    const unlisten = vi.fn();
    previewBridge.subscribe.mockResolvedValue(unlisten);
    const onExpandedChange = vi.fn();
    const view = render(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );

    expect(previewBridge.discover).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(previewBridge.discover).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));
    expect(screen.queryByLabelText("Sage browser")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    expect(previewBridge.discover).toHaveBeenCalledOnce();
    expect(previewBridge.stop).not.toHaveBeenCalled();

    view.rerender(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );
    view.rerender(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    await waitFor(() => expect(previewBridge.discover).toHaveBeenCalledOnce());
    expect(previewBridge.stop).not.toHaveBeenCalled();
    expect(unlisten).not.toHaveBeenCalled();
  });
});
