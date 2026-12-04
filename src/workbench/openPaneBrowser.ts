import { useWorkbenchStore } from "../app/store";
import { isTauriRuntime } from "../ports/nativeInvoke";
import {
  browserTabCapacity,
  useBrowserPaneError,
} from "./AgentArtifactPaneControls";

/** Whether the pane can open another browser tab right now. */
export function useBrowserPaneDisabled() {
  return useWorkbenchStore(
    (state) =>
      !state.project ||
      state.projectTransitioning ||
      !browserTabCapacity(state.tabs) ||
      !isTauriRuntime(),
  );
}

/** Opens a browser tab in the pane; a refusal shows in the pane status. */
export function openPaneBrowser(url?: string, ownerChatId?: string | null) {
  const wb = useWorkbenchStore.getState();
  const projectId = wb.project?.id;
  useBrowserPaneError.setState({ error: null });
  void wb.openBrowser(url, ownerChatId).then((message) => {
    if (message && projectId)
      useBrowserPaneError.setState({ error: { projectId, message } });
  });
}
