import { dispatchLoadDirectory } from "../../../../app/workbenchReads";
import { readChatWorkbenchSnapshot } from "../../state/chatActionSelectors";
import { resourceKey } from "../../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../../domain/resource";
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
  projectId: string;
  projectEpoch: number;
  normalizedDest: string;
  absNeg: boolean;
  indexKeys: string[];
}

interface InFlightEntry {
  promise: Promise<ResolvedChatFileRef | null>;
  projectId: string;
  projectEpoch: number;
  globalEpoch: number;
  normalizedDest: string;
  invalidated: boolean;
}

const cache = new Map<string, CacheEntry>();
const inFlight = new Map<string, InFlightEntry>();
const projectEpochs = new Map<string, number>();
const pendingSweeps = new Set<string>();
const byPath = new Map<string, Set<string>>();
const negAbsByProject = new Map<string, Set<string>>();
let activeResolver = acpDesktop.resolveChatFileReference;
let globalEpoch = 0;
let unsubscribeNotify: (() => void) | null = null;

const projectEpochFor = (projectId: string) =>
  projectEpochs.get(projectId) ?? 0;

function resetAllState(): void {
  globalEpoch += 1;
  cache.clear();
  inFlight.clear();
  projectEpochs.clear();
  pendingSweeps.clear();
  byPath.clear();
  negAbsByProject.clear();
}

function syncResolver(): void {
  if (acpDesktop.resolveChatFileReference !== activeResolver) {
    activeResolver = acpDesktop.resolveChatFileReference;
    resetAllState();
  }
}

const cacheKey = (projectId: string, rootKey: string, dest: string) =>
  `${projectId}\0${rootKey}\0${dest}`;

const normalizeNoticePath = (p: string) =>
  p.replaceAll("\\", "/").replace(/^\/+|\/+$/g, "");

function normalizeDestPath(dest: string): string {
  const hash = dest.indexOf("#");
  const base = (hash >= 0 ? dest.slice(0, hash) : dest)
    .replaceAll("\\", "/")
    .replace(/(?::\d+){1,2}$/, "");
  return base.replace(/^(?:\.\/)+/, "").replace(/\/+$/, "");
}

const isAbsoluteLike = (p: string) =>
  p.startsWith("/") || p.startsWith("~/") || /^[A-Za-z]:\//.test(p);

function destMatchesNoticePath(dest: string, rel: string): boolean {
  if (!rel || dest === rel || dest.startsWith(`${rel}/`)) return true;
  if (!isAbsoluteLike(dest)) return false;
  return dest.endsWith(`/${rel}`) || dest.includes(`/${rel}/`);
}

function indexAdd(map: Map<string, Set<string>>, k: string, v: string): void {
  let set = map.get(k);
  if (!set) map.set(k, (set = new Set()));
  set.add(v);
}

function indexDel(map: Map<string, Set<string>>, k: string, v: string): void {
  const set = map.get(k);
  if (!set) return;
  set.delete(v);
  if (set.size === 0) map.delete(k);
}

function prefixKeys(prefix: string, rel: string): string[] {
  const keys: string[] = [];
  for (let cur = rel; cur;) {
    keys.push(`${prefix}${cur}`);
    const slash = cur.lastIndexOf("/");
    if (slash <= 0) break;
    cur = cur.slice(0, slash);
  }
  return keys;
}

function deleteCacheKey(key: string): void {
  const entry = cache.get(key);
  if (!entry) return;
  cache.delete(key);
  if (entry.absNeg) indexDel(negAbsByProject, entry.projectId, key);
  for (const idx of entry.indexKeys) indexDel(byPath, idx, key);
}

function writeCache(
  key: string,
  projectId: string,
  projectEpoch: number,
  normalizedDest: string,
  value: ResolvedChatFileRef | null,
): void {
  deleteCacheKey(key);
  let absNeg = false;
  let indexKeys: string[] = [];
  if (value === null) {
    if (isAbsoluteLike(normalizedDest)) {
      absNeg = true;
      indexAdd(negAbsByProject, projectId, key);
    } else if (normalizedDest) {
      indexKeys = prefixKeys(`n\0${projectId}\0`, normalizedDest);
    }
  } else {
    const rel = normalizeNoticePath(value.resource.relativePath);
    if (rel) {
      indexKeys = prefixKeys(
        `p\0${projectId}\0${value.resource.rootId}\0`,
        rel,
      );
    }
  }
  for (const idx of indexKeys) indexAdd(byPath, idx, key);
  cache.set(key, {
    value,
    cachedAt: Date.now(),
    projectId,
    projectEpoch,
    normalizedDest,
    absNeg,
    indexKeys,
  });
  if (cache.size > MAX_CHAT_FILE_REF_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) deleteCacheKey(oldest);
  }
}

function invalidateProjectBroad(projectId: string): void {
  projectEpochs.set(projectId, projectEpochFor(projectId) + 1);
  if (pendingSweeps.has(projectId)) return;
  pendingSweeps.add(projectId);
  const sweepGlobal = globalEpoch;
  queueMicrotask(() => {
    pendingSweeps.delete(projectId);
    if (globalEpoch !== sweepGlobal) return;
    const epoch = projectEpochFor(projectId);
    for (const [key, entry] of [...cache]) {
      if (entry.projectId === projectId && entry.projectEpoch !== epoch)
        deleteCacheKey(key);
    }
    for (const [key, entry] of inFlight) {
      if (entry.projectId === projectId && entry.projectEpoch !== epoch) {
        entry.invalidated = true;
        inFlight.delete(key);
      }
    }
  });
}

function invalidateForNotice(notice: WorkspaceNotifyNotice): void {
  const { kind, projectId, rootId, relativePath } = notice;
  if (kind === "resync" || kind === "ignored") {
    invalidateProjectBroad(projectId);
    return;
  }
  if (kind !== "created" && kind !== "deleted") return;
  const rel = normalizeNoticePath(relativePath);
  if (!rel) {
    invalidateProjectBroad(projectId);
    return;
  }
  for (const [key, entry] of inFlight) {
    if (
      entry.projectId === projectId &&
      destMatchesNoticePath(entry.normalizedDest, rel)
    ) {
      entry.invalidated = true;
      inFlight.delete(key);
    }
  }
  const bucket = byPath.get(
    kind === "created"
      ? `n\0${projectId}\0${rel}`
      : `p\0${projectId}\0${rootId}\0${rel}`,
  );
  if (bucket) {
    for (const key of [...bucket]) deleteCacheKey(key);
  }
  if (kind === "created") {
    const absBucket = negAbsByProject.get(projectId);
    if (absBucket) {
      for (const key of [...absBucket]) {
        const entry = cache.get(key);
        if (entry && destMatchesNoticePath(entry.normalizedDest, rel))
          deleteCacheKey(key);
      }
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
  const hit = cache.get(key);
  if (!hit) return undefined;
  if (hit.projectEpoch !== projectEpochFor(projectId)) {
    deleteCacheKey(key);
    return undefined;
  }
  if (
    hit.value === null &&
    Date.now() - hit.cachedAt >= NEGATIVE_CHAT_FILE_REF_TTL_MS
  ) {
    deleteCacheKey(key);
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
  const currentProjectEpoch = projectEpochFor(projectId);
  const pending = inFlight.get(key);
  if (
    pending &&
    !pending.invalidated &&
    pending.projectEpoch === currentProjectEpoch &&
    pending.globalEpoch === globalEpoch
  ) {
    return pending.promise;
  }
  const normalizedDest = normalizeDestPath(dest);
  const entry: InFlightEntry = {
    promise: Promise.resolve(null),
    projectId,
    projectEpoch: currentProjectEpoch,
    globalEpoch,
    normalizedDest,
    invalidated: false,
  };
  const request = acpDesktop
    .resolveChatFileReference(projectId, dest)
    .then(
      (result) => {
        if (
          !entry.invalidated &&
          entry.globalEpoch === globalEpoch &&
          entry.projectEpoch === projectEpochFor(projectId)
        ) {
          writeCache(
            key,
            projectId,
            entry.projectEpoch,
            normalizedDest,
            result,
          );
        }
        return result;
      },
      () => null,
    )
    .finally(() => {
      if (inFlight.get(key) === entry) inFlight.delete(key);
    });
  entry.promise = request;
  inFlight.set(key, entry);
  return request;
}

export function clearChatFileRefCache(): void {
  resetAllState();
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
  const getWb = readChatWorkbenchSnapshot;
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
              await dispatchLoadDirectory(parent);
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
