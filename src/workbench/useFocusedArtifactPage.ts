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
import type { WorkbenchTab } from "../domain/workbench";
import { agentArtifactVisible } from "./agentArtifactAdmission";
import { artifactChipStatsForTab } from "./artifactChipStats";
import { useArtifactSync, useChatArtifacts } from "./chatArtifactsStore";

export function visibleAgentArtifacts(
  tabs: WorkbenchTab[],
  admissions: Parameters<typeof agentArtifactVisible>[0]["admissions"],
  focusedOwner: AgentArtifactOwner | null,
  focusedPage: AcpChatPage | null,
): WorkbenchTab[] {
  return orderedTabs(tabs).filter((tab) =>
    agentArtifactVisible({
      tabId: tab.id,
      kind: tab.kind,
      admissions,
      focusedOwner,
      hasFocusedChatStats:
        artifactChipStatsForTab(tab, focusedOwner ? focusedPage : null) != null,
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
  const focusedPageValid = validFocusedSubagentPage(
    focusedPage,
    focusedScope,
    project?.id ?? null,
    focusedChatId,
    projectGeneration,
    projectTransitioning,
  );
  const focusedOwner = useMemo<AgentArtifactOwner | null>(
    () => ownerFromFocusedPage(focusedPage, focusedPageValid),
    [focusedPage, focusedPageValid],
  );
  const validPage = focusedPageValid ? focusedPage : null;
  const openSubagentTabs = useMemo(
    () => subagentTabsForPage(subagentTabs, validPage),
    [subagentTabs, validPage],
  );
  const selectedSubagent = subagentPaneForPage(subagentOpen, validPage);
  const activeSubagentTab =
    openSubagentTabs.find((tab) => sameSubagentTarget(tab, selectedSubagent)) ??
    null;
  const subagentTarget = activeSubagentTab
    ? {
        owner: activeSubagentTab.owner,
        itemId: activeSubagentTab.itemId,
        agentKey: activeSubagentTab.agentKey,
      }
    : selectedSubagent;
  const collapsedSubagent = useMemo(
    () => latestSubagentForPage(validPage),
    [validPage],
  );
  return {
    subagentOpen,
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
    focusedPageValid,
    focusedOwner,
    openSubagentTabs,
    activeSubagentTab,
    selectedSubagent,
    subagentTarget,
    subagentItemId:
      openSubagentTabs[0]?.itemId ??
      selectedSubagent?.itemId ??
      collapsedSubagent?.itemId ??
      null,
  };
}
