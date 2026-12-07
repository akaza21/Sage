import { selectAgentPaneView } from "../../shared/state/agentPaneViews";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import {
  type SubagentPaneShowInput,
  type SubagentPaneTarget,
  useSubagentPaneStore,
} from "../subagentPaneStore";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import { acpProjectionStoreFor } from "../acp/acpProjectionRegistry";
import { useWorkbenchStore } from "../store";

export function agentArtifactOwnerIsCurrent(
  owner: AgentArtifactOwner,
  projectGeneration: number,
): boolean {
  const workbench = useWorkbenchStore.getState();
  if (
    workbench.projectTransitioning ||
    workbench.projectGeneration !== projectGeneration ||
    workbench.project?.id !== owner.projectId
  )
    return false;
  const { scope, page } = acpProjectionStoreFor(owner.chatId).getState();
  return Boolean(
    scope &&
    scope.projectId === owner.projectId &&
    scope.chatId === owner.chatId &&
    scope.projectGeneration === String(projectGeneration) &&
    page &&
    page.projectId === owner.projectId &&
    page.chatId === owner.chatId &&
    (page.currentSessionId === owner.sessionId ||
      page.sessions.some((session) => session.id === owner.sessionId)),
  );
}

/** Opens or focuses a named subagent tab in the right pane cleanly. */
export function openSubagentTab(target: SubagentPaneShowInput): void {
  useAgentChangesState.getState().select(false);
  selectAgentPaneView(null);
  useSubagentPaneStore.getState().show(target);
}

/** Closes one named subagent tab in the right pane without closing siblings. */
export function closeSubagentTab(target: SubagentPaneTarget): void {
  useSubagentPaneStore.getState().closeTab(target);
}
