import type { StateCreator } from "zustand";

import {
  isRootRepository,
  rootRepositoryStatus,
  sameRepository,
} from "../domain/repositoryInventory";
import type {
  RepositoryRef,
  RepositorySummary,
  RootRepositoryStatus,
} from "../domain/workbench";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { matchesProjectIntent, nextProjectGeneration } from "./projectIntent";
import { hasFileMoveOrTransition } from "./projectProjection";
import type { WorkbenchState } from "./store";

export type RepositoryInventoryPhase = "idle" | "loading" | "ready" | "error";
export type RepositoryStatusPhase = "idle" | "loading" | "ready" | "error";

export interface RepositoryInventorySlice {
  repositoryInventoryPhase: RepositoryInventoryPhase;
  repositoryInventoryError: string | null;
  repositoryRefs: RepositoryRef[];
  /** Folder-of-repositories rows; empty when the root is itself a repository. */
  repositorySummaries: RepositorySummary[];
  repositoryDiscoveryTruncated: boolean;
  repositoryInventoryProjectScope: string | null;
  repositoryInventoryRequestGeneration: number;
  selectedRepository: RepositoryRef | null;
  selectedRepositoryStatus: RootRepositoryStatus | null;
  repositoryStatusPhase: RepositoryStatusPhase;
  repositoryStatusError: string | null;
  repositoryStatusRequestGeneration: number;
  /** `background` keeps the shown list and changes until fresh ones arrive. */
  loadRepositoryInventory: (options?: {
    background?: boolean;
  }) => Promise<void>;
  selectRepository: (
    repository: RepositoryRef,
    options?: { background?: boolean },
  ) => Promise<void>;
}

const CLEARED_REPO_STATUS = {
  selectedRepositoryStatus: null,
  repositoryStatusPhase: "idle" as const,
  repositoryStatusError: null,
};

function projectScope(state: WorkbenchState): string | null {
  if (!state.project) return null;
  const roots = state.project.roots
    .map((root) => `${root.id}:${root.availability}`)
    .join(",");
  return `${state.project.id}\0${roots}`;
}

const stillCurrent = (
  s: WorkbenchState,
  gen: number,
  projectId: string,
  epoch: number,
  reqGen: number,
  key:
    | "repositoryInventoryRequestGeneration"
    | "repositoryStatusRequestGeneration",
) =>
  matchesProjectIntent(s, gen, projectId) &&
  s.nativeTransitionEpoch === epoch &&
  s[key] === reqGen;

export const createRepositoryInventorySlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryInventorySlice
> = (set, get) => ({
  repositoryInventoryPhase: "idle",
  repositoryInventoryError: null,
  repositoryRefs: [],
  repositorySummaries: [],
  repositoryDiscoveryTruncated: false,
  repositoryInventoryProjectScope: null,
  repositoryInventoryRequestGeneration: 0,
  selectedRepository: null,
  ...CLEARED_REPO_STATUS,
  repositoryStatusRequestGeneration: 0,

  loadRepositoryInventory: async (options) => {
    const initial = get();
    const projectId = initial.project?.id;
    const scope = projectScope(initial);
    const background =
      options?.background === true &&
      initial.repositoryInventoryProjectScope === scope &&
      initial.repositoryInventoryPhase === "ready";
    if (initial.repositoryInventoryProjectScope !== scope) {
      set({
        repositoryInventoryPhase: "idle",
        repositoryInventoryError: null,
        repositoryRefs: [],
        repositorySummaries: [],
        repositoryDiscoveryTruncated: false,
        repositoryInventoryProjectScope: scope,
        repositoryInventoryRequestGeneration: nextProjectGeneration(
          initial.repositoryInventoryRequestGeneration,
        ),
        selectedRepository: null,
        ...CLEARED_REPO_STATUS,
        repositoryStatusRequestGeneration: nextProjectGeneration(
          initial.repositoryStatusRequestGeneration,
        ),
      });
    }
    const current = get();
    if (hasFileMoveOrTransition(current) || !projectId) return;
    const projectGeneration = current.projectGeneration;
    const expectedTransitionEpoch = current.nativeTransitionEpoch;
    const requestGeneration = nextProjectGeneration(
      current.repositoryInventoryRequestGeneration,
    );
    set({
      repositoryInventoryPhase: background ? "ready" : "loading",
      repositoryInventoryError: null,
      repositoryInventoryRequestGeneration: requestGeneration,
    });
    try {
      const result =
        await getWorkbenchPorts().repository.discoverProjectRepositories({
          projectId,
          projectGeneration,
          expectedTransitionEpoch,
        });
      const s = get();
      if (
        !stillCurrent(
          s,
          projectGeneration,
          projectId,
          expectedTransitionEpoch,
          requestGeneration,
          "repositoryInventoryRequestGeneration",
        ) ||
        result.projectId !== projectId ||
        result.transitionEpoch !== expectedTransitionEpoch
      ) {
        return;
      }
      const selected = s.selectedRepository;
      const kept =
        selected !== null &&
        result.refs.some((ref) => sameRepository(ref, selected));
      const nextSelected = kept ? selected : (result.refs[0] ?? null);
      const keepStatus = background && kept;
      set({
        repositoryInventoryPhase: "ready",
        repositoryRefs: result.refs,
        repositorySummaries: result.summaries ?? [],
        repositoryDiscoveryTruncated: result.truncated,
        repositoryInventoryProjectScope: scope,
        selectedRepository: nextSelected,
        ...(keepStatus
          ? {}
          : {
              ...CLEARED_REPO_STATUS,
              repositoryStatusPhase: nextSelected ? "loading" : "idle",
            }),
      });
      if (nextSelected) {
        await s.selectRepository(nextSelected, { background: keepStatus });
      }
    } catch (error) {
      if (
        stillCurrent(
          get(),
          projectGeneration,
          projectId,
          expectedTransitionEpoch,
          requestGeneration,
          "repositoryInventoryRequestGeneration",
        )
      ) {
        set({
          repositoryInventoryPhase: "error",
          repositoryInventoryError: errorMessage(error),
          repositoryRefs: [],
          repositorySummaries: [],
          repositoryDiscoveryTruncated: false,
          repositoryInventoryProjectScope: scope,
          selectedRepository: null,
          ...CLEARED_REPO_STATUS,
        });
      }
    }
  },

  selectRepository: async (repository, options) => {
    const s0 = get();
    const projectId = s0.project?.id;
    if (hasFileMoveOrTransition(s0) || !projectId) return;
    const projectGeneration = s0.projectGeneration;
    const expectedTransitionEpoch = s0.nativeTransitionEpoch;
    const requestGeneration = nextProjectGeneration(
      s0.repositoryStatusRequestGeneration,
    );
    const rootStatus = rootRepositoryStatus(repository, s0.repositories.roots);
    const quiet =
      options?.background === true &&
      !isRootRepository(repository) &&
      sameRepository(s0.selectedRepository, repository) &&
      s0.selectedRepositoryStatus !== null;
    set(
      quiet
        ? { repositoryStatusRequestGeneration: requestGeneration }
        : {
            selectedRepository: repository,
            selectedRepositoryStatus: rootStatus,
            repositoryStatusPhase: isRootRepository(repository)
              ? "ready"
              : "loading",
            repositoryStatusError: null,
            repositoryStatusRequestGeneration: requestGeneration,
          },
    );
    if (isRootRepository(repository)) return;
    try {
      const result =
        await getWorkbenchPorts().repository.getNestedRepositoryStatus({
          projectId,
          projectGeneration,
          expectedTransitionEpoch,
          ref: repository,
        });
      const s = get();
      if (
        !stillCurrent(
          s,
          projectGeneration,
          projectId,
          expectedTransitionEpoch,
          requestGeneration,
          "repositoryStatusRequestGeneration",
        ) ||
        !sameRepository(s.selectedRepository, repository) ||
        result.projectId !== projectId ||
        result.transitionEpoch !== expectedTransitionEpoch ||
        !sameRepository(result.ref, repository)
      ) {
        return;
      }
      set({
        selectedRepositoryStatus: result.status,
        repositoryStatusPhase: "ready",
        repositoryStatusError: null,
      });
    } catch (error) {
      const s = get();
      if (
        stillCurrent(
          s,
          projectGeneration,
          projectId,
          expectedTransitionEpoch,
          requestGeneration,
          "repositoryStatusRequestGeneration",
        ) &&
        sameRepository(s.selectedRepository, repository)
      ) {
        set({
          selectedRepositoryStatus: null,
          repositoryStatusPhase: "error",
          repositoryStatusError: errorMessage(error),
        });
      }
    }
  },
});
import { errorMessage } from "../domain/errors";
