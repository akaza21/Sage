import { useStore } from "zustand";
import { agentPaneStores } from "../../../../shared/state/featureAdapters";
import {
  clearCachedAcpPages,
  MAX_CACHED_ACP_PAGES,
  peekCachedAcpPage,
  cachedAcpPageCount,
} from "./acpProjectionCache";
import {
  createAcpProjectionStore,
  useAcpProjectionStore,
  type AcpProjectionStore,
} from "./acpProjectionStore";

export { MAX_CACHED_ACP_PAGES, peekCachedAcpPage, cachedAcpPageCount };
export const MAX_VISIBLE_ACP_PROJECTION_SLOTS = 2;

const slots = new Map<string, AcpProjectionStore>();
const pinnedIds = new Set<string>();
const registryListeners = new Set<() => void>();

function notifyRegistryListeners(): void {
  for (const listener of registryListeners) listener();
}

export function subscribeAcpProjectionRegistry(
  listener: () => void,
): () => void {
  registryListeners.add(listener);
  return () => {
    registryListeners.delete(listener);
  };
}

export function pinnedAcpProjectionIds(): string[] {
  return [...pinnedIds];
}

function isAcpProjectionPinned(chatId: string): boolean {
  return pinnedIds.has(chatId);
}

export function pinAcpProjectionIds(ids: readonly string[]): void {
  pinnedIds.clear();
  for (const id of ids) {
    if (pinnedIds.size >= MAX_VISIBLE_ACP_PROJECTION_SLOTS) break;
    pinnedIds.add(id);
  }
}

function evictUnpinnedSlot(): boolean {
  for (const id of slots.keys()) {
    if (!pinnedIds.has(id)) {
      slots.delete(id);
      return true;
    }
  }
  return false;
}

export function acpProjectionStoreFor(
  chatId?: string | null,
): AcpProjectionStore {
  if (!chatId) return useAcpProjectionStore;
  const existing = slots.get(chatId);
  if (existing) return existing;
  if (slots.size >= MAX_VISIBLE_ACP_PROJECTION_SLOTS) {
    if (!evictUnpinnedSlot()) {
      return useAcpProjectionStore;
    }
  }
  const store = createAcpProjectionStore({ sharedCache: true });
  slots.set(chatId, store);
  notifyRegistryListeners();
  return store;
}

export function peekAcpProjectionStore(
  chatId?: string | null,
): AcpProjectionStore | null {
  if (!chatId) return useAcpProjectionStore;
  const slot = slots.get(chatId);
  if (slot) return slot;
  if (useAcpProjectionStore.getState().scope?.chatId === chatId) {
    return useAcpProjectionStore;
  }
  return null;
}

export function occupiedAcpProjectionSlotCount(): number {
  return slots.size;
}

export function hasActiveAcpTurn(activeChatId: string | null): boolean {
  const activeSlot = activeChatId ? slots.get(activeChatId) : null;
  return [useAcpProjectionStore, ...(activeSlot ? [activeSlot] : [])].some(
    (store) => {
      const page = store.getState().page;
      return (
        page?.turns.some(
          (turn) =>
            turn.sessionId === page.currentSessionId &&
            ![
              "completed",
              "interrupted",
              "cancelled",
              "failed",
              "deliveryUnknown",
            ].includes(turn.state),
        ) ?? false
      );
    },
  );
}

export function releaseAcpProjectionStore(chatId: string): void {
  if (!pinnedIds.has(chatId) && slots.delete(chatId)) {
    notifyRegistryListeners();
  }
}

export function useScopedAcpPage(
  chatId: string | null | undefined,
  projectId: string | null | undefined,
  projectGeneration: number,
) {
  return useStore(acpProjectionStoreFor(chatId), (s) =>
    chatId &&
    projectId &&
    s.scope?.projectId === projectId &&
    s.scope.projectGeneration === String(projectGeneration) &&
    s.scope.chatId === chatId
      ? s.page
      : null,
  );
}

export function clearAcpProjectionRegistry(): void {
  const hadSlots = slots.size > 0;
  slots.clear();
  pinnedIds.clear();
  clearCachedAcpPages();
  if (hadSlots) notifyRegistryListeners();
}

agentPaneStores.acp = {
  hasActiveTurn: (chatId) => hasActiveAcpTurn(chatId ?? null),
  isPinned: (chatId) => Boolean(chatId && isAcpProjectionPinned(chatId)),
  activeScopeChatId: () =>
    useAcpProjectionStore.getState().scope?.chatId ?? null,
  getSnapshot: (chatId) => {
    const s = acpProjectionStoreFor(chatId).getState();
    return { scope: s.scope, page: s.page };
  },
};
