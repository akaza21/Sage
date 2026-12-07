import { projectNewChatDraft } from "./newChatDraftState";
import type { StoreApi } from "zustand";

import { childResource } from "../../domain/resourceIdentity";
import type { ProjectLayoutRequest } from "../../domain/chat";
import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../domain/project";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import {
  matchesProjectIntent,
  nextProjectGeneration,
  validateTransitionIntent,
} from "../project/projectIntent";
import {
  patchSameProjectProjection,
  reconcileLiveBrowserTabs,
  snapshotProjection,
} from "../project/projectProjection";
import {
  projectChatOwnership,
  projectOptimisticActiveChat,
} from "./chatOwnershipProjection";
import type { WorkbenchState } from "../storeTypes";
import type { ProjectionOutcome } from "./chatIdentityCommit";

export type { ProjectionOutcome };

const MAX_PROJECTION_ATTEMPTS = 2;

export { errorMessage };

export function matchesLayout(
  snapshot: BootstrapSnapshot,
  layout: ProjectLayoutRequest,
) {
  if (
    snapshot.project?.id !== layout.projectId ||
    snapshot.activeTabId !== layout.activeTabId ||
    snapshot.tabs.length !== layout.tabs.length
  ) {
    return false;
  }
  const requestedKinds = new Map(
    layout.tabs.map((tab) => [tab.id, tab.kind] as const),
  );
  return snapshot.tabs.every((tab) => requestedKinds.get(tab.id) === tab.kind);
}

export function matchesExactLayout(
  snapshot: BootstrapSnapshot,
  layout: ProjectLayoutRequest,
  rename?: readonly [chatId: string, title: string],
) {
  if (
    !matchesLayout(snapshot, layout) ||
    snapshot.selectedRootId !== layout.selectedRootId ||
    snapshot.selectedResource?.rootId !== layout.selectedResource?.rootId ||
    snapshot.selectedResource?.relativePath !==
      layout.selectedResource?.relativePath
  ) {
    return false;
  }
  return layout.tabs.every((tab) => {
    const projected = snapshot.tabs.find(
      (candidate) => candidate.id === tab.id,
    );
    return (
      projected?.kind === tab.kind &&
      projected.title ===
        (rename && tab.id === rename[0] ? rename[1] : tab.title) &&
      projected.position === tab.position &&
      projected.pinned === tab.pinned &&
      projected.dirty === tab.dirty &&
      (projected.status ?? null) === (tab.status ?? null) &&
      projected.resource?.rootId === tab.resource?.rootId &&
      projected.resource?.relativePath === tab.resource?.relativePath
    );
  });
}

export function matchesRenameProjection(
  snapshot: BootstrapSnapshot,
  current: ProjectLayoutRequest,
  chatId: string,
  title: string,
) {
  return matchesExactLayout(snapshot, current, [chatId, title]);
}

function sameAvailableRoots(
  left?: ReadonlyArray<{ id: string; availability: string }>,
  right?: ReadonlyArray<{ id: string; availability: string }>,
): boolean {
  const a = (left ?? []).filter((r) => r.availability === "available");
  const b = (right ?? []).filter((r) => r.availability === "available");
  return (
    a.length === b.length && a.every((root, index) => root.id === b[index]?.id)
  );
}

export function createChatTransitionContext(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
) {
  const { project } = getWorkbenchPorts();
  const applyProjection = async (
    snapshot: BootstrapSnapshot,
    generation: number,
    options?: { sameProjectLayoutOnly?: boolean; expectedLayoutEpoch?: number },
  ) => {
    snapshot = await reconcileLiveBrowserTabs(snapshot);
    const s = get();
    if (s.projectGeneration !== generation) return;
    if (
      options?.expectedLayoutEpoch !== undefined &&
      s.chatLayoutEpoch !== options.expectedLayoutEpoch
    )
      return;
    const projectId = snapshot.project?.id ?? null;
    const sameProject = Boolean(projectId && s.project?.id === projectId);
    const rootsUnchanged =
      sameProject &&
      sameAvailableRoots(s.project?.roots, snapshot.project?.roots);
    const projected =
      options?.sameProjectLayoutOnly && sameProject
        ? patchSameProjectProjection(s, snapshot)
        : snapshotProjection(snapshot);
    const sameHarness = projected.selectedHarnessId === s.selectedHarnessId;
    set({
      ...projected,
      ...(sameProject &&
        !(options?.sameProjectLayoutOnly && sameProject) && {
          repositories: snapshot.repositories.roots.length
            ? snapshot.repositories
            : s.repositories,
          directoryListings: s.directoryListings,
          expandedDirectories: s.expandedDirectories,
          diffs: s.diffs,
          activeEditor: s.activeEditor,
          ...(sameHarness && {
            harnessDiscoveryPhase: s.harnessDiscoveryPhase,
            ...(s.models.length && { models: s.models }),
          }),
        }),
      ...projectNewChatDraft(s, projectId, snapshot.activeTabId),
      ...projectChatOwnership(s, snapshot, true),
      projectGeneration: generation,
      projectTransitioning: !sameProject,
      ...(!sameProject && {
        repositoryRequestGeneration: nextProjectGeneration(
          s.repositoryRequestGeneration,
        ),
        harnessRequestGeneration: nextProjectGeneration(
          s.harnessRequestGeneration,
        ),
      }),
    });
    const cur = get();
    const modelDiscovery =
      projectId &&
      snapshot.selectedHarnessId &&
      (!sameProject || !sameHarness || s.models.length === 0)
        ? cur.loadHarnessModelsForProjection(
            snapshot.selectedHarnessId,
            snapshot.selectedModelId,
            generation,
            projectId,
          )
        : null;
    if (!sameProject && snapshot.project) {
      await Promise.all(
        snapshot.project.roots
          .filter((root) => root.availability === "available")
          .map((root) => cur.loadDirectory(childResource(root.id))),
      );
    }
    if (!projectId || matchesProjectIntent(get(), generation, projectId)) {
      if (!sameProject) set({ projectTransitioning: false });
      if (!(options?.sameProjectLayoutOnly && rootsUnchanged)) {
        try {
          // The watcher loads with the first Project, off the startup path.
          const { bindWorkspaceNotifyFromState } =
            await import("../project/workspaceNotifyLifecycle");
          await bindWorkspaceNotifyFromState(get);
        } catch {
          /* watch failure must not fail Chat projection */
        }
      }
    }
    void modelDiscovery;
  };

  const loadAuthoritativeProjection = async (
    generation: number,
    classify: (snapshot: BootstrapSnapshot) => ProjectionOutcome | null,
  ) => {
    let lastError: unknown = new Error(
      "authoritative Chat projection unavailable",
    );
    for (let attempt = 0; attempt < MAX_PROJECTION_ATTEMPTS; attempt += 1) {
      try {
        const snapshot = await reconcileLiveBrowserTabs(
          await project.getBootstrapSnapshot(),
        );
        const outcome = classify(snapshot);
        if (!outcome) {
          throw new Error(
            "authoritative projection has an unexpected Chat layout",
          );
        }
        await applyProjection(snapshot, generation);
        return outcome;
      } catch (error) {
        lastError = error;
      }
    }
    throw lastError;
  };

  const runChatTransition = async (options: {
    action:
      "activation" | "rename" | "archive" | "restore" | "project selection";
    expectedTransitionEpoch: number;
    optimisticActiveTabId?: string;
    prepare?: () => Promise<void>;
    invoke: () => Promise<ProjectTransitionResult>;
    classify: (snapshot: BootstrapSnapshot) => ProjectionOutcome;
  }): Promise<ProjectionOutcome | null> => {
    const quiet = options.action === "activation";
    const initial = get();
    const previousActiveTabId = initial.activeTabId;
    const layoutEpoch = nextProjectGeneration(initial.chatLayoutEpoch);
    set(
      quiet
        ? {
            error: null,
            chatLayoutEpoch: layoutEpoch,
            ...(options.optimisticActiveTabId
              ? projectOptimisticActiveChat(
                  initial,
                  options.optimisticActiveTabId,
                )
              : {}),
          }
        : { projectTransitioning: true, error: null },
    );
    const revertOptimistic = () =>
      quiet &&
      options.optimisticActiveTabId &&
      get().chatLayoutEpoch === layoutEpoch
        ? projectOptimisticActiveChat(get(), previousActiveTabId)
        : {};
    // Preparation failures happen before any native mutation. Keep the live
    // projection so an editor whose flush failed retains its unsaved buffer.
    try {
      if (options.prepare) await options.prepare();
    } catch (error) {
      set({
        projectTransitioning: false,
        error: errorMessage(error),
        ...revertOptimistic(),
      });
      return "unchanged";
    }
    let committed = false;
    try {
      const result = await options.invoke();
      validateTransitionIntent(result, options.expectedTransitionEpoch, quiet);
      if (!result.committed) {
        set({
          projectTransitioning: false,
          error:
            result.recoveryError ??
            `native Chat ${options.action} did not commit`,
          ...revertOptimistic(),
        });
        return "unchanged";
      }
      committed = true;
      const before = get();
      const sameProjectActivation =
        quiet &&
        Boolean(
          before.project?.id &&
          (!result.snapshot ||
            result.snapshot.project?.id === before.project.id),
        );
      const generation = sameProjectActivation
        ? before.projectGeneration
        : nextProjectGeneration(before.projectGeneration);
      if (sameProjectActivation) {
        if (before.nativeTransitionEpoch !== result.transitionEpoch) {
          set({ nativeTransitionEpoch: result.transitionEpoch });
        }
      } else {
        set({
          projectGeneration: generation,
          chatLayoutEpoch: layoutEpoch,
          nativeTransitionEpoch: result.transitionEpoch,
          repositoryRefreshing: false,
        });
      }
      if (result.snapshot) {
        const snapshot = await reconcileLiveBrowserTabs(result.snapshot);
        if (
          snapshot.transitionEpoch !== result.transitionEpoch ||
          options.classify(snapshot) !== "committed"
        ) {
          throw new Error(
            `native Chat ${options.action} returned an invalid projection`,
          );
        }
        await applyProjection(
          snapshot,
          generation,
          sameProjectActivation
            ? { sameProjectLayoutOnly: true, expectedLayoutEpoch: layoutEpoch }
            : undefined,
        );
      } else {
        await loadAuthoritativeProjection(generation, (snapshot) =>
          options.classify(snapshot) === "committed" ? "committed" : null,
        );
      }
      return "committed";
    } catch (error) {
      if (committed) {
        set({
          phase: "error",
          projectTransitioning: false,
          repositoryRefreshing: false,
          error: `Chat ${options.action} committed but projection recovery failed: ${errorMessage(error)}`,
        });
        return null;
      }
      const generation = nextProjectGeneration(get().projectGeneration);
      set({ projectGeneration: generation, repositoryRefreshing: false });
      try {
        const outcome = await loadAuthoritativeProjection(
          generation,
          options.classify,
        );
        if (outcome === "unchanged") set({ error: errorMessage(error) });
        return outcome;
      } catch (recoveryError) {
        set({
          phase: "error",
          projectTransitioning: false,
          error: `Chat ${options.action} state is unknown: ${errorMessage(recoveryError)}`,
        });
        return null;
      }
    }
  };

  return {
    applyProjection,
    loadAuthoritativeProjection,
    runChatTransition,
    commitIdentityChat: (
      failedMessage: string,
      invoke: () => Promise<ProjectTransitionResult>,
      failureMessage?: string,
    ) =>
      commitIdentityChatResult({
        set,
        get,
        applyProjection,
        loadAuthoritativeProjection,
        failedMessage,
        failureMessage,
        invoke,
      }),
  };
}
import { errorMessage } from "../../domain/errors";
import {
  commitIdentityChatResult,
  flushBeforeChatMutation,
} from "./chatIdentityCommit";
export { commitIdentityChatResult, flushBeforeChatMutation };
