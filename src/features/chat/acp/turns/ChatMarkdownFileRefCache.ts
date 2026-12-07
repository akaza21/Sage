import { useWorkbenchStore } from "../../../../app/store";
import { resourceKey } from "../../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../../domain/workbench";
import { acpDesktop } from "../../../../services/acpDesktop";
import { subscribeWorkspaceNotifySearch } from "../../../../shared/state/workspaceNotifyBus";
import type { WorkspaceNotifyNotice } from "../../../../domain/workspaceNotify";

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
  cache.delete(key);
  cache.set(key, { value, cachedAt: Date.now() });
  if (cache.size > MAX_CHAT_FILE_REF_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

function invalidateForNotice(notice: WorkspaceNotifyNotice): void {
  const { kind, projectId, rootId, relativePath } = notice;
  if (
    kind !== "created" &&
    kind !== "deleted" &&
    kind !== "resync" &&
    kind !== "ignored"
  )
    return;
  const prefix = `${projectId}\0`;
  invalidationEpoch += 1;
  for (const key of inFlight.keys()) {
    if (key.startsWith(prefix)) inFlight.delete(key);
  }
  const dir = `${relativePath}/`;
  for (const [key, { value }] of cache) {
    if (!key.startsWith(prefix)) continue;
    const drop =
      kind === "created"
        ? value === null
        : kind === "deleted"
          ? value !== null &&
            value.resource.rootId === rootId &&
            (value.resource.relativePath === relativePath ||
              value.resource.relativePath.startsWith(dir))
          : true;
    if (drop) cache.delete(key);
  }
}

export function peekChatFileRefCache(
  projectId: string,
  rootKey: string,
  dest: string,
): ResolvedChatFileRef | null | undefined {
  syncResolver();
  const key = cacheKey(projectId, rootKey, dest);
  const hit = cache.get(key);
  if (!hit) return undefined;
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
  unsubscribeNotify ??= subscribeWorkspaceNotifySearch(invalidateForNotice);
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
  unsubscribeNotify?.();
  unsubscribeNotify = null;
}

export async function resolveMarkdownRefs(
  projectId: string,
  fileLinks: ReadonlyArray<{ destination: string }>,
  inlineCandidates: readonly string[],
): Promise<{
  links: (ResolvedChatFileRef | null)[];
  inlineRefs: ReadonlyMap<string, ResolvedInlineRef>;
}> {
  const getWb = useWorkbenchStore.getState;
  const wb = getWb();
  const rootKey =
    wb.project?.id === projectId
      ? wb.project.roots.map((r) => r.id).join(",")
      : "";
  const resolveFile = (dest: string) =>
    resolveChatFileRefCached(projectId, rootKey, dest);
  const [links, inlineEntries] = await Promise.all([
    Promise.all(
      fileLinks.map(({ destination }) =>
        destination.startsWith("artifact:") ? null : resolveFile(destination),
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
          const cur = getWb();
          const root =
            cur.project?.id === projectId ? cur.project.roots[0] : null;
          const slash = rel.lastIndexOf("/");
          const leaf = rel.slice(slash + 1);
          if (
            root &&
            rel &&
            !rel.includes(":") &&
            (raw.endsWith("/") || (slash >= 0 && !leaf.includes(".")))
          ) {
            const parent: ResourceRef = {
              rootId: root.id,
              relativePath: slash >= 0 ? rel.slice(0, slash) : "",
            };
            const key = resourceKey(parent);
            if (cur.directoryListings[key]?.phase !== "ready")
              await cur.loadDirectory(parent);
            const list = getWb().directoryListings[key];
            if (
              list?.phase === "ready" &&
              list.value.entries.some(
                (e) => e.kind === "directory" && e.name === leaf,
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
