import {
  dispatchRefreshRepository,
  readWorkbenchNavigationSnapshot as readRepositoryRefreshSnapshot,
  useOpenProjectId,
} from "../app/workbenchReads";
import { useEffect, type ReactNode } from "react";
import { useEditorSettingsStore } from "../features/settings";
import { startRepositoryAutoRefresh } from "../features/git";
import { subscribeWorkspaceNotifyRepository } from "../shared/state/workspaceNotifyBus";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { desktop } from "../services/desktop";

export type TerminalDockProjection = Readonly<{
  visible: boolean;
  controls: ReactNode;
  setOpen: (open: boolean) => void;
  open: () => void;
}>;

const ignoreTerminal = () => undefined;

export const DISCONNECTED_TERMINAL: TerminalDockProjection = {
  visible: false,
  controls: null,
  setOpen: ignoreTerminal,
  open: ignoreTerminal,
};

export function useRepositoryAutoRefresh() {
  const enabled = useEditorSettingsStore(
    (store) => store.settings["git.autoRefresh"],
  );
  const projectId = useOpenProjectId();
  useEffect(() => {
    if (!enabled || !projectId || !isTauriRuntime()) return;
    return startRepositoryAutoRefresh({
      refresh: async () => {
        const before = readRepositoryRefreshSnapshot();
        await dispatchRefreshRepository();
        const after = readRepositoryRefreshSnapshot();
        if (
          after.repositoryRequestGeneration ===
          before.repositoryRequestGeneration
        ) {
          return "skipped";
        }
        return after.repositories === before.repositories
          ? "unchanged"
          : "changed";
      },
      changeStamp: () => desktop.getRepositoryChangeStamp(),
      subscribeNotices: subscribeWorkspaceNotifyRepository,
      // Only the Windows watcher sees every edit. macOS watches folders,
      // which misses a file edited in place, and the Linux and macOS watchers
      // stop at 64 folders, saying so only once, when the watch starts.
      pollAlways: !/windows/i.test(navigator.userAgent),
    });
  }, [enabled, projectId]);
}
