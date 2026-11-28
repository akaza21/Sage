import { lazy, Suspense, useId, useMemo, useRef, useState } from "react";
import type * as OverviewChunk from "./AgentResourcesPopover";
import type { PreviewTargetRef } from "../domain/previewProjection";

import { useAgentArtifactAdmissionStore } from "../app/agentArtifactAdmissionStore";
import {
  agentArtifactFollowRecordFor,
  sameAgentArtifactTarget,
  useAgentArtifactFollowStore,
  type AgentArtifactTarget,
} from "../app/agentArtifactFollowStore";
import { closeSubagentTab, openSubagentTab } from "../app/openSubagentTab";
import { useWorkbenchStore } from "../app/store";
import { orderedTabs } from "../app/tabState";
import { AgentPreviewSurface } from "../features/preview/AgentPreviewSurface";
import { RetainedActivity } from "../ui/RetainedActivity";
import { useRetainedElement } from "../ui/useRetainedElement";
import {
  agentArtifactAdmitted,
  agentArtifactVisible,
} from "./agentArtifactAdmission";
import { AgentArtifactCollapsedPane } from "./AgentArtifactCollapsedPane";
import { AgentArtifactFocusGuard } from "./AgentArtifactFocusGuard";
import {
  AgentArtifactPaneControls,
  AgentBrowserPaneStatus,
} from "./AgentArtifactPaneControls";
import { showAgentPaneLauncher, useAgentPaneViewsFor } from "./agentPaneViews";
import { lazyParts } from "../features/chat/lazyParts";
import { activeArtifactForTarget } from "./agentArtifactTabPresentation";
import { useAgentChangesState } from "./agentChangesState";
import { agentPreviewControllerOwner } from "./agentPreviewControllerOwner";
import { artifactChipStatsForTab } from "./artifactChipStats";
import { loadSubagentSurface } from "./loadSubagentSurface";
import {
  renderFileOrDiffCanvas,
  renderRegisteredCanvas,
} from "./surfaceRegistry";
import {
  useAgentArtifactFollowLifecycle,
  useExpandOnNewArtifact,
  useFocusedBrowse,
  useSelectOpenedBrowserTab,
} from "./useAgentArtifactFollowLifecycle";
import { useAgentArtifactPaneFocus } from "./useAgentArtifactPaneFocus";
import { useFocusedArtifactPage } from "./useFocusedArtifactPage";
import { useAgentChangesPane, useChangesOnExpand } from "./useAgentChangesPane";
import { useSubagentPaneExpansion } from "./useSubagentPaneExpansion";

const SubagentSurface = lazy(() =>
  loadSubagentSurface().then((module) => ({
    default: module.SubagentSurface,
  })),
);
const TabsPart = lazyParts(() => import("./AgentArtifactTabStrip"));
// The launcher and Ask pill share the Overview card chunk.
const OverviewPart = lazyParts<typeof OverviewChunk>(
  () => import("./AgentResourcesPopover"),
);
const AgentArtifactHeader = lazy(() =>
  import("./AgentArtifactHeader").then((module) => ({
    default: module.AgentArtifactHeader,
  })),
);

const PANE_CANVAS = { readOnly: true, hostHeader: true };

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
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const userOpenedBrowserTabId = useWorkbenchStore(
    (state) => state.userOpenedBrowserTabId,
  );
  const activateTab = useWorkbenchStore((state) => state.activateTab);
  const closeTab = useWorkbenchStore((state) => state.closeTab);
  const paneRef = useRef<HTMLElement | null>(null);
  const [canvasNode, setCanvasNode] = useRetainedElement<HTMLDivElement>();
  const [localMaximized, setLocalMaximized] = useState(false);
  const maximized = suppliedMaximized ?? localMaximized;
  const setMaximized = (next: boolean) => {
    setLocalMaximized(next);
    onMaximizedChange?.(next);
  };
  const collapse = () => {
    setMaximized(false);
    onExpandedChange?.(false);
  };
  const edgeTriggerRef = useRef<HTMLButtonElement | null>(null);
  const onPaneKeyDown = useAgentArtifactPaneFocus({
    expanded,
    overlay: focusOnExpand,
    overlayOnExpand,
    modal,
    paneRef,
    triggerRef: edgeTriggerRef,
    onExpandedChange,
  });
  const paneId = useId();
  const admissions = useAgentArtifactAdmissionStore(
    (state) => state.admissions,
  );
  const followRecords = useAgentArtifactFollowStore((state) => state.records);
  const {
    subagentSelectedState,
    subagentOpenSeq,
    project,
    projectGeneration,
    nativeTransitionEpoch,
    projectTransitioning,
    focusedChatId,
    focusedPage,
    focusedScope,
    focusedPageValid,
    focusedOwner,
    openSubagentTabs,
    activeSubagentTab,
    subagentTarget,
    subagentItemId,
  } = useFocusedArtifactPage();
  const changes = useAgentChangesPane(
    focusedOwner,
    projectGeneration,
    expanded,
    onExpandedChange,
    projectTransitioning ? null : (project?.id ?? null),
    focusedChatId,
    focusedPageValid && focusedPage?.currentSessionId === null,
  );
  const paneViews = useAgentPaneViewsFor(
    focusedChatId,
    expanded,
    onExpandedChange,
  );
  const viewSelected = paneViews.selected !== null || paneViews.launcher;
  const subagentSelected =
    !changes.selected && subagentTarget !== null && subagentSelectedState;
  const otherSelected = changes.selected || subagentSelected || viewSelected;
  useSubagentPaneExpansion({
    expanded,
    selected: subagentSelected,
    openSeq: subagentOpenSeq,
    onExpandedChange,
  });
  const artifacts = useMemo(
    () =>
      orderedTabs(tabs).filter((tab) =>
        agentArtifactVisible({
          tabId: tab.id,
          kind: tab.kind,
          admissions,
          focusedOwner,
          hasFocusedChatStats:
            artifactChipStatsForTab(tab, focusedOwner ? focusedPage : null) !=
            null,
        }),
      ),
    [admissions, focusedOwner, focusedPage, tabs],
  );
  const { browseOwner, browseSession } = useFocusedBrowse(focusedOwner);
  const previewOpen = browseSession !== null;
  const availableTargets = useMemo<AgentArtifactTarget[]>(
    () => [
      ...artifacts.map((tab) => ({ kind: "tab" as const, tabId: tab.id })),
      ...(focusedOwner !== null && previewOpen
        ? [{ kind: "preview" as const }]
        : []),
    ],
    [artifacts, focusedOwner, previewOpen],
  );
  const record = agentArtifactFollowRecordFor(followRecords, focusedOwner);
  const activeWorkbenchArtifact = artifacts.find(
    ({ id }) => id === activeTabId,
  );
  const latestArtifact = artifacts.at(-1);
  const defaultTarget: AgentArtifactTarget | null = activeWorkbenchArtifact
    ? { kind: "tab", tabId: activeWorkbenchArtifact.id }
    : previewOpen
      ? { kind: "preview" }
      : latestArtifact
        ? { kind: "tab", tabId: latestArtifact.id }
        : null;
  const selectedTarget = record
    ? (availableTargets.find((target) =>
        sameAgentArtifactTarget(target, record.selected),
      ) ?? null)
    : defaultTarget;
  const previewSelected = !otherSelected && selectedTarget?.kind === "preview";
  const previewControllerOwner = agentPreviewControllerOwner({
    browseOwner,
    focusedOwner,
    focusedPage,
    focusedScope,
    nativeTransitionEpoch,
    projectGeneration,
  });
  const previewController = (
    <AgentPreviewSurface
      onTargetChange={onPreviewTargetChange}
      key={JSON.stringify(Object.values(previewControllerOwner ?? {}))}
      owner={previewControllerOwner}
      browseOwner={browseOwner}
      selected={previewSelected}
      visible={expanded && previewSelected}
      container={canvasNode}
    />
  );
  const activeArtifact = otherSelected
    ? null
    : activeArtifactForTarget(artifacts, selectedTarget);
  const activeArtifactAdmitted = Boolean(
    activeArtifact &&
    agentArtifactAdmitted(admissions, focusedOwner, activeArtifact.id),
  );
  const selectedPosition = availableTargets.findIndex((target) =>
    sameAgentArtifactTarget(target, selectedTarget),
  );
  const stepArtifact = (direction: -1 | 1) => {
    if (!focusedOwner || selectedPosition < 0) return;
    const target = availableTargets[selectedPosition + direction];
    if (!target) return;
    useAgentArtifactFollowStore.getState().pin(focusedOwner, target);
    if (target.kind === "tab") void activateTab(target.tabId);
  };
  const focusedRuntimeEpoch =
    focusedPage?.sessions.find(
      (session) => session.id === focusedOwner?.sessionId,
    )?.runtimeEpoch ?? null;

  useAgentArtifactFollowLifecycle({
    availableTargets,
    browseSession,
    browseOwnerChatId: browseOwner?.chatId ?? null,
    focusedOwner,
  });
  useSelectOpenedBrowserTab({
    artifacts,
    activeTabId,
    userOpenedBrowserTabId,
    focusedOwner,
  });

  const hasResources =
    changes.open ||
    artifacts.length > 0 ||
    previewOpen ||
    openSubagentTabs.length > 0 ||
    paneViews.views.length > 0;
  useChangesOnExpand(expanded, !hasResources, changes.owner, projectGeneration);
  useExpandOnNewArtifact({
    artifacts,
    previewOpen,
    browseRevision: browseSession?.revision ?? 0,
    focusedOwner,
    expanded,
    onExpandedChange,
  });

  return (
    <div className="agent-artifact-surface" onKeyDown={onPaneKeyDown}>
      <AgentArtifactCollapsedPane
        expanded={expanded}
        count={
          artifacts.length + (previewOpen ? 1 : 0) + (changes.open ? 1 : 0)
        }
        subagentPage={subagentItemId ? focusedPage : null}
        subagentItemId={subagentItemId ?? undefined}
        edgeTriggerRef={edgeTriggerRef}
        onExpand={() => onExpandedChange?.(true)}
        onCollapse={collapse}
        paneId={paneId}
        overlay={overlayOnExpand}
        headerNode={headerNode}
      />
      <RetainedActivity visible={expanded}>
        <aside
          id={paneId}
          ref={paneRef}
          role={focusOnExpand ? "dialog" : undefined}
          aria-modal={modal || undefined}
          className={`agent-artifact-pane surface surface--card${
            hasResources ? "" : " agent-artifact-pane--empty"
          }${activeArtifact && activeArtifact.kind !== "browser" ? " agent-artifact-pane--with-header" : ""}${maximized ? " agent-artifact-pane--maximized" : ""}`}
          aria-label="Agent artifacts"
          data-owner-project-id={focusedOwner?.projectId}
          data-owner-chat-id={focusedOwner?.chatId}
          data-owner-session-id={focusedOwner?.sessionId}
          data-owner-runtime-epoch={focusedRuntimeEpoch ?? undefined}
          tabIndex={focusOnExpand ? -1 : undefined}
        >
          <AgentArtifactFocusGuard active={focusOnExpand} paneRef={paneRef} />
          <header className="agent-artifact-pane__header">
            {hasResources ? (
              <TabsPart
                part="AgentArtifactTabStrip"
                views={paneViews.views}
                selectedViewId={paneViews.selected?.id ?? null}
                artifacts={artifacts}
                selectedTarget={otherSelected ? null : selectedTarget}
                changesTab={changes.tab}
                focusedOwner={focusedOwner}
                focusedPage={focusedPage}
                previewSelected={previewSelected}
                previewOpen={previewOpen}
                subagentTabs={openSubagentTabs}
                selectedSubagentKey={activeSubagentTab?.key ?? null}
                subagentSelected={subagentSelected}
                onSelectSubagentTab={openSubagentTab}
                onCloseSubagentTab={closeSubagentTab}
                record={record}
                availableTargets={availableTargets}
                activateTab={activateTab}
                closeTab={closeTab}
              />
            ) : null}
            <AgentArtifactPaneControls
              disabled={!focusedChatId}
              launcherOpen={paneViews.launcher}
              onNewTab={() =>
                focusedChatId && showAgentPaneLauncher(focusedChatId)
              }
              maximized={maximized}
              onMaximizedChange={setMaximized}
              onCollapse={collapse}
            />
          </header>
          {activeArtifact && activeArtifact.kind !== "browser" ? (
            <Suspense fallback={null}>
              <AgentArtifactHeader
                key={activeArtifact.id}
                tab={activeArtifact}
                admitted={activeArtifactAdmitted}
                page={focusedOwner ? focusedPage : null}
                position={selectedPosition}
                total={availableTargets.length}
                onStep={stepArtifact}
                onOpenInEditor={() => onOpenInEditor?.(activeArtifact.id)}
              />
            </Suspense>
          ) : null}
          <div ref={setCanvasNode} className="agent-artifact-pane__canvas">
            <AgentBrowserPaneStatus />
            {changes.surface}
            {subagentSelected && focusedPage && subagentTarget ? (
              <Suspense fallback={<p role="status">Loading subagent view…</p>}>
                <SubagentSurface
                  page={focusedPage}
                  projectGeneration={String(nativeTransitionEpoch)}
                  itemId={subagentTarget.itemId}
                  agentKey={subagentTarget.agentKey}
                  maximized={maximized}
                  onToggleFullView={() => setMaximized(!maximized)}
                />
              </Suspense>
            ) : null}
            {!previewSelected && activeArtifact
              ? activeArtifact.kind === "browser"
                ? renderRegisteredCanvas("browser", activeArtifact)
                : renderFileOrDiffCanvas(activeArtifact, PANE_CANVAS)
              : null}
            {paneViews.selected ? (
              <OverviewPart
                part="AgentPaneViewCanvas"
                view={paneViews.selected}
              />
            ) : null}
            {paneViews.launcher ||
            (!otherSelected && !previewSelected && !activeArtifact) ? (
              <OverviewPart part="AgentPaneLauncher" chatId={focusedChatId} />
            ) : null}
          </div>
          {maximized && focusedChatId ? (
            <OverviewPart
              part="AgentPaneAskPill"
              chatId={focusedChatId}
              onRestore={() => setMaximized(false)}
            />
          ) : null}
          <AgentArtifactFocusGuard active={focusOnExpand} paneRef={paneRef} />
        </aside>
      </RetainedActivity>
      {previewController}
    </div>
  );
}
