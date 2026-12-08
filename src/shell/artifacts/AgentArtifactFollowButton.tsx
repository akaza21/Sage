import type { RefObject } from "react";
import { Eye } from "../../ui/leanIcons";
import { Pin } from "../../ui/leanIconNodesLazy";
import {
  useAgentArtifactFollowStore,
  type AgentArtifactFollowRecord,
  type AgentArtifactTarget,
} from "../../shared/state/agentArtifactFollowStore";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";

export function AgentArtifactFollowButton({
  focusedOwner,
  record,
  availableCount,
  pendingTargets,
  scrollRef,
  clearPane,
}: {
  focusedOwner: AgentArtifactOwner | null;
  record: AgentArtifactFollowRecord | null;
  availableCount: number;
  pendingTargets: readonly AgentArtifactTarget[];
  scrollRef: RefObject<HTMLDivElement | null>;
  clearPane: () => void;
}) {
  if (!focusedOwner || !record || availableCount <= 1) return null;
  const following = record.mode !== "pinned";
  const hasPending = pendingTargets.length > 0;
  const previewPending = pendingTargets.some((t) => t.kind === "preview");
  const fileOrDiffPending = pendingTargets.some((t) => t.kind === "tab");
  const followTitle = following
    ? "Following the newest resource from this chat"
    : hasPending
      ? "A newer resource arrived. Select to follow it."
      : "Pinned to this resource. Select to follow the newest resource.";
  const Icon = following ? Eye : Pin;
  const pendingSuffix =
    previewPending && fileOrDiffPending
      ? ", new file, diff, and preview available"
      : previewPending
        ? ", new Preview available"
        : fileOrDiffPending
          ? ", new file or diff available"
          : "";
  return (
    <button
      className={`agent-artifact-pane__follow agent-artifact-pane__follow--${record.mode}${
        hasPending ? " agent-artifact-pane__follow--pending" : ""
      }`}
      type="button"
      aria-label={
        following
          ? "Following latest resource"
          : `Pinned resource${pendingSuffix}`
      }
      aria-pressed={following}
      data-tooltip={followTitle}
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
      <Icon size={14} strokeWidth={1.9} aria-hidden="true" />
      <span>{following ? "Following latest" : "Pinned"}</span>
      {hasPending ? (
        <span className="agent-artifact-pane__follow-new" aria-hidden="true">
          New
        </span>
      ) : null}
    </button>
  );
}
