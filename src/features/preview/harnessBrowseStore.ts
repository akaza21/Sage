import { useSyncExternalStore } from "react";
import { admitHarnessBrowseUrl } from "../../domain/harnessBrowseUrl";
import {
  type PreviewProjectionOwner,
  samePreviewOwner as sameOwner,
  previewOwnerKey as ownerKey,
} from "../../domain/previewProjection";
import {
  harnessBrowseOwner,
  setCurrentHarnessBrowseOwner,
} from "../../shared/state/harnessBrowseOwner";

export const MAX_HARNESS_BROWSE_URL_BYTES = 2048;
export { admitHarnessBrowseUrl, harnessBrowseOwner };
export type HarnessBrowseOwner = PreviewProjectionOwner;
export type HarnessBrowseSession = {
  owner: HarnessBrowseOwner;
  href: string;
  revision: number;
};
export type BrowseHistoryStack = { hrefs: string[]; index: number };

let visibleChatIds = new Set<string>();
export const browseSessions = new Map<string, HarnessBrowseSession>();
export const browseHistories = new Map<string, BrowseHistoryStack>();
const listeners = new Set<() => void>();

export const emitBrowseSessions = () => {
  for (const listener of listeners) listener();
};

export const browseVisibleChatIds = () => visibleChatIds;

function pruneSessions(keep: (s: HarnessBrowseSession) => boolean) {
  for (const [key, session] of browseSessions) {
    if (!keep(session)) {
      browseSessions.delete(key);
      browseHistories.delete(key);
    }
  }
}

export function setHarnessBrowseOwner(
  nextOwner: HarnessBrowseOwner | null,
  nextVisibleChatIds: readonly string[] = nextOwner ? [nextOwner.chatId] : [],
): void {
  const next = ownerKey(nextOwner) ? nextOwner : null;
  const visible = new Set(nextVisibleChatIds.slice(0, 2));
  if (!next || !visible.has(next.chatId)) visible.clear();
  const curOwner = harnessBrowseOwner();
  if (
    sameOwner(next, curOwner) &&
    visible.size === visibleChatIds.size &&
    [...visible].every((id) => visibleChatIds.has(id))
  )
    return;
  if (next)
    pruneSessions(
      ({ owner: cur }) =>
        cur.projectId === next.projectId &&
        cur.projectGeneration === next.projectGeneration &&
        cur.transitionEpoch === next.transitionEpoch,
    );
  setCurrentHarnessBrowseOwner(next);
  visibleChatIds = visible;
  pruneSessions((s) => visibleChatIds.has(s.owner.chatId));
  emitBrowseSessions();
}

export function browseSessionForOwner(
  browseOwner: HarnessBrowseOwner,
): HarnessBrowseSession | null {
  const key = ownerKey(browseOwner);
  return key ? (browseSessions.get(key) ?? null) : null;
}

export function subscribeBrowseSessions(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function clearBrowseSessions(): void {
  const had =
    browseSessions.size > 0 ||
    browseHistories.size > 0 ||
    harnessBrowseOwner() !== null;
  browseSessions.clear();
  browseHistories.clear();
  setCurrentHarnessBrowseOwner(null);
  visibleChatIds.clear();
  if (had) emitBrowseSessions();
}

export function useHarnessBrowseSession(
  owner: HarnessBrowseOwner | null,
): HarnessBrowseSession | null {
  return useSyncExternalStore(
    subscribeBrowseSessions,
    () => (owner ? browseSessionForOwner(owner) : null),
    () => null,
  );
}

export function useHarnessBrowseOwner(): HarnessBrowseOwner | null {
  return useSyncExternalStore(
    subscribeBrowseSessions,
    harnessBrowseOwner,
    () => null,
  );
}
