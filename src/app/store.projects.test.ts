import {
  deferred,
  chatTab as makeChatTab,
  harness as makeHarness,
  tab as makeTab,
} from "../test/__tests__/factories";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AcpChatPage } from "../domain/acp";
import { resourceKey } from "../domain/resourceIdentity";
import type { WorkbenchTab } from "../domain/chat";
import type {
  BufferSnapshotAck,
  EditorDocument,
  FileDiff,
} from "../domain/editor";
import type { ModelOption } from "../domain/harness";
import type { BootstrapSnapshot, DirectoryListing } from "../domain/project";
import type { ResourceRef } from "../domain/resource";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { desktop } from "../services/desktop";
import { useWorkbenchStore } from "./store";
import {
  acpProjectionStoreFor,
  pinAcpProjectionIds,
  releaseAcpProjectionStore,
} from "../features/chat/acp/state/acpProjectionRegistry";

const projectPort = getWorkbenchPorts().project;
const repositoryPort = getWorkbenchPorts().repository;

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

  it.each(["success", "error"] as const)(
    "ignores late harness/model %s after switching projects",
    async (outcome) => {
      const pending = deferred<ModelOption[]>();
      vi.spyOn(desktop, "listHarnessModels").mockReturnValue(pending.promise);
      vi.spyOn(projectPort, "switchProject").mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: snapshotB(),
        recoveryError: null,
      });
      vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
        resource: resource("", "root-b"),
        entries: [],
        truncated: false,
      });

      const oldSelection = useWorkbenchStore.getState().selectHarness("old");
      await vi.waitFor(() =>
        expect(useWorkbenchStore.getState().selectedHarnessId).toBe("old"),
      );
      await useWorkbenchStore.getState().switchProject("project-b");
      if (outcome === "success") {
        pending.resolve([{ id: "stale", name: "Stale" }]);
      } else {
        pending.reject(new Error("old harness failed"));
      }
      await oldSelection;

      const state = useWorkbenchStore.getState();
      expect(state.project?.id).toBe("project-b");
      expect(state.models).toEqual([]);
      expect(state.error).not.toBe("old harness failed");
    },
  );

  it("ignores a rejected same-harness ABA completion", async () => {
    const old = deferred<ModelOption[]>();
    let oldCalls = 0;
    vi.spyOn(desktop, "listHarnessModels").mockImplementation((harnessId) => {
      if (harnessId === "old" && oldCalls++ === 0) return old.promise;
      return Promise.resolve([{ id: `${harnessId}-new`, name: "New" }]);
    });
    const first = useWorkbenchStore.getState().selectHarness("old");
    await useWorkbenchStore.getState().selectHarness("new");
    await useWorkbenchStore.getState().selectHarness("old");
    old.reject(new Error("stale ABA failure"));
    await first;
    expect(useWorkbenchStore.getState().selectedHarnessId).toBe("old");
    expect(useWorkbenchStore.getState().selectedModelId).toBe("old-new");
    expect(useWorkbenchStore.getState().error).not.toBe("stale ABA failure");
  });

  it("restores persisted harness models during initialization", async () => {
    const restored = snapshotB();
    restored.selectedHarnessId = "saved-harness";
    restored.selectedModelId = "saved-model";
    vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(restored);
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
    const models = vi.spyOn(desktop, "listHarnessModels").mockResolvedValue([
      { id: "fallback-model", name: "Fallback" },
      { id: "saved-model", name: "Saved" },
    ]);

    await useWorkbenchStore.getState().initialize();

    expect(models).toHaveBeenCalledWith("saved-harness");
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        projectTransitioning: false,
        selectedHarnessId: "saved-harness",
        selectedModelId: "saved-model",
      }),
    );
  });

  it("restores persisted harness models after a project switch without holding the project", async () => {
    const restored = snapshotB();
    restored.selectedHarnessId = "saved-harness";
    restored.selectedModelId = "saved-model";
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: restored,
      recoveryError: null,
    });
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
    const pending = deferred<ModelOption[]>();
    vi.spyOn(desktop, "listHarnessModels").mockReturnValue(pending.promise);

    await useWorkbenchStore.getState().switchProject("project-b");
    // The project is usable while the harness's live listing is asked.
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        projectTransitioning: false,
        selectedHarnessId: "saved-harness",
        selectedModelId: null,
      }),
    );
    pending.resolve([{ id: "saved-model", name: "Saved" }]);

    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().selectedModelId).toBe("saved-model"),
    );
  });

  const savedHarness = (version: string) =>
    makeHarness({
      id: "saved-harness",
      name: "Saved",
      bindingId: "saved-binding",
      version,
    });

  const restoreSwitchInto = (
    harness: ReturnType<typeof savedHarness>,
    selectedModelId: string | null,
  ) => {
    const restored = snapshotB();
    restored.harnesses = [harness];
    restored.selectedHarnessId = "saved-harness";
    restored.selectedModelId = selectedModelId;
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: restored,
      recoveryError: null,
    });
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
  };

  it("resolves a repeat project switch from cached harness models without blocking on discovery", async () => {
    const harness = savedHarness("1.0.0");
    const models = [{ id: "saved-model", name: "Saved" }];
    useWorkbenchStore.setState({ harnesses: [harness] });
    const discovery = vi
      .spyOn(desktop, "listHarnessModels")
      .mockResolvedValue(models);
    await useWorkbenchStore.getState().selectHarness("saved-harness");
    expect(discovery).toHaveBeenCalledTimes(1);

    const pending = deferred<ModelOption[]>();
    discovery.mockReturnValue(pending.promise);
    restoreSwitchInto(harness, "saved-model");

    await useWorkbenchStore.getState().switchProject("project-b");

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        projectTransitioning: false,
        selectedHarnessId: "saved-harness",
        selectedModelId: "saved-model",
        models,
      }),
    );
  });

  it("keeps phase ready across a project switch and never enters booting", async () => {
    const harness = savedHarness("1.0.0");
    restoreSwitchInto(harness, "saved-model");
    const phases: string[] = [];
    const transitioning: boolean[] = [];
    const unsubscribe = useWorkbenchStore.subscribe((state) => {
      phases.push(state.phase);
      transitioning.push(state.projectTransitioning);
    });
    try {
      await useWorkbenchStore.getState().switchProject("project-b");
      expect(phases).not.toContain("booting");
      expect(transitioning).toContain(true);
      expect(useWorkbenchStore.getState().phase).toBe("ready");
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    } finally {
      unsubscribe();
    }
  });

  it("forces fresh discovery when the installed harness identity changes", async () => {
    useWorkbenchStore.setState({ harnesses: [savedHarness("1.0.0")] });
    const discovery = vi
      .spyOn(desktop, "listHarnessModels")
      .mockResolvedValue([{ id: "saved-model", name: "Saved" }]);
    await useWorkbenchStore.getState().selectHarness("saved-harness");
    discovery.mockClear();

    const pending = deferred<ModelOption[]>();
    discovery.mockReturnValue(pending.promise);
    restoreSwitchInto(savedHarness("2.0.0"), "saved-model");

    await useWorkbenchStore.getState().switchProject("project-b");
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        projectTransitioning: false,
        selectedHarnessId: "saved-harness",
        selectedModelId: null,
      }),
    );
    pending.resolve([{ id: "upgraded-model", name: "Upgraded" }]);

    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().selectedModelId).toBe(
        "upgraded-model",
      ),
    );
    expect(discovery).toHaveBeenCalledTimes(1);
  });

  it("clears a vanished model when cached harness models revalidate", async () => {
    const harness = savedHarness("1.0.0");
    useWorkbenchStore.setState({ harnesses: [harness] });
    const discovery = vi
      .spyOn(desktop, "listHarnessModels")
      .mockResolvedValue([{ id: "saved-model", name: "Saved" }]);
    await useWorkbenchStore.getState().selectHarness("saved-harness");

    const pending = deferred<ModelOption[]>();
    discovery.mockReturnValue(pending.promise);
    restoreSwitchInto(harness, "saved-model");
    await useWorkbenchStore.getState().switchProject("project-b");

    expect(useWorkbenchStore.getState().selectedModelId).toBe("saved-model");

    pending.resolve([{ id: "replacement-model", name: "Replacement" }]);
    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState()).toEqual(
        expect.objectContaining({
          models: [{ id: "replacement-model", name: "Replacement" }],
          selectedModelId: null,
        }),
      ),
    );
  });

  it("blocks the workbench if projection recovery fails after a committed switch", async () => {
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: null,
      recoveryError: null,
    });
    const bootstrap = vi
      .spyOn(projectPort, "getBootstrapSnapshot")
      .mockRejectedValue(new Error("bootstrap unavailable"));

    await useWorkbenchStore.getState().switchProject("project-b");

    const state = useWorkbenchStore.getState();
    expect(bootstrap).toHaveBeenCalledTimes(2);
    expect(state.phase).toBe("error");
    expect(state.error).toContain("project change committed");
    expect(state.projectTransitioning).toBe(false);
  });

  it("applies a committed Project snapshot but blocks when native cleanup is unsafe", async () => {
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: snapshotB(),
      recoveryError:
        "Codex discovery cleanup did not converge; restart Sage before retrying.",
    });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource("", "root-b"),
      entries: [],
      truncated: false,
    });

    await useWorkbenchStore.getState().switchProject("project-b");

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        phase: "error",
        projectTransitioning: false,
        project: expect.objectContaining({ id: "project-b" }),
        error: expect.stringContaining(
          "Codex discovery cleanup did not converge",
        ),
      }),
    );
  });

  it("blocks the workbench if projection recovery fails after project creation", async () => {
    vi.spyOn(projectPort, "createProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: null,
      recoveryError: null,
    });
    const bootstrap = vi
      .spyOn(projectPort, "getBootstrapSnapshot")
      .mockRejectedValue(new Error("bootstrap unavailable"));

    await useWorkbenchStore
      .getState()
      .createProject({ name: "Project", sourceTokens: [] });

    const state = useWorkbenchStore.getState();
    expect(bootstrap).toHaveBeenCalledTimes(2);
    expect(state.phase).toBe("error");
    expect(state.error).toContain("project change committed");
  });

  it("blocks the workbench if projection recovery fails after adding a root", async () => {
    vi.spyOn(projectPort, "addProjectRootFromPicker").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: null,
      recoveryError: null,
    });
    const bootstrap = vi
      .spyOn(projectPort, "getBootstrapSnapshot")
      .mockRejectedValue(new Error("bootstrap unavailable"));

    await useWorkbenchStore.getState().addProjectRoot();

    const state = useWorkbenchStore.getState();
    expect(bootstrap).toHaveBeenCalledTimes(2);
    expect(state.phase).toBe("error");
    expect(state.error).toContain("project change committed");
  });

  it.each(["create", "addRoot"] as const)(
    "flushes and persists a dirty editor before the owning %s transition",
    async (operation) => {
      const target = resource("dirty-project-transition.txt");
      const fileTab: WorkbenchTab = makeTab({
        id: "file:dirty-project-transition",
        title: "dirty-project-transition.txt",
        position: 1,
        dirty: true,
        resource: target,
      });
      useWorkbenchStore.setState({
        tabs: [chatTab, fileTab],
        activeTabId: fileTab.id,
        activeEditor: {
          phase: "ready",
          resource: target,
          document: document(target, "base", 0, false),
          content: "dirty owner content",
          revision: 1,
          persistedRevision: 0,
          persisting: false,
          saving: false,
          message: null,
        },
      });
      const snapshot = vi
        .spyOn(editorPort, "snapshotEditorBuffer")
        .mockResolvedValue({
          revision: 1,
          applied: true,
          persistedAt: 1,
          dirty: true,
        });
      const persist = vi
        .spyOn(projectPort, "persistProjectLayout")
        .mockResolvedValue();
      const create = vi.spyOn(projectPort, "createProject").mockResolvedValue({
        committed: false,
        transitionEpoch: 0,
        snapshot: null,
        recoveryError: null,
      });
      const addRoot = vi
        .spyOn(projectPort, "addProjectRootFromPicker")
        .mockResolvedValue({
          committed: false,
          transitionEpoch: 0,
          snapshot: null,
          recoveryError: null,
        });

      if (operation === "create") {
        await useWorkbenchStore
          .getState()
          .createProject({ name: "Project", sourceTokens: [] });
      } else {
        await useWorkbenchStore.getState().addProjectRoot();
      }

      const mutate = operation === "create" ? create : addRoot;
      expect(snapshot).toHaveBeenCalledWith(
        expect.objectContaining({
          resource: target,
          content: "dirty owner content",
          revision: 1,
        }),
      );
      expect(persist).toHaveBeenCalledWith(
        expect.objectContaining({
          projectId: "project-a",
          tabs: expect.arrayContaining([
            expect.objectContaining({ id: fileTab.id, dirty: true }),
          ]),
        }),
        0,
      );
      expect(mutate).toHaveBeenCalledOnce();
      expect(snapshot.mock.invocationCallOrder[0]).toBeLessThan(
        persist.mock.invocationCallOrder[0],
      );
      expect(persist.mock.invocationCallOrder[0]).toBeLessThan(
        mutate.mock.invocationCallOrder[0],
      );
    },
  );

  it("uses an authoritative snapshot returned by the switch command without a second bootstrap", async () => {
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: snapshotB(),
      recoveryError: null,
    });
    const bootstrap = vi.spyOn(projectPort, "getBootstrapSnapshot");
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource("", "root-b"),
      entries: [],
      truncated: false,
    });

    await useWorkbenchStore.getState().switchProject("project-b");

    expect(useWorkbenchStore.getState().project?.id).toBe("project-b");
    expect(bootstrap).not.toHaveBeenCalled();
  });

  it.each(["file", "diff"] as const)(
    "reveals the restored nested active %s after a Project switch without replacing a folder selection",
    async (kind) => {
      const restored = snapshotB();
      const target = resource("src/workbench/AgentChatPanes.tsx", "root-b");
      const selectedFolder = resource("src", "root-b");
      const active: WorkbenchTab = {
        id: `${kind}:restored-nested`,
        kind,
        title: "AgentChatPanes.tsx",
        position: 1,
        pinned: false,
        dirty: false,
        resource: target,
      };
      restored.tabs = [...restored.tabs, active];
      restored.activeTabId = active.id;
      restored.selectedResource = selectedFolder;
      vi.spyOn(projectPort, "switchProject").mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: restored,
        recoveryError: null,
      });
      const listDirectory = vi
        .spyOn(projectPort, "listDirectory")
        .mockImplementation(async (requested) => ({
          resource: requested,
          entries: [],
          truncated: false,
        }));
      if (kind === "file") {
        vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
          document(target, "restored", 0, false),
        );
      } else {
        vi.spyOn(repositoryPort, "getFileDiff").mockResolvedValue({
          resource: target,
          binary: false,
          truncated: false,
          hunks: [],
        });
      }

      await useWorkbenchStore.getState().switchProject("project-b");

      expect(useWorkbenchStore.getState().selectedResource).toEqual(
        selectedFolder,
      );
      expect(useWorkbenchStore.getState().expandedDirectories).toMatchObject({
        [resourceKey(resource("src", "root-b"))]: true,
        [resourceKey(resource("src/workbench", "root-b"))]: true,
      });
      expect(listDirectory).toHaveBeenCalledWith(resource("src", "root-b"));
      expect(listDirectory).toHaveBeenCalledWith(
        resource("src/workbench", "root-b"),
      );
    },
  );

  it("reveals a restored nested File after the initial bootstrap", async () => {
    const restored = snapshotB();
    const target = resource("src/restored.ts", "root-b");
    const active: WorkbenchTab = makeTab({
      id: "file:bootstrap-restored",
      title: "restored.ts",
      position: 1,
      resource: target,
    });
    restored.tabs = [...restored.tabs, active];
    restored.activeTabId = active.id;
    vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(restored);
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (requested) => ({
        resource: requested,
        entries: [],
        truncated: false,
      }),
    );
    vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
      document(target, "restored", 0, false),
    );

    await useWorkbenchStore.getState().initialize();

    expect(useWorkbenchStore.getState().expandedDirectories).toMatchObject({
      [resourceKey(resource("src", "root-b"))]: true,
    });
  });

  it("does not bind the outgoing Project when a new transition starts during restored-file reveal", async () => {
    const restored = snapshotB();
    const target = resource("src/restored.ts", "root-b");
    const active: WorkbenchTab = makeTab({
      id: "file:reveal-race",
      title: "restored.ts",
      position: 1,
      resource: target,
    });
    restored.tabs = [...restored.tabs, active];
    restored.activeTabId = active.id;
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: restored,
      recoveryError: null,
    });
    const parentListing = deferred<DirectoryListing>();
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (requested) => {
        if (requested.relativePath === "src") return parentListing.promise;
        return { resource: requested, entries: [], truncated: false };
      },
    );
    vi.spyOn(editorPort, "openEditorDocument").mockResolvedValue(
      document(target, "restored", 0, false),
    );
    const watch = vi
      .spyOn(projectPort, "watchWorkspaceNotify")
      .mockResolvedValue({ generation: 1 });

    const switching = useWorkbenchStore.getState().switchProject("project-b");
    await vi.waitFor(() =>
      expect(
        useWorkbenchStore.getState().expandedDirectories[
          resourceKey(resource("src", "root-b"))
        ],
      ).toBe(true),
    );
    useWorkbenchStore.setState({ projectTransitioning: true });
    parentListing.resolve({
      resource: resource("src", "root-b"),
      entries: [],
      truncated: false,
    });
    await switching;

    expect(watch).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().projectTransitioning).toBe(true);
  });

  it.each(["switch", "create", "addRoot"] as const)(
    "authoritatively recovers an unknown %s commit outcome",
    async (operation) => {
      const recovered = snapshotB();
      if (operation === "addRoot") {
        recovered.project = {
          id: "project-a",
          name: "A",
          roots: [
            ...useWorkbenchStore.getState().project!.roots,
            {
              id: "root-new",
              name: "New",
              ordinal: 2,
              availability: "available",
              message: null,
            },
          ],
        };
        recovered.tabs = [chatTab];
        recovered.activeTabId = chatTab.id;
        recovered.selectedRootId = "root-a";
        recovered.sessionId = "session-a";
      }
      vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(
        recovered,
      );
      vi.spyOn(projectPort, "listDirectory").mockImplementation(
        async (target) => ({
          resource: target,
          entries: [],
          truncated: false,
        }),
      );
      if (operation === "switch") {
        vi.spyOn(projectPort, "switchProject").mockRejectedValue(
          new Error("response lost"),
        );
        await useWorkbenchStore.getState().switchProject("project-b");
      } else if (operation === "create") {
        vi.spyOn(projectPort, "createProject").mockRejectedValue(
          new Error("response lost"),
        );
        await useWorkbenchStore
          .getState()
          .createProject({ name: "Project", sourceTokens: [] });
      } else {
        vi.spyOn(projectPort, "addProjectRootFromPicker").mockRejectedValue(
          new Error("response lost"),
        );
        await useWorkbenchStore.getState().addProjectRoot();
      }

      expect(useWorkbenchStore.getState().phase).toBe("ready");
      expect(useWorkbenchStore.getState().project?.id).toBe(
        operation === "addRoot" ? "project-a" : "project-b",
      );
      if (operation === "addRoot") {
        expect(useWorkbenchStore.getState().project?.roots).toHaveLength(3);
      }
    },
  );

  it("rejects old project-scoped actions while a transition flush is pending", async () => {
    const target = resource("old-action.txt");
    const pending = deferred<BufferSnapshotAck>();
    vi.spyOn(editorPort, "snapshotEditorBuffer").mockReturnValue(
      pending.promise,
    );
    const open = vi.spyOn(editorPort, "openEditorDocument");
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: snapshotB(),
      recoveryError: null,
    });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource("", "root-b"),
      entries: [],
      truncated: false,
    });
    useWorkbenchStore.setState({
      tabs: [
        chatTab,
        makeTab({
          id: "file:dirty-transition",
          title: "dirty.txt",
          position: 1,
          dirty: true,
          resource: target,
        }),
      ],
      activeTabId: "file:dirty-transition",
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

    const switching = useWorkbenchStore.getState().switchProject("project-b");
    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(true),
    );
    await useWorkbenchStore.getState().openFile(resource("another-old.txt"));
    expect(open).not.toHaveBeenCalled();
    pending.resolve({
      revision: 1,
      applied: true,
      persistedAt: 1,
      dirty: true,
    });
    await switching;
    expect(useWorkbenchStore.getState().project?.id).toBe("project-b");
  });

  it("keeps a newer directory request when an older same-resource request finishes last", async () => {
    const target = resource("");
    const old = deferred<DirectoryListing>();
    let calls = 0;
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (requested) => {
        calls += 1;
        if (calls === 1) return old.promise;
        return {
          resource: requested,
          entries: [
            {
              name: "new.txt",
              resource: resource("new.txt"),
              kind: "file",
              byteLen: 1,
            },
          ],
          truncated: false,
        };
      },
    );
    const first = useWorkbenchStore.getState().loadDirectory(target);
    await vi.waitFor(() => expect(calls).toBe(1));
    useWorkbenchStore.setState({ directoryListings: {} });
    await useWorkbenchStore.getState().loadDirectory(target);
    old.resolve({ resource: target, entries: [], truncated: false });
    await first;
    const listing =
      useWorkbenchStore.getState().directoryListings[resourceKey(target)];
    expect(listing).toEqual(
      expect.objectContaining({
        phase: "ready",
        value: expect.objectContaining({
          entries: [expect.objectContaining({ name: "new.txt" })],
        }),
      }),
    );
  });

  it("bounds every ancestor inserted by Explorer reveal", async () => {
    vi.spyOn(projectPort, "listDirectory").mockImplementation(
      async (target) => ({
        resource: target,
        entries: [],
        truncated: false,
      }),
    );
    const path = `${Array.from({ length: 80 }, (_, index) => `d${index}`).join("/")}/file.txt`;
    await useWorkbenchStore.getState().revealFile(resource(path));
    expect(
      Object.keys(useWorkbenchStore.getState().expandedDirectories),
    ).toHaveLength(64);
  });

  it.each(["editor", "diff"] as const)(
    "keeps a newer same-resource %s selection when the older request finishes last",
    async (kind) => {
      const target = resource("aba.txt");
      const tab: WorkbenchTab = {
        id: `${kind}:${resourceKey(target)}`,
        kind: kind === "editor" ? "file" : "diff",
        title: "aba.txt",
        position: 1,
        pinned: false,
        dirty: false,
        resource: target,
      };
      useWorkbenchStore.setState({ tabs: [chatTab, tab], activeTabId: tab.id });
      if (kind === "editor") {
        const old = deferred<EditorDocument>();
        let calls = 0;
        vi.spyOn(editorPort, "openEditorDocument").mockImplementation(() => {
          calls += 1;
          return calls === 1
            ? old.promise
            : Promise.resolve(document(target, "new", 2, false));
        });
        const first = useWorkbenchStore.getState().loadEditor(target);
        await vi.waitFor(() => expect(calls).toBe(1));
        await useWorkbenchStore.getState().activateTab(chatTab.id);
        await useWorkbenchStore.getState().activateTab(tab.id);
        old.resolve(document(target, "old", 1, false));
        await first;
        const editor = useWorkbenchStore.getState().activeEditor;
        expect(editor?.phase).toBe("ready");
        if (editor?.phase === "ready") expect(editor.content).toBe("new");
      } else {
        const old = deferred<FileDiff>();
        let calls = 0;
        vi.spyOn(repositoryPort, "getFileDiff").mockImplementation(() => {
          calls += 1;
          return calls === 1
            ? old.promise
            : Promise.resolve({
                resource: target,
                hunks: [{ header: "new", lines: [] }],
                binary: false,
                truncated: false,
              });
        });
        const first = useWorkbenchStore.getState().loadDiff(target);
        await vi.waitFor(() => expect(calls).toBe(1));
        await useWorkbenchStore.getState().activateTab(chatTab.id);
        await useWorkbenchStore.getState().activateTab(tab.id);
        await vi.waitFor(() =>
          expect(
            useWorkbenchStore.getState().diffs[resourceKey(target)],
          ).toEqual(expect.objectContaining({ phase: "ready" })),
        );
        old.resolve({
          resource: target,
          hunks: [],
          binary: false,
          truncated: false,
        });
        await first;
        const diff = useWorkbenchStore.getState().diffs[resourceKey(target)];
        expect(diff).toEqual(
          expect.objectContaining({
            phase: "ready",
            value: expect.objectContaining({
              hunks: [expect.objectContaining({ header: "new" })],
            }),
          }),
        );
      }
    },
  );

  it("allows project switching with an idle Chat focused while an unfocused visible Chat runs", async () => {
    const store = acpProjectionStoreFor("chat:a");
    pinAcpProjectionIds(["chat:a", "chat:b"]);
    const scope = {
      projectId: "project-a",
      projectGeneration: "0",
      chatId: "chat:a",
    } as const;
    const page = {
      projectId: "project-a",
      chatId: "chat:a",
      title: "Running Chat",
      projectionRevision: "1",
      currentSessionId: "session-a",
      sessions: [{ id: "session-a" }],
      turns: [
        {
          id: "turn-a",
          sessionId: "session-a",
          runtimeEpoch: "1",
          ordinal: 0,
          state: "running",
          revision: "1",
          createdAt: 1,
          updatedAt: 1,
          terminalAt: null,
          items: [],
          activities: [],
        },
      ],
      nextCursor: null,
    } as unknown as AcpChatPage;
    store.getState().activateScope(scope as never);
    store.getState().applyAuthoritativePage(scope as never, page);
    useWorkbenchStore.setState({
      tabs: [chatTab, chatTabB],
      activeTabId: chatTabB.id,
    });
    const switchProject = vi
      .spyOn(projectPort, "switchProject")
      .mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: snapshotB(),
        recoveryError: null,
      });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource("", "root-b"),
      entries: [],
      truncated: false,
    });
    try {
      await useWorkbenchStore.getState().switchProject("project-b");
      expect(switchProject).toHaveBeenCalledOnce();
      expect(useWorkbenchStore.getState().project?.id).toBe("project-b");
    } finally {
      // Unpin first, as the panes re-render before an unmount cleanup runs:
      // R3-13 keeps a store that is released while still pinned.
      pinAcpProjectionIds([]);
      releaseAcpProjectionStore("chat:a");
    }
  });

  it("prevents harness ABA completions and waits for pending prompt before switch", async () => {
    const firstOld = deferred<ModelOption[]>();
    let oldCalls = 0;
    vi.spyOn(desktop, "listHarnessModels").mockImplementation((harnessId) => {
      if (harnessId === "old" && oldCalls++ === 0) return firstOld.promise;
      return Promise.resolve([{ id: `${harnessId}-latest`, name: "Latest" }]);
    });
    const first = useWorkbenchStore.getState().selectHarness("old");
    await useWorkbenchStore.getState().selectHarness("new");
    await useWorkbenchStore.getState().selectHarness("old");
    firstOld.resolve([{ id: "old-stale", name: "Stale" }]);
    await first;
    expect(useWorkbenchStore.getState().models).toEqual([
      { id: "old-latest", name: "Latest" },
    ]);

    useWorkbenchStore.setState({ sending: true, composerText: "old draft" });
    vi.spyOn(projectPort, "switchProject").mockResolvedValue({
      committed: true,
      transitionEpoch: 1,
      snapshot: snapshotB(),
      recoveryError: null,
    });
    vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
      resource: resource("", "root-b"),
      entries: [],
      truncated: false,
    });
    await useWorkbenchStore.getState().switchProject("project-b");
    expect(useWorkbenchStore.getState().sending).toBe(true);
    expect(useWorkbenchStore.getState().project?.id).toBe("project-a");
    useWorkbenchStore.setState({ sending: false });
    await useWorkbenchStore.getState().switchProject("project-b");
    expect(useWorkbenchStore.getState().sending).toBe(false);
    expect(useWorkbenchStore.getState().composerText).toBe("");
    expect(useWorkbenchStore.getState().models).toEqual([]);
  });
});
