import { dispatchActivateTab } from "../../app/workbenchReads";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type RefObject,
} from "react";
import type { ProjectGeneration } from "../../domain/acp";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { HarnessBrowseOwner } from "../../features/preview";
import {
  getActiveSplitSnapshot,
  isPersistentChatId,
  subscribeActiveSplitSnapshot,
} from "./agentChatSplitSnapshot";
import { observeResizeSettled } from "../../ui/resizeSession";

export const AGENT_CHAT_SPLIT_MIN_CONTAINER = 860;

export { getActiveSplitSnapshot, subscribeActiveSplitSnapshot };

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
        if (survivor) void dispatchActivateTab(survivor);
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
  page: Pick<
    AcpChatPage,
    "projectId" | "chatId" | "currentSessionId" | "sessions"
  > | null;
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
    const measure = (entries?: readonly ResizeObserverEntry[]) => {
      const w =
        entries?.[0]?.contentRect.width ?? panes.getBoundingClientRect().width;
      if (w > 0) setNarrow(!canShowAgentChatSplit(w));
    };
    measure();
    return observeResizeSettled(panes, measure);
  }, [enabled, panesRef]);
  return narrow;
}

export function canShowAgentChatSplit(containerWidth: number): boolean {
  return (
    Number.isFinite(containerWidth) &&
    containerWidth >= AGENT_CHAT_SPLIT_MIN_CONTAINER
  );
}
