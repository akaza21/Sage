import { useContext, useEffect, useLayoutEffect } from "react";
import { useStore } from "zustand";

import {
  acpProjectionStoreFor,
  peekCachedAcpPage,
  releaseAcpProjectionStore,
} from "../../../../app/acp/acpProjectionRegistry";
import { useWorkbenchStore } from "../../../../app/store";
import type {
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../../../domain/acp";
import { errorMessage } from "../../../../domain/errors";
import { acpDesktop } from "../../../../services/acpDesktop";
import {
  getGoalChatPage,
  subscribeGoalChanges,
} from "../../../../services/acpGoalDesktop";

import { AcpProjectionOwnerContext } from "../acpChatPresentationTypes";
import { applyDeltaToPage } from "./acpProjectionDelta";
import { coalescedRefresh } from "./coalescedRefresh";
import { harnessSignInFailures } from "../../../../services/acpHarnessDesktop";

// The native side admits four page reads per Chat at once: these two, the live
// snapshot's read and the history's earlier page.
// Status and file-snapshot reads share that limit.
const PAGE_LOADS_IN_FLIGHT = 2;

export function useAcpRetentionIncomplete(boundChatId?: string | null) {
  return useStore(
    acpProjectionStoreFor(boundChatId),
    (state) => state.retentionIncomplete,
  );
}

export function useAcpChatLoadFailure(boundChatId?: string | null) {
  const store = acpProjectionStoreFor(boundChatId);
  const error = useStore(store, (state) => state.error);
  const retry = useStore(store, (state) => state.requestReload);
  return { error, retry };
}

export function useAcpChatProjection(
  enabled = true,
  boundChatId?: string | null,
  mode: "read" | "subscribe" = "read",
) {
  const owners = useContext(AcpProjectionOwnerContext);
  const externallyOwned =
    mode === "subscribe" ||
    (!!boundChatId && owners?.has(boundChatId) === true);
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const projectGeneration = useWorkbenchStore(
    (state) => state.projectGeneration,
  );
  const nativeTransitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const activeTabKind = useWorkbenchStore(
    (state) =>
      state.tabs.find((tab) => tab.id === state.activeTabId)?.kind ?? null,
  );
  const resolvedChatId =
    boundChatId ?? (activeTabKind === "chat" ? activeTabId : null);
  const store = acpProjectionStoreFor(boundChatId);
  const page = useStore(store, (state) => state.page);
  const projectionScope = useStore(store, (state) => state.scope);
  const loadNonce = useStore(store, (state) => state.loadNonce);
  useEffect(() => {
    if (!boundChatId || externallyOwned) return;
    return () => releaseAcpProjectionStore(boundChatId);
  }, [boundChatId, externallyOwned]);

  useLayoutEffect(() => {
    if (externallyOwned) return;
    if (!enabled || !projectId || !resolvedChatId || projectTransitioning) {
      return;
    }
    store.getState().activateScope({
      projectId: projectId as SageProjectId,
      projectGeneration: String(projectGeneration) as ProjectGeneration,
      chatId: resolvedChatId as SageChatId,
    });
  }, [
    enabled,
    externallyOwned,
    projectGeneration,
    projectId,
    projectTransitioning,
    resolvedChatId,
    store,
  ]);

  useEffect(() => {
    const s = store.getState();
    if (externallyOwned) return;
    if (!enabled || !projectId || !resolvedChatId || projectTransitioning) {
      s.clear(true);
      return;
    }

    const scope = {
      projectId: projectId as SageProjectId,
      projectGeneration: String(projectGeneration) as ProjectGeneration,
      chatId: resolvedChatId as SageChatId,
    };
    s.activateScope(scope);
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let retry = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    const schedule = (ms: number) => {
      if (!retryTimer && !disposed)
        retryTimer = setTimeout(
          () => ((retryTimer = undefined), !disposed && refresh.now()),
          ms,
        );
    };

    const refresh = coalescedRefresh(
      () => {
        const intent = s.beginPageLoad(null);
        return getGoalChatPage({
          projectId: scope.projectId,
          projectGeneration: String(nativeTransitionEpoch) as ProjectGeneration,
          chatId: scope.chatId,
          cursor: null,
        })
          .then((projection) => {
            if (disposed) return;
            retry = 0;
            retryTimer = void clearTimeout(retryTimer);
            if (s.completePageLoad(intent, projection) === "accepted") {
              harnessSignInFailures.page(projection);
            }
          })
          .catch((error: unknown) => {
            if (disposed) return;
            s.failPageLoad(intent, errorMessage(error));
            if (retry < 3) schedule(400 << retry++);
          });
      },
      {
        onThrow: (error) => {
          if (!disposed) s.failRefresh(errorMessage(error));
        },
        maxInFlight: PAGE_LOADS_IN_FLIGHT,
      },
    );

    const scheduleRefresh = (disposition: string) => {
      if (disposed || disposition === "ignoredStale") return;
      refresh.schedule(() => {
        s.takeProjectionChange();
        s.takeSessionConfigChange();
      });
    };
    // Install wake and delta channels before the authoritative bootstrap snapshot.
    void Promise.allSettled([
      acpDesktop.subscribeProjectionDeltas((event) => {
        if (!disposed) s.applyProjectionDelta(event, applyDeltaToPage);
      }),
      acpDesktop.subscribeProjectionChanges((event) =>
        scheduleRefresh(s.enqueueProjectionChange(event)),
      ),
      acpDesktop.subscribeSessionConfigChanges((event) =>
        scheduleRefresh(s.enqueueSessionConfigChange(scope, event)),
      ),
      subscribeGoalChanges((event) => {
        const page = store.getState().page;
        if (
          event.sageProjectId === scope.projectId &&
          event.sageChatId === scope.chatId &&
          (!page ||
            (page.currentSessionId === event.sageAgentSessionId &&
              page.sessions.find(
                (session) => session.id === event.sageAgentSessionId,
              )?.runtimeEpoch === event.runtimeEpoch))
        )
          scheduleRefresh("goalChanged");
      }),
    ])
      .then((listeners) => {
        const disposeListener = () =>
          listeners.forEach((listener) => {
            if (listener.status === "fulfilled") listener.value();
          });
        if (disposed) {
          disposeListener();
        } else {
          unlisten = disposeListener;
          refresh.now();
        }
      })
      .catch(() => {
        // Bootstrap remains authoritative when the disposable event listener
        // is unavailable. A later scope activation retries once.
        refresh.now();
      });

    return () => {
      disposed = true;
      clearTimeout(retryTimer);
      refresh.dispose();
      unlisten?.();
    };
  }, [
    resolvedChatId,
    enabled,
    externallyOwned,
    loadNonce,
    nativeTransitionEpoch,
    projectGeneration,
    projectId,
    projectTransitioning,
    store,
  ]);

  if (!enabled || projectTransitioning || !projectId || !resolvedChatId) {
    return null;
  }
  if (mode === "subscribe") {
    return projectionScope?.projectId === projectId &&
      projectionScope.projectGeneration === String(projectGeneration) &&
      projectionScope.chatId === resolvedChatId
      ? page
      : null;
  }
  if (
    projectionScope?.projectId === projectId &&
    projectionScope.chatId === resolvedChatId
  ) {
    return page;
  }
  return peekCachedAcpPage(projectId, resolvedChatId)?.page ?? null;
}
