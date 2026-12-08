import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { callAction } from "../../../app/workbenchReads";

export type GitProjectFence = Pick<
  WorkbenchState,
  | "project"
  | "projectGeneration"
  | "nativeTransitionEpoch"
  | "projectTransitioning"
>;

type RepositoryRoot = WorkbenchState["repositories"]["roots"][number];

export function selectRepositoryRoot(
  state: Pick<WorkbenchState, "repositories">,
  rootId: string,
): RepositoryRoot | undefined {
  return state.repositories.roots.find((root) => root.rootId === rootId);
}

export function useRepositoryRoot(
  rootId: string,
  enabled: boolean,
): RepositoryRoot | undefined {
  return useWorkbenchStore((state) => {
    const root = enabled ? selectRepositoryRoot(state, rootId) : undefined;
    return root?.state === "repository" ? root : undefined;
  });
}

export const readGitMutationState = (): GitProjectFence &
  Pick<WorkbenchState, "repositories"> => useWorkbenchStore.getState();

export const dispatchMutateRepositoryPaths = /*#__PURE__*/ callAction(
  "mutateRepositoryPaths",
);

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
