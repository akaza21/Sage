import {
  deferred,
  chatTab as makeChatTab,
  harness as makeHarness,
  tab as makeTab,
} from "../test/__tests__/factories";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CodexDiscoveryResponse } from "../domain/acp";
import { resourceKey } from "../domain/resourceIdentity";
import type { WorkbenchTab } from "../domain/chat";
import type { EditorDocument, FileDiff } from "../domain/editor";
import type { ModelOption } from "../domain/harness";
import type { BootstrapSnapshot, DirectoryListing } from "../domain/project";
import type { ProjectRepositoryStatus } from "../domain/repository";
import type { ResourceRef } from "../domain/resource";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { desktop } from "../services/desktop";
import { acpHarnessDesktop } from "../services/acpHarnessDesktop";
import { useWorkbenchStore } from "./store";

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
    "ignores a late old-project directory %s after switching",
    async (outcome) => {
      const target = resource("src");
      const pending = deferred<DirectoryListing>();
      vi.spyOn(projectPort, "listDirectory").mockImplementation((requested) =>
        requested.rootId === "root-a"
          ? pending.promise
          : Promise.resolve({
              resource: requested,
              entries: [],
              truncated: false,
            }),
      );
      vi.spyOn(projectPort, "switchProject").mockResolvedValue({
        committed: true,
        transitionEpoch: 1,
        snapshot: null,
        recoveryError: null,
      });
      vi.spyOn(projectPort, "getBootstrapSnapshot").mockResolvedValue(
        snapshotB(),
      );

      const oldLoad = useWorkbenchStore.getState().loadDirectory(target);
      await vi.waitFor(() =>
        expect(
          useWorkbenchStore.getState().directoryListings[resourceKey(target)],
        ).toEqual({ phase: "loading" }),
      );
      await useWorkbenchStore.getState().switchProject("project-b");
      if (outcome === "success") {
        pending.resolve({ resource: target, entries: [], truncated: false });
      } else {
        pending.reject(new Error("old directory failed"));
      }
      await oldLoad;

      const state = useWorkbenchStore.getState();
      expect(state.project?.id).toBe("project-b");
      expect(state.directoryListings[resourceKey(target)]).toBeUndefined();
      expect(state.error).not.toBe("old directory failed");
    },
  );

  it("drops a late old-generation directory request so the current Project can retry", async () => {
    const target = resource("");
    const pending = deferred<DirectoryListing>();
    const listDirectory = vi
      .spyOn(projectPort, "listDirectory")
      .mockReturnValueOnce(pending.promise)
      .mockResolvedValueOnce({
        resource: target,
        entries: [],
        truncated: false,
      });

    const oldLoad = useWorkbenchStore.getState().loadDirectory(target);
    await vi.waitFor(() =>
      expect(
        useWorkbenchStore.getState().directoryListings[resourceKey(target)],
      ).toEqual({ phase: "loading" }),
    );
    useWorkbenchStore.setState({ projectGeneration: 1 });
    pending.resolve({ resource: target, entries: [], truncated: false });
    await oldLoad;

    expect(
      useWorkbenchStore.getState().directoryListings[resourceKey(target)],
    ).toBeUndefined();
    await useWorkbenchStore.getState().loadDirectory(target);
    expect(listDirectory).toHaveBeenCalledTimes(2);
    expect(
      useWorkbenchStore.getState().directoryListings[resourceKey(target)],
    ).toEqual({
      phase: "ready",
      value: { resource: target, entries: [], truncated: false },
    });
  });

  it("preserves authoritative directory evidence when an old generation resolves late", async () => {
    const target = resource("");
    const pending = deferred<DirectoryListing>();
    vi.spyOn(projectPort, "listDirectory").mockReturnValue(pending.promise);

    const oldLoad = useWorkbenchStore.getState().loadDirectory(target);
    await vi.waitFor(() =>
      expect(
        useWorkbenchStore.getState().directoryListings[resourceKey(target)],
      ).toEqual({ phase: "loading" }),
    );
    const authoritative = { resource: target, entries: [], truncated: false };
    useWorkbenchStore.setState({
      projectGeneration: 1,
      directoryListings: {
        [resourceKey(target)]: { phase: "ready", value: authoritative },
      },
    });
    pending.resolve({ resource: target, entries: [], truncated: false });
    await oldLoad;

    expect(
      useWorkbenchStore.getState().directoryListings[resourceKey(target)],
    ).toEqual({ phase: "ready", value: authoritative });
  });

  it.each(["success", "error"] as const)(
    "ignores a late old-project diff %s after switching",
    async (outcome) => {
      const target = resource("old.ts");
      const diffTab: WorkbenchTab = makeTab({
        id: "diff:old",
        kind: "diff",
        title: "old.ts",
        position: 1,
        resource: target,
      });
      const pending = deferred<FileDiff>();
      vi.spyOn(repositoryPort, "getFileDiff").mockReturnValue(pending.promise);
      vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
        resource: resource("", "root-b"),
        entries: [],
        truncated: false,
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
      useWorkbenchStore.setState({
        tabs: [chatTab, diffTab],
        activeTabId: diffTab.id,
      });

      const oldLoad = useWorkbenchStore.getState().loadDiff(target);
      await vi.waitFor(() =>
        expect(useWorkbenchStore.getState().diffs[resourceKey(target)]).toEqual(
          { phase: "loading" },
        ),
      );
      await useWorkbenchStore.getState().switchProject("project-b");
      if (outcome === "success") {
        pending.resolve({
          resource: target,
          hunks: [],
          binary: false,
          truncated: false,
        });
      } else {
        pending.reject(new Error("old diff failed"));
      }
      await oldLoad;

      const state = useWorkbenchStore.getState();
      expect(state.project?.id).toBe("project-b");
      expect(state.diffs[resourceKey(target)]).toBeUndefined();
      expect(state.error).not.toBe("old diff failed");
    },
  );

  it.each(["success", "error"] as const)(
    "ignores a late old-project editor %s after switching",
    async (outcome) => {
      const target = resource("old.txt");
      const fileTab: WorkbenchTab = makeTab({
        id: "file:old",
        title: "old.txt",
        position: 1,
        resource: target,
      });
      const pending = deferred<EditorDocument>();
      vi.spyOn(editorPort, "openEditorDocument").mockReturnValue(
        pending.promise,
      );
      vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
        resource: resource("", "root-b"),
        entries: [],
        truncated: false,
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
      useWorkbenchStore.setState({
        tabs: [chatTab, fileTab],
        activeTabId: fileTab.id,
      });

      const oldLoad = useWorkbenchStore.getState().loadEditor(target);
      await vi.waitFor(() =>
        expect(useWorkbenchStore.getState().activeEditor).toEqual({
          phase: "loading",
          resource: target,
        }),
      );
      await useWorkbenchStore.getState().switchProject("project-b");
      if (outcome === "success") {
        pending.resolve(document(target, "old", 1, false));
      } else {
        pending.reject(new Error("old editor failed"));
      }
      await oldLoad;

      const state = useWorkbenchStore.getState();
      expect(state.project?.id).toBe("project-b");
      expect(state.activeEditor).toBeNull();
      expect(state.error).not.toBe("old editor failed");
    },
  );

  it("keeps the repository status object when a refresh finds nothing new", async () => {
    const status = (
      elapsedMs: number,
      branch = "main",
    ): ProjectRepositoryStatus => ({
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch,
          changes: [],
          truncated: false,
          elapsedMs,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs,
    });
    const port = vi.spyOn(desktop, "getRepositoryStatus");
    port.mockResolvedValueOnce(status(10));
    await useWorkbenchStore.getState().refreshRepository();
    const first = useWorkbenchStore.getState().repositories;
    expect(first.roots[0]?.branch).toBe("main");
    port.mockResolvedValueOnce(status(25));
    await useWorkbenchStore.getState().refreshRepository();
    expect(useWorkbenchStore.getState().repositories).toBe(first);
    port.mockResolvedValueOnce(status(12, "topic"));
    await useWorkbenchStore.getState().refreshRepository();
    expect(useWorkbenchStore.getState().repositories.roots[0]?.branch).toBe(
      "topic",
    );
  });

  it.each(["success", "error"] as const)(
    "ignores an old repository refresh %s after switching",
    async (outcome) => {
      const pending = deferred<ProjectRepositoryStatus>();
      vi.spyOn(desktop, "getRepositoryStatus").mockReturnValue(pending.promise);
      vi.spyOn(projectPort, "listDirectory").mockResolvedValue({
        resource: resource("", "root-b"),
        entries: [],
        truncated: false,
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

      const oldRefresh = useWorkbenchStore.getState().refreshRepository();
      await vi.waitFor(() =>
        expect(useWorkbenchStore.getState().repositoryRefreshing).toBe(true),
      );
      await useWorkbenchStore.getState().switchProject("project-b");
      if (outcome === "success") {
        pending.resolve({
          roots: [
            {
              rootId: "root-a",
              state: "repository",
              branch: "old",
              changes: [],
              truncated: false,
              elapsedMs: 1,
              message: null,
            },
          ],
          truncated: false,
          elapsedMs: 1,
        });
      } else {
        pending.reject(new Error("old repository failed"));
      }
      await oldRefresh;

      const state = useWorkbenchStore.getState();
      expect(state.project?.id).toBe("project-b");
      expect(state.repositories).toEqual(snapshotB().repositories);
      expect(state.repositoryRefreshing).toBe(false);
      expect(state.error).not.toBe("old repository failed");
    },
  );

  it("stages only the exact root-qualified Source Control change and adopts native status", async () => {
    const samePathA = resource("same.txt", "root-a");
    const samePathB = resource("same.txt", "root-b");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: samePathA,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 1,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
        {
          rootId: "root-b",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: samePathB,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 2,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 2,
    };
    const after: ProjectRepositoryStatus = {
      ...before,
      roots: [
        {
          ...before.roots[0],
          changes: [
            {
              ...before.roots[0].changes[0],
              indexStatus: "modified",
              worktreeStatus: "unchanged",
            },
          ],
        },
        before.roots[1],
      ],
    };
    const mutate = vi.spyOn(desktop, "mutateGitFile").mockResolvedValue({
      projectId: "project-a",
      transitionEpoch: 0,
      repositories: after,
      error: null,
    });
    useWorkbenchStore.setState({ repositories: before });

    await expect(
      useWorkbenchStore.getState().mutateRepositoryFile(samePathA, "stage"),
    ).resolves.toBe(true);

    expect(mutate).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        resource: samePathA,
        action: "stage",
        discardConfirmed: false,
      },
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      repositories: after,
      repositoryMutation: null,
      error: null,
    });
  });

  it("requires confirmation before discarding and adopts the exact authoritative result", async () => {
    const target = resource("partial.txt", "root-a");
    const samePathOtherRoot = resource("partial.txt", "root-b");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: target,
              originalResource: null,
              indexStatus: "modified",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 1,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
        {
          rootId: "root-b",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: samePathOtherRoot,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 2,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 2,
    };
    const after: ProjectRepositoryStatus = {
      ...before,
      roots: [{ ...before.roots[0], changes: [] }, before.roots[1]],
    };
    const mutate = vi.spyOn(desktop, "mutateGitFile").mockResolvedValue({
      projectId: "project-a",
      transitionEpoch: 0,
      repositories: after,
      error: null,
    });
    useWorkbenchStore.setState({ repositories: before });

    await expect(
      useWorkbenchStore.getState().mutateRepositoryFile(target, "discard"),
    ).resolves.toBe(false);
    expect(mutate).not.toHaveBeenCalled();

    await expect(
      useWorkbenchStore
        .getState()
        .mutateRepositoryFile(target, "discard", true),
    ).resolves.toBe(true);
    expect(mutate).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        resource: target,
        action: "discard",
        discardConfirmed: true,
      },
      0,
    );
    expect(useWorkbenchStore.getState()).toMatchObject({
      repositories: after,
      repositoryMutation: null,
      repositoryMutationError: null,
    });
  });

  it.each([
    ["untracked", "unchanged", "untracked"],
    ["staged-only", "modified", "unchanged"],
    ["renamed", "renamed", "modified"],
    ["copied", "copied", "modified"],
    ["conflicted", "conflicted", "conflicted"],
    ["unknown", "unchanged", "unknown"],
  ] as const)(
    "rejects unsafe %s discard state before desktop invocation",
    async (_label, indexStatus, worktreeStatus) => {
      const target = resource("unsafe.txt");
      const mutate = vi.spyOn(desktop, "mutateGitFile");
      useWorkbenchStore.setState({
        repositories: {
          roots: [
            {
              rootId: "root-a",
              state: "repository",
              branch: "main",
              changes: [
                {
                  resource: target,
                  ...(indexStatus === "renamed" || indexStatus === "copied"
                    ? {
                        originalResource: resource("before.txt"),
                      }
                    : {}),
                  indexStatus,
                  worktreeStatus,
                  additions: null,
                  deletions: null,
                },
              ],
              truncated: false,
              elapsedMs: 1,
              message: null,
            },
          ],
          truncated: false,
          elapsedMs: 1,
        },
      });

      await expect(
        useWorkbenchStore
          .getState()
          .mutateRepositoryFile(target, "discard", true),
      ).resolves.toBe(false);
      expect(mutate).not.toHaveBeenCalled();
    },
  );

  it("preserves the prior Source Control projection and reports a Git mutation failure", async () => {
    const target = resource("failed.txt");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: target,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    };
    vi.spyOn(desktop, "mutateGitFile").mockRejectedValue(
      new Error("Git index is locked"),
    );
    useWorkbenchStore.setState({
      repositories: before,
      error: "Chat error stays scoped to Chat",
    });

    await expect(
      useWorkbenchStore.getState().mutateRepositoryFile(target, "stage"),
    ).resolves.toBe(false);

    expect(useWorkbenchStore.getState().repositories).toBe(before);
    expect(useWorkbenchStore.getState()).toMatchObject({
      repositoryMutation: null,
      repositoryMutationError: {
        resource: target,
        action: "stage",
        kind: "failed",
        message: "Git index is locked",
      },
      error: "Chat error stays scoped to Chat",
    });
  });

  it("preserves the prior Source Control projection for a containment rejection", async () => {
    const target = resource("contained.txt");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: target,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    };
    vi.spyOn(desktop, "mutateGitFile").mockRejectedValue({
      kind: "containment",
      processState: "terminatedUnreaped",
      message: "Git termination is proven, but reap did not converge",
    });
    useWorkbenchStore.setState({ repositories: before });

    await expect(
      useWorkbenchStore.getState().mutateRepositoryFile(target, "stage"),
    ).resolves.toBe(false);

    expect(useWorkbenchStore.getState().repositories).toBe(before);
    expect(useWorkbenchStore.getState()).toMatchObject({
      repositoryMutation: null,
      repositoryMutationError: {
        resource: target,
        action: "stage",
        kind: "containment",
        processState: "terminatedUnreaped",
        message: "Git termination is proven, but reap did not converge",
      },
    });
  });

  it("applies authoritative status and scopes an effect-unknown mutation error", async () => {
    const target = resource("timeout.txt");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: target,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    };
    const authoritative: ProjectRepositoryStatus = {
      ...before,
      roots: [
        {
          ...before.roots[0],
          changes: [
            {
              ...before.roots[0].changes[0],
              indexStatus: "modified",
              worktreeStatus: "unchanged",
            },
          ],
        },
      ],
    };
    vi.spyOn(desktop, "mutateGitFile").mockResolvedValue({
      projectId: "project-a",
      transitionEpoch: 0,
      repositories: authoritative,
      error: {
        kind: "effectUnknown",
        message: "Git timed out; authoritative status was refreshed.",
      },
    });
    useWorkbenchStore.setState({
      repositories: before,
      error: "Chat error stays scoped to Chat",
    });

    await expect(
      useWorkbenchStore.getState().mutateRepositoryFile(target, "stage"),
    ).resolves.toBe(false);

    expect(useWorkbenchStore.getState()).toMatchObject({
      repositories: authoritative,
      repositoryMutation: null,
      repositoryMutationError: {
        resource: target,
        action: "stage",
        kind: "effectUnknown",
        message: "Git timed out; authoritative status was refreshed.",
      },
      error: "Chat error stays scoped to Chat",
    });
  });

  it("retires a Git mutation completion after its Project intent becomes stale", async () => {
    const target = resource("stale.txt");
    const before: ProjectRepositoryStatus = {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          changes: [
            {
              resource: target,
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 0,
            },
          ],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    };
    const pending =
      deferred<Awaited<ReturnType<typeof desktop.mutateGitFile>>>();
    vi.spyOn(desktop, "mutateGitFile").mockReturnValue(pending.promise);
    useWorkbenchStore.setState({ repositories: before });

    const mutation = useWorkbenchStore
      .getState()
      .mutateRepositoryFile(target, "discard", true);
    await vi.waitFor(() =>
      expect(useWorkbenchStore.getState().repositoryMutation).toMatchObject({
        resource: target,
        action: "discard",
      }),
    );
    const next = snapshotB().repositories;
    useWorkbenchStore.setState({
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      repositories: next,
      repositoryMutation: null,
    });
    pending.resolve({
      projectId: "project-a",
      transitionEpoch: 0,
      repositories: before,
      error: {
        kind: "effectUnknown",
        message: "Stale Git timeout",
      },
    });

    await expect(mutation).resolves.toBe(false);
    expect(useWorkbenchStore.getState().repositories).toBe(next);
    expect(useWorkbenchStore.getState().repositoryMutationError).toBeNull();
    expect(useWorkbenchStore.getState().error).toBeNull();
  });

  it("keeps the newest harness/model intent when an older load finishes last", async () => {
    const oldModels = deferred<ModelOption[]>();
    vi.spyOn(desktop, "listHarnessModels").mockImplementation((harnessId) =>
      harnessId === "old"
        ? oldModels.promise
        : Promise.resolve([{ id: "new-model", name: "New" }]),
    );

    const oldSelection = useWorkbenchStore.getState().selectHarness("old");
    await useWorkbenchStore.getState().selectHarness("new");
    oldModels.resolve([{ id: "old-model", name: "Old" }]);
    await oldSelection;

    const state = useWorkbenchStore.getState();
    expect(state.selectedHarnessId).toBe("new");
    expect(state.models).toEqual([{ id: "new-model", name: "New" }]);
    expect(state.selectedModelId).toBe("new-model");
  });

  it("publishes admitted Codex models only after managed-account discovery completes", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
        }),
      ],
    });
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockResolvedValue({
      projectId: "project-a",
      projectGeneration: "0",
      rootId: "root-a",
      bindingId: "codex-app-server",
      runtimeEpoch: "1",
      account: "managedChatgpt",
      models: [
        { id: "gpt-a", name: "GPT A", isDefault: false },
        { id: "gpt-b", name: "GPT B", isDefault: true },
      ],
      defaultModelId: "gpt-b",
    } as never);

    const selecting = useWorkbenchStore.getState().selectHarness("codex");
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "checking",
        models: [],
        selectedModelId: null,
      }),
    );
    await selecting;

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "ready",
        selectedModelId: "gpt-b",
        models: [
          { id: "gpt-a", name: "GPT A", isDefault: false },
          { id: "gpt-b", name: "GPT B", isDefault: true },
        ],
      }),
    );
  });

  it("routes account model discovery through curated capability metadata", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "curated-account-models",
          name: "Curated account models",
          bindingId: "future-curated-binding",
          accountModelDiscovery: true,
        }),
      ],
    });
    const genericModels = vi.spyOn(desktop, "listHarnessModels");
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockResolvedValue({
      projectId: "project-a",
      projectGeneration: "0",
      rootId: "root-a",
      bindingId: "future-curated-binding",
      runtimeEpoch: "1",
      account: "managedChatgpt",
      models: [{ id: "capability-model", name: "Capability", isDefault: true }],
      defaultModelId: "capability-model",
    } as never);

    await useWorkbenchStore.getState().selectHarness("curated-account-models");

    expect(genericModels).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "ready",
        selectedModelId: "capability-model",
      }),
    );
  });

  it("lists the signed-out Codex catalog while sign-in is required", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
        }),
      ],
    });
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockResolvedValue({
      projectId: "project-a",
      projectGeneration: "0",
      rootId: "root-a",
      bindingId: "codex-app-server",
      runtimeEpoch: "1",
      account: "signedOut",
      models: [{ id: "gpt-a", name: "GPT A", isDefault: true }],
      defaultModelId: "gpt-a",
    } as never);

    await useWorkbenchStore.getState().selectHarness("codex");

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "signInRequired",
        harnessAccount: "signedOut",
        models: [{ id: "gpt-a", name: "GPT A", isDefault: true }],
        selectedModelId: "gpt-a",
      }),
    );
  });

  it("advances signed-out through waiting into automatic discovery", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "account-harness",
          name: "Account harness",
          accountModelDiscovery: true,
        }),
      ],
    });
    const discover = vi
      .spyOn(acpHarnessDesktop, "discoverCodex")
      .mockResolvedValueOnce({
        projectId: "project-a",
        projectGeneration: "0",
        rootId: "root-a",
        bindingId: "codex-app-server",
        runtimeEpoch: "1",
        account: "signedOut",
        models: [],
        defaultModelId: null,
      } as never)
      .mockResolvedValueOnce({
        projectId: "project-a",
        projectGeneration: "0",
        rootId: "root-a",
        bindingId: "codex-app-server",
        runtimeEpoch: "2",
        account: "managedChatgpt",
        models: [{ id: "gpt-auth", name: "GPT Auth", isDefault: true }],
        defaultModelId: "gpt-auth",
      } as never);
    const login =
      deferred<Awaited<ReturnType<typeof acpHarnessDesktop.startCodexAuth>>>();
    vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockReturnValue(
      login.promise,
    );

    await useWorkbenchStore.getState().selectHarness("account-harness");
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe(
      "signInRequired",
    );
    const signingIn = useWorkbenchStore
      .getState()
      .signInHarnessWith(acpHarnessDesktop.startCodexAuth, "waiting");
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("waiting");
    login.resolve({
      projectId: "project-a",
      projectGeneration: "0",
      bindingId: "codex-app-server",
      phase: "signedIn",
      revision: "2",
    } as never);
    await signingIn;

    expect(discover).toHaveBeenCalledTimes(2);
    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "ready",
        selectedModelId: "gpt-auth",
      }),
    );
  });

  it("sends cancel and logout only through capability-derived auth scope", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "future-auth",
          name: "Future auth",
          bindingId: "future-auth-binding",
          accountModelDiscovery: true,
        }),
      ],
      selectedHarnessId: "future-auth",
      harnessDiscoveryPhase: "signInRequired",
    });
    const login =
      deferred<Awaited<ReturnType<typeof acpHarnessDesktop.startCodexAuth>>>();
    vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockReturnValue(
      login.promise,
    );
    const signingIn = useWorkbenchStore
      .getState()
      .signInHarnessWith(acpHarnessDesktop.startCodexAuth, "waiting");
    const cancel = vi
      .spyOn(acpHarnessDesktop, "cancelCodexAuth")
      .mockImplementation(async (scope) => {
        login.resolve({ ...scope, phase: "signedOut", revision: "2" });
        return { ...scope, phase: "waiting", revision: "2" };
      });
    await useWorkbenchStore.getState().cancelHarnessSignIn();
    await signingIn;
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe(
      "signInRequired",
    );
    expect(useWorkbenchStore.getState().pendingHarnessSignIn).toBeNull();
    expect(cancel).toHaveBeenCalledWith({
      projectId: "project-a",
      projectGeneration: "0",
      bindingId: "future-auth-binding",
    });

    useWorkbenchStore.setState({
      harnessDiscoveryPhase: "ready",
      harnessAccount: "apiKey",
    });
    const logout = vi
      .spyOn(acpHarnessDesktop, "logoutCodexAuth")
      .mockResolvedValue({
        projectId: "project-a",
        projectGeneration: "0",
        bindingId: "future-auth-binding",
        phase: "signedOut",
        revision: "3",
      } as never);
    await useWorkbenchStore.getState().logoutHarness();
    expect(logout).toHaveBeenCalledOnce();
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe(
      "signInRequired",
    );
    expect(useWorkbenchStore.getState().harnessAccount).toBeNull();
  });

  it("ignores a completed auth request after the native project epoch changes", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "auth-stale",
          name: "Auth stale",
          bindingId: "auth-stale-binding",
          accountModelDiscovery: true,
        }),
      ],
      selectedHarnessId: "auth-stale",
      harnessDiscoveryPhase: "signInRequired",
    });
    const pending =
      deferred<Awaited<ReturnType<typeof acpHarnessDesktop.startCodexAuth>>>();
    vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockReturnValue(
      pending.promise,
    );
    const discover = vi.spyOn(acpHarnessDesktop, "discoverCodex");

    const signingIn = useWorkbenchStore
      .getState()
      .signInHarnessWith(acpHarnessDesktop.startCodexAuth, "waiting");
    useWorkbenchStore.setState({ nativeTransitionEpoch: 1 });
    pending.resolve({
      projectId: "project-a",
      projectGeneration: "0",
      bindingId: "auth-stale-binding",
      phase: "signedIn",
      revision: "2",
    } as never);
    await signingIn;

    expect(discover).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("waiting");
  });

  it("ignores Codex discovery from a stale native transition epoch", async () => {
    const pending = deferred<CodexDiscoveryResponse>();
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
        }),
      ],
    });
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockReturnValue(
      pending.promise,
    );

    const selecting = useWorkbenchStore.getState().selectHarness("codex");
    useWorkbenchStore.setState({ nativeTransitionEpoch: 1 });
    pending.resolve({
      projectId: "project-a",
      projectGeneration: "0",
      rootId: "root-a",
      bindingId: "codex-app-server",
      runtimeEpoch: "1",
      account: "managedChatgpt",
      models: [{ id: "stale", name: "Stale", isDefault: true }],
      defaultModelId: "stale",
    } as unknown as CodexDiscoveryResponse);
    await selecting;

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "checking",
        models: [],
        selectedModelId: null,
      }),
    );
  });

  it("ignores Codex discovery for a different Project root", async () => {
    const onlyRoot = useWorkbenchStore.getState().project!.roots[0];
    useWorkbenchStore.setState({
      project: { ...useWorkbenchStore.getState().project!, roots: [onlyRoot] },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
        }),
      ],
    });
    vi.spyOn(acpHarnessDesktop, "discoverCodex").mockResolvedValue({
      projectId: "project-a",
      projectGeneration: "0",
      rootId: "root-foreign",
      bindingId: "codex-app-server",
      runtimeEpoch: "1",
      account: "managedChatgpt",
      models: [{ id: "foreign", name: "Foreign", isDefault: true }],
      defaultModelId: "foreign",
    } as never);

    await useWorkbenchStore.getState().selectHarness("codex");

    expect(useWorkbenchStore.getState()).toEqual(
      expect.objectContaining({
        harnessDiscoveryPhase: "checking",
        models: [],
        selectedModelId: null,
      }),
    );
  });
});
