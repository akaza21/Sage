import {
  deferred,
  chatTab as makeChatTab,
  harness as makeHarness,
  tab as makeTab,
} from "../test/factories";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CodexDiscoveryResponse } from "../domain/acp";
import type { ChatMessage, WorkbenchTab } from "../domain/chat";
import type { EditorDocument } from "../domain/editor";
import type { BootstrapSnapshot } from "../domain/project";
import type { ResourceRef } from "../domain/resource";
import {
  chatReadThrough,
  markChatRead,
  resetChatReadMarks,
} from "../features/chat/acp/projection/chatReadMarks";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { acpHarnessDesktop } from "../services/acpHarnessDesktop";
import { useWorkbenchStore } from "./store";

const projectPort = getWorkbenchPorts().project;
const repositoryPort = getWorkbenchPorts().repository;
type WorkbenchPorts = ReturnType<typeof getWorkbenchPorts>;
type RenameChatResult = Awaited<
  ReturnType<WorkbenchPorts["chat"]["renameChat"]>
>;
type ArchiveChatResult = Awaited<
  ReturnType<WorkbenchPorts["chat"]["archiveChat"]>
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

  it("addresses simulator prompts by Chat and adopts the durable session head", async () => {
    const messages = [
      {
        id: "message-new",
        sessionId: "session-new",
        sequence: 2,
        role: "assistant" as const,
        text: "ack",
        createdAt: 2,
      },
    ];
    const send = vi
      .spyOn(getWorkbenchPorts().agent, "sendPrompt")
      .mockResolvedValue({
        sessionId: "session-new",
        messages,
      });
    useWorkbenchStore.setState({
      selectedHarnessId: "sage-simulator",
      selectedModelId: "sim-fast",
      sessionId: null,
      composerText: "continue",
    });

    await useWorkbenchStore.getState().sendPrompt();

    expect(send).toHaveBeenCalledWith({
      chatId: chatTab.id,
      harnessId: "sage-simulator",
      modelId: "sim-fast",
      text: "continue",
    });
    expect(useWorkbenchStore.getState()).toMatchObject({
      sessionId: "session-new",
      messages,
      sending: false,
    });
  });

  it("hands an edited ordinary prompt to an authoritatively activated target without sending or copying history", async () => {
    const send = vi.spyOn(getWorkbenchPorts().agent, "sendPrompt");
    const targetMessages: ChatMessage[] = [
      {
        id: "target-only",
        sessionId: "session-b",
        sequence: 1,
        role: "assistant",
        text: "Target history",
        createdAt: 1,
      },
    ];
    const targetProjection = chatProjection(
      [chatTab, chatTabB],
      chatTabB.id,
      1,
      "session-b",
      targetMessages,
    );
    vi.spyOn(getWorkbenchPorts().chat, "activateChat").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: targetProjection,
      recoveryError: null,
    });
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      composerText: "source draft stays source-only",
      messages: [
        {
          id: "source-only",
          sessionId: "session-a",
          sequence: 1,
          role: "user",
          text: "Source history",
          createdAt: 1,
        },
      ],
    });

    const committed = await useWorkbenchStore.getState().handoffChat({
      projectId: "project-a",
      projectGeneration: 0,
      transitionEpoch: 0,
      sourceChatId: chatTab.id,
      targetChatId: chatTabB.id,
      draft: "Edited handoff prompt",
    });

    expect(committed).toBe(true);
    expect(send).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatTabB.id,
      messages: targetMessages,
      composerText: "Edited handoff prompt",
      nativeTransitionEpoch: 1,
      projectGeneration: 0,
      chatLayoutEpoch: 1,
    });
    expect(useWorkbenchStore.getState().chatUiById).toMatchObject({
      [chatTab.id]: { composerText: "source draft stays source-only" },
      [chatTabB.id]: { composerText: "Edited handoff prompt" },
    });

    vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(
      targetProjection,
    );
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
    await useWorkbenchStore.getState().initialize();
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatTabB.id,
      messages: targetMessages,
      composerText: "",
    });
    expect(useWorkbenchStore.getState().chatUiById).toMatchObject({
      [chatTab.id]: { composerText: "" },
      [chatTabB.id]: { composerText: "" },
    });
  });

  it("rejects stale empty foreign or changed-source handoff intents without navigation", async () => {
    const activate = vi.spyOn(getWorkbenchPorts().chat, "activateChat");
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      composerText: "source draft",
    });
    const valid = {
      projectId: "project-a",
      projectGeneration: 0,
      transitionEpoch: 0,
      sourceChatId: chatTab.id,
      targetChatId: chatTabB.id,
      draft: "Handoff prompt",
    };

    for (const intent of [
      { ...valid, projectGeneration: 1 },
      { ...valid, transitionEpoch: 1 },
      { ...valid, sourceChatId: chatTabB.id },
      { ...valid, targetChatId: "chat:foreign" },
      { ...valid, targetChatId: chatTab.id },
      { ...valid, draft: " \n " },
    ]) {
      expect(await useWorkbenchStore.getState().handoffChat(intent)).toBe(
        false,
      );
    }
    expect(activate).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatTab.id,
      composerText: "source draft",
      messages: [],
    });
  });

  it("keeps source state isolated when handoff editor flush or navigation fails", async () => {
    const selectedResource = resource("src/dirty.ts");
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockRejectedValueOnce(
      new Error("snapshot unavailable"),
    );
    const activate = vi.spyOn(getWorkbenchPorts().chat, "activateChat");
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTab.id,
      composerText: "source draft",
      activeEditor: {
        phase: "ready",
        resource: selectedResource,
        document: document(selectedResource, "base", 0, false),
        content: "dirty",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });
    const intent = {
      projectId: "project-a",
      projectGeneration: 0,
      transitionEpoch: 0,
      sourceChatId: chatTab.id,
      targetChatId: chatTabB.id,
      draft: "Handoff prompt",
    };

    expect(await useWorkbenchStore.getState().handoffChat(intent)).toBe(false);
    expect(activate).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().composerText).toBe("source draft");

    useWorkbenchStore.setState({ activeEditor: null, error: null });
    activate.mockResolvedValueOnce({
      committed: false,
      transitionEpoch: 0,
      snapshot: null,
      recoveryError: "activation rejected",
    });
    expect(await useWorkbenchStore.getState().handoffChat(intent)).toBe(false);
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatTab.id,
      composerText: "source draft",
      messages: [],
      projectTransitioning: false,
    });
  });

  it.each([false, true])(
    "keeps a failed New chat local when projection recovery is unavailable (committed: %s)",
    async (committed) => {
      const creation = vi.spyOn(getWorkbenchPorts().chat, "createChat");
      if (committed)
        creation.mockResolvedValueOnce({
          committed: true,
          transitionEpoch: 1,
          snapshot: null,
          recoveryError: null,
        });
      else
        creation.mockRejectedValueOnce(
          new TypeError("Cannot read properties of undefined (reading invoke)"),
        );
      vi.spyOn(projectPort, "getBootstrapSnapshot").mockRejectedValue(
        new TypeError("Cannot read properties of undefined (reading invoke)"),
      );
      expect(await useWorkbenchStore.getState().createChat()).toEqual({
        status: "unconfirmed",
        reconcile: expect.any(Function),
      });
      expect(useWorkbenchStore.getState()).toMatchObject({
        phase: "ready",
        projectTransitioning: false,
        activeTabId: chatTab.id,
        error: expect.stringContaining("Chat creation"),
      });
      expect(useWorkbenchStore.getState().tabs).toEqual([chatTab]);
      expect(useWorkbenchStore.getState().error).not.toMatch(
        /invoke|undefined|properties/,
      );
    },
  );

  it("creates a Chat from the current layout and adopts its authoritative projection", async () => {
    vi.spyOn(crypto, "randomUUID").mockReturnValue(
      "11111111-1111-4111-8111-111111111111",
    );
    const newChat: WorkbenchTab = makeChatTab(
      "11111111-1111-4111-8111-111111111111",
      { title: "Chat: New chat 2", position: 1, status: "idle" },
    );
    const createdSnapshot: BootstrapSnapshot = {
      transitionEpoch: 1,
      projects: useWorkbenchStore.getState().projects,
      project: useWorkbenchStore.getState().project,
      tabs: [chatTab, newChat],
      archivedChats: [],
      activeTabId: newChat.id,
      selectedRootId: "root-a",
      selectedResource: null,
      harnesses: [],
      sessionId: null,
      selectedHarnessId: null,
      selectedModelId: null,
      messages: [],
      repositories: { roots: [], truncated: false, elapsedMs: 0 },
      turnChanges: [],
      recoveredBuffers: [],
      recoveryNotice: null,
    };
    const create = vi
      .spyOn(getWorkbenchPorts().chat, "createChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: createdSnapshot,
        recoveryError: null,
      });
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );

    expect(await useWorkbenchStore.getState().createChat()).toEqual({
      status: "confirmed",
      chatId: newChat.id,
    });

    expect(create).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        tabs: [chatTab],
        activeTabId: chatTab.id,
        selectedRootId: "root-a",
        selectedResource: null,
      },
      0,
      "project-a",
      newChat.id,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      nativeTransitionEpoch: 1,
      activeTabId: newChat.id,
      tabs: [chatTab, newChat],
      sessionId: null,
      messages: [],
      projectTransitioning: false,
    });
  });

  it("settles a new Chat projection while Codex model discovery is still pending", async () => {
    vi.spyOn(crypto, "randomUUID").mockReturnValue(
      "22222222-2222-4222-8222-222222222222",
    );
    const newChat: WorkbenchTab = makeChatTab(
      "22222222-2222-4222-8222-222222222222",
      { title: "Chat: New chat 2", position: 1, status: "idle" },
    );
    const codex = makeHarness({
      id: "codex",
      name: "Codex",
      accountModelDiscovery: true,
    });
    const pending = deferred<CodexDiscoveryResponse>();
    useWorkbenchStore.setState({ harnesses: [codex] });
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockReturnValue(
      pending.promise,
    );
    vi.spyOn(getWorkbenchPorts().chat, "createChat").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: {
        ...chatProjection([chatTab, newChat], newChat.id, 1, null, []),
        harnesses: [codex],
        selectedHarnessId: "codex",
      },
      recoveryError: null,
    });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource(""),
      entries: [],
      truncated: false,
    });

    const creation = useWorkbenchStore.getState().createChat();
    try {
      await expect(
        Promise.race([
          creation.then(() => true),
          new Promise<boolean>((resolve) =>
            setTimeout(() => resolve(false), 50),
          ),
        ]),
      ).resolves.toBe(true);
      expect(useWorkbenchStore.getState()).toMatchObject({
        activeTabId: newChat.id,
        projectTransitioning: false,
        harnessDiscoveryPhase: "checking",
      });
    } finally {
      pending.resolve({
        projectId: "project-a",
        projectGeneration: "1",
        rootId: "root-a",
        bindingId: "codex-app-server",
        runtimeEpoch: "2",
        account: "managedChatgpt",
        models: [{ id: "gpt-pending", name: "GPT Pending", isDefault: true }],
        defaultModelId: "gpt-pending",
      } as never);
      await creation;
    }
  });

  it("creates a chat on a foreign folder without switching the active Project", async () => {
    const created = {
      id: "chat:cross-new",
      title: "Chat: New chat 2",
      pinned: false,
      position: 1,
    };
    const create = vi
      .spyOn(getWorkbenchPorts().chat, "createChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          ...chatProjection([chatTab], chatTab.id, 1, null, []),
          projects: [
            { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
            {
              id: "cross",
              name: "Cross",
              rootCount: 1,
              lastOpenedAt: 2,
              railChats: [
                {
                  id: "chat:seeded",
                  title: "Chat: New project",
                  pinned: true,
                  position: 0,
                },
                created,
              ],
            },
          ],
        },
        recoveryError: null,
      });

    await useWorkbenchStore.getState().createChat("cross");

    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: "project-a",
        tabs: [chatTab],
        activeTabId: chatTab.id,
      }),
      0,
      "cross",
    );
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
    expect(useWorkbenchStore.getState().activeTabId).toBe(chatTab.id);
    expect(
      useWorkbenchStore
        .getState()
        .projects.find((item) => item.id === "cross")
        ?.railChats?.map((chat) => chat.id),
    ).toEqual(["chat:seeded", "chat:cross-new"]);
  });

  it("pins a foreign-folder chat without switching the active Project", async () => {
    const pin = vi
      .spyOn(getWorkbenchPorts().chat, "pinChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          ...chatProjection([chatTab], chatTab.id, 1, null, []),
          projects: [
            { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
            {
              id: "cross",
              name: "Cross",
              rootCount: 1,
              lastOpenedAt: 2,
              railChats: [
                {
                  id: "chat:cross",
                  title: "Research",
                  pinned: true,
                  position: 0,
                },
              ],
            },
          ],
        },
        recoveryError: null,
      });

    await useWorkbenchStore.getState().pinChat("chat:cross", "cross");

    expect(pin).toHaveBeenCalledWith(
      { projectId: "cross", chatId: "chat:cross" },
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      nativeTransitionEpoch: 1,
      project: { id: "project-a" },
      projectTransitioning: false,
    });
    expect(
      useWorkbenchStore.getState().projects.find((item) => item.id === "cross")
        ?.railChats?.[0],
    ).toMatchObject({ id: "chat:cross", pinned: true });
  });

  it("renames a foreign-folder chat without switching the active Project", async () => {
    const rename = vi
      .spyOn(getWorkbenchPorts().chat, "renameChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          ...chatProjection([chatTab], chatTab.id, 1, null, []),
          projects: [
            { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
            {
              id: "cross",
              name: "Cross",
              rootCount: 1,
              lastOpenedAt: 2,
              railChats: [
                {
                  id: "chat:cross",
                  title: "Chat: Research",
                  pinned: false,
                  position: 0,
                },
              ],
            },
          ],
        },
        recoveryError: null,
      });

    expect(
      await useWorkbenchStore
        .getState()
        .renameChat("chat:cross", "Research", "cross"),
    ).toBe(true);
    expect(rename).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: "cross",
        chatId: "chat:cross",
        title: "Research",
      }),
      0,
    );
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
    expect(
      useWorkbenchStore.getState().projects.find((item) => item.id === "cross")
        ?.railChats?.[0],
    ).toMatchObject({ id: "chat:cross", title: "Chat: Research" });
  });

  it("archives a foreign-folder chat without switching the active Project", async () => {
    useWorkbenchStore.setState({
      projects: [
        { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
        {
          id: "cross",
          name: "Cross",
          rootCount: 1,
          lastOpenedAt: 2,
          railChats: [
            {
              id: "chat:seeded",
              title: "Chat: New project",
              pinned: true,
              position: 0,
            },
            {
              id: "chat:cross",
              title: "Research",
              pinned: false,
              position: 1,
            },
          ],
        },
      ],
    });
    const archive = vi
      .spyOn(getWorkbenchPorts().chat, "archiveChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          ...chatProjection([chatTab], chatTab.id, 1, null, []),
          projects: [
            { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
            {
              id: "cross",
              name: "Cross",
              rootCount: 1,
              lastOpenedAt: 2,
              railChats: [
                {
                  id: "chat:seeded",
                  title: "Chat: New project",
                  pinned: true,
                  position: 0,
                },
              ],
              railArchived: [{ id: "chat:cross", title: "Research" }],
            },
          ],
        },
        recoveryError: null,
      });

    markChatRead("chat:cross", 5_000);
    expect(chatReadThrough("chat:cross")).toBe(5_000);

    expect(
      await useWorkbenchStore.getState().archiveChat("chat:cross", "cross"),
    ).toBe(true);
    expect(chatReadThrough("chat:cross")).toBeUndefined();
    resetChatReadMarks();
    expect(archive).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: "cross",
        chatId: "chat:cross",
      }),
      0,
    );
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
    expect(
      useWorkbenchStore
        .getState()
        .projects.find((item) => item.id === "cross")
        ?.railChats?.map((chat) => chat.id),
    ).toEqual(["chat:seeded"]);
  });

  it("restores a foreign-folder chat without switching the active Project", async () => {
    useWorkbenchStore.setState({
      projects: [
        { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
        {
          id: "cross",
          name: "Cross",
          rootCount: 1,
          lastOpenedAt: 2,
          railChats: [
            {
              id: "chat:seeded",
              title: "Chat: New project",
              pinned: true,
              position: 0,
            },
          ],
          railArchived: [{ id: "chat:cross", title: "Research" }],
        },
      ],
    });
    const restore = vi
      .spyOn(getWorkbenchPorts().chat, "restoreChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: {
          ...chatProjection([chatTab], chatTab.id, 1, null, []),
          projects: [
            { id: "project-a", name: "A", rootCount: 1, lastOpenedAt: 1 },
            {
              id: "cross",
              name: "Cross",
              rootCount: 1,
              lastOpenedAt: 2,
              railChats: [
                {
                  id: "chat:seeded",
                  title: "Chat: New project",
                  pinned: true,
                  position: 0,
                },
                {
                  id: "chat:cross",
                  title: "Research",
                  pinned: false,
                  position: 1,
                },
              ],
              railArchived: [],
            },
          ],
        },
        recoveryError: null,
      });

    expect(
      await useWorkbenchStore.getState().restoreChat("chat:cross", "cross"),
    ).toBe(true);
    expect(restore).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: "cross",
        chatId: "chat:cross",
      }),
      0,
    );
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
    expect(
      useWorkbenchStore
        .getState()
        .projects.find((item) => item.id === "cross")
        ?.railChats?.map((chat) => chat.id),
    ).toEqual(["chat:seeded", "chat:cross"]);
    expect(
      useWorkbenchStore.getState().projects.find((item) => item.id === "cross")
        ?.railArchived,
    ).toEqual([]);
  });

  it("renames an inactive Chat from its authoritative projection", async () => {
    const renamedTab = { ...chatTabB, title: "Chat: Focus" };
    const selectedResource = resource("src/current.ts", "root-b");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:current",
      title: "current.ts",
      position: 2,
      dirty: true,
      status: "idle",
      resource: selectedResource,
    });
    const snapshot = vi
      .spyOn(editorPort, "snapshotEditorBuffer")
      .mockResolvedValue({
        revision: 1,
        applied: true,
        persistedAt: 1,
        dirty: true,
      });
    const pendingRename = deferred<RenameChatResult>();
    const rename = vi
      .spyOn(getWorkbenchPorts().chat, "renameChat")
      .mockReturnValue(pendingRename.promise);
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB, fileTab],
      activeTabId: fileTab.id,
      selectedRootId: "root-b",
      selectedResource,
      activeEditor: {
        phase: "ready",
        resource: selectedResource,
        document: document(selectedResource, "before rename", 0, false),
        content: "latest unsnapshotted bytes",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    const renaming = useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "  Focus  ");

    await vi.waitFor(() => expect(rename).toHaveBeenCalledOnce());
    useWorkbenchStore
      .getState()
      .updateEditorContent("post-flush bytes must be rejected");
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      content: "latest unsnapshotted bytes",
      revision: 1,
      persistedRevision: 1,
    });
    pendingRename.resolve({
      committed: true,
      transitionEpoch: 1,
      snapshot: chatProjection(
        [chatTab, renamedTab, fileTab],
        fileTab.id,
        1,
        null,
        [],
        "root-b",
        selectedResource,
      ),
      recoveryError: null,
    });
    const committed = await renaming;

    expect(committed).toBe(true);
    expect(snapshot).toHaveBeenCalledWith(
      expect.objectContaining({
        resource: selectedResource,
        content: "latest unsnapshotted bytes",
        revision: 1,
      }),
    );
    expect(snapshot.mock.invocationCallOrder[0]).toBeLessThan(
      rename.mock.invocationCallOrder[0],
    );
    expect(rename).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        chatId: chatTabB.id,
        title: "Focus",
        currentLayout: {
          projectId: "project-a",
          tabs: [chatTab, chatTabB, fileTab],
          activeTabId: fileTab.id,
          selectedRootId: "root-b",
          selectedResource,
        },
      },
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: fileTab.id,
      tabs: [chatTab, renamedTab, fileTab],
      selectedRootId: "root-b",
      selectedResource,
      sessionId: null,
      messages: [],
      projectTransitioning: false,
    });
  });

  it("renames a Chat with a newly opened Diff after native nullable status round-trips", async () => {
    useWorkbenchStore.setState({ tabs: [{ ...chatTab, status: "idle" }] });
    const target = resource("src/example.ts");
    vi.spyOn(repositoryPort, "getFileDiff").mockResolvedValue({
      resource: target,
      hunks: [],
      binary: false,
      truncated: false,
    });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource(""),
      entries: [],
      truncated: false,
    });
    await useWorkbenchStore.getState().openDiff(target);
    const opened = useWorkbenchStore.getState().activeTabId!;
    expect(
      useWorkbenchStore.getState().tabs.find((tab) => tab.id === opened),
    ).toMatchObject({ kind: "diff", resource: target });
    vi.spyOn(getWorkbenchPorts().chat, "renameChat").mockImplementation(
      async (request, epoch) => ({
        committed: true,
        transitionEpoch: epoch + 1,
        snapshot: chatProjection(
          // Serde serializes WorkbenchTab.status: None as JSON null.
          JSON.parse(
            JSON.stringify(
              request.currentLayout.tabs.map((tab) => ({
                ...tab,
                title: tab.id === request.chatId ? "Chat: Focus" : tab.title,
                status: tab.status ?? null,
              })),
            ),
          ),
          opened,
          epoch + 1,
          null,
          [],
          "root-a",
          target,
        ),
        recoveryError: null,
      }),
    );

    expect(
      await useWorkbenchStore.getState().renameChat(chatTab.id, "Focus"),
    ).toBe(true);
    expect(useWorkbenchStore.getState()).toMatchObject({
      phase: "ready",
      error: null,
      activeTabId: opened,
      selectedResource: target,
    });
    expect(
      useWorkbenchStore.getState().tabs.find((tab) => tab.id === chatTab.id)
        ?.title,
    ).toBe("Chat: Focus");
  });

  it("blocks Chat rename when the newest editor snapshot fails", async () => {
    const selectedResource = resource("src/unsnapshotted.ts");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:unsnapshotted",
      title: "unsnapshotted.ts",
      position: 2,
      dirty: true,
      resource: selectedResource,
    });
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockRejectedValue(
      new Error("snapshot unavailable"),
    );
    const rename = vi.spyOn(getWorkbenchPorts().chat, "renameChat");
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB, fileTab],
      activeTabId: fileTab.id,
      selectedResource,
      activeEditor: {
        phase: "ready",
        resource: selectedResource,
        document: document(selectedResource, "before rename", 0, false),
        content: "must survive",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    const committed = await useWorkbenchStore
      .getState()
      .renameChat(chatTabB.id, "Blocked");

    expect(committed).toBe(false);
    expect(rename).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toMatchObject({
      projectTransitioning: false,
      error: expect.stringContaining("snapshot unavailable"),
      activeEditor: {
        phase: "ready",
        content: "must survive",
        revision: 1,
        persistedRevision: 0,
      },
    });
  });

  it("archives the active Chat through an editor-safe authoritative transition", async () => {
    const archive = vi
      .spyOn(getWorkbenchPorts().chat, "archiveChat")
      .mockResolvedValue({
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
    useWorkbenchStore.setState({ tabs: [chatTab, chatTabB] });

    const committed = await useWorkbenchStore
      .getState()
      .archiveChat(chatTab.id);

    expect(committed).toBe(true);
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
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
      projectTransitioning: false,
    });
  });

  it("flushes and freezes the active File editor before archiving an inactive Chat", async () => {
    const selectedResource = resource("src/current.ts");
    const fileTab: WorkbenchTab = makeTab({
      id: "file:current",
      title: "current.ts",
      position: 2,
      dirty: true,
      status: "idle",
      resource: selectedResource,
    });
    const snapshot = vi
      .spyOn(editorPort, "snapshotEditorBuffer")
      .mockResolvedValue({
        revision: 1,
        applied: true,
        persistedAt: 1,
        dirty: true,
      });
    const pendingArchive = deferred<ArchiveChatResult>();
    const archive = vi
      .spyOn(getWorkbenchPorts().chat, "archiveChat")
      .mockReturnValue(pendingArchive.promise);
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB, fileTab],
      activeTabId: fileTab.id,
      selectedResource,
      activeEditor: {
        phase: "ready",
        resource: selectedResource,
        document: document(selectedResource, "before archive", 0, false),
        content: "latest unsnapshotted bytes",
        revision: 1,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });

    const archiving = useWorkbenchStore.getState().archiveChat(chatTabB.id);
    await vi.waitFor(() => expect(archive).toHaveBeenCalledOnce());
    useWorkbenchStore
      .getState()
      .updateEditorContent("post-flush bytes must be rejected");
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      content: "latest unsnapshotted bytes",
      revision: 1,
      persistedRevision: 1,
    });
    pendingArchive.resolve({
      committed: true,
      transitionEpoch: 1,
      snapshot: chatProjection(
        [chatTab, fileTab],
        fileTab.id,
        1,
        null,
        [],
        "root-a",
        selectedResource,
        [{ id: chatTabB.id, title: chatTabB.title }],
      ),
      recoveryError: null,
    });

    expect(await archiving).toBe(true);
    expect(snapshot).toHaveBeenCalledWith(
      expect.objectContaining({
        resource: selectedResource,
        content: "latest unsnapshotted bytes",
        revision: 1,
      }),
    );
    expect(snapshot.mock.invocationCallOrder[0]).toBeLessThan(
      archive.mock.invocationCallOrder[0],
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: fileTab.id,
      archivedChats: [{ id: chatTabB.id, title: chatTabB.title }],
      projectTransitioning: false,
    });
  });

  it("restores and selects an archived Chat through the authoritative transition", async () => {
    const restoredTab = {
      ...chatTab,
      position: 2,
      pinned: false,
      status: "idle" as const,
    };
    const restore = vi
      .spyOn(getWorkbenchPorts().chat, "restoreChat")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: chatProjection(
          [chatTabB, restoredTab],
          restoredTab.id,
          1,
          "session-a",
          [],
        ),
        recoveryError: null,
      });
    useWorkbenchStore.setState({
      tabs: [chatTabB],
      activeTabId: chatTabB.id,
      archivedChats: [{ id: chatTab.id, title: chatTab.title }],
    });

    const committed = await useWorkbenchStore
      .getState()
      .restoreChat(chatTab.id);

    expect(committed).toBe(true);
    expect(restore).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        chatId: chatTab.id,
        currentLayout: expect.objectContaining({
          tabs: [chatTabB],
          activeTabId: chatTabB.id,
        }),
      },
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      tabs: [chatTabB, restoredTab],
      activeTabId: restoredTab.id,
      archivedChats: [],
      projectTransitioning: false,
    });
  });
});
