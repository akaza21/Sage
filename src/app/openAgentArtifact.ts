import { acpProjectionStoreFor } from "./acpProjectionRegistry";
import { useAgentArtifactAdmissionStore } from "./agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "./agentArtifactFollowStore";
import { useWorkbenchStore } from "./store";
import type {
  AgentArtifactOpenIntent,
  AgentArtifactOwner,
} from "../domain/agentArtifact";
import { validAgentArtifactOwner } from "../domain/agentArtifact";
import { sameRepository } from "../domain/diffIdentity";
import { sameResource } from "../domain/resourceIdentity";
import { sameAgentArtifactOwner } from "../domain/agentArtifact";
import { agentDiffKey } from "../domain/agentDiffIdentity";
import { useAgentChangesState } from "../workbench/agentChangesState";
import { useSubagentPaneStore } from "./subagentPaneStore";
import type { RepositoryRef, ResourceRef } from "../domain/workbench";
import { enterEditorModeFromChat } from "../workbench/workbenchWindowMode";

export function openAgentFolderInEditor(
  owner: AgentArtifactOwner,
  resource: ResourceRef,
) {
  const state = useWorkbenchStore.getState();
  if (state.projectTransitioning || state.project?.id !== owner.projectId) {
    return false;
  }
  enterEditorModeFromChat(owner.projectId, owner.chatId);
  useWorkbenchStore.setState({ sidebarOpen: true, sidebarView: "explorer" });
  state.selectDirectory(resource);
  void state.revealFile({
    rootId: resource.rootId,
    relativePath: resource.relativePath ? `${resource.relativePath}/_` : "_",
  });
  return true;
}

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
  const projection = acpProjectionStoreFor(owner.chatId).getState();
  const scope = projection.scope;
  const page = projection.page;
  return Boolean(
    scope &&
    scope.projectId === owner.projectId &&
    scope.chatId === owner.chatId &&
    scope.projectGeneration === String(projectGeneration) &&
    page &&
    page.projectId === owner.projectId &&
    page.chatId === owner.chatId &&
    page.currentSessionId === owner.sessionId,
  );
}

export async function openAgentArtifact(
  intent: AgentArtifactOpenIntent,
): Promise<boolean> {
  if (
    !validAgentArtifactOwner(intent.owner) ||
    !intent.resource.relativePath.trim()
  )
    return false;
  const projectGeneration = useWorkbenchStore.getState().projectGeneration;
  if (!agentArtifactOwnerIsCurrent(intent.owner, projectGeneration)) {
    return false;
  }

  let repository: RepositoryRef | undefined;
  if (intent.target === "file") {
    await useWorkbenchStore.getState().openFile(intent.resource);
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
    await useWorkbenchStore.getState().openDiff(intent.resource, repository);
  } else {
    const admission = await import("./agentDiffAdmission");
    const ref = intent.diffRef;
    if (
      !ref ||
      !sameAgentArtifactOwner(intent.owner, ref) ||
      !sameResource(intent.resource, ref) ||
      !agentArtifactOwnerIsCurrent(intent.owner, projectGeneration) ||
      !admission.selectedSnapshotIsCurrent(useWorkbenchStore.getState(), ref)
    )
      return false;
    const revision = admission.snapshotProjectionRevision(
      useWorkbenchStore.getState(),
      ref,
    );
    await useWorkbenchStore
      .getState()
      .openDiff(intent.resource, undefined, ref);
    if (
      admission.snapshotProjectionRevision(
        useWorkbenchStore.getState(),
        ref,
      ) !== revision ||
      !admission.selectedSnapshotIsCurrent(useWorkbenchStore.getState(), ref)
    )
      return false;
  }

  if (!agentArtifactOwnerIsCurrent(intent.owner, projectGeneration)) {
    return false;
  }
  const target = intent.target === "workingTreeDiff" ? "diff" : intent.target;
  const tab = useWorkbenchStore
    .getState()
    .tabs.find(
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
  useAgentArtifactAdmissionStore.getState().admit({
    owner: intent.owner,
    tabId: tab.id,
  });
  useAgentArtifactFollowStore.getState().observe(intent.owner, {
    kind: "tab",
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
    changes.select(false);
    subagent.select(false);
    useAgentArtifactFollowStore
      .getState()
      .pin(intent.owner, { kind: "tab", tabId: tab.id });
  }
  enterEditorModeFromChat(intent.owner.projectId, intent.owner.chatId);
  return true;
}
