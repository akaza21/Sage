import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentChangesState } from "./agentChangesState";

const previewBridge = vi.hoisted(() => ({
  discover: vi.fn(),
  health: vi.fn(),
  start: vi.fn(),
  stop: vi.fn(),
  subscribe: vi.fn(),
  available: vi.fn(),
}));

const childBridge = vi.hoisted(() => ({ read: vi.fn() }));

vi.mock("../services/acpChildTranscript", () => ({
  getAcpChildTranscript: childBridge.read,
  subscribeChildProjectionChanges: async () => () => undefined,
}));

vi.mock("../features/preview/previewDesktop", () => ({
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
const browserEvents = vi.hoisted(() => ({ listen: vi.fn() }));

vi.mock("@tauri-apps/api/event", () => browserEvents);

vi.mock("../ports/nativeBrowserPort", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  openBrowser: nativeBrowser.open,
  browserAgentControl: nativeBrowser.control,
  browserPopupPending: nativeBrowser.popupPending,
  browserOpenPopup: nativeBrowser.popupOpen,
  browserPopupAck: nativeBrowser.popupAck,
  closeBrowser: async () => undefined,
}));

vi.mock("../services/acpDesktop", () => ({
  acpDesktop: { subscribePreviewProjectionChanges: previewBridge.subscribe },
}));

import { useState, type ComponentProps } from "react";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
  pinAcpProjectionIds,
} from "../app/acpProjectionRegistry";
import { useAgentArtifactAdmissionStore } from "../app/agentArtifactAdmissionStore";
import {
  agentArtifactFollowRecordFor,
  useAgentArtifactFollowStore,
} from "../app/agentArtifactFollowStore";
import { clearAgentChatOwner, pinAgentChatOwner } from "../app/agentChatOwner";
import { createBrowserSlice } from "../app/browserSlice";
import { useWorkbenchStore } from "../app/store";
import { useTerminalDockStore } from "../app/terminalDockStore";
import { useSubagentPaneStore } from "../app/subagentPaneStore";
import type {
  AcpChatPage,
  AcpItem,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../domain/acp";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import type { PreviewProjectionChangedEvent } from "../domain/previewProjection";
import { CollaborationItem } from "../features/chat/acp/CollaborationItem";
import { AgentTaskSubagentSummary } from "./AgentTaskSubagentSummary";
import {
  applyBrowseIntent,
  clearBrowseSession,
  clearBrowseSessions,
  setHarnessBrowseOwner,
  type HarnessBrowseOwner,
} from "../features/preview/harnessBrowse";
import { usePreviewTargetLifetime } from "../features/preview/usePreviewTargetLifetime";
import { settleLazyModules } from "../test/settleLazyModules";
import { AgentArtifactPane as Pane } from "./AgentArtifactPane";
import { useAgentPaneViews } from "./agentPaneViews";
import { openAgentPaneView } from "./agentPaneViewOpen";
import { getWarning, queryWarning } from "../test/notice";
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
    tabs: Array.from({ length: 64 }, (_, position) => ({
      id: `browser-${position}`,
      kind: "browser",
      title: `Page ${position}`,
      position,
      pinned: false,
      dirty: false,
    })),
  });
  render(<AgentArtifactPane />);
  await settleLazyModules();
  expect(await launcherBrowser()).toBeDisabled();
  expect(
    within(screen.getByLabelText("Agent artifacts")).getByRole("status"),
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
      {
        id: "chat-focused",
        kind: "chat",
        title: "Focused",
        position: 0,
        pinned: false,
        dirty: false,
      },
      {
        id: "file:app",
        kind: "file",
        title: "app.ts",
        position: 1,
        pinned: false,
        dirty: false,
        resource: { rootId: "root-a", relativePath: "src/app.ts" },
      },
      {
        id: "diff:other",
        kind: "diff",
        title: "other.ts",
        position: 2,
        pinned: false,
        dirty: false,
        resource: { rootId: "root-a", relativePath: "src/other.ts" },
      },
    ],
    activeTabId: "chat-focused",
  });
});

afterEach(() => {
  window.dispatchEvent(new Event("pagehide"));
  cleanup();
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
        name: "Show files and preview \u00b7 Ready \u00b7 2 resources",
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

    const fullView = screen.getByRole("button", { name: "Full View" });
    fireEvent.click(fullView);
    expect(screen.getByLabelText("Agent artifacts")).toHaveClass(
      "agent-artifact-pane--maximized",
    );
    expect(
      screen.getByRole("button", { name: "Exit Full View" }),
    ).toHaveAttribute("aria-pressed", "true");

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
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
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
      name: "Show files and preview · Waiting",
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
    fireEvent.keyDown(screen.getByLabelText("Agent artifacts"), {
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
        name: "Show files and preview · Waiting",
      }),
    ).toHaveFocus();
  });

  it("requests expansion when a new Agent file becomes available", () => {
    const onExpandedChange = vi.fn();
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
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
          {
            id: "file:new",
            kind: "file",
            title: "new.ts",
            position: 1,
            pinned: false,
            dirty: false,
            resource: { rootId: "root-a", relativePath: "src/new.ts" },
          },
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

  it("renders a truthful artifact header and pins navigation through its ordered targets", () => {
    admit("file:app");
    openPreviewSession();
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    expect(screen.getByText("Opened by Sage")).toBeVisible();
    expect(screen.getByText("VIEW ONLY")).toBeVisible();
    expect(screen.getByText("src/app.ts")).toBeVisible();
    expect(screen.getByText("1 of 2")).toHaveAttribute("aria-live", "polite");
    expect(
      screen.getByRole("button", { name: "Previous artifact" }),
    ).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Next artifact" }));
    expect(screen.queryByText("2 of 2")).toBeNull();
    expect(screen.queryByText("Opened by Sage")).toBeNull();
    expect(screen.queryByText("VIEW ONLY")).toBeNull();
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
    expect(
      screen.getByRole("button", { name: "Path copied" }),
    ).toHaveTextContent("Copied");
    fireEvent.click(screen.getByRole("button", { name: "Next artifact" }));
    expect(screen.queryByRole("button", { name: "Copy path" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Open in Editor" })).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));
    expect(screen.getByRole("button", { name: "Copy path" })).toHaveTextContent(
      "Copy path",
    );
  });

  it("opens an Agent file in Editor from the File pane Open menu", async () => {
    const onOpenInEditor = vi.fn();
    admit("file:app");
    render(<AgentArtifactPane onOpenInEditor={onOpenInEditor} />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    fireEvent.click(screen.getByRole("button", { name: "Open choices" }));
    const menu = await screen.findByRole("menu", { name: "Open file" });
    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Open in Editor" }),
    );

    expect(onOpenInEditor).toHaveBeenCalledExactlyOnceWith("file:app");
    expect(screen.getByRole("button", { name: "Open choices" })).toHaveFocus();
  });

  it("returns focus after copying from the File pane Open menu", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));

    fireEvent.click(screen.getByRole("button", { name: "Open choices" }));
    fireEvent.click(
      within(await screen.findByRole("menu", { name: "Open file" })).getByRole(
        "menuitem",
        { name: "Copy path" },
      ),
    );

    await waitFor(() => expect(writeText).toHaveBeenCalledWith("src/app.ts"));
    expect(screen.getByRole("button", { name: "Open choices" })).toHaveFocus();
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
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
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
        name: "Show files and preview · Waiting",
      }),
    ).not.toHaveTextContent("1");
  });

  it("counts a live Preview on the collapsed header without File or Diff tabs", () => {
    const onExpandedChange = vi.fn();
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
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
      name: "Show files and preview · Ready · 1 resource",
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

  it("waits for the Agent listener before discovering and enabling Start", async () => {
    openPreviewSession();
    let ready: ((unlisten: () => void) => void) | null = null;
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
    previewBridge.subscribe.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          ready = resolve;
        }),
    );
    previewBridge.discover.mockResolvedValue({ targets: [target] });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(previewBridge.subscribe).toHaveBeenCalledOnce());
    expect(previewBridge.discover).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();

    if (!ready) throw new Error("listener readiness resolver was unavailable");
    (ready as (dispose: () => void) => void)(vi.fn());
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Start" })).toBeEnabled(),
    );
    expect(previewBridge.discover).toHaveBeenCalledOnce();
  });

  it("renders compact bounded Preview targets and one typed native failure notice", async () => {
    openPreviewSession();
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    const target = {
      projectId: "project-a",
      projectGeneration: "0",
      expectedTransitionEpoch: 0,
      chatId: "chat-focused",
      sessionId: "session-a",
      runtimeEpoch: "3",
      rootId: "root-a",
      scriptName: "start-a-very-long-preview-script-name-that-stays-accessible",
    } as const;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
    previewBridge.discover.mockResolvedValue({ targets: [target] });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();

    const targets = await screen.findByRole("group", {
      name: "Preview targets",
    });
    const row = targets.querySelector(".agent-preview-target");
    if (!(row instanceof HTMLElement))
      throw new Error("Preview target row was unavailable");
    expect(row.querySelector(".agent-preview-target__name")).toHaveAttribute(
      "title",
      target.scriptName,
    );
    expect(within(row).getByRole("button", { name: "Start" })).toHaveClass(
      "button",
      "button--compact",
      "button--primary",
    );
    expect(document.querySelector(".agent-preview-stack")).toHaveAttribute(
      "data-preview-listener-ready",
      "true",
    );
    expect(document.querySelector(".agent-preview-stack")).toHaveAttribute(
      "data-preview-phase",
      "none",
    );

    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "2",
          phase: "healthFailed",
          failure: "healthTimeout",
          target,
          origin: null,
        },
      } as unknown as PreviewProjectionChangedEvent),
    );
    expect(document.querySelectorAll(".notice")).toHaveLength(1);
    expect(getWarning()).toHaveTextContent(
      "Preview did not become healthy before its deadline.",
    );
    expect(screen.queryByText("Preview is unavailable")).toBeNull();
    expect(document.querySelector(".agent-preview-stack")).toHaveAttribute(
      "data-preview-phase",
      "healthFailed",
    );
    expect(document.querySelector(".agent-preview-stack")).toHaveAttribute(
      "data-preview-target-identity",
      `${target.rootId}:${target.scriptName}`,
    );
  });

  it("stops the captured target exactly once when focused ownership disposes the controller", async () => {
    openPreviewSession();
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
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
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(receive).not.toBeNull());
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
    act(() => pinAgentChatOwner(null));
    await waitFor(() =>
      expect(previewBridge.stop).toHaveBeenCalledExactlyOnceWith(target),
    );
  });

  it("bridges active native Preview and hides only its matching-origin terminal frame", async () => {
    openPreviewSession();
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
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
    previewBridge.discover.mockResolvedValue({ targets: [target] });
    const view = render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(receive).not.toBeNull());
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
      expect(screen.getByTitle("Sage browser")).toHaveAttribute(
        "src",
        "http://127.0.0.1:5173/native",
      ),
    );
    fireEvent.click(screen.getByRole("tab", { name: "File src/app.ts" }));
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(previewBridge.health).toHaveBeenCalledOnce());
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "3",
          phase: "healthChecking",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "4",
          phase: "active",
          failure: null,
          target,
          origin: "http://127.0.0.1:5173/native",
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(previewBridge.health).toHaveBeenCalledOnce();

    act(() =>
      applyBrowseIntent({
        owner: previewOwner,
        url: "http://127.0.0.1:5174/manual",
      }),
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "5",
          phase: "active",
          failure: null,
          target,
          origin: "http://127.0.0.1:5173/native",
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5174/manual",
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "6",
          phase: "healthChecking",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "7",
          phase: "healthFailed",
          failure: "healthTimeout",
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5174/manual",
    );
    expect(document.querySelectorAll(".notice")).toHaveLength(1);
    expect(getWarning()).toHaveTextContent(
      "Preview did not become healthy before its deadline.",
    );
    previewBridge.start.mockRejectedValueOnce(
      new Error("retry request failed"),
    );
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(
        "retry request failed",
      ),
    );
    expect(screen.getAllByRole("alert")).toHaveLength(1);

    act(() =>
      applyBrowseIntent({
        owner: previewOwner,
        url: "http://127.0.0.1:5173/other",
      }),
    );
    expect(screen.queryByTitle("Sage browser")).toBeNull();
    expect(
      document.querySelector(".agent-preview-lifecycle .notice--warning"),
    ).toHaveTextContent("Preview did not become healthy before its deadline.");
    view.unmount();
    await waitFor(() =>
      expect(previewBridge.stop).toHaveBeenCalledExactlyOnceWith(target),
    );
  });

  it("suppresses a stopped native frame while preserving a different manual origin", async () => {
    openPreviewSession();
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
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
    const emit = (
      revision: string,
      phase: PreviewProjectionChangedEvent["preview"]["phase"],
      origin: string | null,
    ) =>
      act(() =>
        receive?.({
          kind: "preview",
          preview: {
            ...previewOwner,
            previewRevision: revision,
            phase,
            failure: null,
            target,
            origin,
          },
        } as PreviewProjectionChangedEvent),
      );

    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(receive).not.toBeNull());
    emit("2", "active", "http://127.0.0.1:5173/native");
    await waitFor(() =>
      expect(screen.getByTitle("Sage browser")).toHaveAttribute(
        "src",
        "http://127.0.0.1:5173/native",
      ),
    );
    emit("3", "stopping", null);
    expect(screen.queryByTitle("Sage browser")).toBeNull();
    expect(
      screen.getByText("Stopping the native Preview process."),
    ).toBeInTheDocument();
    emit("4", "stopped", null);
    expect(screen.queryByTitle("Sage browser")).toBeNull();
    expect(
      screen.getByText(
        "Preview has stopped. Start it again when you are ready.",
      ),
    ).toBeInTheDocument();

    emit("5", "starting", null);
    emit("6", "waitingForOrigin", null);
    emit("7", "healthChecking", null);
    emit("8", "active", "http://127.0.0.1:5173/native");
    await waitFor(() =>
      expect(screen.getByTitle("Sage browser")).toHaveAttribute(
        "src",
        "http://127.0.0.1:5173/native",
      ),
    );
    act(() =>
      applyBrowseIntent({
        owner: previewOwner,
        url: "http://127.0.0.1:5174/manual",
      }),
    );
    emit("9", "stopping", null);
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5174/manual",
    );
    emit("10", "stopped", null);
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5174/manual",
    );
  });

  it("uses only emitted phases for first-native notices and leaves idle native states as the browser shell", async () => {
    openPreviewSession();
    let receive: ((event: PreviewProjectionChangedEvent) => void) | null = null;
    previewBridge.subscribe.mockImplementation(async (handler) => {
      receive = handler;
      return vi.fn();
    });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    await waitFor(() => expect(receive).not.toBeNull());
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
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "2",
          phase: "starting",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(screen.getByText("Starting process")).toBeInTheDocument();
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "3",
          phase: "starting",
          failure: "conflict",
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    // A conflict warns once; restarting cannot clear it, so no action.
    expect(getWarning()).toHaveTextContent(
      "Another Preview operation is already active.",
    );
    expect(document.querySelectorAll(".notice")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Start again" })).toBeNull();
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "4",
          phase: "healthFailed",
          failure: "healthTimeout",
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(getWarning()).toHaveTextContent(
      "Preview did not become healthy before its deadline.",
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "5",
          phase: "starting",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "6",
          phase: "exited",
          failure: "exitedEarly",
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(getWarning()).toHaveTextContent(
      "Preview exited before it became ready.",
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "7",
          phase: "starting",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "8",
          phase: "stopping",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(screen.getByText("Stopping process")).toBeInTheDocument();
    expect(queryWarning()).toBeNull();
    act(() =>
      receive?.({
        kind: "preview",
        preview: {
          ...previewOwner,
          previewRevision: "9",
          phase: "stopped",
          failure: null,
          target,
          origin: null,
        },
      } as PreviewProjectionChangedEvent),
    );
    expect(screen.getByText("Preview stopped")).toBeInTheDocument();
  });

  it("keeps a pinned File when Preview arrives and resumes Follow latest", () => {
    useAgentArtifactFollowStore
      .getState()
      .pin(focusedOwner, { kind: "tab", tabId: "file:app" });
    render(<AgentArtifactPane />);

    expect(screen.getByRole("tab", { name: /app\.ts/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    act(() => {
      applyBrowseIntent({
        owner: previewOwner,
        url: "http://127.0.0.1:5173/preview",
      });
    });

    expect(screen.getByRole("tab", { name: "Preview" })).toHaveAttribute(
      "aria-selected",
      "false",
    );
    const follow = screen.getByRole("button", {
      name: "Pinned resource, new Preview available",
    });
    expect(follow).toHaveAttribute("aria-pressed", "false");
    expect(follow).toHaveTextContent("Pinned");
    expect(follow).toHaveTextContent("New");
    expect(
      screen.getByRole("tab", { name: "Preview" }),
    ).toHaveAccessibleDescription("New resource");
    fireEvent.click(follow);
    expect(follow).toHaveAttribute("aria-pressed", "true");
    expect(follow).toHaveAccessibleName("Following latest resource");
    expect(screen.getByRole("tab", { name: "Preview" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    act(() => clearBrowseSession(previewOwner));
    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
  });

  it("keeps a spaced tab id connected to its pending description", () => {
    useWorkbenchStore.setState((current) => ({
      tabs: [
        ...current.tabs,
        {
          id: "diff:root-a:src/new file.ts",
          kind: "diff",
          title: "new file.ts",
          position: current.tabs.length,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "src/new file.ts" },
        },
      ],
    }));
    admit("diff:root-a:src/new file.ts");
    useAgentArtifactFollowStore
      .getState()
      .pin(focusedOwner, { kind: "tab", tabId: "file:app" });
    useAgentArtifactFollowStore.getState().observe(focusedOwner, {
      kind: "tab",
      tabId: "diff:root-a:src/new file.ts",
    });
    render(<AgentArtifactPane />);

    const pending = screen.getByRole("tab", { name: "Diff src/new file.ts" });
    expect(pending).toHaveAccessibleDescription("New resource");
    expect(pending.getAttribute("aria-describedby")).toMatch(
      /^agent-artifact-pending-[0-9]+$/,
    );
  });

  it("pins an explicitly selected resource tab for the focused Chat", () => {
    admit("diff:other");
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("tab", { name: /other\.ts$/ }));

    expect(
      agentArtifactFollowRecordFor(
        useAgentArtifactFollowStore.getState().records,
        focusedOwner,
      ),
    ).toMatchObject({
      mode: "pinned",
      selected: { kind: "tab", tabId: "diff:other" },
    });
  });

  it("shows an Agent-admitted unmatched tab without edit-summary counters", () => {
    admit("diff:other");
    render(<AgentArtifactPane />);

    const unmatched = screen.getByRole("tab", { name: /other\.ts$/ });
    expect(within(unmatched).queryByText("+3")).toBeNull();
    expect(within(unmatched).queryByText("-1")).toBeNull();
  });

  it("hides an admission during Project transition and after session replacement", () => {
    admit("diff:other");
    render(<AgentArtifactPane />);
    expect(screen.getByRole("tab", { name: /other\.ts$/ })).toBeVisible();

    act(() => useWorkbenchStore.setState({ projectTransitioning: true }));
    expect(screen.queryByRole("tab", { name: /other\.ts$/ })).toBeNull();

    act(() =>
      useWorkbenchStore.setState({
        projectTransitioning: false,
        projectGeneration: 1,
      }),
    );
    expect(screen.queryByRole("tab", { name: /other\.ts$/ })).toBeNull();

    act(() => {
      useWorkbenchStore.setState({ projectGeneration: 0 });
      const replacementOwner = {
        ...focusedOwner,
        sessionId: "session-new",
      } as AgentArtifactOwner;
      acpProjectionStoreFor(focusedOwner.chatId).setState({
        page: {
          ...pageWithEdit(),
          currentSessionId: replacementOwner.sessionId,
        },
      });
    });

    expect(screen.queryByRole("tab", { name: /other\.ts$/ })).toBeNull();
  });

  it("uses language-aware file icons on file tabs and keeps the diff glyph", () => {
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
        {
          id: "file:app",
          kind: "file",
          title: "app.ts",
          position: 1,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "src/app.ts" },
        },
        {
          id: "file:readme",
          kind: "file",
          title: "README.md",
          position: 2,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "README.md" },
        },
        {
          id: "diff:other",
          kind: "diff",
          title: "other.ts",
          position: 3,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "src/other.ts" },
        },
      ],
      activeTabId: "chat-focused",
    });
    admit("file:readme");
    admit("diff:other");
    render(<AgentArtifactPane />);

    expect(
      screen
        .getByRole("tab", { name: /app\.ts/ })
        .querySelector(".file-kind-icon--typescript"),
    ).not.toBeNull();
    expect(screen.getByRole("tab", { name: /app\.ts/ })).toHaveAttribute(
      "data-resource-root-id",
      "root-a",
    );
    expect(screen.getByRole("tab", { name: /app\.ts/ })).toHaveAttribute(
      "data-resource-relative-path",
      "src/app.ts",
    );
    expect(
      screen
        .getByRole("tab", { name: /README\.md/ })
        .querySelector(".file-kind-icon--markdown"),
    ).not.toBeNull();
    expect(
      screen
        .getByRole("tab", { name: /other\.ts$/ })
        .querySelector(".file-kind-icon"),
    ).toBeNull();
  });

  it("shows a dirty dot only on a dirty file tab", () => {
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "chat-focused",
          kind: "chat",
          title: "Focused",
          position: 0,
          pinned: false,
          dirty: false,
        },
        {
          id: "file:app",
          kind: "file",
          title: "app.ts",
          position: 1,
          pinned: false,
          dirty: true,
          resource: { rootId: "root-a", relativePath: "src/app.ts" },
        },
        {
          id: "file:readme",
          kind: "file",
          title: "README.md",
          position: 2,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "README.md" },
        },
        {
          id: "diff:other",
          kind: "diff",
          title: "other.ts",
          position: 3,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "src/other.ts" },
        },
      ],
      activeTabId: "file:app",
    });
    admit("file:readme");
    admit("diff:other");
    render(<AgentArtifactPane />);

    expect(
      within(screen.getByRole("tab", { name: /app\.ts/ })).getByTitle(
        "Unsaved changes",
      ),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("tab", { name: /README\.md/ })).queryByTitle(
        "Unsaved changes",
      ),
    ).toBeNull();
    expect(
      within(screen.getByRole("tab", { name: /other\.ts$/ })).queryByTitle(
        "Unsaved changes",
      ),
    ).toBeNull();
    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
  });

  it("closes an Agent artifact without adding a close control to Preview", () => {
    render(<AgentArtifactPane />);

    fireEvent.click(screen.getByRole("button", { name: "Close app.ts" }));
    expect(screen.queryByRole("tab", { name: /app\.ts/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Close Preview" })).toBeNull();
  });

  it("disables browser creation without the desktop runtime after collapse and expand", async () => {
    const openBrowser = vi.fn(async () => undefined);
    useWorkbenchStore.setState({ openBrowser });
    const { rerender } = render(<AgentArtifactPane />);
    const browser = await launcherBrowser();
    expect(browser).toBeDisabled();
    fireEvent.click(browser);
    expect(openBrowser).not.toHaveBeenCalled();

    rerender(<AgentArtifactPane expanded={false} />);
    await settleLazyModules();
    rerender(<AgentArtifactPane expanded />);
    await settleLazyModules();
    expect(await launcherBrowser()).toBeDisabled();
    expect(openBrowser).not.toHaveBeenCalled();
  });

  it("keeps a pinned Diff and pending Preview when an agent opens a browser tab", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    browserEvents.listen.mockReset().mockResolvedValue(() => undefined);
    createBrowserSlice(useWorkbenchStore.setState, useWorkbenchStore.getState, {
      subscribe: () => () => undefined,
    } as never);
    let onAgentOpened: (event: {
      payload: { projectId: string; tabId: string; url: string };
    }) => void;
    await waitFor(() => {
      onAgentOpened = browserEvents.listen.mock.calls.find(
        ([name]) => name === "browser:agent-opened",
      )?.[1];
      if (!onAgentOpened) throw new Error("Agent browser listener not ready");
    });
    admit("diff:other");
    render(<AgentArtifactPane />);
    const diff = screen.getByRole("tab", { name: "Diff src/other.ts" });
    fireEvent.click(diff);
    act(openPreviewSession);

    act(() => {
      onAgentOpened({
        payload: {
          projectId: "project-a",
          tabId: "browser:agent",
          url: "https://example.com/agent",
        },
      });
    });

    expect(diff).toHaveAttribute("aria-selected", "true");
    expect(
      screen.getByRole("tab", { name: "Browser example.com" }),
    ).toHaveAttribute("aria-selected", "false");
    expect(
      screen.getByRole("tab", { name: "Preview" }),
    ).toHaveAccessibleDescription("New resource");
    expect(
      screen.getByRole("button", {
        name: "Pinned resource, new Preview available",
      }),
    ).toBeVisible();
  });

  it.each(["follow", "pinned"])(
    "selects the tab that user + opens over a %s agent Diff",
    async (mode) => {
      vi.stubGlobal("__TAURI_INTERNALS__", {});
      nativeBrowser.open.mockResolvedValueOnce("browser:opened");
      admit("diff:other");
      const follow = useAgentArtifactFollowStore.getState();
      follow[mode === "pinned" ? "pin" : "observe"](focusedOwner, {
        kind: "tab",
        tabId: "diff:other",
      });
      useWorkbenchStore.setState({ activeTabId: "diff:other" });
      render(<AgentArtifactPane />);
      expect(
        screen.getByRole("tab", { name: "Diff src/other.ts" }),
      ).toHaveAttribute("aria-selected", "true");

      fireEvent.click(await launcherBrowser());

      const opened = await screen.findByRole("tab", {
        name: "Browser New tab",
      });
      await waitFor(() =>
        expect(opened).toHaveAttribute("aria-selected", "true"),
      );
      expect(
        screen.getByRole("tab", { name: "Diff src/other.ts" }),
      ).toHaveAttribute("aria-selected", "false");
      expect(
        screen.getByRole("button", { name: "Pinned resource" }),
      ).toHaveAttribute("aria-pressed", "false");
    },
  );

  it.each(["unattached", "user takeover", "agent handback"])(
    "inherits popup selection intent from the opener: %s",
    async (control) => {
      vi.stubGlobal("__TAURI_INTERNALS__", {});
      nativeBrowser.open.mockResolvedValueOnce("browser:opener");
      nativeBrowser.control.mockResolvedValue(
        control === "unattached"
          ? null
          : {
              projectId: "project-a",
              chatId: "chat-focused",
              userControl: true,
            },
      );
      nativeBrowser.popupPending.mockResolvedValue([]);
      nativeBrowser.popupAck.mockResolvedValue(undefined);
      browserEvents.listen.mockReset().mockResolvedValue(() => undefined);
      createBrowserSlice(
        useWorkbenchStore.setState,
        useWorkbenchStore.getState,
        {
          subscribe: () => () => undefined,
        } as never,
      );
      let onPopup: (event: {
        payload: { id: number; openerTabId: string; url: string };
      }) => void;
      await waitFor(() => {
        onPopup = browserEvents.listen.mock.calls.find(
          ([name]) => name === "browser:popup-request",
        )?.[1];
        if (!onPopup) throw new Error("Popup listener not ready");
      });
      admit("diff:other");
      render(<AgentArtifactPane />);
      fireEvent.click(await launcherBrowser());
      await waitFor(() =>
        expect(
          screen.getByRole("tab", { name: "Browser New tab" }),
        ).toHaveAttribute("aria-selected", "true"),
      );
      nativeBrowser.popupOpen.mockResolvedValueOnce({
        tabId: "browser:popup",
        openerTabId: "browser:opener",
        url: "https://signin.example.com/",
      });
      act(() =>
        onPopup({
          payload: {
            id: 1,
            openerTabId: "browser:opener",
            url: "https://signin.example.com/",
          },
        }),
      );
      const popup = await screen.findByRole("tab", {
        name: "Browser signin.example.com",
      });
      await waitFor(() =>
        expect(popup).toHaveAttribute("aria-selected", "true"),
      );

      if (control !== "agent handback") return;
      const diff = screen.getByRole("tab", { name: "Diff src/other.ts" });
      fireEvent.click(diff);
      nativeBrowser.control.mockResolvedValue({
        projectId: "project-a",
        chatId: "chat-focused",
        userControl: false,
      });
      nativeBrowser.popupOpen.mockResolvedValueOnce({
        tabId: "browser:agent-popup",
        openerTabId: "browser:opener",
        url: "https://agent.example.com/",
      });
      act(() =>
        onPopup({
          payload: {
            id: 2,
            openerTabId: "browser:opener",
            url: "https://agent.example.com/",
          },
        }),
      );
      const agentPopup = await screen.findByRole("tab", {
        name: "Browser agent.example.com",
      });
      expect(agentPopup).toHaveAttribute("aria-selected", "false");
      expect(diff).toHaveAttribute("aria-selected", "true");
    },
  );

  it("shows browser tabs beside artifacts but keeps them out of Editor", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const openBrowser = vi.fn(async () => undefined);
    const onOpenInEditor = vi.fn();
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "browser:a",
          kind: "browser",
          title: "New tab",
          favicon: "data:image/png;base64,iVBORw0KGgo=",
          position: 8,
          pinned: false,
          dirty: false,
        },
      ],
      openBrowser,
    }));
    render(<AgentArtifactPane onOpenInEditor={onOpenInEditor} />);
    expect(
      screen.getByRole("tab", { name: "Browser New tab" }),
    ).toBeInTheDocument();
    expect(
      screen
        .getByRole("tab", { name: "Browser New tab" })
        .querySelector("img.tab__favicon"),
    ).toHaveAttribute("src", "data:image/png;base64,iVBORw0KGgo=");
    fireEvent.error(
      screen
        .getByRole("tab", { name: "Browser New tab" })
        .querySelector("img.tab__favicon")!,
    );
    expect(
      screen
        .getByRole("tab", { name: "Browser New tab" })
        .querySelector("svg.lucide"),
    ).toBeInTheDocument();
    act(() =>
      useWorkbenchStore.setState((state) => ({
        tabs: state.tabs.map((item) =>
          item.id === "browser:a"
            ? { ...item, favicon: "data:image/png;base64,iVBORw0KGgoAAA=" }
            : item,
        ),
      })),
    );
    expect(
      screen
        .getByRole("tab", { name: "Browser New tab" })
        .querySelector("img.tab__favicon"),
    ).toHaveAttribute("src", "data:image/png;base64,iVBORw0KGgoAAA=");
    expect(
      within(screen.getByRole("tab", { name: "Browser New tab" })).queryByText(
        "Browser",
      ),
    ).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "Browser New tab" }));
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser:a"),
    );
    fireEvent.click(await launcherBrowser());
    expect(openBrowser).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: "Expand resource pane" }),
    ).toBeEnabled();
    expect(onOpenInEditor).not.toHaveBeenCalled();
  });

  it("keeps the newest browser selected after returning to its Chat", () => {
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "browser:example",
          kind: "browser",
          title: "Example Domain",
          position: 3,
          pinned: false,
          dirty: false,
        },
        {
          id: "browser:wiki",
          kind: "browser",
          title: "Web browser - Wikipedia",
          position: 4,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-focused",
    }));

    render(<AgentArtifactPane />);

    expect(
      screen.getByRole("tab", { name: "Browser Web browser - Wikipedia" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(
      screen.getByRole("tab", { name: "Browser Example Domain" }),
    ).toHaveAttribute("aria-selected", "false");
    expect(screen.queryByRole("region", { name: "New tab" })).toBeNull();
  });

  it("keeps an unowned pinned/legacy browser tab available when switching between Chats", () => {
    pinAcpProjectionIds(["chat-focused", "chat-second"]);
    const secondStore = acpProjectionStoreFor("chat-second");
    const secondScope = {
      projectId: "project-a" as SageProjectId,
      projectGeneration: "0" as ProjectGeneration,
      chatId: "chat-second" as SageChatId,
    };
    secondStore.getState().activateScope(secondScope);
    expect(
      secondStore.getState().applyAuthoritativePage(secondScope, {
        projectId: "project-a",
        chatId: "chat-second",
        title: "Second",
        projectionRevision: "1",
        currentSessionId: "session-b",
        sessions: [{ id: "session-b", ordinal: 1 }],
        turns: [],
        nextCursor: null,
      } as unknown as AcpChatPage),
    ).toBe("accepted");
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "chat-second",
          kind: "chat",
          title: "Second",
          position: 3,
          pinned: false,
          dirty: false,
        },
        {
          id: "browser:shared",
          kind: "browser",
          title: "Example Domain",
          position: 4,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-focused",
    }));

    render(<AgentArtifactPane />);
    const browserTab = screen.getByRole("tab", {
      name: "Browser Example Domain",
    });
    expect(browserTab).toHaveAttribute("aria-selected", "true");

    act(() => {
      pinAgentChatOwner("chat-second");
      useWorkbenchStore.setState({ activeTabId: "chat-second" });
    });
    expect(browserTab).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByRole("region", { name: "New tab" })).toBeNull();
  });

  it("scopes normal browser tabs to their originating Chat across switches and restores them on return", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    nativeBrowser.open
      .mockResolvedValueOnce("browser:chat-a")
      .mockResolvedValueOnce("browser:chat-b");
    pinAcpProjectionIds(["chat-focused", "chat-second"]);
    const secondStore = acpProjectionStoreFor("chat-second");
    const secondScope = {
      projectId: "project-a" as SageProjectId,
      projectGeneration: "0" as ProjectGeneration,
      chatId: "chat-second" as SageChatId,
    };
    secondStore.getState().activateScope(secondScope);
    expect(
      secondStore.getState().applyAuthoritativePage(secondScope, {
        projectId: "project-a",
        chatId: "chat-second",
        title: "Second",
        projectionRevision: "1",
        currentSessionId: "session-b",
        sessions: [{ id: "session-b", ordinal: 1 }],
        turns: [],
        nextCursor: null,
      } as unknown as AcpChatPage),
    ).toBe("accepted");
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "chat-second",
          kind: "chat",
          title: "Second",
          position: 3,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-focused",
    }));

    render(<AgentArtifactPane />);

    // Open a browser tab in Chat A via the "+" launcher
    fireEvent.click(await launcherBrowser());
    const tabA = await screen.findByRole("tab", { name: "Browser New tab" });
    expect(tabA).toHaveAttribute("aria-selected", "true");
    expect(
      useWorkbenchStore.getState().tabs.find((t) => t.id === "browser:chat-a")
        ?.ownerChatId,
    ).toBe("chat-focused");

    // Rename so we can distinguish Chat A's tab from Chat B's tab
    act(() => {
      useWorkbenchStore.setState((state) => ({
        tabs: state.tabs.map((tab) =>
          tab.id === "browser:chat-a"
            ? { ...tab, title: "Docs A", browserUrl: "https://a.example.com" }
            : tab,
        ),
      }));
    });
    expect(screen.getByRole("tab", { name: "Browser Docs A" })).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // Switch to Chat B -> Chat A's normal browser tab must NOT carry over
    act(() => {
      pinAgentChatOwner("chat-second");
      useWorkbenchStore.setState({ activeTabId: "chat-second" });
    });
    expect(screen.queryByRole("tab", { name: "Browser Docs A" })).toBeNull();
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeInTheDocument();

    // Open a browser tab in Chat B -> scoped to Chat B only
    fireEvent.click(await launcherBrowser());
    await screen.findByRole("tab", { name: "Browser New tab" });
    act(() => {
      useWorkbenchStore.setState((state) => ({
        tabs: state.tabs.map((tab) =>
          tab.id === "browser:chat-b"
            ? { ...tab, title: "Docs B", browserUrl: "https://b.example.com" }
            : tab,
        ),
      }));
    });
    expect(screen.getByRole("tab", { name: "Browser Docs B" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.queryByRole("tab", { name: "Browser Docs A" })).toBeNull();

    // Switch back to Chat A -> Chat A's tab reappears and Chat B's tab hides
    act(() => {
      pinAgentChatOwner("chat-focused");
      useWorkbenchStore.setState({ activeTabId: "chat-focused" });
    });
    expect(screen.getByRole("tab", { name: "Browser Docs A" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.queryByRole("tab", { name: "Browser Docs B" })).toBeNull();
  });

  it("keeps a background agent-opened browser tab scoped to its originating Chat", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    browserEvents.listen.mockReset().mockResolvedValue(() => undefined);
    createBrowserSlice(useWorkbenchStore.setState, useWorkbenchStore.getState, {
      subscribe: () => () => undefined,
    } as never);
    let onAgentOpened: (event: {
      payload: {
        projectId: string;
        chatId?: string;
        tabId: string;
        url: string;
      };
    }) => void;
    await waitFor(() => {
      onAgentOpened = browserEvents.listen.mock.calls.find(
        ([name]) => name === "browser:agent-opened",
      )?.[1];
      if (!onAgentOpened) throw new Error("Agent browser listener not ready");
    });
    pinAcpProjectionIds(["chat-focused", "chat-second"]);
    const secondStore = acpProjectionStoreFor("chat-second");
    const secondScope = {
      projectId: "project-a" as SageProjectId,
      projectGeneration: "0" as ProjectGeneration,
      chatId: "chat-second" as SageChatId,
    };
    secondStore.getState().activateScope(secondScope);
    secondStore.getState().applyAuthoritativePage(secondScope, {
      projectId: "project-a",
      chatId: "chat-second",
      title: "Second",
      projectionRevision: "1",
      currentSessionId: "session-b",
      sessions: [{ id: "session-b", ordinal: 1 }],
      turns: [],
      nextCursor: null,
    } as unknown as AcpChatPage);
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "chat-second",
          kind: "chat",
          title: "Second",
          position: 3,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-focused",
    }));

    const onExpandedChange = vi.fn();
    render(<AgentArtifactPane expanded onExpandedChange={onExpandedChange} />);

    // Background agent in chat-second opens a browser tab while chat-focused is active
    act(() => {
      onAgentOpened({
        payload: {
          projectId: "project-a",
          chatId: "chat-second",
          tabId: "browser:bg-agent",
          url: "https://bg.example.com/report",
        },
      });
    });

    expect(
      screen.queryByRole("tab", { name: "Browser bg.example.com" }),
    ).toBeNull();
    expect(useWorkbenchStore.getState().activeTabId).toBe("chat-focused");

    // Switching to chat-second reveals its agent-opened browser tab
    act(() => {
      pinAgentChatOwner("chat-second");
      useWorkbenchStore.setState({ activeTabId: "chat-second" });
    });
    expect(
      screen.getByRole("tab", { name: "Browser bg.example.com" }),
    ).toBeInTheDocument();
  });

  it("does not auto-expand a collapsed pane when switching back to a Chat with existing browser tabs", () => {
    pinAcpProjectionIds(["chat-focused", "chat-second"]);
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "chat-second",
          kind: "chat",
          title: "Second",
          position: 3,
          pinned: false,
          dirty: false,
        },
        {
          id: "browser:chat-a",
          kind: "browser",
          title: "Docs A",
          position: 4,
          pinned: false,
          dirty: false,
          ownerChatId: "chat-focused",
        },
      ],
      activeTabId: "chat-focused",
    }));
    const onExpandedChange = vi.fn();
    const { rerender } = render(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    rerender(
      <AgentArtifactPane
        expanded={false}
        onExpandedChange={onExpandedChange}
      />,
    );
    onExpandedChange.mockClear();

    act(() => {
      pinAgentChatOwner("chat-second");
      useWorkbenchStore.setState({ activeTabId: "chat-second" });
    });
    act(() => {
      pinAgentChatOwner("chat-focused");
      useWorkbenchStore.setState({ activeTabId: "chat-focused" });
    });

    expect(onExpandedChange).not.toHaveBeenCalled();
  });

  it("exposes full paths in accessible tab names with basename-visible middle ellipsis", () => {
    admit("diff:other");
    render(<AgentArtifactPane />);

    const fileTab = screen.getByRole("tab", { name: "File src/app.ts" });
    expect(fileTab).toHaveAttribute("title", "File src/app.ts");
    const filePath = fileTab.querySelector(".tab__path");
    expect(filePath).not.toBeNull();
    expect(filePath?.querySelector(".tab__dir")?.textContent).toBe("src/");
    expect(filePath?.querySelector(".tab__basename")?.textContent).toBe(
      "app.ts",
    );

    const diffTab = screen.getByRole("tab", { name: "Diff src/other.ts" });
    expect(diffTab).toHaveAttribute("title", "Diff src/other.ts");
    expect(diffTab.querySelector(".tab__basename")?.textContent).toBe(
      "other.ts",
    );
  });

  it("does not allocate a collapsed resource edge without a Chat header", () => {
    const { container } = render(<AgentArtifactPane expanded={false} />);
    expect(container.querySelector(".agent-artifact-pane")).toBeNull();
    expect(screen.queryByRole("button", { name: /Show/ })).toBeNull();
  });

  it("names the header trigger for all resources and controls the opened pane", () => {
    const header = render(<div data-testid="resource-header" />);
    const headerNode = header.getByTestId("resource-header");
    const view = render(
      <AgentArtifactPane
        expanded={false}
        focusOnExpand
        headerNode={headerNode}
      />,
    );
    const trigger = screen.getByRole("button", {
      name: /Show files and preview/,
    });
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    const paneId = trigger.getAttribute("aria-controls");
    view.rerender(
      <AgentArtifactPane expanded focusOnExpand headerNode={headerNode} />,
    );
    expect(
      screen.getByRole("dialog", { name: "Agent artifacts" }),
    ).toHaveAttribute("id", paneId);
  });

  it("keeps iframe exit focus within the resource overlay", async () => {
    openPreviewSession();
    render(<AgentArtifactPane focusOnExpand />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    const pane = screen.getByRole("dialog", { name: "Agent artifacts" });
    screen.getByTitle("Sage browser").focus();
    const guards = pane.querySelectorAll<HTMLElement>(
      "[data-artifact-focus-guard]",
    );
    expect(guards).toHaveLength(2);
    guards[1].focus();
    expect(pane.contains(document.activeElement)).toBe(true);
    guards[0].focus();
    expect(pane.contains(document.activeElement)).toBe(true);
  });

  it("renders a clean split-panel collapsed toggle with accessible resource status", () => {
    const onExpandedChange = vi.fn();
    render(
      <AgentArtifactPane
        expanded={false}
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );

    const toggle = screen.getByRole("button", {
      name: "Show files and preview · Ready · 1 resource",
    });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle.querySelector(".agent-artifact-pane__count")).toBeNull();
    expect(toggle.querySelector(".agent-artifact-pane__edge-dot")).toBeNull();
    expect(toggle).toHaveTextContent("");
  });

  it("keeps the collapsed pane compact while announcing its ready state", () => {
    render(
      <AgentArtifactPane expanded={false} headerNode={mountArtifactHeader()} />,
    );
    const toggle = screen.getByRole("button", {
      name: /Show files and preview · Ready · 1 resource/,
    });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle.querySelector(".agent-artifact-pane__edge-copy")).toBeNull();
    expect(toggle.querySelector(".agent-artifact-pane__count")).toBeNull();
    expect(toggle.querySelector(".agent-artifact-pane__edge-dot")).toBeNull();
    expect(toggle).not.toHaveTextContent("Ready");
    expect(toggle).toHaveTextContent("");
  });

  it("shows Preview for a browse session and removes it when the browser closes", async () => {
    openPreviewSession();
    render(<AgentArtifactPane />);

    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/native",
    );

    fireEvent.click(screen.getByRole("button", { name: "Close browser" }));
    expect(screen.queryByTitle("Sage browser")).toBeNull();
    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
  });

  it("keeps Preview sessions isolated per Chat in the actual pane", async () => {
    const secondOwner = {
      projectId: "project-a",
      projectGeneration: "0",
      transitionEpoch: 0,
      chatId: "chat-second",
      sessionId: "session-b",
      runtimeEpoch: "3",
    } as HarnessBrowseOwner;
    pinAcpProjectionIds(["chat-focused", "chat-second"]);
    const secondStore = acpProjectionStoreFor("chat-second");
    const secondScope = {
      projectId: "project-a" as SageProjectId,
      projectGeneration: "0" as ProjectGeneration,
      chatId: "chat-second" as SageChatId,
    };
    secondStore.getState().activateScope(secondScope);
    expect(
      secondStore.getState().applyAuthoritativePage(secondScope, {
        projectId: "project-a",
        chatId: "chat-second",
        title: "Second",
        projectionRevision: "1",
        currentSessionId: "session-b",
        sessions: [{ id: "session-b", ordinal: 1 }],
        turns: [],
        nextCursor: null,
      } as unknown as AcpChatPage),
    ).toBe("accepted");
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "chat-second",
          kind: "chat",
          title: "Second",
          position: 3,
          pinned: false,
          dirty: false,
        },
      ],
    }));
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/focused",
    });
    setHarnessBrowseOwner(secondOwner, ["chat-focused", "chat-second"]);
    applyBrowseIntent({
      owner: secondOwner,
      url: "http://127.0.0.1:5174/second",
    });
    render(<AgentArtifactPane />);
    expect(screen.queryByRole("tab", { name: "Preview" })).toBeNull();
    act(() =>
      setHarnessBrowseOwner(previewOwner, ["chat-focused", "chat-second"]),
    );
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/focused",
    );

    act(() => {
      pinAgentChatOwner(secondOwner.chatId);
      setHarnessBrowseOwner(secondOwner, ["chat-focused", "chat-second"]);
    });
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5174/second",
    );
    expect(screen.queryByTitle("Sage browser")?.getAttribute("src")).not.toBe(
      "http://127.0.0.1:5173/focused",
    );

    act(() => {
      pinAgentChatOwner(focusedOwner.chatId);
      setHarnessBrowseOwner(previewOwner, ["chat-focused", "chat-second"]);
    });
    expect(screen.getByTitle("Sage browser")).toHaveAttribute(
      "src",
      "http://127.0.0.1:5173/focused",
    );
  });

  it("dismisses overlay resources with Escape from portalled Preview chrome", async () => {
    const onExpandedChange = vi.fn();
    openPreviewSession();
    render(
      <AgentArtifactPane focusOnExpand onExpandedChange={onExpandedChange} />,
    );
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    const reload = screen.getByRole("button", { name: "Reload preview" });
    reload.focus();
    fireEvent.keyDown(reload, { key: "Escape" });
    expect(onExpandedChange).toHaveBeenCalledWith(false);
  });

  it("keeps Preview chrome order and returns focus when collapsing", async () => {
    const onExpandedChange = vi.fn();
    applyBrowseIntent({
      owner: previewOwner,
      url: "http://127.0.0.1:5173/app",
    });
    render(<AgentArtifactPane expanded onExpandedChange={onExpandedChange} />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();

    const chrome = screen.getByRole("region", { name: "Sage browser" });
    expect(
      Array.from(chrome.querySelectorAll("button, input")).map((element) =>
        element.getAttribute("aria-label"),
      ),
    ).toEqual([
      "Back",
      "Forward",
      "Reload preview",
      "Close browser",
      "Preview controls",
      "Preview address",
    ]);

    fireEvent.keyDown(screen.getByLabelText("Agent artifacts"), {
      key: "Escape",
    });
    expect(onExpandedChange).toHaveBeenLastCalledWith(false);
  });
});

describe("Agent artifact pane Changes ownership", () => {
  const lateScope = {
    projectId: "project-a" as SageProjectId,
    projectGeneration: "0" as ProjectGeneration,
    chatId: "chat-late" as SageChatId,
  };
  const pageFor = (sessionId: string | null) => {
    const page = JSON.parse(
      JSON.stringify(pageWithEdit()).replaceAll("chat-focused", "chat-late"),
    ) as AcpChatPage & { currentSessionId: string | null };
    page.currentSessionId = sessionId as AcpChatPage["currentSessionId"];
    page.projectionRevision = (
      sessionId ? "9" : "8"
    ) as AcpChatPage["projectionRevision"];
    return page;
  };
  function focusLateChat() {
    pinAcpProjectionIds(["chat-focused", "chat-late"]);
    acpProjectionStoreFor("chat-late").getState().activateScope(lateScope);
    pinAgentChatOwner("chat-late");
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "chat-late",
          kind: "chat",
          title: "Late",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-late",
    });
  }
  afterEach(() => {
    useAgentChangesState.getState().close();
    acpProjectionStoreFor("chat-late").getState().clear();
  });

  it("keeps a Chat with an unloaded projection waiting, then opens its session's Changes", async () => {
    focusLateChat();
    const { rerender } = render(<AgentArtifactPane expanded={false} />);
    rerender(<AgentArtifactPane expanded />);
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeVisible();
    expect(useAgentChangesState.getState().owner).toBeNull();
    act(() => {
      acpProjectionStoreFor("chat-late")
        .getState()
        .applyAuthoritativePage(lateScope, pageFor("session-a"));
    });
    expect(useAgentChangesState.getState().owner).toEqual({
      projectId: "project-a",
      chatId: "chat-late",
      sessionId: "session-a",
    });
    expect(
      await screen.findByRole("region", { name: "Chat changes" }),
    ).toBeVisible();
  });

  it("adopts a started session into the sessionless tab and needs a loaded projection to reuse it", async () => {
    focusLateChat();
    const store = acpProjectionStoreFor("chat-late");
    act(() => {
      store.getState().applyAuthoritativePage(lateScope, pageFor(null));
    });
    const { rerender } = render(<AgentArtifactPane expanded={false} />);
    rerender(<AgentArtifactPane expanded />);
    expect(useAgentChangesState.getState().owner?.sessionId).toBeNull();
    act(() => {
      store.getState().applyAuthoritativePage(lateScope, pageFor("session-a"));
    });
    expect(useAgentChangesState.getState()).toMatchObject({
      owner: { chatId: "chat-late", sessionId: "session-a" },
      selected: true,
    });
    act(() => store.getState().clear());
    expect(screen.queryByRole("region", { name: "Chat changes" })).toBeNull();
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeVisible();
  });

  it("expands for every explicit Changes request on a sessionless Chat", () => {
    focusLateChat();
    act(() => {
      acpProjectionStoreFor("chat-late")
        .getState()
        .applyAuthoritativePage(lateScope, pageFor(null));
    });
    const onExpandedChange = vi.fn();
    const sessionless = () => ({
      projectId: "project-a",
      chatId: "chat-late",
      sessionId: null,
    });
    const { rerender } = render(
      <AgentArtifactPane
        expanded={false}
        onExpandedChange={onExpandedChange}
      />,
    );
    act(() => useAgentChangesState.getState().show(sessionless(), 0));
    expect(onExpandedChange).toHaveBeenLastCalledWith(true);
    rerender(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    rerender(
      <AgentArtifactPane
        expanded={false}
        onExpandedChange={onExpandedChange}
      />,
    );
    onExpandedChange.mockClear();
    act(() => useAgentChangesState.getState().show(sessionless(), 0));
    expect(onExpandedChange).toHaveBeenCalledWith(true);
  });

  it("holds a Changes request made while the projection loads", () => {
    focusLateChat();
    const onExpandedChange = vi.fn();
    render(
      <AgentArtifactPane
        expanded={false}
        onExpandedChange={onExpandedChange}
      />,
    );
    act(() =>
      useAgentChangesState.getState().show(
        {
          projectId: "project-a",
          chatId: "chat-late",
          sessionId: "session-a",
        },
        0,
      ),
    );
    expect(onExpandedChange).not.toHaveBeenCalledWith(true);
    act(() => {
      acpProjectionStoreFor("chat-late")
        .getState()
        .applyAuthoritativePage(lateScope, pageFor("session-a"));
    });
    expect(onExpandedChange).toHaveBeenCalledWith(true);
  });

  it("does not reuse a sessionless tab while the projection is unloaded", async () => {
    focusLateChat();
    act(() =>
      useAgentChangesState.getState().show(
        {
          projectId: "project-a",
          chatId: "chat-late",
          sessionId: null,
        },
        0,
      ),
    );
    render(<AgentArtifactPane expanded />);
    expect(screen.queryByRole("region", { name: "Chat changes" })).toBeNull();
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeVisible();
  });

  it("opens an empty review once the projection confirms no session", async () => {
    focusLateChat();
    act(() => {
      acpProjectionStoreFor("chat-late")
        .getState()
        .applyAuthoritativePage(lateScope, pageFor(null));
    });
    const { rerender } = render(<AgentArtifactPane expanded={false} />);
    rerender(<AgentArtifactPane expanded />);
    expect(useAgentChangesState.getState().owner).toEqual({
      projectId: "project-a",
      chatId: "chat-late",
      sessionId: null,
    });
    expect(
      await screen.findByRole("region", { name: "Chat changes" }),
    ).toBeVisible();
    expect(screen.queryByRole("region", { name: "New tab" })).toBeNull();
  });
});

describe("Agent pane launcher, diagram views and Ask pill", () => {
  it("opens an address typed into the launcher as a browser tab", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const openBrowser = vi.fn(async () => undefined);
    useWorkbenchStore.setState({ openBrowser });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("button", { name: "New tab" }));
    const launcher = await screen.findByRole("region", { name: "New tab" });
    expect(screen.getByRole("button", { name: "New tab" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    // Main's new-tab Tools grid, with its shortcuts, stays in the launcher.
    const tools: [string, string][] = [
      ["Changes", "Control+Shift+G"],
      ["Terminal", "Control+`"],
      ["Files", "Control+P"],
      ["Side chat", "Control+Alt+S"],
    ];
    for (const [name, shortcut] of tools)
      expect(
        await within(launcher).findByRole("button", { name }),
      ).toHaveAttribute("aria-keyshortcuts", expect.stringContaining(shortcut));
    expect(
      within(launcher).getByRole("button", { name: "Terminal options" }),
    ).toBeInTheDocument();
    expect(
      within(launcher).getByRole("button", { name: "Browser tab" }),
    ).toBeEnabled();
    const address = within(launcher).getByRole("textbox", {
      name: "Search or enter a URL",
    });
    fireEvent.change(address, { target: { value: "example.com/docs" } });
    fireEvent.submit(address);
    await waitFor(() =>
      expect(openBrowser).toHaveBeenCalledWith(
        "https://example.com/docs",
        "chat-focused",
      ),
    );
    expect(screen.queryByRole("region", { name: "New tab" })).toBeNull();
  });

  it("shows a terminal dock error where Agent opens Terminal", async () => {
    useTerminalDockStore.setState({
      error: "Terminal visibility could not be saved.",
    });
    try {
      render(<AgentArtifactPane />);
      fireEvent.click(screen.getByRole("button", { name: "New tab" }));
      const launcher = await screen.findByRole("region", { name: "New tab" });
      expect(within(launcher).getByRole("status")).toHaveTextContent(
        "Terminal visibility could not be saved.",
      );
    } finally {
      useTerminalDockStore.setState({ error: null });
    }
  });

  it("refuses a non-web address in the launcher without opening a tab", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const openBrowser = vi.fn(async () => undefined);
    useWorkbenchStore.setState({ openBrowser });
    render(<AgentArtifactPane />);
    fireEvent.click(screen.getByRole("button", { name: "New tab" }));
    const address = await screen.findByRole("textbox", {
      name: "Search or enter a URL",
    });
    fireEvent.change(address, { target: { value: "file:///etc/hosts" } });
    fireEvent.submit(address);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Browser addresses must use HTTP or HTTPS",
    );
    expect(openBrowser).not.toHaveBeenCalled();
  });

  it("opens a diagram as a pill tab, expands the pane, and yields to a file", async () => {
    admit("file:app");
    const onExpandedChange = vi.fn();
    const { rerender } = render(
      <AgentArtifactPane
        expanded={false}
        onExpandedChange={onExpandedChange}
      />,
    );
    act(() =>
      openAgentPaneView(
        {
          chatId: "chat-focused",
          kind: "diagram",
          title: "Flowchart",
          source: "graph TD\nA --> B",
        },
        "flow",
      ),
    );
    expect(onExpandedChange).toHaveBeenCalledWith(true);
    rerender(
      <AgentArtifactPane expanded onExpandedChange={onExpandedChange} />,
    );
    const tab = await screen.findByRole("tab", { name: "Flowchart" });
    expect(tab).toHaveAttribute("aria-selected", "true");
    const view = screen.getByRole("region", { name: "Flowchart" });
    expect(
      await within(view).findByRole(
        "img",
        { name: "Mermaid diagram" },
        { timeout: 4000 },
      ),
    ).toBeVisible();

    fireEvent.click(screen.getByRole("tab", { name: /app\.ts/ }));
    expect(screen.queryByRole("region", { name: "Flowchart" })).toBeNull();
    expect(screen.getByRole("tab", { name: /app\.ts/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );

    fireEvent.click(screen.getByRole("tab", { name: "Flowchart" }));
    fireEvent.click(screen.getByRole("button", { name: "Close Flowchart" }));
    expect(screen.queryByRole("tab", { name: "Flowchart" })).toBeNull();
  });

  it("shows the focused chat's own views beside a second chat, and its toggle hides that pane", async () => {
    const onExpandedChange = vi.fn();
    render(
      <AgentArtifactPane
        expanded
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );
    act(() =>
      openAgentPaneView(
        { chatId: "chat-focused", kind: "backgroundTask", title: "npm test" },
        "task-1",
      ),
    );
    expect(await screen.findByRole("tab", { name: "npm test" })).toBeVisible();
    // Focus moves to the side-by-side chat: its pane has none of the first
    // chat's views and opens on the launcher.
    act(() => pinAgentChatOwner("chat-second"));
    expect(screen.queryByRole("tab", { name: "npm test" })).toBeNull();
    expect(
      await screen.findByRole("region", { name: "New tab" }),
    ).toBeVisible();
    act(() => pinAgentChatOwner("chat-focused"));
    expect(await screen.findByRole("tab", { name: "npm test" })).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", { name: "Hide files and preview" }),
    );
    expect(onExpandedChange).toHaveBeenLastCalledWith(false);
  });

  it("shows a placeholder for a background task until its output is wired", async () => {
    render(<AgentArtifactPane />);
    act(() =>
      openAgentPaneView(
        { chatId: "chat-focused", kind: "backgroundTask", title: "npm test" },
        "task-1",
      ),
    );
    const view = await screen.findByRole("region", { name: "npm test" });
    expect(within(view).getByRole("status")).toHaveTextContent(
      "Not available for this harness yet.",
    );
  });

  it("sends from the maximised pane's Ask pill through the Chat's composer and restores the Chat", async () => {
    const submitted = vi.fn((event: Event) => event.preventDefault());
    const chat = document.createElement("div");
    chat.className = "agent-chat-pane";
    chat.dataset.chatId = "chat-focused";
    const form = document.createElement("form");
    form.className = "composer";
    form.addEventListener("submit", submitted);
    chat.append(form);
    document.body.append(chat);
    try {
      const { rerender } = render(<AgentArtifactPane maximized={false} />);
      expect(
        screen.queryByRole("textbox", { name: "Ask anything" }),
      ).toBeNull();
      const onMaximizedChange = vi.fn();
      rerender(
        <AgentArtifactPane maximized onMaximizedChange={onMaximizedChange} />,
      );
      const ask = await screen.findByRole("textbox", { name: "Ask anything" });
      fireEvent.change(ask, { target: { value: "  Summarise the diff  " } });
      fireEvent.click(screen.getByRole("button", { name: "Send message" }));
      await waitFor(() => expect(submitted).toHaveBeenCalledOnce());
      // The covered Chat comes back to show the turn it just started.
      expect(onMaximizedChange).toHaveBeenCalledWith(false);
      expect(
        useWorkbenchStore.getState().chatUiById["chat-focused"]?.composerText,
      ).toBe("Summarise the diff");
      expect(ask).toHaveValue("");
    } finally {
      chat.remove();
    }
  });

  it("collapses automatically when switching to a chat with no open resources, and stays open when the target chat has resources", () => {
    const onExpandedChange = vi.fn();
    admit("file:app");
    render(
      <AgentArtifactPane
        expanded
        headerNode={mountArtifactHeader()}
        onExpandedChange={onExpandedChange}
      />,
    );
    expect(onExpandedChange).not.toHaveBeenCalled();

    // Switching to chat-second with no resources collapses the pane.
    act(() => pinAgentChatOwner("chat-second"));
    expect(onExpandedChange).toHaveBeenCalledWith(false);
    onExpandedChange.mockClear();

    // Switching back to chat-focused (which owns file:app) keeps it open.
    act(() => pinAgentChatOwner("chat-focused"));
    expect(onExpandedChange).not.toHaveBeenCalled();
  });

  it("shows Artifacts (top 4 + See all), Changed files, and Subagents inside the + New tab launcher", async () => {
    const { setChatArtifacts } =
      await import("../features/artifacts/artifactStoreActions");
    render(<AgentArtifactPane expanded />);
    fireEvent.click(screen.getByRole("button", { name: "New tab" }));
    const launcher = await screen.findByRole("region", { name: "New tab" });
    act(() => {
      acpProjectionStoreFor("chat-focused").getState().applyAuthoritativePage(
        {
          projectId: focusedOwner.projectId,
          chatId: focusedOwner.chatId,
          projectGeneration: previewOwner.projectGeneration,
        },
        pageWithEdit(),
      );
      setChatArtifacts(
        "chat-focused",
        Array.from({ length: 5 }, (_, index) => ({
          id: `art-${index + 1}`,
          projectId: "project-a",
          chatId: "chat-focused",
          turnId: null,
          title: `Artifact ${index + 1}`,
          kind: index % 2 === 0 ? "markdown" : "html",
          version: 1,
          summary: `Summary ${index + 1}`,
          actionable: true,
          unresolvedAnnotationCount: 0,
          resolvedAnnotationCount: 0,
          createdAt: 1000 + index,
          updatedAt: 2000 + index,
          filePath: null,
        })),
      );
    });
    const artifactsSection = await within(launcher).findByRole("region", {
      name: "Artifacts",
    });
    expect(within(artifactsSection).getByText("Artifact 5")).toBeVisible();
    expect(within(artifactsSection).getByText("Artifact 2")).toBeVisible();
    expect(within(artifactsSection).queryByText("Artifact 1")).toBeNull();
    expect(
      within(artifactsSection).getByRole("button", { name: "See all" }),
    ).toBeVisible();
    expect(
      within(launcher).getByRole("region", { name: "Changed files" }),
    ).toBeVisible();
  });
});
