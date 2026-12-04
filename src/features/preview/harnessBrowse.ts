import {
  samePreviewOwner as sameOwner,
  previewOwnerKey as ownerKey,
} from "../../domain/previewProjection";
import {
  admitHarnessBrowseUrl,
  browseHistories,
  browseSessions,
  browseVisibleChatIds,
  emitBrowseSessions,
  harnessBrowseOwner,
  type HarnessBrowseOwner,
  type HarnessBrowseSession,
} from "./harnessBrowseStore";

export {
  MAX_HARNESS_BROWSE_URL_BYTES,
  admitHarnessBrowseUrl,
  browseSessionForOwner,
  clearBrowseSessions,
  extractAdmittedBrowseUrl,
  harnessBrowseOwner,
  setHarnessBrowseOwner,
  subscribeBrowseSessions,
  type HarnessBrowseOwner,
  type HarnessBrowseSession,
  type HarnessBrowseUrl,
} from "./harnessBrowseStore";

export const MAX_HARNESS_BROWSE_SESSIONS = 2;
export const MAX_HARNESS_BROWSE_HISTORY = 8;

export type HarnessBrowseIntent = { owner: HarnessBrowseOwner; url: string };
export type HarnessBrowseHistory = { canBack: boolean; canForward: boolean };

const EMPTY_HISTORY: HarnessBrowseHistory = {
  canBack: false,
  canForward: false,
};
let nextRevision = 1;

function recordHistory(key: string, href: string) {
  const s = browseHistories.get(key);
  if (!s) return void browseHistories.set(key, { hrefs: [href], index: 0 });
  if (s.hrefs[s.index] === href) return;
  const next = [...s.hrefs.slice(0, s.index + 1), href].slice(
    -MAX_HARNESS_BROWSE_HISTORY,
  );
  s.hrefs = next;
  s.index = next.length - 1;
}

function commitSession(
  key: string,
  sessionOwner: HarnessBrowseOwner,
  href: string,
): HarnessBrowseSession {
  const session = { owner: sessionOwner, href, revision: nextRevision++ };
  browseSessions.set(key, session);
  emitBrowseSessions();
  return session;
}

function moveHistory(browseOwner: HarnessBrowseOwner, delta: -1 | 1) {
  const key = ownerKey(browseOwner);
  if (!key) return null;
  const existing = browseSessions.get(key);
  const stack = browseHistories.get(key);
  const nextIndex = (stack?.index ?? 0) + delta;
  const href = stack?.hrefs[nextIndex];
  const admitted =
    existing && stack && href ? admitHarnessBrowseUrl(href) : null;
  if (!existing || !stack || !admitted) return null;
  stack.index = nextIndex;
  return commitSession(key, existing.owner, admitted.href);
}

export function applyBrowseIntent(
  intent: HarnessBrowseIntent,
): HarnessBrowseSession | null {
  const key = ownerKey(intent.owner);
  if (
    !key ||
    !sameOwner(intent.owner, harnessBrowseOwner()) ||
    !browseVisibleChatIds().has(intent.owner.chatId)
  )
    return null;
  const admitted = admitHarnessBrowseUrl(intent.url);
  if (!admitted) return null;
  const existing = browseSessions.get(key);
  if (existing?.href === admitted.href) {
    recordHistory(key, admitted.href);
    return existing;
  }
  const chatSessions = [...browseSessions.entries()].filter(
    ([, c]) => c.owner.chatId === intent.owner.chatId,
  );
  if (!existing && chatSessions.length >= MAX_HARNESS_BROWSE_SESSIONS) {
    const oldest = chatSessions.reduce((a, b) =>
      b[1].revision < a[1].revision ? b : a,
    )[0];
    browseSessions.delete(oldest);
    browseHistories.delete(oldest);
  }
  recordHistory(key, admitted.href);
  return commitSession(key, intent.owner, admitted.href);
}

export function browseHistoryForOwner(
  browseOwner: HarnessBrowseOwner,
): HarnessBrowseHistory {
  const key = ownerKey(browseOwner);
  const stack = key ? browseHistories.get(key) : undefined;
  return stack
    ? {
        canBack: stack.index > 0,
        canForward: stack.index + 1 < stack.hrefs.length,
      }
    : EMPTY_HISTORY;
}

export const browseBack = (o: HarnessBrowseOwner) => moveHistory(o, -1);
export const browseForward = (o: HarnessBrowseOwner) => moveHistory(o, 1);

export function clearBrowseSession(browseOwner: HarnessBrowseOwner): void {
  const key = ownerKey(browseOwner);
  if (!key) return;
  const h = browseHistories.delete(key);
  if (browseSessions.delete(key) || h) emitBrowseSessions();
}

export function listBrowseSessions(
  filterChatIds: readonly string[] = [],
): HarnessBrowseSession[] {
  const visible = new Set(filterChatIds.slice(0, 2));
  return [...browseSessions.values()]
    .filter((s) => visible.size === 0 || visible.has(s.owner.chatId))
    .sort((a, b) => a.revision - b.revision)
    .slice(0, 4);
}
