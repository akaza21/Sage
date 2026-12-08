import {
  readActiveTabId,
  readOpenProjectId,
  readWorkbenchError,
  setWorkbenchError,
} from "../app/workbenchReads";
import { useEffect } from "react";
import { openNotifiedChat } from "../features/chat";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { nativeNotificationPort } from "../ports/nativeNotificationPort";
import { isTauriRuntime } from "../ports/nativeInvoke";
import {
  listenNotificationNavigation,
  observeNotificationVisibility,
} from "./notificationLifecycle";

export function useNotificationVisibility(
  chatIds: readonly string[],
  visible: boolean,
) {
  const ids = JSON.stringify(chatIds);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    return observeNotificationVisibility(
      nativeNotificationPort,
      JSON.parse(ids) as string[],
      visible,
    );
  }, [ids, visible]);
}

export function useNotificationNavigation(enterAgent: () => void) {
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    const failed = () => {
      if (!disposed)
        setWorkbenchError("The notification chat could not be opened.");
    };
    // A failed open or switch keeps its own error.
    const unreported = () => {
      if (!readWorkbenchError()) failed();
    };
    // A click during a project switch waits in the held-open slot, loaded
    // through the lazy rail entry so it adds no core chunk. A
    // chat deleted meanwhile is still handed to land, which reports it.
    const notified = {
      open: async (projectId: string, chatId: string) => {
        if (disposed) return;
        await openNotifiedChat(projectId, chatId).catch(() => {});
        if (readOpenProjectId() !== projectId || readActiveTabId() !== chatId)
          return unreported();
        useAgentSettingsState.getState().close();
        enterAgent();
      },
      refused: unreported,
    };
    const navigation = listenNotificationNavigation(
      nativeNotificationPort,
      async ({ projectId, chatId }) =>
        (
          await import("./navigation/ProjectChatNavigation")
        ).openChatWhenSettled(projectId, chatId, notified),
      failed,
    );
    return () => {
      disposed = true;
      navigation.dispose();
    };
  }, [enterAgent]);
}
