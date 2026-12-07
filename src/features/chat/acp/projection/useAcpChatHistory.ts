import { useCallback } from "react";
import { useStore } from "zustand";

import { acpProjectionStoreFor } from "../../../../app/acp/acpProjectionRegistry";
import { useChatWorkbench } from "../../state/selectors";
import { errorMessage } from "../../../../domain/errors";
import { getGoalChatPage } from "../../../../services/acpGoalDesktop";
import { currentContext } from "./useAcpChatActions";

export function useAcpChatHistory(boundChatId?: string | null) {
  const store = acpProjectionStoreFor(boundChatId);
  // Only whether an earlier page exists; streamed deltas never move it.
  const hasCursor = useStore(store, (state) => !!state.page?.nextCursor);
  const scope = useStore(store, (state) => state.scope);
  const activeLoad = useStore(store, (state) => state.activeLoad);
  const historyLoad = useStore(store, (state) => state.historyLoad);
  const historyError = useStore(store, (state) => state.historyError);
  const onReloadHistory = useStore(store, (state) => state.requestReload);
  const resolvedChatId = useChatWorkbench(
    (state) =>
      boundChatId ??
      (state.tabs.find((tab) => tab.id === state.activeTabId)?.kind === "chat"
        ? state.activeTabId
        : null),
  );
  const firstPageError = useStore(store, (state) =>
    state.page ? null : state.error,
  );
  // A chat is resolved in a settled project, so its first page is on the
  // way even before the projection's effect has begun loading it.
  const projectReady = useChatWorkbench(
    (state) => !!state.project && !state.projectTransitioning,
  );

  const loadEarlier = useCallback(() => {
    const projection = acpProjectionStoreFor(boundChatId).getState();
    const context = currentContext(boundChatId);
    const cursor = context?.page.nextCursor;
    if (!context || !cursor || projection.historyLoad) return;
    const intent = projection.beginPageLoad(cursor);
    void getGoalChatPage({
      projectId: intent.projectId,
      projectGeneration: context.commandProjectGeneration,
      chatId: intent.chatId,
      cursor,
    })
      .then((historyPage) => {
        acpProjectionStoreFor(boundChatId)
          .getState()
          .completePageLoad(intent, historyPage);
      })
      .catch((loadError: unknown) => {
        acpProjectionStoreFor(boundChatId)
          .getState()
          .failPageLoad(intent, errorMessage(loadError));
      });
  }, [boundChatId]);

  return {
    historyLoading: activeLoad !== null || historyLoad !== null,
    pageExpected: !!resolvedChatId && projectReady,
    hasEarlier: Boolean(hasCursor && scope),
    loadingEarlier: historyLoad !== null,
    historyError,
    firstPageError,
    onLoadEarlier: loadEarlier,
    onReloadHistory,
    historyScope: JSON.stringify([
      scope?.projectId,
      resolvedChatId,
      scope?.projectGeneration,
    ]),
  };
}
