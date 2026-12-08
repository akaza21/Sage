import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeEdge = vi.hoisted(() => vi.fn());
const { listen: listenEdge } = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeEventMock(),
);

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeEdge,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: listenEdge,
}));

import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
  pinAcpProjectionIds,
} from "../../features/chat/acp/state/acpProjectionRegistry";
import { useAgentArtifactFollowStore } from "../../shared/state/agentArtifactFollowStore";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useWorkbenchStore } from "../../app/store";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import type {
  AcpChatPage,
  CuratedBindingId,
  CuratedModelId,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageProjectId,
} from "../../domain/acp";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import { ChatMarkdown } from "../../features/chat/acp/turns/ChatMarkdown";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import { AgentArtifactPane } from "../artifacts/AgentArtifactPane";
import { useAgentPaneViews } from "../../shared/state/agentPaneViews";
import { registerCanvasSurface } from "../surfaceRegistry";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../test/__tests__/tauri";

const initialStore = useWorkbenchStore.getState();

function makePage(): AcpChatPage {
  return {
    projectId: "project-web" as SageProjectId,
    chatId: "chat-web" as SageChatId,
    title: "Security Audit",
    projectionRevision: "1" as ProjectionRevision,
    currentSessionId: "session-web" as SageAgentSessionId,
    sessions: [
      {
        id: "session-web" as SageAgentSessionId,
        ordinal: 1,
        bindingId: "claude-code-sdk" as CuratedBindingId,
        modelId: "opus" as CuratedModelId,
        state: "ready",
        residency: "hot",
        runtimeEpoch: "1" as RuntimeEpoch,
        nextRuntimeEpoch: "2" as RuntimeEpoch,
        capabilities: {
          schemaVersion: 1,
          protocolVersion: "1",
          newSession: true,
          resumeSession: true,
          loadSession: false,
          closeSession: true,
          prompt: true,
          cancel: true,
          activeTurnSteer: false,
          childConversationProjection: false,
          childTranscriptRead: false,
          collaborationEventProjection: false,
          multiRootExtensionSchemaId: null,
          modelCount: 1,
          configCount: 0,
        },
        permissionRequests: false,
        revision: "1" as EntityRevision,
        projectionRevision: "1" as ProjectionRevision,
        legacy: false,
      },
    ],
    turns: [],
    nextCursor: null,
  };
}

function Harness({ text, owner }: { text: string; owner: AgentArtifactOwner }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <div>
      <div data-testid="pane-expanded">{String(expanded)}</div>
      <ChatMarkdown text={text} fileReferenceOwner={owner} />
      <AgentArtifactPane expanded={expanded} onExpandedChange={setExpanded} />
    </div>
  );
}

beforeEach(() => {
  installTauriInternals();
  if (typeof globalThis.ResizeObserver === "undefined") {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
  }
  listenEdge.mockResolvedValue(() => undefined);
  useWorkbenchStore.setState(initialStore, true);
  useWorkbenchStore.setState({
    project: {
      id: "project-web",
      name: "Sage",
      roots: [
        {
          id: "root-web",
          name: "sage",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    projectGeneration: 1,
    projectTransitioning: false,
    tabs: [],
    activeTabId: null,
    userOpenedBrowserTabId: null,
  });
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  useAgentArtifactFollowStore.setState({ records: [] });
  useAgentChangesState.getState().close();
  useSubagentPaneStore.setState({
    tabs: [],
    open: null,
    selected: false,
    openSeq: 0,
  });
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
});

afterEach(() => {
  clearTauriInternals();
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  useWorkbenchStore.setState(initialStore, true);
});

describe("Chat web link clicks open multi-tab in-app browser in the right pane", () => {
  it("opens a new browser tab on each click, expands the collapsed pane, and clears Changes", async () => {
    let nextTab = 0;
    const openedUrls: string[] = [];
    invokeEdge.mockImplementation(
      async (command: string, args?: Record<string, unknown>) => {
        if (command === "browser_open") {
          nextTab += 1;
          openedUrls.push(String(args?.url ?? ""));
          return `browser-${nextTab}`;
        }
        if (command === "list_chat_artifacts") return [];
        if (command === "get_artifact_preferences") {
          return { autoOpenArtifacts: true };
        }
        if (command === "browser_popup_pending") return [];
        if (command === "browser_status") {
          return {
            tabId: args?.tabId,
            url: openedUrls[nextTab - 1] ?? "",
            title: "Page",
            loading: false,
            canGoBack: false,
            canGoForward: false,
            securityState: "secure",
          };
        }
        return null;
      },
    );

    // Dynamically load and register the real browser surface so switching chats exercises native hideBrowser cleanup
    const { BrowserSurface } =
      await import("../../features/browser/BrowserSurface");
    registerCanvasSurface("browser", ({ tab }) => <BrowserSurface tab={tab} />);
    const owner: AgentArtifactOwner = {
      projectId: "project-web",
      chatId: "chat-web",
      sessionId: "session-web",
    } as AgentArtifactOwner;
    const page = makePage();
    pinAgentChatOwner("chat-web");
    pinAcpProjectionIds(["chat-web"]);
    acpProjectionStoreFor("chat-web").setState({
      page,
      scope: {
        projectId: "project-web" as SageProjectId,
        chatId: "chat-web" as SageChatId,
        projectGeneration: "1" as ProjectGeneration,
      },
    });
    useAgentChangesState.getState().show(owner, 1);

    render(
      <Harness
        owner={owner}
        text={
          "Spec: [Sage security audit](https://example.com/artifact/sample-doc), bare https://docs.rs/tauri, quoted `https://example.com/org/project`, autolink <https://example.org/notes>, and [mail](mailto:sec@example.com)."
        }
      />,
    );

    expect(screen.getByTestId("pane-expanded")).toHaveTextContent("false");
    expect(screen.queryByRole("button", { name: "mail" })).toBeNull();
    expect(screen.getByText("mail")).toHaveAttribute(
      "title",
      "mailto:sec@example.com",
    );

    // 1st click: markdown web link -> opens tab 1, expands right pane, clears Changes
    fireEvent.click(
      screen.getByRole("button", { name: "Sage security audit" }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-1"),
    );
    await waitFor(() =>
      expect(screen.getByTestId("pane-expanded")).toHaveTextContent("true"),
    );
    expect(useAgentChangesState.getState().selected).toBe(false);

    // 2nd click: bare URL -> opens a second distinct browser tab
    fireEvent.click(
      screen.getByRole("button", { name: "https://docs.rs/tauri" }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-2"),
    );

    // 3rd click: backtick-quoted URL -> opens a third distinct browser tab
    fireEvent.click(
      screen.getByRole("button", {
        name: "Open https://example.com/org/project in browser",
      }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-3"),
    );

    // 4th click: autolink URL -> opens a fourth distinct browser tab
    fireEvent.click(
      screen.getByRole("button", { name: "https://example.org/notes" }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-4"),
    );

    expect(openedUrls).toEqual([
      "https://example.com/artifact/sample-doc",
      "https://docs.rs/tauri",
      "https://example.com/org/project",
      "https://example.org/notes",
    ]);
    const browserTabs = useWorkbenchStore
      .getState()
      .tabs.filter((tab) => tab.kind === "browser");
    expect(browserTabs.map((tab) => tab.id)).toEqual([
      "browser-1",
      "browser-2",
      "browser-3",
      "browser-4",
    ]);
    expect(browserTabs.every((tab) => tab.ownerChatId === "chat-web")).toBe(
      true,
    );

    // Wait for browser-4's LiveBrowserSurface to mount and become selected
    await waitFor(() =>
      expect(
        screen.getByRole("tab", { name: "Browser example.org" }),
      ).toHaveAttribute("aria-selected", "true"),
    );
    expect(
      screen.getByRole("region", { name: "Browser page" }),
    ).toBeInTheDocument();

    // Switching to another chat hides Chat A's web-link browser tabs cleanly,
    // invokes native browser_hide so WebView2 does not leak over Chat B, and
    // switching back restores them.
    invokeEdge.mockClear();
    pinAgentChatOwner("chat-other");
    await waitFor(() =>
      expect(screen.queryByRole("tab", { name: /Browser / })).toBeNull(),
    );
    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("browser_hide", {
        tabId: "browser-4",
      }),
    );
    pinAgentChatOwner("chat-web");
    await waitFor(() =>
      expect(screen.getAllByRole("tab", { name: /Browser / })).toHaveLength(4),
    );
  });
});
