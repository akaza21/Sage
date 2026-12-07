import { useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import type { PreviewTargetRef } from "../domain/previewProjection";
import { useAgentArtifactAdmissionStore } from "../app/agentArtifactAdmissionStore";
import {
  agentArtifactFollowRecordFor,
  sameAgentArtifactTarget,
  useAgentArtifactFollowStore,
  type AgentArtifactTarget,
} from "../app/agentArtifactFollowStore";
import { useWorkbenchStore } from "../app/store";
import { useBrowserSlice } from "../features/browser/state/selectors";
import { useRetainedElement } from "../ui/useRetainedElement";
import { agentArtifactAdmitted } from "./agentArtifactAdmission";
import { AgentArtifactCollapsedPane } from "./AgentArtifactCollapsedPane";
import { useAgentPaneViewsFor } from "./useAgentPaneViewsFor";
import { lazyParts } from "../ui/lazyPartsFactory";
import { agentPreviewControllerOwner } from "./agentPreviewControllerOwner";
import {
  useAgentArtifactFollowLifecycle,
  useFocusedBrowse,
} from "./useAgentArtifactFollowLifecycle";
import {
  useFocusedArtifactPage,
  visibleAgentArtifacts,
} from "./useFocusedArtifactPage";
import { useAgentChangesPane, useChangesOnExpand } from "./useAgentChangesPane";

const PreviewPart = lazyParts(
  () => import("../features/preview/AgentPreviewSurface"),
);
const TabsPart = lazyParts(() => import("./AgentArtifactTabStrip"));

export function AgentArtifactPane({
  expanded = true,
  focusOnExpand = false,
  modal = false,
  overlayOnExpand = focusOnExpand,
  onExpandedChange,
  onOpenInEditor,
  headerNode,
  onMaximizedChange,
  onPreviewTargetChange,
  maximized: suppliedMaximized,
}: {
  expanded?: boolean;
  focusOnExpand?: boolean;
  modal?: boolean;
  overlayOnExpand?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  onOpenInEditor?: (tabId: string) => void;
  headerNode?: HTMLElement | null;
  onMaximizedChange?: (maximized: boolean) => void;
  onPreviewTargetChange?: (target: PreviewTargetRef | null) => void;
  maximized?: boolean;
} = {}) {
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const userOpenedBrowserTabId = useBrowserSlice(
    (s) => s.userOpenedBrowserTabId,
  );
  const { activateTab, closeTab } = useWorkbenchStore.getState();
  const paneRef = useRef<HTMLElement | null>(null);
  const paneKeyDownRef = useRef<
    ((event: KeyboardEvent<HTMLElement>) => void) | null
  >(null);
  const edgeTriggerRef = useRef<HTMLButtonElement | null>(null);
  const paneId = useId();
  const [canvasNode, setCanvasNode] = useRetainedElement<HTMLDivElement>();
  const [everExpanded, setEverExpanded] = useState(expanded);
  if (expanded && !everExpanded) setEverExpanded(true);
  const [localMaximized, setLocalMaximized] = useState(false);
  const maximized = suppliedMaximized ?? localMaximized;
  const setMaximized = (next: boolean) => {
    setLocalMaximized(next);
    onMaximizedChange?.(next);
  };
  const admissions = useAgentArtifactAdmissionStore((s) => s.admissions);
  const followRecords = useAgentArtifactFollowStore((s) => s.records);
  const page = useFocusedArtifactPage();
  const {
    project,
    projectGeneration,
    nativeTransitionEpoch,
    projectTransitioning,
    focusedChatId,
    focusedPage,
    focusedScope,
    validPage,
    focusedOwner,
    openSubagentTabs,
    activeSubagentTab,
    subagentTarget,
    subagentItemId,
  } = page;
  const changes = useAgentChangesPane(
    focusedOwner,
    projectGeneration,
    expanded,
    onExpandedChange,
    projectTransitioning ? null : (project?.id ?? null),
    focusedChatId,
    validPage?.currentSessionId === null,
  );
  const paneViews = useAgentPaneViewsFor(
    focusedChatId,
    expanded,
    onExpandedChange,
  );
  const subagentSelected =
    !changes.selected && subagentTarget !== null && page.subagentSelectedState;
  const otherSelected =
    changes.selected ||
    subagentSelected ||
    paneViews.selected !== null ||
    paneViews.launcher;
  const artifacts = useMemo(
    () =>
      visibleAgentArtifacts(
        tabs,
        admissions,
        focusedOwner,
        focusedPage,
        focusedChatId,
      ),
    [admissions, focusedChatId, focusedOwner, focusedPage, tabs],
  );
  const { browseOwner, browseSession } = useFocusedBrowse(focusedOwner);
  const previewOpen = browseSession !== null;
  const availableTargets = useMemo<AgentArtifactTarget[]>(
    () => [
      ...artifacts.map((t) => ({ kind: "tab" as const, tabId: t.id })),
      ...(focusedOwner && previewOpen ? [{ kind: "preview" as const }] : []),
    ],
    [artifacts, focusedOwner, previewOpen],
  );
  const record = agentArtifactFollowRecordFor(followRecords, focusedOwner);
  const fallbackTab =
    artifacts.find(({ id }) => id === activeTabId) ??
    (previewOpen ? null : artifacts.at(-1));
  const fallbackTarget: AgentArtifactTarget | null = fallbackTab
    ? { kind: "tab", tabId: fallbackTab.id }
    : previewOpen
      ? { kind: "preview" }
      : null;
  const selectedTarget =
    record?.selected === null
      ? null
      : ((record &&
          availableTargets.find((t) =>
            sameAgentArtifactTarget(t, record.selected),
          )) ??
        fallbackTarget);
  const previewSelected = !otherSelected && selectedTarget?.kind === "preview";
  const previewOwner = agentPreviewControllerOwner({
    browseOwner,
    focusedOwner,
    focusedPage,
    focusedScope,
    nativeTransitionEpoch,
    projectGeneration,
  });
  const activeArtifact =
    !otherSelected && selectedTarget?.kind === "tab"
      ? (artifacts.find((a) => a.id === selectedTarget.tabId) ?? null)
      : null;
  const selectedPosition = availableTargets.findIndex((t) =>
    sameAgentArtifactTarget(t, selectedTarget),
  );
  const stepArtifact = (dir: -1 | 1) => {
    const target = availableTargets[selectedPosition + dir];
    if (!focusedOwner || selectedPosition < 0 || !target) return;
    useAgentArtifactFollowStore.getState().pin(focusedOwner, target);
    if (target.kind === "tab") void activateTab(target.tabId);
  };
  const hasResources = Boolean(
    changes.open ||
    artifacts.length ||
    previewOpen ||
    openSubagentTabs.length ||
    paneViews.views.length ||
    page.chatArtifacts.length,
  );
  useAgentArtifactFollowLifecycle({
    availableTargets,
    artifacts,
    activeTabId,
    userOpenedBrowserTabId,
    browseSession,
    browseOwnerChatId: browseOwner?.chatId ?? null,
    focusedOwner,
    focusedChatId,
    hasResources,
    projectGeneration,
    projectTransitioning,
    expanded,
    onExpandedChange,
    subagentSelected,
    subagentOpenSeq: page.subagentOpenSeq,
  });
  useChangesOnExpand(expanded, !hasResources, changes.owner, projectGeneration);

  return (
    <div
      className="agent-artifact-surface"
      onKeyDown={(event) => paneKeyDownRef.current?.(event)}
    >
      <AgentArtifactCollapsedPane
        expanded={expanded}
        count={
          artifacts.length + (previewOpen ? 1 : 0) + (changes.open ? 1 : 0)
        }
        subagentPage={subagentItemId ? focusedPage : null}
        subagentItemId={subagentItemId ?? undefined}
        edgeTriggerRef={edgeTriggerRef}
        onExpand={() => onExpandedChange?.(true)}
        onCollapse={() => {
          setMaximized(false);
          onExpandedChange?.(false);
        }}
        paneId={paneId}
        overlay={overlayOnExpand}
        headerNode={headerNode}
      />
      {everExpanded ? (
        <TabsPart
          part="AgentArtifactExpandedView"
          expanded={expanded}
          paneId={paneId}
          paneRef={paneRef}
          paneKeyDownRef={paneKeyDownRef}
          triggerRef={edgeTriggerRef}
          overlayOnExpand={overlayOnExpand}
          onExpandedChange={onExpandedChange}
          focusOnExpand={focusOnExpand}
          modal={modal}
          hasResources={hasResources}
          activeArtifact={activeArtifact}
          activeArtifactAdmitted={Boolean(
            activeArtifact &&
            agentArtifactAdmitted(admissions, focusedOwner, activeArtifact.id),
          )}
          maximized={maximized}
          setMaximized={setMaximized}
          focusedOwner={focusedOwner}
          focusedRuntimeEpoch={
            focusedPage?.sessions.find((s) => s.id === focusedOwner?.sessionId)
              ?.runtimeEpoch ?? null
          }
          focusedChatId={focusedChatId}
          focusedPage={focusedPage}
          nativeTransitionEpoch={nativeTransitionEpoch}
          selectedPosition={selectedPosition}
          availableTargets={availableTargets}
          stepArtifact={stepArtifact}
          onOpenInEditor={onOpenInEditor}
          setCanvasNode={setCanvasNode}
          projectGeneration={projectGeneration}
          changesOpen={changes.open}
          changesSelected={changes.selected}
          onSelectChanges={changes.select}
          onCloseChanges={changes.close}
          views={paneViews.views}
          selectedViewId={paneViews.selected?.id ?? null}
          launcherOpen={paneViews.launcher}
          selectedView={paneViews.selected}
          artifacts={artifacts}
          selectedTarget={selectedTarget}
          otherSelected={otherSelected}
          previewSelected={previewSelected}
          previewOpen={previewOpen}
          openSubagentTabs={openSubagentTabs}
          activeSubagentTab={activeSubagentTab}
          subagentSelected={subagentSelected}
          subagentTarget={subagentTarget}
          record={record}
          activateTab={activateTab}
          closeTab={closeTab}
        />
      ) : null}
      {previewOwner || browseOwner || previewSelected ? (
        <PreviewPart
          part="AgentPreviewSurface"
          onTargetChange={onPreviewTargetChange}
          key={JSON.stringify(Object.values(previewOwner ?? {}))}
          owner={previewOwner}
          browseOwner={browseOwner}
          selected={previewSelected}
          visible={expanded && previewSelected}
          container={canvasNode}
        />
      ) : null}
    </div>
  );
}
