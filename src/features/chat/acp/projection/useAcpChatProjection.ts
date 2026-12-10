import { useContext, useEffect, useLayoutEffect, useMemo } from "react";
import { useStore } from "zustand";
import { useShallowRead } from "../state/acpPageSelectors";

import {
  acpProjectionStoreFor,
  peekCachedAcpPage,
  releaseAcpProjectionStore,
} from "../state/acpProjectionRegistry";
import { useActiveTabKind } from "../../state/selectors";
import type {
  AcpChatPage,
  AcpProjectionDeltaEvent,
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
import {
  PROJECTION_CHANGE_DEBOUNCE_MS,
  PROJECTION_CHANGE_MAX_WAIT_MS,
  coalescedRefresh,
  type ScheduleRefreshOptions,
} from "./coalescedRefresh";
import { harnessSignInFailures } from "../../../../services/acpHarnessDesktop";
import {
  useProjectGeneration,
  readNativeTransitionEpoch,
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
  const projectTransitioning = useProjectTransitioning();
  const activeTabId = useActiveTabId();
  const activeTabKind = useActiveTabKind();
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

  const scope = useMemo(
    () =>
      !externallyOwned &&
      enabled &&
      projectId &&
      resolvedChatId &&
      !projectTransitioning
        ? {
            projectId: projectId as SageProjectId,
            projectGeneration: String(projectGeneration) as ProjectGeneration,
            chatId: resolvedChatId as SageChatId,
          }
        : null,
    [
      enabled,
      externallyOwned,
      projectGeneration,
      projectId,
      projectTransitioning,
      resolvedChatId,
    ],
  );

  useLayoutEffect(() => {
    if (scope) store.getState().activateScope(scope);
  }, [scope, store]);

  useEffect(() => {
    if (externallyOwned) return;
    const s = store.getState();
    if (!scope) return s.clear(true);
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
          projectGeneration: String(
            readNativeTransitionEpoch(),
          ) as ProjectGeneration,
          chatId: scope.chatId,
          cursor: null,
        })
          .then((projection) => {
            if (disposed) return;
            retry = 0;
            retryTimer = void clearTimeout(retryTimer);
            if (s.completePageLoad(intent, projection) === "accepted")
              harnessSignInFailures.page(projection);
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

    const scheduleRefresh = (
      disposition: string,
      options?: ScheduleRefreshOptions,
    ) => {
      if (disposed || disposition === "ignoredStale") return;
      refresh.schedule(() => {
        s.takeProjectionChange();
        s.takeSessionConfigChange();
      }, options);
    };
    const MAX_QUEUED_DELTAS = 64;
    let deltaQueue: AcpProjectionDeltaEvent[] = [];
    let deltaFrame = 0;
    const flushDeltas = () => {
      if (deltaFrame) {
        cancelAnimationFrame(deltaFrame);
        deltaFrame = 0;
      }
      if (disposed || !deltaQueue.length) return;
      const batch = deltaQueue;
      deltaQueue = [];
      if (s.applyProjectionDelta(batch, applyDeltaToPage) === "requiresRefresh")
        scheduleRefresh("requiresRefresh");
    };
    // Install wake and delta channels before the authoritative bootstrap snapshot.
    void Promise.allSettled([
      acpDesktop.subscribeProjectionDeltas((event) => {
        if (
          disposed ||
          event.projectId !== scope.projectId ||
          event.chatId !== scope.chatId
        )
          return;
        deltaQueue.push(event);
        if (
          deltaQueue.length >= MAX_QUEUED_DELTAS ||
          globalThis.document?.visibilityState === "hidden" ||
          typeof requestAnimationFrame !== "function"
        )
          flushDeltas();
        else deltaFrame ||= requestAnimationFrame(flushDeltas);
      }),
      acpDesktop.subscribeProjectionChanges((event) => {
        if (deltaQueue.length) flushDeltas();
        const disposition = s.enqueueProjectionChange(event);
        scheduleRefresh(
          disposition,
          disposition === "queued" || disposition === "coalesced"
            ? {
                delayMs: PROJECTION_CHANGE_DEBOUNCE_MS,
                trailing: true,
                maxWaitMs: PROJECTION_CHANGE_MAX_WAIT_MS,
              }
            : undefined,
        );
      }),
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
    ]).then((listeners) => {
      const disposeListener = () =>
        listeners.forEach((l) => l.status === "fulfilled" && l.value());
      if (disposed) disposeListener();
      else {
        unlisten = disposeListener;
        refresh.now();
      }
    });

    return () => {
      disposed = true;
      if (deltaFrame) cancelAnimationFrame(deltaFrame);
      deltaQueue = [];
      clearTimeout(retryTimer);
      refresh.dispose();
      unlisten?.();
    };
  }, [externallyOwned, loadNonce, scope, store]);

  const live =
    projectionScope?.projectId === projectId &&
    projectionScope.chatId === resolvedChatId &&
    (mode === "read" ||
      projectionScope.projectGeneration === String(projectGeneration));
  const cachedPage =
    mode === "read" && !live && projectId && resolvedChatId
      ? (peekCachedAcpPage(projectId, resolvedChatId)?.page ?? null)
      : null;
  // Stabilize derived reads across re-renders when reading from cache.
  const cached = useShallowRead(select)(cachedPage);

  if (!enabled || projectTransitioning || !projectId || !resolvedChatId) {
    return null;
  }
  if (live) return selected;
  return mode === "subscribe" ? null : cached;
}
