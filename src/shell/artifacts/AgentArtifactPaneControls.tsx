import { useOpenProjectId } from "../../app/workbenchReads";
import { Plus } from "../../ui/leanIcons";
import { Maximize2 } from "../../ui/leanIconNodesLazy";
import {
  useBrowserPaneStatusMessage,
  useChatDisplayTitle,
} from "../state/agentSelectors";
import { useActiveSplitSnapshot } from "../agent/agentChatSplit";
import { browserTabCapacity, useBrowserPaneError } from "../../features/chat";

export { browserTabCapacity, useBrowserPaneError };

export function AgentBrowserPaneStatus() {
  const error = useBrowserPaneError((state) => state.error);
  const message = useBrowserPaneStatusMessage(error);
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
  const projectId = useOpenProjectId();
  const focusedTabTitle = useChatDisplayTitle(focusedChatId);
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
