import { acpProjectionStoreFor } from "../../../../app/acp/acpProjectionRegistry";
import { useWorkbenchStore } from "../../../../app/store";
import type { ProjectGeneration } from "../../../../domain/acp";
import type { AcpActionContext } from "./acpActionTypes";

export function currentContext(
  boundChatId?: string | null,
): AcpActionContext | null {
  const projection = acpProjectionStoreFor(boundChatId).getState();
  const workbench = useWorkbenchStore.getState();
  if (
    !projection.scope ||
    !projection.page ||
    workbench.projectTransitioning ||
    workbench.project?.id !== projection.scope.projectId ||
    String(workbench.projectGeneration) !==
      projection.scope.projectGeneration ||
    (boundChatId
      ? projection.scope.chatId !== boundChatId
      : workbench.activeTabId !== projection.scope.chatId)
  ) {
    return null;
  }
  const ownership = workbench.captureChatOwnership(projection.scope.chatId);
  if (!ownership) return null;
  return {
    scope: projection.scope,
    ownershipEpoch: ownership.ownershipEpoch,
    commandProjectGeneration: String(
      workbench.nativeTransitionEpoch,
    ) as ProjectGeneration,
    page: projection.page,
  };
}
