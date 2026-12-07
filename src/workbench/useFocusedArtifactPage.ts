import { useMemo } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { usePinnedAgentChatOwner } from "../app/agentChatOwner";
import { useWorkbenchStore } from "../app/store";
import {
  latestSubagentForPage,
  ownerFromFocusedPage,
  sameSubagentTarget,
  subagentPaneForPage,
  subagentTabsForPage,
  useSubagentPaneStore,
  validFocusedSubagentPage,
} from "../app/subagentPaneStore";
import { orderedTabs } from "../app/tabState";
import type { AcpChatPage } from "../domain/acpProjection";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import { resourceKey } from "../domain/resourceIdentity";
import type { WorkbenchTab } from "../domain/workbench";
import { currentOrLatestTurn } from "../features/chat/acp/statusSemantics";
import { itemOwnershipMatches } from "../features/chat/acp/turnOwnerHelpers";
import { agentArtifactVisible } from "./agentArtifactAdmission";
import { useChatArtifacts } from "../features/artifacts/chatArtifactsStore";
import { useArtifactSync } from "../features/artifacts/useArtifactSync";

function hasFocusedChatStatsForTab(
  tab: WorkbenchTab,
  page: AcpChatPage | null,
): boolean {
  const resource = tab.resource;
  if ((tab.kind !== "file" && tab.kind !== "diff") || !resource || !page)
    return false;
  const turn = page.currentSessionId
    ? currentOrLatestTurn(page, page.currentSessionId)
    : null;
  if (!turn) return false;
  const target = resourceKey(resource);
  return turn.items.some(
    (item) =>
      item.kind === "fileChangeDiff" &&
      itemOwnershipMatches(page, turn, item) &&
      item.payload.changes.some(
        (c) =>
          c.resource.kind === "resource" &&
          resourceKey(c.resource.resource) === target &&
          (c.additions !== null || c.deletions !== null),
      ),
  );
}

export function visibleAgentArtifacts(
  tabs: WorkbenchTab[],
  admissions: Parameters<typeof agentArtifactVisible>[0]["admissions"],
  focusedOwner: AgentArtifactOwner | null,
  focusedPage: AcpChatPage | null,
  focusedChatId: string | null = focusedOwner?.chatId ?? null,
): WorkbenchTab[] {
  return orderedTabs(tabs).filter((tab) =>
    agentArtifactVisible({
      tabId: tab.id,
      kind: tab.kind,
      admissions,
      focusedOwner,
      focusedChatId,
      ownerChatId: tab.ownerChatId,
      hasFocusedChatStats: hasFocusedChatStatsForTab(
        tab,
        focusedOwner ? focusedPage : null,
      ),
    }),
  );
}

/** The focused Chat's page, owner and subagent tabs for the right pane. */
export function useFocusedArtifactPage() {
  const subagentTabs = useSubagentPaneStore((state) => state.tabs);
  const subagentOpen = useSubagentPaneStore((state) => state.open);
  const subagentSelectedState = useSubagentPaneStore((state) => state.selected);
  const subagentOpenSeq = useSubagentPaneStore((state) => state.openSeq);
  const project = useWorkbenchStore((state) => state.project);
  const projectGeneration = useWorkbenchStore(
    (state) => state.projectGeneration,
  );
  const nativeTransitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const focusedChatId = usePinnedAgentChatOwner();
  useArtifactSync(
    projectTransitioning ? null : (project?.id ?? null),
    focusedChatId,
  );
  const chatArtifacts = useChatArtifacts(focusedChatId);
  const focusedProjectionStore = acpProjectionStoreFor(focusedChatId);
  const focusedPage = useStore(focusedProjectionStore, (state) => state.page);
  const focusedScope = useStore(focusedProjectionStore, (state) => state.scope);
  const validPage = validFocusedSubagentPage(
    focusedPage,
    focusedScope,
    project?.id ?? null,
    focusedChatId,
    projectGeneration,
    projectTransitioning,
  )
    ? focusedPage
    : null;
  const focusedOwner = useMemo<AgentArtifactOwner | null>(
    () => ownerFromFocusedPage(validPage, validPage !== null),
    [validPage],
  );
  const openSubagentTabs = useMemo(
    () => subagentTabsForPage(subagentTabs, validPage),
    [subagentTabs, validPage],
  );
  const selectedSubagent = subagentPaneForPage(subagentOpen, validPage);
  const activeSubagentTab =
    openSubagentTabs.find((tab) => sameSubagentTarget(tab, selectedSubagent)) ??
    null;
  const subagentTarget = activeSubagentTab ?? selectedSubagent;
  const collapsedSubagent = useMemo(
    () => latestSubagentForPage(validPage),
    [validPage],
  );
  return {
    subagentSelectedState,
    subagentOpenSeq,
    project,
    projectGeneration,
    nativeTransitionEpoch,
    projectTransitioning,
    focusedChatId,
    chatArtifacts,
    focusedPage,
    focusedScope,
    validPage,
    focusedOwner,
    openSubagentTabs,
    activeSubagentTab,
    subagentTarget,
    subagentItemId:
      openSubagentTabs[0]?.itemId ??
      selectedSubagent?.itemId ??
      collapsedSubagent?.itemId ??
      null,
  };
}
