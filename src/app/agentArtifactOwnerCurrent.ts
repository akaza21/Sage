import type { AgentArtifactOwner } from "../domain/agentArtifact";
import { acpProjectionStoreFor } from "./acpProjectionRegistry";
import { useWorkbenchStore } from "./store";

export function agentArtifactOwnerIsCurrent(
  owner: AgentArtifactOwner,
  projectGeneration: number,
): boolean {
  const workbench = useWorkbenchStore.getState();
  if (
    workbench.projectTransitioning ||
    workbench.projectGeneration !== projectGeneration ||
    workbench.project?.id !== owner.projectId
  ) {
    return false;
  }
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
