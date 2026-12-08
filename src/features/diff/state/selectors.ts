import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { diffCacheKey } from "../../../domain/diffIdentity";
import type { ResourceRef } from "../../../domain/resource";

/**
 * True while a diff line comment cannot be attached: no Chat owns the diff,
 * or that Chat is still sending its last prompt.
 */
export function useDiffCommentBusy(chatId: string | null): boolean {
  return useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.sending ?? false) : true,
  );
}

/** The store's cached diff for one tab's resource, repository and source. */
export function useCachedTabDiff(
  repository: Parameters<typeof diffCacheKey>[0],
  resource: ResourceRef | null | undefined,
  diffRef: Parameters<typeof diffCacheKey>[2],
): WorkbenchState["diffs"][string] | undefined {
  return useWorkbenchStore((state) =>
    resource
      ? state.diffs[diffCacheKey(repository, resource, diffRef)]
      : undefined,
  );
}

export function readDiffProjectSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    projectGeneration: s.projectGeneration,
    projectTransitioning: s.projectTransitioning,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    repositories: s.repositories,
  };
}

export const dispatchLoadDiff: WorkbenchState["loadDiff"] = (...args) =>
  useWorkbenchStore.getState().loadDiff(...args);

export function evictCachedDiff(key: string): void {
  useWorkbenchStore.setState((state) => {
    const diffs = { ...state.diffs };
    delete diffs[key];
    return { diffs };
  });
}
