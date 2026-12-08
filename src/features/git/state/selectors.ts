import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { ResourceRef } from "../../../domain/resource";
import { resourceGitDecoration } from "../gitDecorations";

export type GitProjectFence = Pick<
  WorkbenchState,
  | "project"
  | "projectGeneration"
  | "nativeTransitionEpoch"
  | "projectTransitioning"
>;

/** The open project's per-root Git status. */
export function useGitStatus(): WorkbenchState["repositories"] {
  return useWorkbenchStore((state) => state.repositories);
}

type RepositoryRoot = WorkbenchState["repositories"]["roots"][number];

/** One root's status, by root id. */
export function selectRepositoryRoot(
  state: Pick<WorkbenchState, "repositories">,
  rootId: string,
): RepositoryRoot | undefined {
  return state.repositories.roots.find((root) => root.rootId === rootId);
}

/** A root's status while it is a Git repository and `enabled`, else undefined. */
export function useRepositoryRoot(
  rootId: string,
  enabled: boolean,
): RepositoryRoot | undefined {
  return useWorkbenchStore((state) => {
    const root = enabled ? selectRepositoryRoot(state, rootId) : undefined;
    return root?.state === "repository" ? root : undefined;
  });
}

export function useResourceGitDecoration(resource: ResourceRef) {
  return useWorkbenchStore((state) =>
    resourceGitDecoration(state.repositories, resource),
  );
}

export function readGitMutationState() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    projectGeneration: s.projectGeneration,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
    repositories: s.repositories,
  };
}

export const dispatchMutateRepositoryPaths: WorkbenchState["mutateRepositoryPaths"] =
  (...args) => useWorkbenchStore.getState().mutateRepositoryPaths(...args);

/**
 * True while the open project, its generation and the native transition fence
 * are the ones `initial` captured and no transition is committing.
 */
export function sameProjectFence(
  state: GitProjectFence,
  initial: GitProjectFence,
): boolean {
  return (
    !state.projectTransitioning &&
    state.project?.id === initial.project?.id &&
    state.projectGeneration === initial.projectGeneration &&
    state.nativeTransitionEpoch === initial.nativeTransitionEpoch
  );
}
