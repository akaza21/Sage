export const RENDERER_CACHE_BUDGET_BYTES = 40 * 1024 * 1024;
const MAX_EVICTION_STEPS = 512;

export interface RendererCacheHandle {
  readonly id: string;
  bytes(): number;
  oldestTouchedAt(): number | null;
  evictOldest(): boolean;
  clear(): void;
}

const caches = new Map<string, RendererCacheHandle>();
let budgetBytes = RENDERER_CACHE_BUDGET_BYTES;
let touchClock = 0;

/** Returns a strictly increasing logical timestamp for cross-cache LRU order. */
export function nextRendererCacheTouch(): number {
  touchClock += 1;
  return touchClock;
}

export function registerRendererCache(handle: RendererCacheHandle): () => void {
  caches.set(handle.id, handle);
  return () => {
    if (caches.get(handle.id) === handle) caches.delete(handle.id);
  };
}

export function totalRendererCacheBytes(): number {
  let total = 0;
  for (const handle of caches.values()) {
    total += Math.max(0, handle.bytes());
  }
  return total;
}

export function rendererCacheBreakdown(): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [id, handle] of caches) {
    out[id] = Math.max(0, handle.bytes());
  }
  return out;
}

/**
 * Enforces the unified 40 MB renderer cache cap by evicting the globally
 * least-recently-touched entry across all registered disposable caches
 * (ACP pages, diffs, editor states, browser snapshots).
 */
export function enforceRendererCacheBudget(): void {
  for (let step = 0; step < MAX_EVICTION_STEPS; step += 1) {
    const before = totalRendererCacheBytes();
    if (before <= budgetBytes) return;
    let victim: RendererCacheHandle | null = null;
    let oldest = Number.POSITIVE_INFINITY;
    for (const handle of caches.values()) {
      if (handle.bytes() <= 0) continue;
      const touchedAt = handle.oldestTouchedAt();
      if (touchedAt !== null && touchedAt < oldest) {
        oldest = touchedAt;
        victim = handle;
      }
    }
    if (!victim || !victim.evictOldest()) return;
    if (totalRendererCacheBytes() >= before) return;
  }
}

export function clearAllRendererCaches(): void {
  for (const handle of caches.values()) {
    handle.clear();
  }
}

export function setRendererCacheBudgetForTest(bytes: number): void {
  budgetBytes = Math.max(0, bytes);
}

export function resetRendererCacheBudgetForTest(): void {
  budgetBytes = RENDERER_CACHE_BUDGET_BYTES;
}

export interface ManagedLruMap<V> {
  get(key: string): V | undefined;
  set(key: string, value: V, bytes: number): void;
  clear(): void;
}

/**
 * Count-bounded LRU map that automatically registers with the unified 40 MB
 * renderer cache budget and updates cross-cache recency on every read/write.
 */
export function createManagedLruMap<V>(
  id: string,
  maxEntries: number,
): ManagedLruMap<V> {
  const entries = new Map<
    string,
    { value: V; bytes: number; touchedAt: number }
  >();
  let total = 0;
  const evictOldest = () => {
    const oldest = entries.entries().next().value;
    if (!oldest) return false;
    entries.delete(oldest[0]);
    total = Math.max(0, total - oldest[1].bytes);
    return true;
  };
  const clear = () => {
    entries.clear();
    total = 0;
  };
  registerRendererCache({
    id,
    bytes: () => total,
    oldestTouchedAt: () => entries.values().next().value?.touchedAt ?? null,
    evictOldest,
    clear,
  });
  return {
    get(key) {
      const hit = entries.get(key);
      if (!hit) return undefined;
      entries.delete(key);
      hit.touchedAt = nextRendererCacheTouch();
      entries.set(key, hit);
      return hit.value;
    },
    set(key, value, bytes) {
      const prev = entries.get(key);
      if (prev) {
        total = Math.max(0, total - prev.bytes);
        entries.delete(key);
      }
      entries.set(key, { value, bytes, touchedAt: nextRendererCacheTouch() });
      total += bytes;
      while (entries.size > maxEntries) evictOldest();
      enforceRendererCacheBudget();
    },
    clear,
  };
}
