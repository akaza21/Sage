import { useMemo, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { AcpChatPage } from "../domain/acp";
import { projectRecentAgents } from "./agentArtifactTabPresentation";

function RightPaneToggleIcon({ expanded }: { expanded: boolean }) {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      aria-hidden="true"
    >
      <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2" />
      {expanded ? (
        <rect
          x="10.25"
          y="2.75"
          width="4"
          height="10.5"
          rx="1"
          fill="currentColor"
          fillOpacity="0.26"
          stroke="none"
        />
      ) : null}
      <line x1="10.25" y1="2.75" x2="10.25" y2="13.25" />
    </svg>
  );
}

/**
 * The toolbar's right-pane toggle. Agent mode always shows it, for drafts
 * too; it shows or hides the focused Chat's pane.
 */
export function AgentArtifactCollapsedPane({
  expanded = false,
  count: artifactCount,
  subagentPage,
  subagentItemId,
  edgeTriggerRef,
  onExpand,
  onCollapse,
  paneId,
  overlay,
  headerNode,
}: {
  expanded?: boolean;
  count: number;
  subagentPage?: AcpChatPage | null;
  subagentItemId?: string;
  edgeTriggerRef: RefObject<HTMLButtonElement | null>;
  onExpand: () => void;
  onCollapse?: () => void;
  paneId: string;
  overlay: boolean;
  headerNode?: HTMLElement | null;
}) {
  // The header rule: each spawn invocation is one subagent, even when a
  // child thread id is reused; repeated observations of one spawn share it.
  const subagents = useMemo(() => {
    const turn = subagentPage?.turns.find((turn) =>
      turn.items.some((item) => item.id === subagentItemId),
    );
    return subagentPage && turn
      ? projectRecentAgents(
          { ...subagentPage, turns: [turn] },
          subagentPage.chatId,
        ).length
      : 0;
  }, [subagentPage, subagentItemId]);
  const count = artifactCount + subagents;
  const label = expanded
    ? "Hide files and preview"
    : count > 0
      ? `Show files and preview · Ready · ${count} ${count === 1 ? "resource" : "resources"}`
      : "Show files and preview · Waiting";
  const button = (
    <button
      ref={edgeTriggerRef}
      className="pill-button agent-artifact-pane__edge-action"
      type="button"
      aria-label={label}
      aria-controls={paneId}
      aria-haspopup={overlay && !expanded ? "dialog" : undefined}
      aria-expanded={expanded}
      data-tooltip=""
      onClick={expanded ? onCollapse : onExpand}
    >
      <RightPaneToggleIcon expanded={expanded} />
    </button>
  );
  return headerNode ? createPortal(button, headerNode) : null;
}
