import { useEffect, useMemo, useState, useSyncExternalStore } from "react";

import { compareDecimalRevision } from "../../../../app/acp/acpProjectionMerge";
import { applyDeltaToPage } from "./acpProjectionDelta";
import {
  peekAcpProjectionStore,
  peekCachedAcpPage,
  subscribeAcpProjectionRegistry,
} from "../../../../app/acp/acpProjectionRegistry";
import { useWorkbenchStore } from "../../../../app/store";
import type {
  AcpChatPage,
  AcpProjectionChangedEvent,
  AcpProjectionDeltaEvent,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../../../domain/acp";
import { acpDesktop } from "../../../../services/acpDesktop";
import { getGoalChatPage } from "../../../../services/acpGoalDesktop";
import {
  type ChatLiveSnapshot,
  projectChatLiveSnapshot,
} from "./chatLiveSnapshot";
import { coalescedRefresh } from "./coalescedRefresh";

function idleSnapshot(chatId: string): ChatLiveSnapshot {
  return projectChatLiveSnapshot(chatId, null);
}

export function useAcpChatLiveSnapshot(
  chatId: string,
  enabled: boolean,
): ChatLiveSnapshot {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const nativeTransitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const [snapshot, setSnapshot] = useState<ChatLiveSnapshot | null>(null);
  const idle = useMemo(() => idleSnapshot(chatId), [chatId]);
  const active = Boolean(
    enabled && projectId && chatId && !projectTransitioning,
  );
  const sharedStore = useSyncExternalStore(
    subscribeAcpProjectionRegistry,
    () => (active ? peekAcpProjectionStore(chatId) : null),
  );
  const sharedPage = useSyncExternalStore(
    (notify) => (sharedStore ? sharedStore.subscribe(notify) : () => undefined),
    () => {
      if (!sharedStore || !projectId) return null;
      const page = sharedStore.getState().page;
      return page?.projectId === projectId && page.chatId === chatId
        ? page
        : null;
    },
  );
  const sharedSnapshot = useMemo(
    () => (sharedPage ? projectChatLiveSnapshot(chatId, sharedPage) : null),
    [chatId, sharedPage],
  );

  const cachedPage =
    active && projectId && !sharedStore
      ? (peekCachedAcpPage(projectId, chatId)?.page ?? null)
      : null;
  const cachedSnapshot = useMemo(
    () => (cachedPage ? projectChatLiveSnapshot(chatId, cachedPage) : null),
    [cachedPage, chatId],
  );

  useEffect(() => {
    if (!active || !projectId || sharedStore) {
      return;
    }

    let disposed = false;
    let unlisten: (() => void) | null = null;
    let currentPage: AcpChatPage | null =
      peekCachedAcpPage(projectId, chatId)?.page ?? null;
    let lastDelta: { sessionId: string; projectionRevision: string } | null =
      null;

    const refresh = coalescedRefresh(
      () =>
        getGoalChatPage({
          projectId: projectId as SageProjectId,
          projectGeneration: String(nativeTransitionEpoch) as ProjectGeneration,
          chatId: chatId as SageChatId,
          cursor: null,
        })
          .then((page) => {
            if (disposed || page.chatId !== chatId) return;
            currentPage = page;
            setSnapshot(projectChatLiveSnapshot(chatId, page));
          })
          .catch(() => {
            if (!disposed) {
              currentPage = null;
              setSnapshot(null);
            }
          }),
      {
        onThrow: () => {
          if (!disposed) {
            currentPage = null;
            setSnapshot(null);
          }
        },
      },
    );

    const onDelta = (event: AcpProjectionDeltaEvent) => {
      if (
        disposed ||
        event.projectId !== projectId ||
        event.chatId !== chatId ||
        !currentPage
      ) {
        return;
      }
      const cmp = compareDecimalRevision(
        event.projectionRevision,
        currentPage.projectionRevision,
      );
      if (cmp === null || cmp <= 0) return;
      const patched = applyDeltaToPage(currentPage, event);
      if (!patched) return;
      currentPage = patched;
      lastDelta = {
        sessionId: event.sessionId,
        projectionRevision: event.projectionRevision,
      };
      setSnapshot(projectChatLiveSnapshot(chatId, patched));
    };

    const onChange = (event: AcpProjectionChangedEvent) => {
      if (
        disposed ||
        event.projectId !== projectId ||
        event.chatId !== chatId
      ) {
        return;
      }
      if (
        lastDelta &&
        lastDelta.sessionId === event.sessionId &&
        (compareDecimalRevision(
          event.projectionRevision,
          lastDelta.projectionRevision,
        ) ?? -1) <= 0
      ) {
        return;
      }
      refresh.schedule();
    };

    void Promise.allSettled([
      acpDesktop.subscribeProjectionDeltas(onDelta),
      acpDesktop.subscribeProjectionChanges(onChange),
    ])
      .then((listeners) => {
        const disposeListener = () =>
          listeners.forEach((listener) => {
            if (listener.status === "fulfilled") listener.value();
          });
        if (disposed) {
          disposeListener();
          return;
        }
        unlisten = disposeListener;
        refresh.now();
      })
      .catch(() => {
        refresh.now();
      });

    return () => {
      disposed = true;
      refresh.dispose();
      unlisten?.();
    };
  }, [active, chatId, nativeTransitionEpoch, projectId, sharedStore]);

  if (!active) return idle;
  if (sharedSnapshot) return sharedSnapshot;
  if (snapshot?.chatId === chatId) return snapshot;
  return cachedSnapshot ?? idle;
}
