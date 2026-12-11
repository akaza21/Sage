import { useSyncExternalStore } from "react";
import type { RailAttention } from "../../features/chat";

interface ArchiveUndo {
  projectId: string;
  chatId: string;
  title: string;
}
interface RailMeta {
  label: string;
  live: boolean;
}
const MAX_INTERACTION_CHATS = 64;
export const ARCHIVE_UNDO_MS = 8_000;
let undoTimer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();
let state: {
  unread: ReadonlySet<string>;
  attention: ReadonlyMap<string, RailAttention>;
  railMeta: ReadonlyMap<string, RailMeta>;
  undo: ArchiveUndo | null;
} = {
  unread: new Set(),
  attention: new Map(),
  railMeta: new Map(),
  undo: null,
};
const patchState = (patch: Partial<typeof state>) => {
  state = { ...state, ...patch };
  listeners.forEach((l) => l());
};

export function useAgentRailInteractions() {
  return useSyncExternalStore(
    (l) => (listeners.add(l), () => void listeners.delete(l)),
    () => state,
  );
}
export function markAgentRailUnread(chatId: string) {
  const unread = new Set(state.unread);
  if (unread.size >= MAX_INTERACTION_CHATS)
    unread.delete(unread.values().next().value!);
  unread.add(chatId);
  patchState({ unread });
}
export function clearAgentRailUnread(chatId?: string) {
  if (chatId && !state.unread.has(chatId)) return;
  const unread = new Set(state.unread);
  if (chatId) unread.delete(chatId);
  else unread.clear();
  patchState({ unread });
}
export function setAgentRailArchiveUndo(
  undo: ArchiveUndo | null,
  expected?: ArchiveUndo,
) {
  if (expected && state.undo !== expected) return;
  if (undoTimer) clearTimeout(undoTimer);
  undoTimer = undo
    ? setTimeout(() => setAgentRailArchiveUndo(null, undo), ARCHIVE_UNDO_MS)
    : undefined;
  patchState({ undo });
}
function putBounded<V>(
  current: ReadonlyMap<string, V>,
  key: string,
  value: V | undefined,
): Map<string, V> {
  const next = new Map(current);
  next.delete(key);
  if (value !== undefined) {
    if (next.size >= MAX_INTERACTION_CHATS)
      next.delete(next.keys().next().value!);
    next.set(key, value);
  }
  return next;
}

/** What a chat's latest turn waits on the user for, kept while it unmounts. */
export function setAgentRailAttention(
  chatId: string,
  kind?: RailAttention,
  meta?: RailMeta,
) {
  const prev = state.railMeta.get(chatId);
  const metaSame =
    !meta || (prev?.label === meta.label && prev?.live === meta.live);
  if (state.attention.get(chatId) === kind && metaSame) return;
  const attention = putBounded(state.attention, chatId, kind);
  patchState(
    meta
      ? { attention, railMeta: putBounded(state.railMeta, chatId, meta) }
      : { attention },
  );
}
export function resetAgentRailInteractions() {
  if (undoTimer) clearTimeout(undoTimer);
  undoTimer = undefined;
  patchState({
    unread: new Set(),
    attention: new Map(),
    railMeta: new Map(),
    undo: null,
  });
}
export function pruneAgentRailInteractions(chatIds: ReadonlySet<string>) {
  const unread = new Set([...state.unread].filter((id) => chatIds.has(id)));
  const attention = new Map(
    [...state.attention].filter(([id]) => chatIds.has(id)),
  );
  const railMeta = new Map(
    [...state.railMeta].filter(([id]) => chatIds.has(id)),
  );
  if (
    unread.size === state.unread.size &&
    attention.size === state.attention.size &&
    railMeta.size === state.railMeta.size
  )
    return;
  patchState({ unread, attention, railMeta });
}
