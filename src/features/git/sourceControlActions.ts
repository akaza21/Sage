import { useWorkbenchStore } from "../../app/store";
import { getGitSlice } from "./state/selectors";
import {
  isConflictedChange,
  isSafeDiscardChange,
} from "../../domain/gitMutation";
import type { FileChange, RootRepositoryStatus } from "../../domain/workbench";

export type SourceGroupAction = "stage" | "unstage" | "discard";

export function refreshSourceControl(): void {
  void useWorkbenchStore.getState().refreshRepository();
  void getGitSlice().loadRepositoryInventory();
}

export function sourceActionCandidates(
  changes: readonly FileChange[],
  action: SourceGroupAction,
): FileChange[] {
  return changes.slice(0, 300).filter((change) => {
    if (action === "discard") return isSafeDiscardChange(change);
    const status =
      action === "stage" ? change.worktreeStatus : change.indexStatus;
    return (
      !isConflictedChange(change) &&
      status !== "unchanged" &&
      status !== "unknown"
    );
  });
}

export function sourceActionChanges(
  repository: RootRepositoryStatus,
  action: SourceGroupAction,
): FileChange[] {
  if (
    repository.state !== "repository" ||
    repository.truncated ||
    repository.changes.length > 300
  )
    return [];
  return sourceActionCandidates(repository.changes, action);
}

/** One bounded native batch and authoritative refresh. A smart commit must
 * stop on failure or a project/branch change. */
export async function mutateSourceGroup(
  repository: RootRepositoryStatus,
  action: SourceGroupAction,
): Promise<boolean> {
  const initial = useWorkbenchStore.getState();
  const current = () => {
    const state = useWorkbenchStore.getState();
    const root = state.repositories.roots.find(
      (candidate) => candidate.rootId === repository.rootId,
    );
    return (
      !state.projectTransitioning &&
      state.project?.id === initial.project?.id &&
      state.projectGeneration === initial.projectGeneration &&
      state.nativeTransitionEpoch === initial.nativeTransitionEpoch &&
      root?.state === "repository" &&
      !root.truncated &&
      root.branch === repository.branch
    );
  };
  const changes = sourceActionChanges(repository, action);
  return (
    changes.length > 0 &&
    current() &&
    (await initial.mutateRepositoryPaths(
      changes.map((change) => change.resource),
      action,
      action === "discard",
    )) &&
    current()
  );
}
