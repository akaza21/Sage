import type { RefObject } from "react";
import { Eye } from "../ui/leanIcons";
import { Pin } from "../ui/leanIconNodesLazy";
import {
  useAgentArtifactFollowStore,
  type AgentArtifactFollowRecord,
  type AgentArtifactTarget,
} from "../app/agentArtifactFollowStore";
import type { AgentArtifactOwner } from "../domain/agentArtifact";

export function AgentArtifactFollowButton({
  focusedOwner,
  record,
  availableCount,
  following,
  latestPendingTarget,
  previewPending,
  fileOrDiffPending,
  pendingLabel,
  modeLabel,
  followTitle,
  scrollRef,
  clearPane,
}: {
  focusedOwner: AgentArtifactOwner | null;
  record: AgentArtifactFollowRecord | null;
  availableCount: number;
  following: boolean;
  latestPendingTarget: AgentArtifactTarget | null;
  previewPending: boolean;
  fileOrDiffPending: boolean;
  pendingLabel: string | null;
  modeLabel: string;
  followTitle: string;
  scrollRef: RefObject<HTMLDivElement | null>;
  clearPane: () => void;
}) {
  if (!focusedOwner || !record || availableCount <= 1) return null;
  return (
    <button
      className={`agent-artifact-pane__follow agent-artifact-pane__follow--${record.mode}${
        latestPendingTarget ? " agent-artifact-pane__follow--pending" : ""
      }`}
      type="button"
      aria-label={
        following
          ? "Following latest resource"
          : previewPending && fileOrDiffPending
            ? "Pinned resource, new file, diff, and preview available"
            : previewPending
              ? "Pinned resource, new Preview available"
              : fileOrDiffPending
                ? "Pinned resource, new file or diff available"
                : "Pinned resource"
      }
      aria-pressed={following}
      title={followTitle}
      onClick={() => {
        clearPane();
        useAgentArtifactFollowStore.getState().followLatest(focusedOwner);
        requestAnimationFrame(() => {
          scrollRef.current
            ?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')
            ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
        });
      }}
    >
      {following ? (
        <Eye size={14} strokeWidth={1.9} aria-hidden="true" />
      ) : (
        <Pin size={14} strokeWidth={1.9} aria-hidden="true" />
      )}
      <span>{modeLabel}</span>
      {pendingLabel ? (
        <span className="agent-artifact-pane__follow-new" aria-hidden="true">
          {pendingLabel}
        </span>
      ) : null}
    </button>
  );
}
