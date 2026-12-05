import { useWorkbenchStore } from "../../../app/store";
import { resourceKey } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import { acpDesktop } from "../../../services/acpDesktop";

export interface ResolvedChatFileRef {
  resource: ResourceRef;
  lineNumber: number | null;
}

export type ResolvedInlineRef =
  | { kind: "file"; resource: ResourceRef; lineNumber: number | null }
  | { kind: "folder"; resource: ResourceRef };

export const MAX_CHAT_FILE_REF_CACHE_ENTRIES = 512;

const cache = new Map<string, ResolvedChatFileRef | null>();
const inFlight = new Map<string, Promise<ResolvedChatFileRef | null>>();
let activeResolver = acpDesktop.resolveChatFileReference;

function syncResolver(): void {
  if (acpDesktop.resolveChatFileReference !== activeResolver) {
    activeResolver = acpDesktop.resolveChatFileReference;
    cache.clear();
    inFlight.clear();
  }
}

function cacheKey(projectId: string, rootKey: string, dest: string): string {
  return `${projectId}\0${rootKey}\0${dest}`;
}

function writeCache(key: string, value: ResolvedChatFileRef | null): void {
  if (cache.has(key)) cache.delete(key);
  cache.set(key, value);
  if (cache.size > MAX_CHAT_FILE_REF_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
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
  cache.delete(key);
  cache.set(key, hit);
  return hit;
}

export function resolveChatFileRefCached(
  projectId: string,
  rootKey: string,
  dest: string,
): Promise<ResolvedChatFileRef | null> {
  const cached = peekChatFileRefCache(projectId, rootKey, dest);
  if (cached !== undefined) return Promise.resolve(cached);
  const key = cacheKey(projectId, rootKey, dest);
  const pending = inFlight.get(key);
  if (pending) return pending;
  const request = acpDesktop
    .resolveChatFileReference(projectId, dest)
    .then(
      (result) => {
        writeCache(key, result);
        return result;
      },
      () => null,
    )
    .finally(() => {
      inFlight.delete(key);
    });
  inFlight.set(key, request);
  return request;
}

export function clearChatFileRefCache(): void {
  cache.clear();
  inFlight.clear();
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
