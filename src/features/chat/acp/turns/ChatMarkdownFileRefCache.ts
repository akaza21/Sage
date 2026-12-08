import { dispatchLoadDirectory } from "../../../../app/workbenchReads";
import { readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot } from "../../../../app/workbenchReads";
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

const epochOf = (id: string) => projectEpochs.get(id) ?? 0;
const keyOf = (p: string, r: string, d: string) => `${p}\0${r}\0${d}`;
const normPath = (p: string) =>
  p.replaceAll("\\", "/").replace(/^\/+|\/+$/g, "");
const isAbs = (p: string) =>
  p.startsWith("/") || p.startsWith("~/") || /^[A-Za-z]:\//.test(p);

const normDest = (dest: string) => {
  const hash = dest.indexOf("#");
  return (hash >= 0 ? dest.slice(0, hash) : dest)
    .replaceAll("\\", "/")
    .replace(/(?::\d+){1,2}$/, "")
    .replace(/^(?:\.\/)+/, "")
    .replace(/\/+$/, "");
};

const matchesNotice = (dest: string, rel: string) =>
  !rel ||
  dest === rel ||
  dest.startsWith(`${rel}/`) ||
  (isAbs(dest) && (dest.endsWith(`/${rel}`) || dest.includes(`/${rel}/`)));

const idxAdd = (m: Map<string, Set<string>>, k: string, v: string) => {
  let s = m.get(k);
  if (!s) m.set(k, (s = new Set()));
  s.add(v);
};

const idxDel = (m: Map<string, Set<string>>, k: string, v: string) => {
  const s = m.get(k);
  if (!s) return;
  s.delete(v);
  if (!s.size) m.delete(k);
};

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

function delCache(key: string): void {
  const e = cache.get(key);
  if (!e) return;
  cache.delete(key);
  if (e.absNeg) idxDel(negAbsByProject, e.projectId, key);
  for (const idx of e.indexKeys) idxDel(byPath, idx, key);
}

function writeCache(
  key: string,
  projectId: string,
  projectEpoch: number,
  normalizedDest: string,
  value: ResolvedChatFileRef | null,
): void {
  delCache(key);
  let absNeg = false;
  let indexKeys: string[] = [];
  if (value === null) {
    if (isAbs(normalizedDest)) {
      absNeg = true;
      idxAdd(negAbsByProject, projectId, key);
    } else if (normalizedDest) {
      indexKeys = prefixKeys(`n\0${projectId}\0`, normalizedDest);
    }
  } else {
    const rel = normPath(value.resource.relativePath);
    if (rel)
      indexKeys = prefixKeys(
        `p\0${projectId}\0${value.resource.rootId}\0`,
        rel,
      );
  }
  for (const idx of indexKeys) idxAdd(byPath, idx, key);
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
    if (oldest !== undefined) delCache(oldest);
  }
}

function invalidateBroad(projectId: string): void {
  projectEpochs.set(projectId, epochOf(projectId) + 1);
  if (pendingSweeps.has(projectId)) return;
  pendingSweeps.add(projectId);
  const sweepGlobal = globalEpoch;
  queueMicrotask(() => {
    pendingSweeps.delete(projectId);
    if (globalEpoch !== sweepGlobal) return;
    const ep = epochOf(projectId);
    for (const [k, e] of [...cache])
      if (e.projectId === projectId && e.projectEpoch !== ep) delCache(k);
    for (const [k, e] of inFlight)
      if (e.projectId === projectId && e.projectEpoch !== ep) {
        e.invalidated = true;
        inFlight.delete(k);
      }
  });
}

function invalidateForNotice({
  kind,
  projectId,
  rootId,
  relativePath,
}: WorkspaceNotifyNotice): void {
  if (kind === "resync" || kind === "ignored")
    return invalidateBroad(projectId);
  if (kind !== "created" && kind !== "deleted") return;
  const rel = normPath(relativePath);
  if (!rel) return invalidateBroad(projectId);
  for (const [k, e] of inFlight) {
    if (e.projectId === projectId && matchesNotice(e.normalizedDest, rel)) {
      e.invalidated = true;
      inFlight.delete(k);
    }
  }
  const bucket = byPath.get(
    kind === "created"
      ? `n\0${projectId}\0${rel}`
      : `p\0${projectId}\0${rootId}\0${rel}`,
  );
  if (bucket) for (const k of [...bucket]) delCache(k);
  if (kind === "created") {
    const abs = negAbsByProject.get(projectId);
    if (abs) {
      for (const k of [...abs]) {
        const e = cache.get(k);
        if (e && matchesNotice(e.normalizedDest, rel)) delCache(k);
      }
    }
  }
}

function resetAll(): void {
  globalEpoch += 1;
  cache.clear();
  inFlight.clear();
  projectEpochs.clear();
  pendingSweeps.clear();
  byPath.clear();
  negAbsByProject.clear();
}

export function peekChatFileRefCache(
  projectId: string,
  rootKey: string,
  dest: string,
): ResolvedChatFileRef | null | undefined {
  if (acpDesktop.resolveChatFileReference !== activeResolver) {
    activeResolver = acpDesktop.resolveChatFileReference;
    resetAll();
  }
  const key = keyOf(projectId, rootKey, dest);
  const hit = cache.get(key);
  if (!hit) return undefined;
  if (
    hit.projectEpoch !== epochOf(projectId) ||
    (hit.value === null &&
      Date.now() - hit.cachedAt >= NEGATIVE_CHAT_FILE_REF_TTL_MS)
  ) {
    delCache(key);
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
  const key = keyOf(projectId, rootKey, dest);
  const ep = epochOf(projectId);
  const pending = inFlight.get(key);
  if (
    pending &&
    !pending.invalidated &&
    pending.projectEpoch === ep &&
    pending.globalEpoch === globalEpoch
  )
    return pending.promise;
  const normalizedDest = normDest(dest);
  const entry: InFlightEntry = {
    promise: Promise.resolve(null),
    projectId,
    projectEpoch: ep,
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
          entry.projectEpoch === epochOf(projectId)
        )
          writeCache(key, projectId, ep, normalizedDest, result);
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
  resetAll();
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
  const resolveFile = (d: string) =>
    resolveChatFileRefCached(projectId, rootKey, d);
  const [links, inlineEntries] = await Promise.all([
    Promise.all(
      fileLinks.map(({ destination }) =>
        destination.startsWith("artifact:") ? null : resolveFile(destination),
      ),
    ),
    Promise.all(
      inlineCandidates.map(async (raw) => {
        try {
          const norm =
            raw.includes("\\") && !/^[A-Za-z]:\\/.test(raw)
              ? raw.replaceAll("\\", "/")
              : raw;
          const hit = norm.endsWith("/") ? null : await resolveFile(norm);
          if (hit) return [raw, { kind: "file" as const, ...hit }] as const;
          const rel = norm.replace(/\/+$/, "");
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
            const k = resourceKey(parent);
            if (cur.directoryListings[k]?.phase !== "ready")
              await dispatchLoadDirectory(parent);
            const list = getWb().directoryListings[k];
            if (
              list?.phase === "ready" &&
              list.value.entries.some(
                (e) => e.kind === "directory" && e.name === leaf,
              )
            )
              return [
                raw,
                {
                  kind: "folder" as const,
                  resource: { rootId: root.id, relativePath: rel },
                },
              ] as const;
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
