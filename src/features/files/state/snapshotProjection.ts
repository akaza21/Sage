import type { AcpChatPage } from "../../../domain/acp";
import type { AgentDiffRef } from "../../../domain/agentDiff";
import { agentPaneStores } from "../../../shared/state/featureAdapters";
import type { WorkbenchState } from "../../../app/storeTypes";

export function snapshotProjectionRevision(
  state: Pick<
    WorkbenchState,
    "project" | "projectGeneration" | "projectTransitioning"
  >,
  ref: AgentDiffRef,
  projection: {
    scope: {
      projectId: string;
      chatId: string;
      projectGeneration: string;
    } | null;
    page: AcpChatPage | null;
  } = agentPaneStores.acp?.getSnapshot(ref.chatId) ?? {
    scope: null,
    page: null,
  },
) {
  const { scope, page } = projection;
  if (
    state.projectTransitioning ||
    state.project?.id !== ref.projectId ||
    !state.project.roots.some((root) => root.id === ref.rootId) ||
    scope?.projectId !== ref.projectId ||
    scope.chatId !== ref.chatId ||
    scope.projectGeneration !== String(state.projectGeneration) ||
    page?.projectId !== ref.projectId ||
    page.chatId !== ref.chatId ||
    page.currentSessionId !== ref.sessionId
  )
    return null;
  return page.projectionRevision;
}
