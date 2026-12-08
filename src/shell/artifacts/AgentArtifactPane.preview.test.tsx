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
import {
  agentArtifactFollowRecordFor,
  useAgentArtifactFollowStore,
} from "../../shared/state/agentArtifactFollowStore";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { createBrowserSlice } from "../../features/browser/state/browserSlice";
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
import {
  applyBrowseIntent,
  clearBrowseSession,
  clearBrowseSessions,
  setHarnessBrowseOwner,
  type HarnessBrowseOwner,
} from "../../shared/state/harnessBrowse";
import { usePreviewTargetLifetime } from "../../features/preview/usePreviewTargetLifetime";
import { settleLazyModules } from "../../test/settleLazyModules";
import { AgentArtifactPane as Pane } from "./AgentArtifactPane";
import { useAgentPaneViews } from "../../shared/state/agentPaneViews";
import { getWarning, queryWarning } from "../../test/notice";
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
        makeTab({
          id: "diff:root-a:src/new file.ts",
          kind: "diff",
          title: "new file.ts",
          position: current.tabs.length,
          resource: { rootId: "root-a", relativePath: "src/new file.ts" },
        }),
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
        chatTab("chat-focused", { title: "Focused" }),
        makeTab({
          id: "file:app",
          title: "app.ts",
          position: 1,
          resource: { rootId: "root-a", relativePath: "src/app.ts" },
        }),
        makeTab({
          id: "file:readme",
          title: "README.md",
          position: 2,
          resource: { rootId: "root-a", relativePath: "README.md" },
        }),
        makeTab({
          id: "diff:other",
          kind: "diff",
          title: "other.ts",
          position: 3,
          resource: { rootId: "root-a", relativePath: "src/other.ts" },
        }),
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
        chatTab("chat-focused", { title: "Focused" }),
        makeTab({
          id: "file:app",
          title: "app.ts",
          position: 1,
          dirty: true,
          resource: { rootId: "root-a", relativePath: "src/app.ts" },
        }),
        makeTab({
          id: "file:readme",
          title: "README.md",
          position: 2,
          resource: { rootId: "root-a", relativePath: "README.md" },
        }),
        makeTab({
          id: "diff:other",
          kind: "diff",
          title: "other.ts",
          position: 3,
          resource: { rootId: "root-a", relativePath: "src/other.ts" },
        }),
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
      const handler = browserEvents.listen.mock.calls.find(
        ([name]) => name === "browser:agent-opened",
      )?.[1];
      if (!handler) throw new Error("Agent browser listener not ready");
      onAgentOpened = handler;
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
        const handler = browserEvents.listen.mock.calls.find(
          ([name]) => name === "browser:popup-request",
        )?.[1];
        if (!handler) throw new Error("Popup listener not ready");
        onPopup = handler;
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
        makeTab({
          id: "browser:a",
          kind: "browser",
          title: "New tab",
          favicon: "data:image/png;base64,iVBORw0KGgo=",
          position: 8,
        }),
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
        makeTab({
          id: "browser:example",
          kind: "browser",
          title: "Example Domain",
          position: 3,
        }),
        makeTab({
          id: "browser:wiki",
          kind: "browser",
          title: "Web browser - Wikipedia",
          position: 4,
        }),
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
});
