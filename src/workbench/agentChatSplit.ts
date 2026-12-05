import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type RefObject,
} from "react";
import { useWorkbenchStore } from "../app/store";
import type { ProjectGeneration } from "../domain/acp";
import type { AcpChatPage } from "../domain/acpProjection";
import type { HarnessBrowseOwner } from "../features/preview/harnessBrowse";
import {
  isDelegatedSubthreadId,
  isSideChatId,
} from "../shared/state/sideChatState";

const AGENT_CHAT_SPLIT_DEFAULT = 50;
export const AGENT_CHAT_SPLIT_MIN = 30;
export const AGENT_CHAT_SPLIT_MAX = 70;
export const AGENT_CHAT_SPLIT_MIN_CONTAINER = 860;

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

export const getActiveSplitSnapshot = () => snapshot;
export const subscribeActiveSplitSnapshot = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useActiveSplitSnapshot = () =>
  useSyncExternalStore(
    subscribeActiveSplitSnapshot,
    getActiveSplitSnapshot,
    getActiveSplitSnapshot,
  );

export const loadAgentChatSplitStore = () => import("./agentChatSplitStore");

type SplitStoreState = ReturnType<
  Awaited<
    ReturnType<typeof loadAgentChatSplitStore>
  >["useAgentChatSplitStore"]["getState"]
>;
const withSplitStore = (fn: (s: SplitStoreState) => void) =>
  void loadAgentChatSplitStore().then((m) =>
    fn(m.useAgentChatSplitStore.getState()),
  );

export function useAgentPersistentSplit({
  projectId,
  projectTransitioning,
  draftOpened,
  ephemeralSplitRequested,
  chatIds,
}: {
  projectId: string | null;
  projectTransitioning: boolean;
  draftOpened: boolean;
  ephemeralSplitRequested: boolean;
  chatIds: readonly string[];
}) {
  const { pair, hydratedProjectId } = useActiveSplitSnapshot();
  useEffect(() => {
    if (!projectTransitioning && projectId !== hydratedProjectId)
      withSplitStore((s) => s.hydrateForProject(projectId));
  }, [hydratedProjectId, projectId, projectTransitioning]);
  const activePersistentPair = useMemo(() => {
    if (
      !projectId ||
      draftOpened ||
      ephemeralSplitRequested ||
      pair?.projectId !== projectId
    )
      return null;
    const { primaryChatId: a, secondaryChatId: b } = pair;
    return a !== b &&
      isPersistentChatId(a) &&
      isPersistentChatId(b) &&
      chatIds.includes(a) &&
      chatIds.includes(b)
      ? pair
      : null;
  }, [chatIds, draftOpened, ephemeralSplitRequested, pair, projectId]);
  const swapSplit = useCallback(() => {
    if (projectId) withSplitStore((s) => s.swapSplitPanes(projectId));
  }, [projectId]);
  const closeSplitSlot = useCallback(
    (closingId: string) => {
      if (!projectId) return;
      withSplitStore((s) => {
        const survivor = s.closeSplitSlot(projectId, closingId);
        if (survivor) void useWorkbenchStore.getState().activateTab(survivor);
      });
    },
    [projectId],
  );
  return { activePersistentPair, swapSplit, closeSplitSlot };
}

export function resolveFocusedBrowseOwner(input: {
  projectTransitioning: boolean;
  projectId: string | null;
  focusedId: string | null;
  page: AcpChatPage | null;
  scope: {
    projectId: string;
    chatId: string;
    projectGeneration: string;
  } | null;
  projectGeneration: number;
  nativeTransitionEpoch: number;
}): HarnessBrowseOwner | null {
  const { page: p, scope: s } = input;
  const session = p?.sessions.find((c) => c.id === p.currentSessionId);
  return !input.projectTransitioning &&
    input.projectId &&
    p?.currentSessionId &&
    s &&
    session?.runtimeEpoch &&
    Number.isSafeInteger(input.nativeTransitionEpoch) &&
    input.nativeTransitionEpoch >= 0 &&
    p.projectId === input.projectId &&
    p.chatId === input.focusedId &&
    s.projectId === p.projectId &&
    s.chatId === p.chatId &&
    s.projectGeneration === String(input.projectGeneration)
    ? {
        projectId: p.projectId,
        projectGeneration: s.projectGeneration as ProjectGeneration,
        transitionEpoch: input.nativeTransitionEpoch,
        chatId: p.chatId,
        sessionId: p.currentSessionId,
        runtimeEpoch: session.runtimeEpoch,
      }
    : null;
}

export function useSplitNarrowCheck(
  panesRef: RefObject<HTMLDivElement | null>,
  enabled: boolean,
) {
  const [narrow, setNarrow] = useState(false);
  useLayoutEffect(() => {
    const panes = panesRef.current;
    if (!enabled || !panes) return;
    const update = (w: number) => {
      if (w > 0) setNarrow(!canShowAgentChatSplit(w));
    };
    update(panes.getBoundingClientRect().width);
    if (typeof ResizeObserver === "undefined") return;
    const obs = new ResizeObserver((es) =>
      update(es[0]?.contentRect.width ?? 0),
    );
    obs.observe(panes);
    return () => obs.disconnect();
  }, [enabled, panesRef]);
  return narrow;
}

export function canShowAgentChatSplit(containerWidth: number): boolean {
  return (
    Number.isFinite(containerWidth) &&
    containerWidth >= AGENT_CHAT_SPLIT_MIN_CONTAINER
  );
}

export function resizeAgentChatSplit({
  containerWidth,
  pointerOffset,
}: {
  containerWidth: number;
  pointerOffset: number;
}): number {
  if (!Number.isFinite(containerWidth) || containerWidth <= 0) {
    return AGENT_CHAT_SPLIT_DEFAULT;
  }

  const percentage = Math.round((pointerOffset / containerWidth) * 100);
  return Math.min(
    AGENT_CHAT_SPLIT_MAX,
    Math.max(AGENT_CHAT_SPLIT_MIN, percentage),
  );
}
