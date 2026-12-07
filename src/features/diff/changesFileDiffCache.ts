import { useCallback, useState, useSyncExternalStore } from "react";
import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { FileDiff } from "../../domain/workbench";

const MAX_ENTRIES = 64;
const MAX_BYTES = 24 * 1024 * 1024;
const MAX_ENTRY_BYTES = 8 * 1024 * 1024;

const diffCache = new Map<string, { diff: FileDiff; bytes: number }>();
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
  const maxEntry = Math.min(limits?.maxEntryBytes ?? MAX_ENTRY_BYTES, maxBytes);
  const bytes = estimateFileDiffBytes(diff);
  if (bytes > maxEntry) return;
  diffCache.set(cacheKey, { diff, bytes });
  diffCacheBytes += bytes;
  while (diffCache.size > maxEntries || diffCacheBytes > maxBytes) {
    const oldest = diffCache.entries().next().value;
    if (!oldest) break;
    diffCache.delete(oldest[0]);
    diffCacheBytes -= oldest[1].bytes;
  }
}

export function clearChangesFileDiffCacheForTest(): void {
  diffCache.clear();
  diffCacheBytes = 0;
}

const noopSubscribe = () => () => {};
const nullSnapshot = () => null;

export function useChangesPage(
  suppliedPage: AcpChatPage | null,
  storeChatId: string | null,
) {
  const [heldSuppliedPage, setHeldSuppliedPage] = useState<AcpChatPage | null>(
    () => suppliedPage,
  );
  const subscribe = useCallback(
    (onChange: () => void) =>
      storeChatId
        ? acpProjectionStoreFor(storeChatId).subscribe(onChange)
        : noopSubscribe(),
    [storeChatId],
  );
  const getSnapshot = useCallback(
    () =>
      storeChatId
        ? acpProjectionStoreFor(storeChatId).getState().page
        : nullSnapshot(),
    [storeChatId],
  );
  const storePage = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  const refresh = () => {
    if (suppliedPage !== null) setHeldSuppliedPage(suppliedPage);
  };
  return {
    page: suppliedPage !== null ? heldSuppliedPage : storePage,
    refresh,
  };
}
