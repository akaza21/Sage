import { Maximize2, PanelRightClose, Plus } from "../ui/leanIcons";
import { useWorkbenchStore } from "../app/store";
import type { WorkbenchTab } from "../domain/workbench";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { create } from "zustand";

const useBrowserPaneError = create(() => ({
  error: null as { projectId: string; message: string } | null,
}));

const BROWSER_TAB_LIMIT_MESSAGE =
  "Browser tab limit reached. Close a browser tab to open another.";
const browserTabCapacity = (tabs: readonly WorkbenchTab[]) =>
  tabs.filter((tab) => tab.kind === "browser" && tab.status !== "closed")
    .length < 64;

export function AgentBrowserPaneStatus() {
  const error = useBrowserPaneError((state) => state.error);
  const message = useWorkbenchStore((state) => {
    if (!state.project || state.projectTransitioning) return null;
    if (!browserTabCapacity(state.tabs)) return BROWSER_TAB_LIMIT_MESSAGE;
    return error?.projectId === state.project.id &&
      error.message !== BROWSER_TAB_LIMIT_MESSAGE
      ? error.message
      : null;
  });
  return message ? <p role="status">{message}</p> : null;
}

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

export function AgentArtifactPaneControls({
  maximized,
  onMaximizedChange,
  disabled,
  launcherOpen = false,
  onNewTab,
  onCollapse,
}: {
  maximized: boolean;
  onMaximizedChange: (maximized: boolean) => void;
  disabled: boolean;
  launcherOpen?: boolean;
  onNewTab: () => void;
  onCollapse: () => void;
}) {
  const cls = "pill-button agent-artifact-pane__collapse";
  return (
    <>
      <button
        className={`${cls} agent-artifact-pane__new-tab${launcherOpen ? " agent-artifact-pane__new-tab--open" : ""}`}
        type="button"
        aria-label="New tab"
        aria-pressed={launcherOpen}
        data-tooltip=""
        disabled={disabled}
        onClick={onNewTab}
      >
        <Plus size={16} aria-hidden="true" />
      </button>
      <button
        className={cls}
        type="button"
        aria-label={
          maximized ? "Restore resource pane" : "Expand resource pane"
        }
        data-tooltip=""
        aria-pressed={maximized}
        onClick={() => onMaximizedChange(!maximized)}
      >
        <Maximize2 size={14} aria-hidden="true" />
      </button>
      <button
        className={cls}
        type="button"
        aria-label="Collapse files, changes, and preview"
        data-tooltip="Collapse resources"
        onClick={onCollapse}
      >
        <PanelRightClose size={16} aria-hidden="true" />
      </button>
    </>
  );
}
