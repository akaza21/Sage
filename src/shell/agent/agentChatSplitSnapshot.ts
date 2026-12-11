import {
  isDelegatedSubthreadId,
  isSideChatId,
} from "../../shared/state/sideChatState";

export const AGENT_CHAT_SPLIT_MIN = 30;
export const AGENT_CHAT_SPLIT_MAX = 70;

export interface PersistentChatSplit {
  projectId: string;
  primaryChatId: string;
  secondaryChatId: string;
  splitPercent: number;
}

export function isPersistentChatId(
  id: string | null | undefined,
): id is string {
  return (
    typeof id === "string" &&
    id.length > 0 &&
    id.length <= 512 &&
    !isSideChatId(id) &&
    !isDelegatedSubthreadId(id)
  );
}

type SplitSnapshot = {
  pair: PersistentChatSplit | null;
  hydratedProjectId: string | null;
};

let snapshot: SplitSnapshot = { pair: null, hydratedProjectId: null };
const listeners = new Set<() => void>();

export function publishActiveSplitSnapshot(
  pair: PersistentChatSplit | null,
  hydratedProjectId: string | null,
) {
  if (
    snapshot.pair === pair &&
    snapshot.hydratedProjectId === hydratedProjectId
  )
    return;
  snapshot = { pair, hydratedProjectId };
  listeners.forEach((l) => l());
}

export const isChatInSplitPair = (
  pair: PersistentChatSplit | null,
  projectId: string,
  chatId: string,
) =>
  Boolean(
    pair?.projectId === projectId &&
    (pair.primaryChatId === chatId || pair.secondaryChatId === chatId),
  );

export const getActiveSplitSnapshot = () => snapshot;
export const subscribeActiveSplitSnapshot = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};
