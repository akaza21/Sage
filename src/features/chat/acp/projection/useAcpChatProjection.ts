import { useContext, useEffect, useLayoutEffect, useMemo } from "react";
import { useStore } from "zustand";
import { useShallowRead } from "../../../../app/acp/acpPageSelectors";

import {
  acpProjectionStoreFor,
  peekCachedAcpPage,
  releaseAcpProjectionStore,
} from "../../../../app/acp/acpProjectionRegistry";
import { useChatWorkbench } from "../../state/selectors";
import type {
  AcpChatPage,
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
import {
  useProjectGeneration,
  useNativeTransitionEpoch,
  useProjectTransitioning,
  useActiveTabId,
  useOpenProjectId,
} from "../../../../app/workbenchReads";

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

type PageRead<T> = (page: AcpChatPage | null) => T;
const wholePage: PageRead<AcpChatPage | null> = (page) => page;

/**
 * Owns one Chat's projection load and delta subscription and returns a read
 * of its scoped page. `select` narrows the read (PF-16): the result is
 * compared field by field, so a caller that does not render turns passes a
 * selector that drops them and a streamed token does not re-render it. Without
 * `select` the whole page is returned for transcript readers.
 */
export function useAcpChatProjection(
  enabled?: boolean,
  boundChatId?: string | null,
  mode?: "read" | "subscribe",
): AcpChatPage | null;
export function useAcpChatProjection<T>(
  enabled: boolean,
  boundChatId: string | null | undefined,
  mode: "read" | "subscribe",
  select: PageRead<T>,
): T | null;
export function useAcpChatProjection<T>(
  enabled = true,
  boundChatId?: string | null,
  mode: "read" | "subscribe" = "read",
  select: PageRead<T> = wholePage as PageRead<T>,
): T | null {
  const owners = useContext(AcpProjectionOwnerContext);
  const externallyOwned =
    mode === "subscribe" ||
    (!!boundChatId && owners?.has(boundChatId) === true);
  const projectId = useOpenProjectId();
  const projectGeneration = useProjectGeneration();
  const nativeTransitionEpoch = useNativeTransitionEpoch();
  const projectTransitioning = useProjectTransitioning();
  const activeTabId = useActiveTabId();
  const activeTabKind = useChatWorkbench(
    (state) =>
      state.tabs.find((tab) => tab.id === state.activeTabId)?.kind ?? null,
  );
  const resolvedChatId =
    boundChatId ?? (activeTabKind === "chat" ? activeTabId : null);
  const store = acpProjectionStoreFor(boundChatId);
  const selected = useStore(
    store,
    useShallowRead((state) => select(state.page)),
  );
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

  const live =
    projectionScope?.projectId === projectId &&
    projectionScope.chatId === resolvedChatId &&
    (mode === "read" ||
      projectionScope.projectGeneration === String(projectGeneration));
  const cachedPage =
    mode === "read" && !live && projectId && resolvedChatId
      ? (peekCachedAcpPage(projectId, resolvedChatId)?.page ?? null)
      : null;
  // Keyed on the cached page's identity, so a re-render keeps the read stable.
  // eslint-disable-next-line react-hooks/exhaustive-deps -- select is a read
  const cached = useMemo(() => select(cachedPage), [cachedPage]);

  if (!enabled || projectTransitioning || !projectId || !resolvedChatId) {
    return null;
  }
  if (live) return selected;
  return mode === "subscribe" ? null : cached;
}
