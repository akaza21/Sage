import type { StateCreator } from "zustand";
import { errorMessage } from "../../../domain/errors";
import {
  isRootRepository,
  rootRepositoryStatus,
  sameInventoryRepository,
} from "../../../domain/repository";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "../../../app/project/projectIntent";
import { hasFileMoveOrTransition } from "../../../app/project/projectProjection";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { RepositoryInventorySlice } from "./types";

const CLEARED_REPO_STATUS = {
  selectedRepositoryStatus: null,
  repositoryStatusPhase: "idle" as const,
  repositoryStatusError: null,
};

const CLEARED_INVENTORY = {
  repositoryRefs: [],
  repositorySummaries: [],
  repositoryDiscoveryTruncated: false,
  selectedRepository: null,
  ...CLEARED_REPO_STATUS,
};

function projectScope(s: WorkbenchState): string | null {
  if (!s.project) return null;
  return `${s.project.id}\0${s.project.roots.map((r) => `${r.id}:${r.availability}`).join(",")}`;
}

export const createRepositoryInventorySlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryInventorySlice
> = (set, get) => ({
  repositoryInventoryPhase: "idle",
  repositoryInventoryError: null,
  repositoryInventoryProjectScope: null,
  repositoryInventoryRequestGeneration: 0,
  repositoryStatusRequestGeneration: 0,
  ...CLEARED_INVENTORY,

  loadRepositoryInventory: async (options) => {
    const init = get();
    const projectId = init.project?.id;
    const scope = projectScope(init);
    const background =
      options?.background === true &&
      init.repositoryInventoryProjectScope === scope &&
      init.repositoryInventoryPhase === "ready";
    if (init.repositoryInventoryProjectScope !== scope) {
      set({
        repositoryInventoryPhase: "idle",
        repositoryInventoryError: null,
        repositoryInventoryProjectScope: scope,
        repositoryInventoryRequestGeneration: nextProjectGeneration(
          init.repositoryInventoryRequestGeneration,
        ),
        repositoryStatusRequestGeneration: nextProjectGeneration(
          init.repositoryStatusRequestGeneration,
        ),
        ...CLEARED_INVENTORY,
      });
    }
    const cur = get();
    if (hasFileMoveOrTransition(cur) || !projectId) return;
    const { projectGeneration: gen, nativeTransitionEpoch: epoch } = cur;
    const reqGen = nextProjectGeneration(
      cur.repositoryInventoryRequestGeneration,
    );
    const isCurrent = (s = get()) =>
      matchesProjectIntent(s, gen, projectId) &&
      s.nativeTransitionEpoch === epoch &&
      s.repositoryInventoryRequestGeneration === reqGen;
    set({
      repositoryInventoryPhase: background ? "ready" : "loading",
      repositoryInventoryError: null,
      repositoryInventoryRequestGeneration: reqGen,
    });
    try {
      const result =
        await getWorkbenchPorts().repository.discoverProjectRepositories({
          projectId,
          projectGeneration: gen,
          expectedTransitionEpoch: epoch,
        });
      const s = get();
      if (
        !isCurrent(s) ||
        result.projectId !== projectId ||
        result.transitionEpoch !== epoch
      )
        return;
      const selected = s.selectedRepository;
      const kept =
        selected !== null &&
        result.refs.some((r) => sameInventoryRepository(r, selected));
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
      if (nextSelected)
        await s.selectRepository(nextSelected, { background: keepStatus });
    } catch (error) {
      if (isCurrent()) {
        set({
          repositoryInventoryPhase: "error",
          repositoryInventoryError: errorMessage(error),
          repositoryInventoryProjectScope: scope,
          ...CLEARED_INVENTORY,
        });
      }
    }
  },

  selectRepository: async (repository, options) => {
    const s0 = get();
    const projectId = s0.project?.id;
    if (hasFileMoveOrTransition(s0) || !projectId) return;
    const { projectGeneration: gen, nativeTransitionEpoch: epoch } = s0;
    const reqGen = nextProjectGeneration(s0.repositoryStatusRequestGeneration);
    const isCurrent = (s = get()) =>
      matchesProjectIntent(s, gen, projectId) &&
      s.nativeTransitionEpoch === epoch &&
      s.repositoryStatusRequestGeneration === reqGen &&
      sameInventoryRepository(s.selectedRepository, repository);
    const rootStatus = rootRepositoryStatus(repository, s0.repositories.roots);
    const quiet =
      options?.background === true &&
      !isRootRepository(repository) &&
      sameInventoryRepository(s0.selectedRepository, repository) &&
      s0.selectedRepositoryStatus !== null;
    set(
      quiet
        ? { repositoryStatusRequestGeneration: reqGen }
        : {
            selectedRepository: repository,
            selectedRepositoryStatus: rootStatus,
            repositoryStatusPhase: isRootRepository(repository)
              ? "ready"
              : "loading",
            repositoryStatusError: null,
            repositoryStatusRequestGeneration: reqGen,
          },
    );
    if (isRootRepository(repository)) return;
    try {
      const result =
        await getWorkbenchPorts().repository.getNestedRepositoryStatus({
          projectId,
          projectGeneration: gen,
          expectedTransitionEpoch: epoch,
          ref: repository,
        });
      if (
        !isCurrent() ||
        result.projectId !== projectId ||
        result.transitionEpoch !== epoch ||
        !sameInventoryRepository(result.ref, repository)
      )
        return;
      set({
        selectedRepositoryStatus: result.status,
        repositoryStatusPhase: "ready",
        repositoryStatusError: null,
      });
    } catch (error) {
      if (isCurrent()) {
        set({
          selectedRepositoryStatus: null,
          repositoryStatusPhase: "error",
          repositoryStatusError: errorMessage(error),
        });
      }
    }
  },
});
