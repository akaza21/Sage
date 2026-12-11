import { useCallback, useState, useSyncExternalStore } from "react";
import {
  enforceRendererCacheBudget,
  nextRendererCacheTouch,
  registerRendererCache,
} from "../../shared/state/rendererCacheBudget";
import { acpProjectionStoreFor } from "../chat";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { FileDiff } from "../../domain/editor";
import { onHiddenReclaim } from "../../ui/useRetainedElement";

const MAX_ENTRIES = 32;
const MAX_BYTES = 12 * 1024 * 1024;
const MAX_ENTRY_BYTES = 4 * 1024 * 1024;

const diffCache = new Map<
  string,
  { diff: FileDiff; bytes: number; touchedAt: number }
>();
let diffCacheBytes = 0;

function estimateFileDiffBytes(diff: FileDiff): number {
  let bytes =
    (diff.resource.rootId.length + diff.resource.relativePath.length) * 2 + 64;
  for (const h of diff.hunks) {
    bytes += h.header.length * 2 + 64;
    for (const l of h.lines) bytes += l.text.length * 2 + 48;
  }
  return bytes;
}

export function readCachedDiff(cacheKey: string): FileDiff | undefined {
  const hit = diffCache.get(cacheKey);
  if (!hit) return undefined;
  diffCache.delete(cacheKey);
  hit.touchedAt = nextRendererCacheTouch();
  diffCache.set(cacheKey, hit);
  return hit.diff;
}

export function writeCachedDiff(
  cacheKey: string,
  diff: FileDiff,
  limits?: { maxEntries?: number; maxBytes?: number; maxEntryBytes?: number },
): void {
  const prev = diffCache.get(cacheKey);
  if (prev) {
    diffCacheBytes -= prev.bytes;
    diffCache.delete(cacheKey);
  }
  const maxEntries = limits?.maxEntries ?? MAX_ENTRIES;
  const maxBytes = limits?.maxBytes ?? MAX_BYTES;
  const bytes = estimateFileDiffBytes(diff);
  if (bytes > Math.min(limits?.maxEntryBytes ?? MAX_ENTRY_BYTES, maxBytes))
    return;
  diffCache.set(cacheKey, {
    diff,
    bytes,
    touchedAt: nextRendererCacheTouch(),
  });
  diffCacheBytes += bytes;
  while (diffCache.size > maxEntries || diffCacheBytes > maxBytes) {
    const oldest = diffCache.entries().next().value;
    if (!oldest) break;
    diffCache.delete(oldest[0]);
    diffCacheBytes -= oldest[1].bytes;
  }
  enforceRendererCacheBudget();
}

function clearChangesFileDiffCache(): void {
  diffCache.clear();
  diffCacheBytes = 0;
}

registerRendererCache({
  id: "diffs",
  bytes: () => diffCacheBytes,
  oldestTouchedAt: () => diffCache.values().next().value?.touchedAt ?? null,
  evictOldest: () => {
    const oldest = diffCache.entries().next().value;
    if (!oldest) return false;
    diffCache.delete(oldest[0]);
    diffCacheBytes = Math.max(0, diffCacheBytes - oldest[1].bytes);
    return true;
  },
  clear: clearChangesFileDiffCache,
});

export function clearChangesFileDiffCacheForTest(): void {
  clearChangesFileDiffCache();
}

onHiddenReclaim(clearChangesFileDiffCache);

const emptySubscribe = () => () => {};

export function useChangesPage(
  suppliedPage: AcpChatPage | null,
  storeChatId: string | null,
) {
  const [held, setHeld] = useState(() => suppliedPage);
  const subscribe = useCallback(
    (onChange: () => void) =>
      storeChatId
        ? acpProjectionStoreFor(storeChatId).subscribe(onChange)
        : emptySubscribe(),
    [storeChatId],
  );
  const getSnapshot = useCallback(
    () =>
      storeChatId ? acpProjectionStoreFor(storeChatId).getState().page : null,
    [storeChatId],
  );
  const storePage = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return {
    page: suppliedPage !== null ? held : storePage,
    refresh: () => {
      if (suppliedPage !== null) setHeld(suppliedPage);
    },
  };
}
