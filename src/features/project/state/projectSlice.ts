import type { ProjectSlice } from "../../../app/storeTypes";
import type { StateCreator } from "zustand";

import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../../domain/project";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import {
  nextProjectGeneration,
  validateTransitionIntent,
} from "./projectIntent";
import { errorMessage } from "../../../domain/errors";
import {
  currentProjectLayout as layout,
  hasFileMoveOrTransition,
  selectProjectSwitchBlocked,
} from "./projectProjection";
import { loadProjectProjection } from "./projectProjectionLoader";
import type { WorkbenchState } from "../../../app/storeTypes";
import { closeLiveWorkbench } from "./workbenchClose";
import { agentPaneStores } from "../../../shared/state/featureAdapters";

const MAX_COMMITTED_BOOTSTRAP_ATTEMPTS = 2;

export const createProjectSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ProjectSlice
> = (set, get) => {
  const beginProjectTransition = () => {
    if (hasFileMoveOrTransition(get())) {
      return false;
    }
    set({ projectTransitioning: true, error: null });
    return true;
  };

  const persistCurrentLayout = async () => {
    await get().flushActiveEditor();
    const request = layout(get());
    if (request) {
      await getWorkbenchPorts().project.persistProjectLayout(
        request,
        get().nativeTransitionEpoch,
      );
    }
  };

  const invalidateProjectIntents = () => {
    const generation = nextProjectGeneration(get().projectGeneration);
    set({ projectGeneration: generation, repositoryRefreshing: false });
    return generation;
  };

  const failProjectTransition = (error: unknown) => {
    set({
      phase: "ready",
      projectTransitioning: false,
      repositoryRefreshing: false,
      error: errorMessage(error),
    });
  };

  const blockCommittedTransition = (error: unknown) => {
    set({
      phase: "error",
      projectTransitioning: false,
      repositoryRefreshing: false,
      error: `project change committed but projection recovery failed: ${errorMessage(error)}`,
    });
  };

  const loadRecoveryProjection = async <T extends string>(
    generation: number,
    classify: (snapshot: BootstrapSnapshot) => T | null,
    preserveChatOwnership: boolean,
    fallbackError: string,
    mismatchError: string,
  ): Promise<T> => {
    let lastError: unknown = new Error(fallbackError);
    for (
      let attempt = 0;
      attempt < MAX_COMMITTED_BOOTSTRAP_ATTEMPTS;
      attempt += 1
    ) {
      try {
        const snapshot =
          await getWorkbenchPorts().project.getBootstrapSnapshot();
        const outcome = classify(snapshot);
        if (!outcome) throw new Error(mismatchError);
        await loadProjectProjection(
          set,
          get,
          snapshot,
          generation,
          preserveChatOwnership,
        );
        return outcome;
      } catch (error) {
        lastError = error;
      }
    }
    throw lastError;
  };

  const applyCommittedProjection = async (
    result: ProjectTransitionResult,
    generation: number,
    validate: (snapshot: BootstrapSnapshot) => boolean,
    preserveChatOwnership: boolean,
  ) => {
    if (!result.committed) {
      throw new Error("native project transition did not commit");
    }
    if (result.snapshot) {
      if (result.snapshot.transitionEpoch !== result.transitionEpoch) {
        throw new Error(
          "native project transition returned inconsistent intent metadata",
        );
      }
      if (!validate(result.snapshot)) {
        throw new Error("native project change returned an invalid project");
      }
      await loadProjectProjection(
        set,
        get,
        result.snapshot,
        generation,
        preserveChatOwnership,
      );
    } else {
      await loadRecoveryProjection(
        generation,
        (snapshot) => (validate(snapshot) ? ("committed" as const) : null),
        preserveChatOwnership,
        "authoritative projection unavailable",
        "native project change returned an invalid project",
      );
    }
    if (result.recoveryError) {
      throw new Error(result.recoveryError);
    }
  };

  const runNativeTransition = async (spec: {
    preInvalidate?: boolean;
    prepare?: () => Promise<void>;
    invoke: (
      expectedTransitionEpoch: number,
    ) => Promise<ProjectTransitionResult>;
    validateCommitted: (snapshot: BootstrapSnapshot) => boolean;
    classifyUnknown: (
      snapshot: BootstrapSnapshot,
    ) => "committed" | "unchanged" | null;
    preserveChatOwnership: boolean;
  }): Promise<boolean> => {
    if (!beginProjectTransition()) return false;
    const expectedTransitionEpoch = get().nativeTransitionEpoch;
    let committed = false;
    let mutationInvoked = false;
    try {
      await (spec.prepare ? spec.prepare() : persistCurrentLayout());
      const generation = spec.preInvalidate ? invalidateProjectIntents() : null;
      set({ phase: "booting" });
      mutationInvoked = true;
      const result = await spec.invoke(expectedTransitionEpoch);
      validateTransitionIntent(result, expectedTransitionEpoch);
      if (result.committed || spec.preInvalidate) {
        committed = result.committed;
        await applyCommittedProjection(
          result,
          generation ?? invalidateProjectIntents(),
          spec.validateCommitted,
          spec.preserveChatOwnership,
        );
      } else if (result.recoveryError) {
        failProjectTransition(new Error(result.recoveryError));
      } else {
        set({ phase: "ready", projectTransitioning: false });
      }
    } catch (error) {
      if (committed) {
        blockCommittedTransition(error);
      } else if (mutationInvoked) {
        const generation = spec.preInvalidate
          ? get().projectGeneration
          : invalidateProjectIntents();
        try {
          const outcome = await loadRecoveryProjection(
            generation,
            spec.classifyUnknown,
            spec.preserveChatOwnership,
            "authoritative transition state unavailable",
            "authoritative projection does not match either transition state",
          );
          if (outcome === "unchanged") set({ error: errorMessage(error) });
          committed = outcome === "committed";
        } catch (recoveryError) {
          blockCommittedTransition(recoveryError);
        }
      } else {
        failProjectTransition(error);
      }
    }
    return committed;
  };

  return {
    projectGeneration: 0,
    chatLayoutEpoch: 0,
    nativeTransitionEpoch: 0,
    projectTransitioning: false,

    initialize: async () => {
      if (!beginProjectTransition()) return;
      const generation = invalidateProjectIntents();
      set({ phase: "booting", error: null });
      try {
        const snapshot =
          await getWorkbenchPorts().project.getBootstrapSnapshot();
        const draft = get().newChatDraft;
        const creation =
          draft?.submission.status === "submitting"
            ? draft.submission.creation
            : draft?.submission;
        await loadProjectProjection(
          set,
          get,
          snapshot,
          generation,
          creation !== undefined &&
            creation.status !== "released" &&
            draft?.projectId === snapshot.project?.id,
        );
      } catch (error) {
        set({
          phase: "error",
          projectTransitioning: false,
          error: errorMessage(error),
        });
      }
    },

    persistLayout: async () => {
      if (get().projectTransitioning) return;
      await persistCurrentLayout();
    },

    closeWorkbench: async () => {
      if (get().projectTransitioning) {
        throw new Error("Project layout mutation is already in progress");
      }
      await closeLiveWorkbench(get);
    },

    createProject: (request) => {
      const previousProjectId = get().project?.id ?? null;
      return runNativeTransition({
        invoke: (epoch) =>
          getWorkbenchPorts().project.createProject(
            request,
            previousProjectId,
            epoch,
          ),
        validateCommitted: (snapshot) =>
          snapshot.project !== null &&
          snapshot.project.id !== previousProjectId,
        classifyUnknown: (snapshot) =>
          snapshot.project?.id === previousProjectId
            ? "unchanged"
            : snapshot.project || previousProjectId === null
              ? snapshot.project
                ? "committed"
                : "unchanged"
              : null,
        preserveChatOwnership: false,
      });
    },

    ensureLocalProject: async () => {
      await runNativeTransition(
        localProjectTransitionSpec(get().project?.id ?? null),
      );
    },

    addProjectRoot: async () => {
      const project = get().project;
      if (!project) return;
      const previousRootCount = project.roots.length;
      await runNativeTransition({
        invoke: (epoch) =>
          getWorkbenchPorts().project.addProjectRootFromPicker(
            project.id,
            epoch,
          ),
        validateCommitted: (snapshot) =>
          snapshot.project?.id === project.id &&
          snapshot.project.roots.length > previousRootCount,
        classifyUnknown: (snapshot) =>
          snapshot.project?.id !== project.id
            ? null
            : snapshot.project.roots.length > previousRootCount
              ? "committed"
              : snapshot.project.roots.length === previousRootCount
                ? "unchanged"
                : null,
        preserveChatOwnership: true,
      });
    },

    switchProject: async (projectId) => {
      const state = get();
      const current = layout(state);
      const activeChatId =
        state.tabs.find(
          (tab) => tab.id === state.activeTabId && tab.kind === "chat",
        )?.id ?? null;
      if (
        !current ||
        current.projectId === projectId ||
        selectProjectSwitchBlocked(state) ||
        (agentPaneStores.acp?.hasActiveTurn(activeChatId) ?? false)
      ) {
        return;
      }
      await runNativeTransition(
        switchProjectTransitionSpec(projectId, current.projectId, get),
      );
    },
  };
};

function localProjectTransitionSpec(previousProjectId: string | null) {
  return {
    invoke: (expectedTransitionEpoch: number) =>
      getWorkbenchPorts().project.ensureLocalProject(expectedTransitionEpoch),
    validateCommitted: (snapshot: BootstrapSnapshot) =>
      snapshot.project !== null &&
      (previousProjectId === null ||
        snapshot.project.id !== previousProjectId ||
        snapshot.project.roots.length === 0),
    classifyUnknown: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.roots.length === 0
        ? ("committed" as const)
        : snapshot.project?.id === previousProjectId ||
            previousProjectId === null
          ? ("unchanged" as const)
          : null,
    preserveChatOwnership: false,
  };
}

function switchProjectTransitionSpec(
  projectId: string,
  previousProjectId: string,
  get: () => WorkbenchState,
) {
  return {
    preInvalidate: true,
    prepare: () => get().flushActiveEditor(),
    invoke: (expectedTransitionEpoch: number) =>
      getWorkbenchPorts().project.switchProject(
        {
          targetProjectId: projectId,
          currentLayout: layout(get())!,
        },
        expectedTransitionEpoch,
      ),
    validateCommitted: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.id === projectId,
    classifyUnknown: (snapshot: BootstrapSnapshot) =>
      snapshot.project?.id === projectId
        ? ("committed" as const)
        : snapshot.project?.id === previousProjectId
          ? ("unchanged" as const)
          : null,
    preserveChatOwnership: false,
  };
}
