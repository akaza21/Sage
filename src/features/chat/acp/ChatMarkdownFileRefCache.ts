import { useWorkbenchStore } from "../../../app/store";
import { resourceKey } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import { acpDesktop } from "../../../services/acpDesktop";
import {
  subscribeWorkspaceNotifySearch,
  type WorkspaceNotifyNotice,
} from "../../files/workspaceNotifyCompose";

export interface ResolvedChatFileRef {
  resource: ResourceRef;
  lineNumber: number | null;
}

export type ResolvedInlineRef =
  | { kind: "file"; resource: ResourceRef; lineNumber: number | null }
  | { kind: "folder"; resource: ResourceRef };

export const MAX_CHAT_FILE_REF_CACHE_ENTRIES = 512;
export const NEGATIVE_CHAT_FILE_REF_TTL_MS = 5_000;

interface CacheEntry {
  value: ResolvedChatFileRef | null;
  cachedAt: number;
}

const cache = new Map<string, CacheEntry>();
const inFlight = new Map<string, Promise<ResolvedChatFileRef | null>>();
let activeResolver = acpDesktop.resolveChatFileReference;
let invalidationEpoch = 0;
let unsubscribeNotify: (() => void) | null = null;

function ensureNotifySubscription(): void {
  if (unsubscribeNotify) return;
  unsubscribeNotify = subscribeWorkspaceNotifySearch(
    invalidateChatFileRefCacheForNotice,
  );
}

function syncResolver(): void {
  if (acpDesktop.resolveChatFileReference !== activeResolver) {
    activeResolver = acpDesktop.resolveChatFileReference;
    invalidationEpoch += 1;
    cache.clear();
    inFlight.clear();
  }
}

function cacheKey(projectId: string, rootKey: string, dest: string): string {
  return `${projectId}\0${rootKey}\0${dest}`;
}

function writeCache(key: string, value: ResolvedChatFileRef | null): void {
  if (cache.has(key)) cache.delete(key);
  cache.set(key, { value, cachedAt: Date.now() });
  if (cache.size > MAX_CHAT_FILE_REF_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

export function invalidateChatFileRefCacheForNotice(
  notice: WorkspaceNotifyNotice,
): void {
  if (
    notice.kind !== "created" &&
    notice.kind !== "deleted" &&
    notice.kind !== "resync" &&
    notice.kind !== "ignored"
  ) {
    return;
  }
  const prefix = `${notice.projectId}\0`;
  invalidationEpoch += 1;
  for (const key of inFlight.keys()) {
    if (key.startsWith(prefix)) inFlight.delete(key);
  }
  if (notice.kind === "created") {
    for (const [key, entry] of cache) {
      if (key.startsWith(prefix) && entry.value === null) {
        cache.delete(key);
      }
    }
    return;
  }
  if (notice.kind === "deleted") {
    const descendantPrefix = `${notice.relativePath}/`;
    for (const [key, entry] of cache) {
      if (!key.startsWith(prefix) || entry.value === null) continue;
      const { rootId, relativePath } = entry.value.resource;
      if (
        rootId === notice.rootId &&
        (relativePath === notice.relativePath ||
          relativePath.startsWith(descendantPrefix))
      ) {
        cache.delete(key);
      }
    }
    return;
  }
  for (const key of cache.keys()) {
    if (key.startsWith(prefix)) {
      cache.delete(key);
    }
  }
}

export function peekChatFileRefCache(
  projectId: string,
  rootKey: string,
  dest: string,
): ResolvedChatFileRef | null | undefined {
  syncResolver();
  const key = cacheKey(projectId, rootKey, dest);
  if (!cache.has(key)) return undefined;
  const hit = cache.get(key)!;
  if (
    hit.value === null &&
    Date.now() - hit.cachedAt >= NEGATIVE_CHAT_FILE_REF_TTL_MS
  ) {
    cache.delete(key);
    return undefined;
  }
  cache.delete(key);
  cache.set(key, hit);
  return hit.value;
}

export function resolveChatFileRefCached(
  projectId: string,
  rootKey: string,
  dest: string,
): Promise<ResolvedChatFileRef | null> {
  const cached = peekChatFileRefCache(projectId, rootKey, dest);
  if (cached !== undefined) return Promise.resolve(cached);
  ensureNotifySubscription();
  const key = cacheKey(projectId, rootKey, dest);
  const pending = inFlight.get(key);
  if (pending) return pending;
  const epoch = invalidationEpoch;
  const request = acpDesktop
    .resolveChatFileReference(projectId, dest)
    .then(
      (result) => {
        if (invalidationEpoch === epoch) writeCache(key, result);
        return result;
      },
      () => null,
    )
    .finally(() => {
      if (inFlight.get(key) === request) inFlight.delete(key);
    });
  inFlight.set(key, request);
  return request;
}

export function clearChatFileRefCache(): void {
  invalidationEpoch += 1;
  cache.clear();
  inFlight.clear();
  if (unsubscribeNotify) {
    unsubscribeNotify();
    unsubscribeNotify = null;
  }
}

export async function resolveMarkdownRefs(
  projectId: string,
  fileLinks: ReadonlyArray<{ destination: string }>,
  inlineCandidates: readonly string[],
): Promise<{
  links: (ResolvedChatFileRef | null)[];
  inlineRefs: ReadonlyMap<string, ResolvedInlineRef>;
}> {
  const wb = useWorkbenchStore.getState();
  const rootKey =
    wb.project?.id === projectId
      ? wb.project.roots.map((r) => r.id).join(",")
      : "";
  const resolveFile = (dest: string) =>
    resolveChatFileRefCached(projectId, rootKey, dest);
  const [links, inlineEntries] = await Promise.all([
    Promise.all(
      fileLinks.map((l) =>
        l.destination.startsWith("artifact:")
          ? Promise.resolve(null)
          : resolveFile(l.destination),
      ),
    ),
    Promise.all(
      inlineCandidates.map(async (raw) => {
        try {
          const normalized =
            raw.includes("\\") && !/^[A-Za-z]:\\/.test(raw)
              ? raw.replaceAll("\\", "/")
              : raw;
          const hit = normalized.endsWith("/")
            ? null
            : await resolveFile(normalized);
          if (hit) return [raw, { kind: "file" as const, ...hit }] as const;
          const rel = normalized.replace(/\/+$/, "");
          const currentWb = useWorkbenchStore.getState();
          const root =
            currentWb.project?.id === projectId
              ? currentWb.project.roots[0]
              : null;
          if (
            root &&
            rel &&
            !rel.includes(":") &&
            (raw.endsWith("/") ||
              (rel.includes("/") &&
                !rel.slice(rel.lastIndexOf("/") + 1).includes(".")))
          ) {
            const slash = rel.lastIndexOf("/");
            const parent: ResourceRef = {
              rootId: root.id,
              relativePath: slash >= 0 ? rel.slice(0, slash) : "",
            };
            const key = resourceKey(parent);
            if (currentWb.directoryListings[key]?.phase !== "ready")
              await currentWb.loadDirectory(parent);
            const list = useWorkbenchStore.getState().directoryListings[key];
            if (
              list?.phase === "ready" &&
              list.value.entries.some(
                (e) =>
                  e.kind === "directory" && e.name === rel.slice(slash + 1),
              )
            ) {
              return [
                raw,
                {
                  kind: "folder" as const,
                  resource: { rootId: root.id, relativePath: rel },
                },
              ] as const;
            }
          }
        } catch {
          // Keep plain code when verification fails.
        }
        return [raw, null] as const;
      }),
    ),
  ]);
  return {
    links,
    inlineRefs: new Map(
      inlineEntries.filter(
        (e): e is [string, ResolvedInlineRef] => e[1] !== null,
      ),
    ),
  };
}
