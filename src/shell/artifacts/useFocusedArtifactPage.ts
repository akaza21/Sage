import {
  useNativeTransitionEpoch,
  useOpenProject,
  useProjectGeneration,
  useProjectTransitioning,
} from "../../app/workbenchReads";
import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../../features/chat";
import { useAcpStructuralPage } from "../../features/chat";
import { usePinnedAgentChatOwner } from "../../shared/state/agentChatOwner";
import {
  latestSubagentForPage,
  ownerFromFocusedPage,
  sameSubagentTarget,
  subagentPaneForPage,
  subagentTabsForPage,
  useSubagentPaneStore,
  validFocusedSubagentPage,
} from "../../shared/state/subagentPaneStore";
import { orderedTabs } from "../../domain/tabState";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import { resourceKey } from "../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import { currentOrLatestTurn } from "../../features/chat";
import { itemOwnershipMatches } from "../../features/chat";
import { agentArtifactVisible } from "../../domain/agentArtifactAdmission";
import { useChatArtifacts } from "../../shared/state/chatArtifactsStore";
import { loadArtifactSync } from "../../features/artifacts";
import type { HarnessBrowseOwner } from "../../features/preview";
import { setHarnessBrowseOwner } from "../../features/preview";

function useArtifactSync(
  projectId: string | null | undefined,
  chatId: string | null | undefined,
): void {
  useEffect(() => {
    if (!projectId || !chatId) return;
    let disposed = false;
    let release = () => {};
    void loadArtifactSync().then(
      ({ retainArtifactEventSync, syncArtifactsForChat }) => {
        if (disposed) return;
        release = retainArtifactEventSync();
        void syncArtifactsForChat(projectId, chatId);
      },
    );
    return () => {
      disposed = true;
      release();
    };
  }, [projectId, chatId]);
}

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
  const project = useOpenProject();
  const projectGeneration = useProjectGeneration();
  const nativeTransitionEpoch = useNativeTransitionEpoch();
  const projectTransitioning = useProjectTransitioning();
  const focusedChatId = usePinnedAgentChatOwner();
  useArtifactSync(
    projectTransitioning ? null : (project?.id ?? null),
    focusedChatId,
  );
  const chatArtifacts = useChatArtifacts(focusedChatId);
  const focusedProjectionStore = acpProjectionStoreFor(focusedChatId);
  // Owner, subagent tabs and file stats derive from turn structure only; the
  // subagent transcript subscribes to the live page itself.
  const focusedPage = useAcpStructuralPage(focusedChatId);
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

const MAX_RETAINED_BROWSE_CHATS = 2;

export function useRetainedHarnessBrowse(
  owner: HarnessBrowseOwner | null,
  displayedIds: readonly string[],
  chatIds: readonly string[],
  ownerLoading: boolean,
): void {
  const recent = useRef<string[]>([]);
  useLayoutEffect(() => {
    if (!owner) {
      if (ownerLoading) return;
      recent.current = [];
      setHarnessBrowseOwner(null);
      return;
    }
    recent.current = [
      owner.chatId,
      ...recent.current.filter(
        (id) => id !== owner.chatId && chatIds.includes(id),
      ),
    ].slice(0, MAX_RETAINED_BROWSE_CHATS);
    setHarnessBrowseOwner(
      owner,
      displayedIds.length > 1 ? displayedIds : recent.current,
    );
  }, [owner, displayedIds, chatIds, ownerLoading]);
}
