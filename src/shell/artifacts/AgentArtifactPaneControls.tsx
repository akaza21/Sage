import { Maximize2, Plus } from "../../ui/leanIcons";
import { useWorkbenchStore } from "../../app/store";
import { chatDisplayTitle } from "../../domain/chatTitle";
import { useActiveSplitSnapshot } from "../agent/agentChatSplit";
import {
  browserTabCapacity,
  useBrowserPaneError,
} from "../../app/chat/openAgentInEditor";

export { browserTabCapacity, useBrowserPaneError };

const BROWSER_TAB_LIMIT_MESSAGE =
  "Browser tab limit reached. Close a browser tab to open another.";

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

export function AgentArtifactPaneControls({
  maximized,
  onMaximizedChange,
  disabled,
  launcherOpen = false,
  onNewTab,
  focusedChatId = null,
}: {
  maximized: boolean;
  onMaximizedChange: (maximized: boolean) => void;
  disabled: boolean;
  launcherOpen?: boolean;
  onNewTab: () => void;
  focusedChatId?: string | null;
}) {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const focusedTabTitle = useWorkbenchStore((state) => {
    if (!focusedChatId) return null;
    const found = state.tabs.find((tab) => tab.id === focusedChatId);
    return found ? chatDisplayTitle(found.title) : null;
  });
  const { pair } = useActiveSplitSnapshot();
  const splitActive = Boolean(
    projectId &&
    focusedChatId &&
    pair?.projectId === projectId &&
    (pair.primaryChatId === focusedChatId ||
      pair.secondaryChatId === focusedChatId),
  );
  const cls = "pill-button agent-artifact-pane__collapse";
  return (
    <>
      {splitActive && focusedTabTitle ? (
        <span
          className="agent-artifact-pane__owner-chip"
          title={`For: ${focusedTabTitle}`}
        >
          For: {focusedTabTitle}
        </span>
      ) : null}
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
    </>
  );
}
