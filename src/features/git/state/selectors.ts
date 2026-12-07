import { useWorkbenchStore } from "../../../app/store";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
} from "../../../app/storeTypes";

// <keys>
export type GitWorkbenchKey =
  | "mutateRepositoryPaths"
  | "nativeTransitionEpoch"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "refreshRepository"
  | "repositories";
// </keys>

export const useGitWorkbench: ScopedWorkbenchStore<GitWorkbenchKey> =
  useWorkbenchStore;

/** The git feature's view of the workbench state. */
export type GitWorkbenchView = ScopedWorkbenchView<GitWorkbenchKey>;

/** The open project's per-root Git status. */
export function useGitStatus(): GitWorkbenchView["repositories"] {
  return useGitWorkbench((state) => state.repositories);
}

type RepositoryRoot = GitWorkbenchView["repositories"]["roots"][number];

/** One root's status, by root id. */
export function selectRepositoryRoot(
  state: Pick<GitWorkbenchView, "repositories">,
  rootId: string,
): RepositoryRoot | undefined {
  return state.repositories.roots.find((root) => root.rootId === rootId);
}

/** A root's status while it is a Git repository and `enabled`, else undefined. */
export function useRepositoryRoot(
  rootId: string,
  enabled: boolean,
): RepositoryRoot | undefined {
  return useGitWorkbench((state) => {
    const root = enabled ? selectRepositoryRoot(state, rootId) : undefined;
    return root?.state === "repository" ? root : undefined;
  });
}

/**
 * True while the open project, its generation and the native transition fence
 * are the ones `initial` captured and no transition is committing.
 */
export function sameProjectFence(
  state: GitWorkbenchView,
  initial: GitWorkbenchView,
): boolean {
  return (
    !state.projectTransitioning &&
    state.project?.id === initial.project?.id &&
    state.projectGeneration === initial.projectGeneration &&
    state.nativeTransitionEpoch === initial.nativeTransitionEpoch
  );
}
