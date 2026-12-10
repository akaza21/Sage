import {
  deferred,
  chatTab as makeChatTab,
  tab as makeTab,
} from "../test/__tests__/factories";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AcpChatPage } from "../domain/acp";
import { resourceKey } from "../domain/resourceIdentity";
import type { ChatMessage, WorkbenchTab } from "../domain/chat";
import type { BufferSnapshotAck, EditorDocument } from "../domain/editor";
import type { BootstrapSnapshot } from "../domain/project";
import type { ResourceRef } from "../domain/resource";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { desktop } from "../services/desktop";
import { useWorkbenchStore } from "./store";
import { useAcpProjectionStore } from "../features/chat/acp/state/acpProjectionStore";
import {
  acpProjectionStoreFor,
  releaseAcpProjectionStore,
} from "../features/chat/acp/state/acpProjectionRegistry";

const projectPort = getWorkbenchPorts().project;
type WorkbenchPorts = ReturnType<typeof getWorkbenchPorts>;
type AgentSendResult = Awaited<
  ReturnType<WorkbenchPorts["agent"]["sendPrompt"]>
>;

const resource = (relativePath: string, rootId = "root-a"): ResourceRef => ({
  rootId,
  relativePath,
});
const editorPort = getWorkbenchPorts().editor;
const chatTab: WorkbenchTab = makeChatTab("chat:a", {
  title: "Chat: A",
  pinned: true,
});
const chatTabB: WorkbenchTab = makeChatTab("chat:b", {
  title: "Chat: B",
  position: 1,
  status: "idle",
});

function document(
  target: ResourceRef,
  content: string,
  revision: number,
  dirty: boolean,
): EditorDocument {
  const version = {
    fingerprint: dirty ? "base" : `saved-${revision}`,
    byteLen: content.length,
    modifiedAt: null,
  };
  return {
    resource: target,
    disk: version,
    base: version,
    buffer: {
      fingerprint: dirty ? `buffer-${revision}` : version.fingerprint,
      byteLen: content.length,
      revision,
      content,
    },
    lineEnding: "lf",
    dirty,
    conflict: null,
  };
}

function snapshotB(): BootstrapSnapshot {
  return {
    transitionEpoch: 1,
    projects: [
      { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
      { id: "project-b", name: "B", rootCount: 1, lastOpenedAt: 2 },
    ],
    project: {
      id: "project-b",
      name: "B",
      roots: [
        {
          id: "root-b",
          name: "B",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    tabs: [makeChatTab("chat:b", { title: "Chat: B", pinned: true })],
    archivedChats: [],
    activeTabId: "chat:b",
    selectedRootId: "root-b",
    selectedResource: null,
    harnesses: [],
    sessionId: "session-b",
    selectedHarnessId: null,
    selectedModelId: null,
    messages: [],
    repositories: { roots: [], truncated: false, elapsedMs: 0 },
    turnChanges: [],
    recoveredBuffers: [],
    recoveryNotice: null,
  };
}

function chatProjection(
  tabs: WorkbenchTab[],
  activeTabId: string,
  transitionEpoch: number,
  sessionId: string | null,
  messages: ChatMessage[],
  selectedRootId = "root-a",
  selectedResource: ResourceRef | null = null,
  archivedChats: BootstrapSnapshot["archivedChats"] = [],
): BootstrapSnapshot {
  const state = useWorkbenchStore.getState();
  return {
    transitionEpoch,
    projects: state.projects,
    project: state.project,
    tabs,
    archivedChats,
    activeTabId,
    selectedRootId,
    selectedResource,
    harnesses: [],
    sessionId,
    selectedHarnessId: null,
    selectedModelId: null,
    messages,
    repositories: { roots: [], truncated: false, elapsedMs: 0 },
    turnChanges: [],
    recoveredBuffers: [],
    recoveryNotice: null,
  };
}

describe("workbench resource and project navigation", () => {
  beforeEach(() => {
    useWorkbenchStore.setState({
      phase: "ready",
      nativeTransitionEpoch: 0,
      projects: [{ id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 }],
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "A",
            ordinal: 0,
            availability: "available",
            message: null,
          },
          {
            id: "root-b",
            name: "B",
            ordinal: 1,
            availability: "available",
            message: null,
          },
        ],
      },
      tabs: [chatTab],
      archivedChats: [],
      activeTabId: chatTab.id,
      selectedRootId: "root-a",
      selectedResource: null,
      sidebarOpen: false,
      sidebarView: "sourceControl",
      error: null,
      projectGeneration: 0,
      projectTransitioning: false,
      directoryListings: {},
      expandedDirectories: {},
      activeEditor: null,
      fileNavigationTarget: null,
      pendingCloseTabId: null,
      diffs: {},
      requestGenerations: {},
      requestIntentSequence: 0,
      repositories: { roots: [], truncated: false, elapsedMs: 0 },
      repositoryRefreshing: false,
      harnesses: [],
      selectedHarnessId: null,
      selectedModelId: null,
      models: [],
      harnessDiscoveryPhase: "idle",
      harnessDiscoveryError: null,
      sendRequestGeneration: 0,
      chatOwnershipEpoch: 0,
      chatUiById: {},
      chatError: null,
      composerText: "",
      sending: false,
      sessionId: "session-a",
      messages: [],
      recoveryNotice: null,
    });
    vi.spyOn(getWorkbenchPorts().chat, "activateChat").mockImplementation(
      async (currentLayout, expectedTransitionEpoch) => {
        const state = useWorkbenchStore.getState();
        return {
          committed: true,
          transitionEpoch: expectedTransitionEpoch + 1,
          snapshot: {
            transitionEpoch: expectedTransitionEpoch + 1,
            projects: state.projects,
            project: state.project,
            tabs: currentLayout.tabs,
            archivedChats: state.archivedChats,
            activeTabId: currentLayout.activeTabId,
            selectedRootId: currentLayout.selectedRootId,
            selectedResource: currentLayout.selectedResource,
            harnesses: state.harnesses,
            sessionId: null,
            selectedHarnessId: null,
            selectedModelId: null,
            messages: [],
            repositories: state.repositories,
            turnChanges: state.turnChanges,
            recoveredBuffers: [],
            recoveryNotice: null,
          },
          recoveryError: null,
        };
      },
    );
    vi.spyOn(getWorkbenchPorts().chat, "renameChat").mockImplementation(
      async (_request, expectedTransitionEpoch) => ({
        committed: false,
        transitionEpoch: expectedTransitionEpoch,
        snapshot: null,
        recoveryError: "rename not configured",
      }),
    );
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("preserves the detached Chat when restore is not committed", async () => {
    const restore = vi
      .spyOn(getWorkbenchPorts().chat, "restoreChat")
      .mockResolvedValue({
        committed: false,
        transitionEpoch: 0,
        snapshot: null,
        recoveryError: "restore rejected",
      });
    useWorkbenchStore.setState({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
    });

    expect(await useWorkbenchStore.getState().restoreChat(chatTab.id)).toBe(
      false,
    );
    expect(restore).toHaveBeenCalledOnce();
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
      projectTransitioning: false,
      error: "restore rejected",
    });
  });

  it("reloads the detached Chat authoritatively when restore throws", async () => {
    vi.spyOn(getWorkbenchPorts().chat, "restoreChat").mockRejectedValue(
      new Error("restore transport interrupted"),
    );
    const bootstrap = vi
      .spyOn(getWorkbenchPorts().project, "getBootstrapSnapshot")
      .mockResolvedValue(
        chatProjection([chatTabB], chatTabB.id, 0, null, [], "root-a", null, [
          { id: chatTab.id, title: chatTab.title },
        ]),
      );
    useWorkbenchStore.setState({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
    });

    expect(await useWorkbenchStore.getState().restoreChat(chatTab.id)).toBe(
      false,
    );
    expect(bootstrap).toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
      projectTransitioning: false,
      error: "restore transport interrupted",
    });
  });

  it("adopts a newer divergent projection after stale restore completion", async () => {
    const restoredTab = {
      ...chatTab,
      position: 2,
      pinned: false,
      status: "idle" as const,
    };
    vi.spyOn(getWorkbenchPorts().chat, "restoreChat").mockResolvedValue({
      committed: false,
      transitionEpoch: 2,
      snapshot: null,
      recoveryError: "stale restore",
    });
    const bootstrap = vi
      .spyOn(getWorkbenchPorts().project, "getBootstrapSnapshot")
      .mockResolvedValue(
        chatProjection([chatTabB, restoredTab], chatTabB.id, 2, null, []),
      );
    useWorkbenchStore.setState({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
    });

    expect(await useWorkbenchStore.getState().restoreChat(chatTab.id)).toBe(
      false,
    );
    expect(bootstrap).toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      nativeTransitionEpoch: 2,
      tabs: [chatTabB, restoredTab],
      activeTabId: chatTabB.id,
      archivedChats: [],
      projectTransitioning: false,
    });
  });

  it("blocks restore when the active File editor cannot be snapshotted", async () => {
    const selectedResource = resource("src/current.ts");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:current",
      title: "current.ts",
      position: 2,
      dirty: true,
      status: "idle",
      resource: selectedResource,
    });
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockRejectedValue(
      new Error("snapshot unavailable"),
    );
    const restore = vi.spyOn(getWorkbenchPorts().chat, "restoreChat");
    useWorkbenchStore.setState({
      tabs: [chatTabB, fileTab],
      activeTabId: fileTab.id,
      selectedResource,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
      activeEditor: {
        phase: "ready",
        resource: selectedResource,
        document: document(selectedResource, "before restore", 0, false),
        content: "must survive",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    expect(await useWorkbenchStore.getState().restoreChat(chatTab.id)).toBe(
      false,
    );
    expect(restore).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      projectTransitioning: false,
      error: expect.stringContaining("snapshot unavailable"),
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
      activeEditor: {
        phase: "ready",
        content: "must survive",
        revision: 1,
        persistedRevision: 0,
      },
    });
  });

  it("preserves Chat titles when rename is not committed", async () => {
    vi.spyOn(getWorkbenchPorts().chat, "renameChat").mockResolvedValue({
      committed: false,
      transitionEpoch: 0,
      snapshot: null,
      recoveryError: "rename rejected",
    });
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    const committed = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "Focus");

    expect(committed).toBe(false);
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      error: "rename rejected",
      projectTransitioning: false,
    });
  });

  it("rejects a committed rename projection with mismatched selection", async () => {
    const renamedTab = { ...chatTabB, title: "Chat: Focus" };
    vi.spyOn(getWorkbenchPorts().chat, "renameChat").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: chatProjection(
        [chatTab, renamedTab],
        chatTab.id,
        1,
        "session-a",
        [],
        "root-b",
        resource("src/unexpected.ts", "root-b"),
      ),
      recoveryError: null,
    });
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    const committed = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "Focus");

    expect(committed).toBe(false);
    expect(useWorkbenchStore.getState()).toMatchObject({
      phase: "error",
      error: expect.stringContaining("invalid projection"),
    });
  });

  it("reconciles ambiguous and stale rename completions authoritatively", async () => {
    const renamedTab = { ...chatTabB, title: "Chat: Recovered" };
    vi.spyOn(getWorkbenchPorts().chat, "renameChat")
      .mockRejectedValueOnce(new Error("transport interrupted"))
      .mockResolvedValueOnce({
        committed: false,
        transitionEpoch: 3,
        snapshot: null,
        recoveryError: "stale rename",
      });
    vi.spyOn(getWorkbenchPorts().project, "getBootstrapSnapshot")
      .mockResolvedValueOnce(
        chatProjection([chatTab, renamedTab], chatTab.id, 1, "session-a", []),
      )
      .mockResolvedValueOnce(
        chatProjection(
          [chatTab, { ...chatTabB, title: "Chat: Newer" }],
          chatTab.id,
          3,
          "session-a",
          [],
        ),
      );
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    const recovered = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "Recovered");
    expect(recovered).toBe(true);
    expect(useWorkbenchStore.getState().tabs).toEqual([chatTab, renamedTab]);

    const stale = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "Stale");
    expect(stale).toBe(false);
    expect(useWorkbenchStore.getState()).toMatchObject({
      nativeTransitionEpoch: 3,
      tabs: [chatTab, { ...chatTabB, title: "Chat: Newer" }],
      activeTabId: chatTab.id,
      sessionId: "session-a",
    });
  });

  it("rejects invalid rename input before invoking the desktop", async () => {
    const rename = vi.spyOn(getWorkbenchPorts().chat, "renameChat");
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    const committed = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, " \t ");

    expect(committed).toBe(false);
    expect(rename).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().error).toContain("not be empty");
  });

  it("does not project a Chat completion while a File tab is active", async () => {
    const pending = deferred<AgentSendResult>();
    vi.spyOn(getWorkbenchPorts().agent, "sendPrompt").mockReturnValue(
      pending.promise,
    );
    const fileTab: WorkbenchTab = makeTab({
      id: "file:a",
      title: "main.rs",
      position: 1,
      resource: resource("src/main.rs"),
    });
    useWorkbenchStore.setState({
      tabs: [chatTab, fileTab],
      selectedHarnessId: "sage-simulator",
      selectedModelId: "sim-fast",
      composerText: "continue",
    });

    const sending = useWorkbenchStore.getState().sendPrompt();
    useWorkbenchStore.setState({ activeTabId: fileTab.id });
    pending.resolve({
      sessionId: "session-new",
      messages: [
        {
          id: "message-new",
          sessionId: "session-new",
          sequence: 2,
          role: "assistant",
          text: "ack",
          createdAt: 2,
        },
      ],
    });
    await sending;

    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: fileTab.id,
      sessionId: "session-a",
      sending: false,
    });
  });

  it("does not let an archived Chat send overwrite the next Chat", async () => {
    const pending = deferred<AgentSendResult>();
    vi.spyOn(getWorkbenchPorts().agent, "sendPrompt").mockReturnValue(
      pending.promise,
    );
    vi.spyOn(getWorkbenchPorts().chat, "archiveChat").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: chatProjection(
        [chatTabB],
        chatTabB.id,
        1,
        null,
        [],
        "root-a",
        null,
        [{ id: chatTab.id, title: chatTab.title }],
      ),
      recoveryError: null,
    });
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB],
      selectedHarnessId: "sage-simulator",
      selectedModelId: "sim-fast",
      composerText: "continue",
    });

    const sending = useWorkbenchStore.getState().sendPrompt();
    useWorkbenchStore.getState().closeTab(chatTab.id);
    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe(chatTabB.id),
    );
    pending.resolve({ sessionId: "detached-session", messages: [] });
    await sending;

    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTabB],
      sending: false,
      sessionId: null,
      messages: [],
    });
  });

  it("never lets Chat A completion overwrite Chat B and reloads A authoritatively", async () => {
    const chatB: WorkbenchTab = makeChatTab("chat:b", {
      title: "Chat: B",
      position: 1,
      status: "idle",
    });
    const message = (id: string, sessionId: string, text: string) => ({
      id,
      sessionId,
      sequence: 1,
      role: "assistant" as const,
      text,
      createdAt: 1,
    });
    const projection = (
      active: WorkbenchTab,
      transitionEpoch: number,
      messages: ChatMessage[],
      sessionId: string,
    ): BootstrapSnapshot => ({
      transitionEpoch,
      projects: useWorkbenchStore.getState().projects,
      project: useWorkbenchStore.getState().project,
      tabs: [chatTab, chatB],
      archivedChats: [],
      activeTabId: active.id,
      selectedRootId: "root-a",
      selectedResource: null,
      harnesses: [],
      sessionId,
      selectedHarnessId: null,
      selectedModelId: null,
      messages,
      repositories: { roots: [], truncated: false, elapsedMs: 0 },
      turnChanges: [],
      recoveredBuffers: [],
      recoveryNotice: null,
    });
    const pending = deferred<AgentSendResult>();
    vi.spyOn(getWorkbenchPorts().agent, "sendPrompt").mockReturnValue(
      pending.promise,
    );
    const chatBMessages = [message("b-message", "session-b", "B only")];
    const chatAMessages = [message("a-message", "session-a2", "A complete")];
    const activate = vi
      .spyOn(getWorkbenchPorts().chat, "activateChat")
      .mockResolvedValueOnce({
        committed: true,
        transitionEpoch: 1,
        snapshot: projection(chatB, 1, chatBMessages, "session-b"),
        recoveryError: null,
      })
      .mockResolvedValueOnce({
        committed: true,
        transitionEpoch: 2,
        snapshot: projection(chatTab, 2, chatAMessages, "session-a2"),
        recoveryError: null,
      });
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
    useWorkbenchStore.setState({
      tabs: [chatTab, chatB],
      selectedHarnessId: "sage-simulator",
      selectedModelId: "sim-fast",
      composerText: "run A",
    });

    const sendingA = useWorkbenchStore.getState().sendPrompt();
    await useWorkbenchStore.getState().activateTab(chatB.id);
    pending.resolve({ sessionId: "session-a2", messages: chatAMessages });
    await sendingA;

    expect(activate).toHaveBeenNthCalledWith(
      1,
      expect.objectContaining({ activeTabId: chatB.id }),
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatB.id,
      sessionId: "session-b",
      messages: chatBMessages,
    });

    await useWorkbenchStore.getState().activateTab(chatTab.id);
    expect(activate).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({ activeTabId: chatTab.id }),
      1,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatTab.id,
      sessionId: "session-a2",
      messages: chatAMessages,
    });
  });

  it("reloads the next Chat authoritatively when the active Chat closes", async () => {
    const chatB: WorkbenchTab = makeChatTab("chat:b", {
      title: "Chat: B",
      position: 1,
      status: "idle",
    });
    const messages: ChatMessage[] = [
      {
        id: "b-message",
        sessionId: "session-b",
        sequence: 1,
        role: "assistant",
        text: "B only",
        createdAt: 1,
      },
    ];
    const archive = vi
      .spyOn(getWorkbenchPorts().chat, "archiveChat")
      .mockResolvedValueOnce({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          transitionEpoch: 1,
          projects: useWorkbenchStore.getState().projects,
          project: useWorkbenchStore.getState().project,
          tabs: [chatB],
          archivedChats: [{ id: chatTab.id, title: chatTab.title }],
          activeTabId: chatB.id,
          selectedRootId: "root-a",
          selectedResource: null,
          harnesses: [],
          sessionId: "session-b",
          selectedHarnessId: null,
          selectedModelId: null,
          messages,
          repositories: { roots: [], truncated: false, elapsedMs: 0 },
          turnChanges: [],
          recoveredBuffers: [],
          recoveryNotice: null,
        },
        recoveryError: null,
      });
    useWorkbenchStore.setState({ tabs: [chatTab, chatB] });

    useWorkbenchStore.getState().closeTab(chatTab.id);

    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState()).toMatchObject({
        activeTabId: chatB.id,
        sessionId: "session-b",
        messages,
        projectTransitioning: false,
      });
    });
    expect(archive).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        chatId: chatTab.id,
        currentLayout: expect.objectContaining({
          tabs: [chatTab, chatB],
          activeTabId: chatTab.id,
        }),
      },
      0,
    );
  });

  it("preserves the active Chat when transactional close is not committed", async () => {
    const bootstrap = vi.spyOn(
      getWorkbenchPorts().project,
      "getBootstrapSnapshot",
    );
    const archive = vi
      .spyOn(getWorkbenchPorts().chat, "archiveChat")
      .mockResolvedValue({
        committed: false,
        transitionEpoch: 0,
        snapshot: null,
        recoveryError: "close rejected",
      });
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    useWorkbenchStore.getState().closeTab(chatTab.id);

    await vi.waitFor(() => expect(archive).toHaveBeenCalled());
    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    });
    expect(archive).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        chatId: chatTab.id,
        currentLayout: expect.objectContaining({
          tabs: [chatTab, chatTabB],
          activeTabId: chatTab.id,
        }),
      },
      0,
    );
    expect(bootstrap).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      sessionId: "session-a",
      messages: [],
      error: "close rejected",
    });
  });

  it("restores the authoritative Chat when transactional close throws", async () => {
    vi.spyOn(getWorkbenchPorts().chat, "archiveChat").mockRejectedValue(
      new Error("transport interrupted"),
    );
    const bootstrap = vi
      .spyOn(getWorkbenchPorts().project, "getBootstrapSnapshot")
      .mockResolvedValue(
        chatProjection([chatTab, chatTabB], chatTab.id, 0, "session-a", []),
      );
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    useWorkbenchStore.getState().closeTab(chatTab.id);

    await vi.waitFor(() =>
      expect(getWorkbenchPorts().chat.archiveChat).toHaveBeenCalled(),
    );
    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    });
    expect(bootstrap).toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      sessionId: "session-a",
      messages: [],
      error: "transport interrupted",
    });
  });

  it("adopts divergent authoritative state after a stale close completion", async () => {
    const messages: ChatMessage[] = [
      {
        id: "b-message",
        sessionId: "session-b",
        sequence: 1,
        role: "assistant",
        text: "B won",
        createdAt: 1,
      },
    ];
    vi.spyOn(getWorkbenchPorts().chat, "archiveChat").mockResolvedValue({
      committed: false,
      transitionEpoch: 2,
      snapshot: null,
      recoveryError: "stale close",
    });
    const bootstrap = vi
      .spyOn(getWorkbenchPorts().project, "getBootstrapSnapshot")
      .mockResolvedValue(
        chatProjection(
          [chatTab, chatTabB],
          chatTabB.id,
          2,
          "session-b",
          messages,
        ),
      );
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    useWorkbenchStore.getState().closeTab(chatTab.id);

    await vi.waitFor(() =>
      expect(getWorkbenchPorts().chat.archiveChat).toHaveBeenCalled(),
    );
    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    });
    expect(bootstrap).toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      nativeTransitionEpoch: 2,
      tabs: [chatTab, chatTabB],
      activeTabId: chatTabB.id,
      sessionId: "session-b",
      messages,
    });
  });

  it("keeps the same relative path in two roots as distinct tabs and caches", async () => {
    const left = resource("src/main.rs", "root-a");
    const right = resource("src/main.rs", "root-b");
    await useWorkbenchStore.getState().openFile(left);
    await useWorkbenchStore.getState().openFile(right);

    const files = useWorkbenchStore
      .getState()
      .tabs.filter((tab) => tab.kind === "file");
    expect(files).toHaveLength(2);
    expect(files.map((tab) => tab.resource?.rootId)).toEqual([
      "root-a",
      "root-b",
    ]);
    expect(resourceKey(left)).not.toBe(resourceKey(right));
  });

  it("opens the exact root-qualified match without losing a dirty editor", async () => {
    const left = resource("src/main.rs", "root-a");
    const right = resource("src/main.rs", "root-b");
    const leftTab: WorkbenchTab = makeTab({
      id: "file:left-main",
      title: "main.rs",
      position: 1,
      dirty: true,
      resource: left,
    });
    const rightTab: WorkbenchTab = {
      ...leftTab,
      id: "file:right-main",
      position: 2,
      dirty: false,
      resource: right,
    };
    const snapshot = vi
      .spyOn(editorPort, "snapshotEditorBuffer")
      .mockResolvedValue({
        revision: 2,
        applied: true,
        persistedAt: 1,
        dirty: true,
      });
    vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
      document(right, "fn needle() {}\n", 0, false),
    );
    useWorkbenchStore.setState({
      tabs: [chatTab, leftTab, rightTab],
      activeTabId: leftTab.id,
      selectedRootId: left.rootId,
      selectedResource: left,
      activeEditor: {
        phase: "ready",
        resource: left,
        document: document(left, "saved\n", 0, false),
        content: "unsaved local change\n",
        revision: 2,
        persistedRevision: 1,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    await useWorkbenchStore.getState().openFileLocation({
      projectId: "project-a",
      transitionEpoch: 0,
      resource: right,
      lineNumber: 1,
      columnNumber: 4,
      selection: {
        kind: "match",
        query: "needle",
        caseSensitive: false,
      },
    });

    expect(snapshot).toHaveBeenCalledWith(
      expect.objectContaining({
        resource: left,
        content: "unsaved local change\n",
        revision: 2,
      }),
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: rightTab.id,
      selectedRootId: "root-b",
      selectedResource: right,
      fileNavigationTarget: {
        resource: right,
        lineNumber: 1,
        columnNumber: 4,
        selection: {
          kind: "match",
          query: "needle",
          caseSensitive: false,
        },
      },
    });
    expect(
      useWorkbenchStore.getState().tabs.find((tab) => tab.id === leftTab.id),
    ).toMatchObject({ dirty: true, resource: left });
  });

  it("retires file-location navigation when its Project intent becomes stale", async () => {
    const target = resource("src/stale.ts");
    const pending = deferred<EditorDocument>();
    vi.spyOn(editorPort, "openEditorDocument").mockReturnValue(pending.promise);

    const navigation = useWorkbenchStore.getState().openFileLocation({
      projectId: "project-a",
      transitionEpoch: 0,
      resource: target,
      lineNumber: 2,
      columnNumber: 3,
      selection: { kind: "caret" },
    });
    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
        phase: "loading",
        resource: target,
      }),
    );

    useWorkbenchStore.setState({
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      fileNavigationTarget: null,
    });
    pending.resolve(document(target, "one\nneedle\n", 0, false));
    await navigation;

    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });

  it.each([true, false])(
    "reveals new and existing files with compact drawer dismissal (%s)",
    async (compact) => {
      vi.stubGlobal("matchMedia", () => ({ matches: compact }));
      const target = resource("src/new-file.ts");
      vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
        document(target, "export const value = 1;", 0, false),
      );
      await useWorkbenchStore.getState().openFile(target);
      expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
        phase: "ready",
        resource: target,
      });
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(!compact);

      useWorkbenchStore.setState({ sidebarOpen: true });
      await useWorkbenchStore.getState().openFile(target);
      expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
        phase: "ready",
        resource: target,
      });
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(!compact);
    },
  );

  it("opens a changed resource as a diff and keeps the active sidebar view", async () => {
    const target = resource("src/app/store.ts");
    await useWorkbenchStore.getState().openDiff(target);
    const state = useWorkbenchStore.getState();
    expect(state.tabs).toContainEqual(
      expect.objectContaining({ kind: "diff", resource: target }),
    );
    expect(state.selectedResource).toEqual(target);
    expect(state.sidebarOpen).toBe(true);
    expect(state.sidebarView).toBe("sourceControl");
  });

  it("keeps Source Control and Search active in the sidebar when opening diffs or files", async () => {
    const diffTarget = resource("src/app/store.ts");
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
    });
    await useWorkbenchStore.getState().openDiff(diffTarget);
    expect(useWorkbenchStore.getState().sidebarView).toBe("sourceControl");
    expect(useWorkbenchStore.getState().selectedResource).toEqual(diffTarget);
    // Re-clicking an already-open diff also preserves Source Control.
    await useWorkbenchStore.getState().openDiff(diffTarget);
    expect(useWorkbenchStore.getState().sidebarView).toBe("sourceControl");

    const fileTarget = resource("src/features/search/SearchSurface.tsx");
    vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
      document(fileTarget, "export function SearchSurface() {}\n", 0, false),
    );
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "search",
    });
    await useWorkbenchStore.getState().openFile(fileTarget);
    expect(useWorkbenchStore.getState().sidebarView).toBe("search");
    expect(useWorkbenchStore.getState().selectedResource).toEqual(fileTarget);
  });

  it("never evicts dirty tabs at the resource-tab cap", async () => {
    const dirtyTabs: WorkbenchTab[] = Array.from({ length: 32 }, (_, index) =>
      makeTab({
        id: `file:${index}`,
        title: `${index}.txt`,
        position: index + 1,
        dirty: true,
        resource: resource(`${index}.txt`),
      }),
    );
    useWorkbenchStore.setState({ tabs: [chatTab, ...dirtyTabs] });

    await useWorkbenchStore.getState().openFile(resource("overflow.txt"));

    expect(
      useWorkbenchStore.getState().tabs.filter((tab) => tab.kind === "file"),
    ).toHaveLength(32);
    expect(useWorkbenchStore.getState().error).toContain(
      "32 resource-tab limit",
    );
  });

  it("requires an explicit decision before closing a dirty tab", async () => {
    await useWorkbenchStore
      .getState()
      .openFile(resource("src-tauri/src/main.rs"));
    useWorkbenchStore.getState().updateEditorContent("dirty");
    const tabId = useWorkbenchStore.getState().activeTabId!;
    useWorkbenchStore.getState().closeTab(tabId);
    expect(useWorkbenchStore.getState().pendingCloseTabId).toBe(tabId);
    expect(
      useWorkbenchStore.getState().tabs.some((tab) => tab.id === tabId),
    ).toBe(true);
  });

  it("serializes overlapping snapshots and saves the latest revision", async () => {
    const target = resource("race.txt");
    const tab: WorkbenchTab = makeTab({
      id: "file:race",
      title: "race.txt",
      position: 1,
      resource: target,
    });
    const first = deferred<BufferSnapshotAck>();
    const requests: string[] = [];
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockImplementation(
      async (request) => {
        requests.push(request.content);
        return requests.length === 1
          ? first.promise
          : {
              revision: request.revision,
              applied: true,
              persistedAt: 2,
              dirty: true,
            };
      },
    );
    vi.spyOn(editorPort, "saveEditorDocument").mockResolvedValue({
      outcome: "saved",
      document: document(target, "latest\n", 2, false),
    });
    vi.spyOn(desktop, "getRepositoryStatus").mockResolvedValue({
      roots: [],
      truncated: false,
      elapsedMs: 0,
    });
    useWorkbenchStore.setState({
      tabs: [chatTab, tab],
      activeTabId: tab.id,
      activeEditor: {
        phase: "ready",
        resource: target,
        document: document(target, "base\n", 0, false),
        content: "base\n",
        revision: 0,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    useWorkbenchStore.getState().updateEditorContent("first\n");
    const timerFlush = useWorkbenchStore.getState().flushActiveEditor();
    await vi.waitFor(() => expect(requests).toEqual(["first\n"]));
    useWorkbenchStore.getState().updateEditorContent("latest\n");
    const save = useWorkbenchStore.getState().saveActiveEditor();
    first.resolve({ revision: 1, applied: true, persistedAt: 1, dirty: true });
    await Promise.all([timerFlush, save]);
    expect(requests).toEqual(["first\n", "latest\n"]);
  });

  it("blocks project switching when the newest snapshot fails", async () => {
    const target = resource("dirty.txt");
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockRejectedValue(
      new Error("disk unavailable"),
    );
    const switchNative = vi.spyOn(projectPort, "switchProject");
    useWorkbenchStore.setState({
      tabs: [
        chatTab,
        makeTab({
          id: "file:dirty",
          title: "dirty.txt",
          position: 1,
          dirty: true,
          resource: target,
        }),
      ],
      activeEditor: {
        phase: "ready",
        resource: target,
        document: document(target, "base", 0, false),
        content: "dirty",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    await useWorkbenchStore.getState().switchProject("project-b");

    expect(switchNative).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
  });

  it("blocks project switching while a chat send is pending", async () => {
    const switchNative = vi.spyOn(projectPort, "switchProject");
    useWorkbenchStore.setState({ sending: true });
    await useWorkbenchStore.getState().switchProject("project-b");
    expect(switchNative).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
  });

  it("blocks project switching while an ACP turn is running", async () => {
    const switchNative = vi.spyOn(projectPort, "switchProject");
    useAcpProjectionStore.setState({
      page: {
        currentSessionId: "session-a",
        turns: [{ sessionId: "session-a", state: "running" }],
      } as unknown as AcpChatPage,
    });
    try {
      await useWorkbenchStore.getState().switchProject("project-b");
      expect(switchNative).not.toHaveBeenCalled();
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    } finally {
      useAcpProjectionStore.getState().clear();
    }
  });

  it("lets a background ACP turn continue through a project switch", async () => {
    const switchNative = vi.spyOn(projectPort, "switchProject");
    const background = acpProjectionStoreFor("chat-background");
    background.setState({
      page: {
        currentSessionId: "session-background",
        turns: [{ sessionId: "session-background", state: "running" }],
      } as unknown as AcpChatPage,
    });
    try {
      await useWorkbenchStore.getState().switchProject("project-b");
      expect(switchNative).toHaveBeenCalled();
    } finally {
      releaseAcpProjectionStore("chat-background");
    }
  });

  it("lets an unmounted background ACP turn continue through a project switch", async () => {
    const switchNative = vi.spyOn(projectPort, "switchProject");
    const background = acpProjectionStoreFor("chat-background");
    background.setState({
      page: {
        currentSessionId: "session-background",
        turns: [{ sessionId: "session-background", state: "running" }],
      } as unknown as AcpChatPage,
    });
    releaseAcpProjectionStore("chat-background");
    await useWorkbenchStore.getState().switchProject("project-b");
    expect(switchNative).toHaveBeenCalled();
  });

  it("clears prior project caches only after a successful switch", async () => {
    const oldRoot = resource("");
    useWorkbenchStore.setState({
      directoryListings: {
        [resourceKey(oldRoot)]: {
          phase: "ready",
          value: { resource: oldRoot, entries: [], truncated: false },
        },
      },
    });
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: null,
      recoveryError: null,
    });
    vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(
      snapshotB(),
    );
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );

    await useWorkbenchStore.getState().switchProject("project-b");

    const state = useWorkbenchStore.getState();
    expect(state.project?.id).toBe("project-b");
    expect(state.directoryListings[resourceKey(oldRoot)]).toBeUndefined();
    expect(
      state.directoryListings[resourceKey(resource("", "root-b"))],
    ).toEqual(expect.objectContaining({ phase: "ready" }));
  });

  it("reuses an existing File tab for the same resource", async () => {
    const target = resource("src/reused.ts");
    await useWorkbenchStore.getState().openFile(target);
    const firstId = useWorkbenchStore.getState().activeTabId;
    await useWorkbenchStore.getState().openFile(target);
    expect(useWorkbenchStore.getState().activeTabId).toBe(firstId);
    expect(
      useWorkbenchStore
        .getState()
        .tabs.filter(
          (tab) =>
            tab.kind === "file" &&
            tab.resource?.rootId === target.rootId &&
            tab.resource.relativePath === target.relativePath,
        ),
    ).toHaveLength(1);
  });

  it("reuses an existing Diff tab for the same resource", async () => {
    const target = resource("src/reused.ts");
    await useWorkbenchStore.getState().openDiff(target);
    const firstId = useWorkbenchStore.getState().activeTabId;
    await useWorkbenchStore.getState().openDiff(target);
    expect(useWorkbenchStore.getState().activeTabId).toBe(firstId);
    expect(
      useWorkbenchStore
        .getState()
        .tabs.filter(
          (tab) =>
            tab.kind === "diff" &&
            tab.resource?.rootId === target.rootId &&
            tab.resource.relativePath === target.relativePath,
        ),
    ).toHaveLength(1);
  });

  it("flushes the latest dirty editor revision before activating another tab", async () => {
    const target = resource("switch.txt");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:switch",
      title: "switch.txt",
      position: 1,
      dirty: true,
      resource: target,
    });
    const pending = deferred<BufferSnapshotAck>();
    const snapshot = vi
      .spyOn(editorPort, "snapshotEditorBuffer")
      .mockReturnValue(pending.promise);
    useWorkbenchStore.setState({
      tabs: [chatTab, fileTab],
      activeTabId: fileTab.id,
      activeEditor: {
        phase: "ready",
        resource: target,
        document: document(target, "base", 0, false),
        content: "dirty",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    const activation = useWorkbenchStore.getState().activateTab(chatTab.id);
    await vi.waitFor(() => expect(snapshot).toHaveBeenCalledOnce());
    expect(useWorkbenchStore.getState().activeTabId).toBe(fileTab.id);
    pending.resolve({
      revision: 1,
      applied: true,
      persistedAt: 1,
      dirty: true,
    });
    await activation;
    expect(useWorkbenchStore.getState().activeTabId).toBe(chatTab.id);
  });

  it("refreshes both Explorer and Source Control after a successful save", async () => {
    const target = resource("saved.txt");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:saved",
      title: "saved.txt",
      position: 1,
      dirty: true,
      resource: target,
    });
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockResolvedValue({
      revision: 1,
      applied: true,
      persistedAt: 1,
      dirty: true,
    });
    vi.spyOn(editorPort, "saveEditorDocument").mockResolvedValue({
      outcome: "saved",
      document: document(target, "saved", 1, false),
    });
    const repository = vi
      .spyOn(desktop, "getRepositoryStatus")
      .mockResolvedValue({ roots: [], truncated: false, elapsedMs: 1 });
    const directory = vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource(""),
      entries: [],
      truncated: false,
    });
    useWorkbenchStore.setState({
      tabs: [chatTab, fileTab],
      activeTabId: fileTab.id,
      activeEditor: {
        phase: "ready",
        resource: target,
        document: document(target, "base", 0, false),
        content: "saved",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    expect(await useWorkbenchStore.getState().saveActiveEditor()).toBe(true);
    expect(repository).toHaveBeenCalledOnce();
    expect(directory).toHaveBeenCalledWith(resource(""));
  });

  it("defers Explorer reveal while Explorer is hidden and reveals selectedResource when Explorer opens", async () => {
    const nested = resource("src/nested/file.ts");
    vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
      document(nested, "export const x = 1;\n", 0, false),
    );
    const listDir = vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource(""),
      entries: [],
      truncated: false,
    });
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "search",
      expandedDirectories: {},
    });

    await useWorkbenchStore.getState().openFile(nested);
    expect(listDir).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().expandedDirectories).toEqual({});

    useWorkbenchStore.getState().setSidebarView("explorer");
    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().expandedDirectories).toMatchObject({
        [resourceKey(resource("src"))]: true,
        [resourceKey(resource("src/nested"))]: true,
      });
    });

    // Also reveals when sidebar is re-opened via toggleSidebar on Explorer.
    useWorkbenchStore.setState({
      sidebarOpen: false,
      sidebarView: "explorer",
      expandedDirectories: {},
    });
    useWorkbenchStore.getState().toggleSidebar();
    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().expandedDirectories).toMatchObject({
        [resourceKey(resource("src"))]: true,
        [resourceKey(resource("src/nested"))]: true,
      });
    });
  });
});
