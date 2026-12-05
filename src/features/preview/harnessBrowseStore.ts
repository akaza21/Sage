import {
  type PreviewProjectionOwner,
  samePreviewOwner as sameOwner,
  previewOwnerKey as ownerKey,
} from "../../domain/previewProjection";
import { utf8ByteLength } from "../../domain/text";

export const MAX_HARNESS_BROWSE_URL_BYTES = 2048;
export type HarnessBrowseUrl = { href: string };
export type HarnessBrowseOwner = PreviewProjectionOwner;
const URL_IN_TEXT = /https?:\/\/[^\s<>"'`]+/gu;

export function admitHarnessBrowseUrl(raw: string): HarnessBrowseUrl | null {
  if (
    !raw ||
    utf8ByteLength(raw) > MAX_HARNESS_BROWSE_URL_BYTES ||
    // eslint-disable-next-line no-control-regex -- rejects ASCII control characters in browse URLs
    /[\0-\x1f\x7f]/.test(raw)
  )
    return null;
  let p: URL;
  try {
    p = new URL(raw);
  } catch {
    return null;
  }
  if (
    !/^https?:$/.test(p.protocol) ||
    p.username ||
    p.password ||
    !p.port ||
    !(
      p.hostname === "127.0.0.1" ||
      p.hostname === "[::1]" ||
      p.hostname === "::1"
    )
  )
    return null;
  const host = p.hostname === "::1" ? "[::1]" : p.hostname;
  return {
    href: `${p.protocol}//${host}:${p.port}${p.pathname}${p.search}${p.hash}`,
  };
}

export function extractAdmittedBrowseUrl(
  text: string,
): HarnessBrowseUrl | null {
  if (!text || utf8ByteLength(text) > MAX_HARNESS_BROWSE_URL_BYTES) return null;
  for (const m of (text.match(URL_IN_TEXT) ?? []).slice(0, 8)) {
    const admitted = admitHarnessBrowseUrl(m.replace(/[.,);]+$/u, ""));
    if (admitted) return admitted;
  }
  return null;
}
export type HarnessBrowseSession = {
  owner: HarnessBrowseOwner;
  href: string;
  revision: number;
};
export type BrowseHistoryStack = { hrefs: string[]; index: number };

let owner: HarnessBrowseOwner | null = null;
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
  if (
    sameOwner(next, owner) &&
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
  owner = next;
  visibleChatIds = visible;
  pruneSessions((s) => visibleChatIds.has(s.owner.chatId));
  emitBrowseSessions();
}

export const harnessBrowseOwner = () => owner;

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
    browseSessions.size > 0 || browseHistories.size > 0 || owner !== null;
  browseSessions.clear();
  browseHistories.clear();
  owner = null;
  visibleChatIds.clear();
  if (had) emitBrowseSessions();
}
