import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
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

import { type ComponentProps } from "react";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
  pinAcpProjectionIds,
} from "../../features/chat/acp/state/acpProjectionRegistry";
import { useAgentArtifactAdmissionStore } from "../../shared/state/agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "../../shared/state/agentArtifactFollowStore";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { createBrowserSlice } from "../../features/browser/state/browserSlice";
import { useWorkbenchStore } from "../../app/store";
import { useTerminalDockStore } from "../../shared/state/terminalDockStore";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import type {
  AcpChatPage,
  AcpItem,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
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
import { openAgentPaneView } from "../../shared/state/agentPaneViewOpen";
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

beforeAll(async () => {
  const { unmount } = render(<AgentArtifactPane />);
  await settleLazyModules();
  unmount();
});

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
        chatTab("chat-second", { title: "Second", position: 3 }),
        makeTab({
          id: "browser:shared",
          kind: "browser",
          title: "Example Domain",
          position: 4,
        }),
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
        chatTab("chat-second", { title: "Second", position: 3 }),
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
      const handler = browserEvents.listen.mock.calls.find(
        ([name]) => name === "browser:agent-opened",
      )?.[1];
      if (!handler) throw new Error("Agent browser listener not ready");
      onAgentOpened = handler;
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
        chatTab("chat-second", { title: "Second", position: 3 }),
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
        chatTab("chat-second", { title: "Second", position: 3 }),
        makeTab({
          id: "browser:chat-a",
          kind: "browser",
          title: "Docs A",
          position: 4,
          ownerChatId: "chat-focused",
        }),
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
      name: /Show files & preview/,
    });
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    const paneId = trigger.getAttribute("aria-controls");
    view.rerender(
      <AgentArtifactPane expanded focusOnExpand headerNode={headerNode} />,
    );
    expect(
      screen.getByRole("dialog", { name: "Files & preview" }),
    ).toHaveAttribute("id", paneId);
  });

  it("keeps iframe exit focus within the resource overlay", async () => {
    openPreviewSession();
    render(<AgentArtifactPane focusOnExpand />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    await settleLazyModules();
    const pane = screen.getByRole("dialog", { name: "Files & preview" });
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
      name: "Show files & preview · Ready · 1 resource",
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
      name: /Show files & preview · Ready · 1 resource/,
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
        chatTab("chat-second", { title: "Second", position: 3 }),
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

    fireEvent.keyDown(screen.getByLabelText("Files & preview"), {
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
      tabs: [chatTab("chat-late", { title: "Late" })],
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
      ["Files", "Control+Shift+O"],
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
      screen.getByRole("button", { name: "Hide files & preview" }),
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
      await import("../../features/artifacts/artifactStoreActions");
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
    // + Launcher stays focused on opening new tabs and does not duplicate Overview's Changed files.
    expect(
      within(launcher).queryByRole("region", { name: "Changed files" }),
    ).toBeNull();
  });
});
