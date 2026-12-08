import { useAgentArtifactAdmissionStore } from "../../../shared/state/agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "../../../shared/state/agentArtifactFollowStore";
import {
  dispatchActivateTab,
  dispatchOpenDiff,
  dispatchOpenFile,
  readOpenProjectId,
  readProjectGeneration,
  readProjectTransitioning,
  readWorkbenchTabs,
} from "../../../app/workbenchReads";
import { readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot } from "../../../app/workbenchReads";
import type {
  AgentArtifactOpenIntent,
  AgentArtifactOwner,
} from "../../../domain/agentArtifact";
import { validAgentArtifactOwner } from "../../../domain/agentArtifact";
import { sameRepository } from "../../../domain/diffIdentity";
import { sameResource } from "../../../domain/resourceIdentity";
import { sameAgentArtifactOwner } from "../../../domain/agentArtifact";
import { agentDiffKey } from "../../../domain/agentDiffIdentity";
import { featureLoaders } from "../../../shared/state/featureAdapters";
import { useAgentChangesState } from "../../../shared/state/agentChangesState";
import {
  clearPaneOverlays,
  selectAgentPaneView,
} from "../../../shared/state/agentPaneViews";
import { useSubagentPaneStore } from "../../../shared/state/subagentPaneStore";
import { agentArtifactOwnerIsCurrent } from "./agentArtifactOwnerCurrent";
import type { RepositoryRef } from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import {
  currentWorkbenchWindowMode,
  notifyEditorReviewActiveResource,
} from "../../../shared/state/workbenchWindowMode";

export { agentArtifactOwnerIsCurrent };

export function openAgentFolderInEditor(
  owner: AgentArtifactOwner,
  resource: ResourceRef,
) {
  if (readProjectTransitioning() || readOpenProjectId() !== owner.projectId) {
    return false;
  }
  void import("./openAgentInEditor").then(({ openAgentInEditor }) =>
    openAgentInEditor({ kind: "folder", owner, resource }),
  );
  return true;
}

export async function openAgentArtifact(
  intent: AgentArtifactOpenIntent,
): Promise<boolean> {
  if (
    !validAgentArtifactOwner(intent.owner) ||
    !intent.resource.relativePath.trim()
  )
    return false;
  const projectGeneration = readProjectGeneration();
  if (!agentArtifactOwnerIsCurrent(intent.owner, projectGeneration)) {
    return false;
  }

  let repository: RepositoryRef | undefined;
  if (intent.target === "file") {
    await dispatchOpenFile(intent.resource);
  } else if (intent.target === "workingTreeDiff") {
    // Summary-only edits use the ordinary Git Diff resource. Never downgrade
    // an invalid or stale saved snapshot reference to a working-tree diff.
    if (intent.diffRef) return false;
    const working = await import("./agentWorkingDiffRepository");
    const resolved = await working.resolveAgentWorkingDiffRepository(
      intent,
      projectGeneration,
    );
    if (!resolved) return false;
    repository = resolved.repository;
    await dispatchOpenDiff(intent.resource, repository);
  } else {
    const admission = await featureLoaders.admission();
    const ref = intent.diffRef;
    if (
      !ref ||
      !sameAgentArtifactOwner(intent.owner, ref) ||
      !sameResource(intent.resource, ref) ||
      !agentArtifactOwnerIsCurrent(intent.owner, projectGeneration) ||
      !admission.selectedSnapshotIsCurrent(readChatWorkbenchSnapshot(), ref)
    )
      return false;
    const revision = admission.snapshotProjectionRevision(
      readChatWorkbenchSnapshot(),
      ref,
    );
    await dispatchOpenDiff(intent.resource, undefined, ref);
    if (
      admission.snapshotProjectionRevision(readChatWorkbenchSnapshot(), ref) !==
        revision ||
      !admission.selectedSnapshotIsCurrent(readChatWorkbenchSnapshot(), ref)
    )
      return false;
  }

  if (!agentArtifactOwnerIsCurrent(intent.owner, projectGeneration)) {
    return false;
  }
  const target = intent.target === "workingTreeDiff" ? "diff" : intent.target;
  const tab = readWorkbenchTabs().find(
    (candidate) =>
      candidate.kind === target &&
      sameResource(candidate.resource, intent.resource) &&
      (intent.target === "file" ||
        (!intent.diffRef &&
          !candidate.diffRef &&
          sameRepository(candidate.repository, repository)) ||
        (sameRepository(candidate.repository, undefined) &&
          candidate.diffRef &&
          intent.diffRef &&
          agentDiffKey(candidate.diffRef) === agentDiffKey(intent.diffRef))),
  );
  if (!tab) return false;
  if (currentWorkbenchWindowMode() === "editor") {
    await dispatchActivateTab(tab.id);
    notifyEditorReviewActiveResource(intent.owner.chatId, intent.resource);
    return true;
  }
  useAgentArtifactAdmissionStore.getState().admit({
    owner: intent.owner,
    tabId: tab.id,
  });
  const changes = useAgentChangesState.getState();
  const subagent = useSubagentPaneStore.getState();
  const changesSelected =
    changes.selected &&
    changes.owner?.projectId === intent.owner.projectId &&
    changes.owner.chatId === intent.owner.chatId &&
    (changes.owner.sessionId === null ||
      changes.owner.sessionId === intent.owner.sessionId);
  if (
    changesSelected ||
    (subagent.selected &&
      sameAgentArtifactOwner(subagent.open?.owner, intent.owner))
  ) {
    clearPaneOverlays();
  }
  selectAgentPaneView(null);
  useAgentArtifactFollowStore
    .getState()
    .pin(intent.owner, { kind: "tab", tabId: tab.id });
  return true;
}
