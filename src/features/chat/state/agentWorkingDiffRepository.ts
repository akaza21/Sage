import {
  readNativeTransitionEpoch,
  setWorkbenchError,
} from "../../../app/workbenchReads";
import type { AgentArtifactOpenIntent } from "../../../domain/agentArtifact";
import { errorMessage } from "../../../domain/errors";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { agentArtifactOwnerIsCurrent } from "./agentArtifactOwnerCurrent";

export async function resolveAgentWorkingDiffRepository(
  intent: AgentArtifactOpenIntent,
  projectGeneration: number,
) {
  if (!agentArtifactOwnerIsCurrent(intent.owner, projectGeneration))
    return null;
  const expectedTransitionEpoch = readNativeTransitionEpoch();
  try {
    const result =
      await getWorkbenchPorts().repository.resolveResourceRepository({
        projectId: intent.owner.projectId,
        projectGeneration,
        expectedTransitionEpoch,
        resource: intent.resource,
      });
    if (
      !agentArtifactOwnerIsCurrent(intent.owner, projectGeneration) ||
      readNativeTransitionEpoch() !== expectedTransitionEpoch ||
      result.projectId !== intent.owner.projectId ||
      result.transitionEpoch !== expectedTransitionEpoch
    )
      return null;
    return { repository: result.repository ?? undefined };
  } catch (error) {
    if (agentArtifactOwnerIsCurrent(intent.owner, projectGeneration))
      setWorkbenchError(errorMessage(error));
    return null;
  }
}
