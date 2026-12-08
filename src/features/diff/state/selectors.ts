import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { diffCacheKey } from "../../../domain/diffIdentity";
import type { ResourceRef } from "../../../domain/resource";

export const useCachedTabDiff = (
  repository: Parameters<typeof diffCacheKey>[0],
  resource: ResourceRef | null | undefined,
  diffRef: Parameters<typeof diffCacheKey>[2],
): WorkbenchState["diffs"][string] | undefined =>
  useWorkbenchStore((state) =>
    resource
      ? state.diffs[diffCacheKey(repository, resource, diffRef)]
      : undefined,
  );

export const dispatchLoadDiff: WorkbenchState["loadDiff"] = (...args) =>
  useWorkbenchStore.getState().loadDiff(...args);

export function evictCachedDiff(key: string): void {
  useWorkbenchStore.setState((state) => {
    const diffs = { ...state.diffs };
    delete diffs[key];
    return { diffs };
  });
}
