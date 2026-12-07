import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";

import {
  useAgentArtifactFollowStore,
  type AgentArtifactTarget,
} from "../../app/chat/agentArtifactFollowStore";
import { useWorkbenchStore } from "../../app/store";
import { useSubagentPaneStore } from "../../app/subagentPaneStore";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import {
  clearPaneOverlays,
  launcherId,
  selectAgentPaneView,
  useAgentPaneViews,
} from "../../shared/state/agentPaneViews";
import { consumeReturningToAgent } from "../../shared/state/workbenchWindowMode";
import {
  agentArtifactOwnerKey,
  type AgentArtifactOwner,
} from "../../domain/agentArtifact";
import type { WorkbenchTab } from "../../domain/workbench";
import type {
  HarnessBrowseOwner,
  HarnessBrowseSession,
} from "../../features/preview/harnessBrowse";
import {
  browseSessionForOwner,
  subscribeBrowseSessions,
  useHarnessBrowseOwner,
} from "../../features/preview/harnessBrowseStore";

const follow = useAgentArtifactFollowStore.getState;

export function useFocusedBrowse(focusedOwner: AgentArtifactOwner | null) {
  const browseOwner = useHarnessBrowseOwner();
  const session = useSyncExternalStore(
    subscribeBrowseSessions,
    () => (browseOwner ? browseSessionForOwner(browseOwner) : null),
    () => null,
  );
  const owned = !focusedOwner || browseOwner?.chatId === focusedOwner.chatId;
  return { browseOwner, browseSession: owned ? session : null };
}

export function useAgentArtifactFollowLifecycle({
  availableTargets,
  artifacts,
  activeTabId,
  userOpenedBrowserTabId,
  browseSession,
  browseOwnerChatId = null,
  focusedOwner,
  focusedChatId = null,
  hasResources = false,
  projectGeneration = 0,
  projectTransitioning = false,
  expanded,
  onExpandedChange,
  subagentSelected,
  subagentOpenSeq,
}: {
  availableTargets: AgentArtifactTarget[];
  artifacts: readonly WorkbenchTab[];
  activeTabId: string | null;
  userOpenedBrowserTabId: string | null;
  browseSession: HarnessBrowseSession | null;
  browseOwnerChatId?: string | null;
  focusedOwner: AgentArtifactOwner | null;
  focusedChatId?: string | null;
  hasResources?: boolean;
  projectGeneration?: number;
  projectTransitioning?: boolean;
  expanded: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  subagentSelected: boolean;
  subagentOpenSeq: number;
}) {
  // While the harness Preview still belongs to the previously focused Chat
  // (the next Chat's projection is loading), it says nothing about this
  // Chat's Preview: observing or reconciling then would misfile a selection.
  const browseSettled =
    browseOwnerChatId === null || browseOwnerChatId === focusedOwner?.chatId;
  useEffect(() => {
    if (!focusedOwner || !browseSession || !browseSettled) return;
    follow().observe(focusedOwner, { kind: "preview" }, browseSession.revision);
  }, [browseSession, browseSettled, focusedOwner]);

  useEffect(() => {
    if (!focusedOwner || !browseSettled) return;
    follow().reconcile(focusedOwner, availableTargets);
  }, [availableTargets, browseSettled, focusedOwner]);

  // Only user-opened browser tabs auto-pin; agent-created tabs preserve Chat
  // follow/notification state.
  const knownBrowserTabs = useRef<ReadonlySet<string> | null>(null);
  const browserTabs = useMemo(
    () =>
      new Set(
        artifacts.filter((tab) => tab.kind === "browser").map((tab) => tab.id),
      ),
    [artifacts],
  );
  useEffect(() => {
    const previous = knownBrowserTabs.current;
    knownBrowserTabs.current = browserTabs;
    if (
      !previous ||
      !activeTabId ||
      activeTabId !== userOpenedBrowserTabId ||
      previous.has(activeTabId) ||
      !browserTabs.has(activeTabId)
    )
      return;
    clearPaneOverlays();
    if (focusedOwner)
      follow().pin(focusedOwner, { kind: "tab", tabId: activeTabId });
  }, [activeTabId, browserTabs, focusedOwner, userOpenedBrowserTabId]);

  const known = useRef(new Set<string>());
  const prevChatId = useRef(focusedChatId);
  const prevProjectGen = useRef(projectGeneration);
  const autoCollapsed = useRef(false);
  const previewOpen = browseSession !== null;
  const browseRevision = browseSession?.revision ?? 0;
  const keys = useMemo(
    () =>
      new Set([
        ...artifacts.map((t) => t.id),
        ...(previewOpen
          ? [`preview:${agentArtifactOwnerKey(focusedOwner)}:${browseRevision}`]
          : []),
      ]),
    [artifacts, browseRevision, focusedOwner, previewOpen],
  );
  useEffect(() => {
    if (projectTransitioning) return;
    const chatChanged = prevChatId.current !== focusedChatId;
    const projectChanged = prevProjectGen.current !== projectGeneration;
    const switched =
      (prevChatId.current !== null && chatChanged) || projectChanged;
    prevChatId.current = focusedChatId;
    prevProjectGen.current = projectGeneration;
    if (consumeReturningToAgent()) {
      known.current = keys;
      return;
    }
    if ((chatChanged || projectChanged) && expanded && !hasResources) {
      autoCollapsed.current = !projectChanged;
      onExpandedChange?.(false);
    } else if (
      chatChanged &&
      !projectChanged &&
      !expanded &&
      hasResources &&
      autoCollapsed.current
    ) {
      autoCollapsed.current = false;
      onExpandedChange?.(true);
    } else {
      if (expanded || projectChanged) autoCollapsed.current = false;
      if (
        !switched &&
        !expanded &&
        [...keys].some((k) => !known.current.has(k))
      ) {
        autoCollapsed.current = false;
        onExpandedChange?.(true);
      }
    }
    known.current = keys;
  }, [
    expanded,
    focusedChatId,
    hasResources,
    onExpandedChange,
    projectGeneration,
    projectTransitioning,
    keys,
  ]);

  const pinSeq = useAgentArtifactFollowStore((state) => state.pinSeq);
  const lastPinnedChatId = useAgentArtifactFollowStore(
    (state) => state.lastPinnedChatId,
  );
  const prevPinSeq = useRef(pinSeq);
  useEffect(() => {
    const prev = prevPinSeq.current;
    prevPinSeq.current = pinSeq;
    if (
      pinSeq > prev &&
      !expanded &&
      focusedOwner &&
      lastPinnedChatId === focusedOwner.chatId
    ) {
      autoCollapsed.current = false;
      onExpandedChange?.(true);
    }
  }, [expanded, focusedOwner, lastPinnedChatId, onExpandedChange, pinSeq]);

  const prevSeq = useRef(subagentOpenSeq);
  useEffect(() => {
    const prev = prevSeq.current;
    prevSeq.current = subagentOpenSeq;
    if (subagentOpenSeq <= 0 || prev === subagentOpenSeq) return;
    useAgentChangesState.getState().select(false);
    selectAgentPaneView(null);
    if (subagentSelected && !expanded) onExpandedChange?.(true);
  }, [expanded, onExpandedChange, subagentOpenSeq, subagentSelected]);
}

type FocusedPage = {
  sessions: ReadonlyArray<{ id: string; runtimeEpoch: string | null }>;
};

type FocusedScope = { projectGeneration: string };

export function agentPreviewControllerOwner({
  browseOwner,
  focusedOwner,
  focusedPage,
  focusedScope,
  nativeTransitionEpoch,
  projectGeneration,
}: {
  browseOwner: HarnessBrowseOwner | null;
  focusedOwner: AgentArtifactOwner | null;
  focusedPage: FocusedPage | null;
  focusedScope: FocusedScope | null;
  nativeTransitionEpoch: number;
  projectGeneration: number;
}): HarnessBrowseOwner | null {
  const session = focusedPage?.sessions.find(
    (candidate) => candidate.id === browseOwner?.sessionId,
  );
  return focusedOwner &&
    browseOwner &&
    browseOwner.projectId === focusedOwner.projectId &&
    browseOwner.chatId === focusedOwner.chatId &&
    browseOwner.sessionId === focusedOwner.sessionId &&
    session?.runtimeEpoch === browseOwner.runtimeEpoch &&
    focusedScope?.projectGeneration === browseOwner.projectGeneration &&
    browseOwner.projectGeneration === String(projectGeneration) &&
    browseOwner.projectGeneration === String(nativeTransitionEpoch) &&
    browseOwner.transitionEpoch === nativeTransitionEpoch
    ? browseOwner
    : null;
}

/** Focused Chat views; Changes, Subagents, or another active tab takes precedence. */
export function useAgentPaneViewsFor(
  chatId: string | null,
  expanded: boolean,
  onExpandedChange?: (expanded: boolean) => void,
) {
  const { views: all, selected: selectedId, tab, opened } = useAgentPaneViews();
  const otherTab = useWorkbenchStore(
    ({ activeTabId, tabs }) =>
      activeTabId !== tab &&
      tabs.some(({ id, kind }) => id === activeTabId && kind !== "chat"),
  );
  const changesSelected = useAgentChangesState((state) => state.selected);
  const subagentSelected = useSubagentPaneStore((state) => state.selected);
  const other = changesSelected || subagentSelected || otherTab;
  const views = all.filter((view) => view.chatId === chatId);
  const launcher =
    !other && chatId !== null && selectedId === launcherId(chatId);
  const selected =
    (!other && views.find((view) => view.id === selectedId)) || null;
  const seen = useRef(opened);
  useEffect(() => {
    if (opened > seen.current && !expanded && (selected || !selectedId))
      onExpandedChange?.(true);
    seen.current = opened;
  }, [expanded, onExpandedChange, opened, selected, selectedId]);
  return { views, selected, launcher };
}
