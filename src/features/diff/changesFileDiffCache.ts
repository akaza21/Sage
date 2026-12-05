import type { FileDiff } from "../../domain/workbench";

const MAX_DIFF_CACHE_ENTRIES = 64;
const diffCache = new Map<string, FileDiff>();

export function readCachedDiff(cacheKey: string): FileDiff | undefined {
  const hit = diffCache.get(cacheKey);
  if (!hit) return undefined;
  diffCache.delete(cacheKey);
  diffCache.set(cacheKey, hit);
  return hit;
}

export function writeCachedDiff(cacheKey: string, diff: FileDiff): void {
  diffCache.delete(cacheKey);
  diffCache.set(cacheKey, diff);
  while (diffCache.size > MAX_DIFF_CACHE_ENTRIES) {
    diffCache.delete(diffCache.keys().next().value!);
  }
}

export function clearChangesFileDiffCacheForTest(): void {
  diffCache.clear();
}
