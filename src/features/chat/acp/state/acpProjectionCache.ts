import type { AcpChatPage } from "../../../../domain/acp";
import { compareDecimalRevision } from "./acpProjectionMerge";

export interface CachedAcpProjection {
  page: AcpChatPage;
  retainedBytes: number;
  retentionIncomplete: boolean;
}

export const MAX_CACHED_ACP_PAGES = 10;
const MAX_CACHED_ACP_BYTES = 12 * 1024 * 1024;

const recentPages = new Map<string, CachedAcpProjection>();
let totalCachedBytes = 0;

function cacheKey(projectId: string, chatId: string): string {
  return `${projectId}\0${chatId}`;
}

function evictOldest(): void {
  const oldest = recentPages.entries().next().value;
  if (!oldest) return;
  recentPages.delete(oldest[0]);
  totalCachedBytes = Math.max(0, totalCachedBytes - oldest[1].retainedBytes);
}

export function peekCachedAcpPage(
  projectId: string,
  chatId: string,
): CachedAcpProjection | null {
  const key = cacheKey(projectId, chatId);
  const existing = recentPages.get(key);
  if (!existing) return null;
  recentPages.delete(key);
  recentPages.set(key, existing);
  return existing;
}

export function writeCachedAcpPage(entry: CachedAcpProjection): void {
  const key = cacheKey(entry.page.projectId, entry.page.chatId);
  const previous = recentPages.get(key);
  if (
    previous &&
    previous.page.currentSessionId === entry.page.currentSessionId &&
    (compareDecimalRevision(
      entry.page.projectionRevision,
      previous.page.projectionRevision,
    ) ?? -1) < 0
  ) {
    return;
  }
  if (previous) {
    recentPages.delete(key);
    totalCachedBytes = Math.max(0, totalCachedBytes - previous.retainedBytes);
  }
  if (entry.retainedBytes > MAX_CACHED_ACP_BYTES) return;
  recentPages.set(key, entry);
  totalCachedBytes += entry.retainedBytes;
  while (
    recentPages.size > MAX_CACHED_ACP_PAGES ||
    (totalCachedBytes > MAX_CACHED_ACP_BYTES && recentPages.size > 1)
  ) {
    evictOldest();
  }
}

export function evictCachedAcpPage(projectId: string, chatId: string): void {
  const key = cacheKey(projectId, chatId);
  const existing = recentPages.get(key);
  if (!existing) return;
  recentPages.delete(key);
  totalCachedBytes = Math.max(0, totalCachedBytes - existing.retainedBytes);
}

export function clearCachedAcpPages(): void {
  recentPages.clear();
  totalCachedBytes = 0;
}

export function cachedAcpPageCount(): number {
  return recentPages.size;
}
