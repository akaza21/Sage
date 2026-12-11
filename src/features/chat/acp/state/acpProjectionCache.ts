import type { AcpChatPage } from "../../../../domain/acp";
import {
  enforceRendererCacheBudget,
  nextRendererCacheTouch,
  registerRendererCache,
} from "../../../../shared/state/rendererCacheBudget";
import { onHiddenReclaim } from "../../../../ui/useRetainedElement";
import { compareDecimalRevision } from "./acpProjectionMerge";

export interface CachedAcpProjection {
  page: AcpChatPage;
  retainedBytes: number;
  retentionIncomplete: boolean;
}

interface TimedCachedAcpProjection extends CachedAcpProjection {
  touchedAt: number;
}

export const MAX_CACHED_ACP_PAGES = 10;
const MAX_CACHED_ACP_BYTES = 12 * 1024 * 1024;

const recentPages = new Map<string, TimedCachedAcpProjection>();
let totalCachedBytes = 0;

const keyOf = (p: string, c: string) => `${p}\0${c}`;

function dropKey(key: string): void {
  const existing = recentPages.get(key);
  if (!existing) return;
  recentPages.delete(key);
  totalCachedBytes = Math.max(0, totalCachedBytes - existing.retainedBytes);
}

export function peekCachedAcpPage(
  projectId: string,
  chatId: string,
): CachedAcpProjection | null {
  const key = keyOf(projectId, chatId);
  const existing = recentPages.get(key);
  if (!existing) return null;
  recentPages.delete(key);
  existing.touchedAt = nextRendererCacheTouch();
  recentPages.set(key, existing);
  return existing;
}

export function writeCachedAcpPage(entry: CachedAcpProjection): void {
  const key = keyOf(entry.page.projectId, entry.page.chatId);
  const previous = recentPages.get(key);
  if (
    previous &&
    previous.page.currentSessionId === entry.page.currentSessionId &&
    (compareDecimalRevision(
      entry.page.projectionRevision,
      previous.page.projectionRevision,
    ) ?? -1) < 0
  )
    return;
  dropKey(key);
  if (entry.retainedBytes > MAX_CACHED_ACP_BYTES) return;
  recentPages.set(key, { ...entry, touchedAt: nextRendererCacheTouch() });
  totalCachedBytes += entry.retainedBytes;
  while (
    recentPages.size > MAX_CACHED_ACP_PAGES ||
    (totalCachedBytes > MAX_CACHED_ACP_BYTES && recentPages.size > 1)
  ) {
    const oldest = recentPages.keys().next().value;
    if (oldest === undefined) break;
    dropKey(oldest);
  }
  enforceRendererCacheBudget();
}

export function evictCachedAcpPage(projectId: string, chatId: string): void {
  dropKey(keyOf(projectId, chatId));
}

export function clearCachedAcpPages(): void {
  recentPages.clear();
  totalCachedBytes = 0;
}

registerRendererCache({
  id: "acpPages",
  bytes: () => totalCachedBytes,
  oldestTouchedAt: () => recentPages.values().next().value?.touchedAt ?? null,
  evictOldest: () => {
    const oldest = recentPages.keys().next().value;
    if (oldest === undefined) return false;
    dropKey(oldest);
    return true;
  },
  clear: clearCachedAcpPages,
});

onHiddenReclaim(clearCachedAcpPages);

export function cachedAcpPageCount(): number {
  return recentPages.size;
}
