import {
  Suspense,
  useLayoutEffect,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import {
  closeSubagentTab,
  openSubagentTab,
} from "../../app/chat/agentArtifactOwnerCurrent";
import { useAgentArtifactPaneFocus } from "./useAgentArtifactPaneFocus";
import type {
  AgentArtifactFollowRecord,
  AgentArtifactTarget,
} from "../../app/chat/agentArtifactFollowStore";
import type {
  SubagentPaneTab,
  SubagentPaneTarget,
} from "../../app/subagentPaneStore";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import type { WorkbenchTab } from "../../domain/workbench";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { RetainedActivity } from "../../ui/QuestionBadgeIcon";
import {
  AgentArtifactPaneControls,
  AgentBrowserPaneStatus,
} from "./AgentArtifactPaneControls";
import { GitCompareArrows, X } from "../../ui/leanIcons";
import { AgentChangesView } from "./AgentChangesViews";
import type * as OverviewChunk from "../agent/AgentResourcesPopover";
import {
  showAgentPaneLauncher,
  type AgentPaneView,
} from "../../shared/state/agentPaneViews";
import { loadSubagentSurface } from "./AgentPaneViewCanvas";
import {
  renderFileOrDiffCanvas,
  renderRegisteredCanvas,
} from "../surfaceRegistry";

const SubagentPart = lazyParts(loadSubagentSurface);
const OverviewPart = lazyParts<typeof OverviewChunk>(
  () => import("../agent/AgentResourcesPopover"),
);
const HeaderPart = lazyParts(() => import("./AgentArtifactHeader"));
const PANE_CANVAS = { readOnly: true, hostHeader: true };

export interface AgentArtifactExpandedViewProps {
  expanded: boolean;
  paneId: string;
  paneRef: RefObject<HTMLElement | null>;
  paneKeyDownRef?: RefObject<
    ((event: KeyboardEvent<HTMLElement>) => void) | null
  >;
  triggerRef: RefObject<HTMLButtonElement | null>;
  overlayOnExpand: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  focusOnExpand: boolean;
  modal: boolean;
  hasResources: boolean;
  activeArtifact: WorkbenchTab | null;
  activeArtifactAdmitted: boolean;
  maximized: boolean;
  setMaximized: (next: boolean) => void;
  focusedOwner: AgentArtifactOwner | null;
  focusedRuntimeEpoch: string | null;
  focusedChatId: string | null;
  focusedPage: AcpChatPage | null;
  nativeTransitionEpoch: number;
  selectedPosition: number;
  availableTargets: readonly AgentArtifactTarget[];
  stepArtifact: (direction: -1 | 1) => void;
  onOpenInEditor?: (tabId: string) => void;
  setCanvasNode: (node: HTMLDivElement | null) => void;
  projectGeneration: number;
  changesOpen: boolean;
  changesSelected: boolean;
  onSelectChanges: () => void;
  onCloseChanges: () => void;
  views: readonly AgentPaneView[];
  selectedViewId: string | null;
  launcherOpen: boolean;
  selectedView: AgentPaneView | null;
  artifacts: readonly WorkbenchTab[];
  selectedTarget: AgentArtifactTarget | null;
  otherSelected: boolean;
  previewSelected: boolean;
  previewOpen: boolean;
  openSubagentTabs: readonly SubagentPaneTab[];
  activeSubagentTab: SubagentPaneTab | null;
  subagentSelected: boolean;
  subagentTarget: SubagentPaneTarget | null;
  record: AgentArtifactFollowRecord | null;
  activateTab: (tabId: string) => Promise<void>;
  closeTab: (tabId: string) => void;
  renderTabStrip: (props: {
    views: readonly AgentPaneView[];
    selectedViewId: string | null;
    artifacts: readonly WorkbenchTab[];
    selectedTarget: AgentArtifactTarget | null;
    changesTab: ReactNode;
    focusedOwner: AgentArtifactOwner | null;
    focusedPage: AcpChatPage | null;
    previewSelected: boolean;
    previewOpen: boolean;
    subagentTabs: readonly SubagentPaneTab[];
    selectedSubagentKey: string | null;
    subagentSelected: boolean;
    onSelectSubagentTab: (target: SubagentPaneTarget) => void;
    onCloseSubagentTab: (target: SubagentPaneTarget) => void;
    record: AgentArtifactFollowRecord | null;
    availableTargets: readonly AgentArtifactTarget[];
    activateTab: (tabId: string) => Promise<void>;
    closeTab: (tabId: string) => void;
  }) => ReactNode;
}

export function AgentArtifactExpandedView(
  props: AgentArtifactExpandedViewProps,
) {
  const {
    expanded,
    paneId,
    paneRef,
    paneKeyDownRef,
    triggerRef,
    overlayOnExpand,
    onExpandedChange,
    focusOnExpand,
    modal,
    hasResources,
    activeArtifact,
    activeArtifactAdmitted,
    maximized,
    setMaximized,
    focusedOwner,
    focusedRuntimeEpoch,
    focusedChatId,
    focusedPage,
    nativeTransitionEpoch,
    selectedPosition,
    availableTargets,
    stepArtifact,
    onOpenInEditor,
    setCanvasNode,
    projectGeneration,
    changesOpen,
    changesSelected,
    onSelectChanges,
    onCloseChanges,
    views,
    selectedViewId,
    launcherOpen,
    selectedView,
    artifacts,
    selectedTarget,
    otherSelected,
    previewSelected,
    previewOpen,
    openSubagentTabs,
    activeSubagentTab,
    subagentSelected,
    subagentTarget,
    record,
    activateTab,
    closeTab,
    renderTabStrip,
  } = props;
  const onPaneKeyDown = useAgentArtifactPaneFocus({
    expanded,
    overlay: focusOnExpand,
    overlayOnExpand,
    modal,
    paneRef,
    triggerRef,
    onExpandedChange,
  });
  useLayoutEffect(() => {
    if (!paneKeyDownRef) return;
    paneKeyDownRef.current = onPaneKeyDown;
    return () => {
      paneKeyDownRef.current = null;
    };
  }, [onPaneKeyDown, paneKeyDownRef]);
  const focusGuard = focusOnExpand ? (
    <span
      className="agent-artifact-pane__focus-guard"
      data-artifact-focus-guard
      tabIndex={0}
      aria-hidden="true"
      onFocus={() => paneRef.current?.focus()}
    />
  ) : null;

  return (
    <RetainedActivity visible={expanded}>
      <aside
        id={paneId}
        ref={paneRef}
        onKeyDown={paneKeyDownRef ? undefined : onPaneKeyDown}
        role={focusOnExpand ? "dialog" : undefined}
        aria-modal={modal || undefined}
        className={`agent-artifact-pane surface surface--card${activeArtifact && activeArtifact.kind !== "browser" ? " agent-artifact-pane--with-header" : ""}${maximized ? " agent-artifact-pane--maximized" : ""}`}
        aria-label="Files & preview"
        data-owner-project-id={focusedOwner?.projectId}
        data-owner-chat-id={focusedOwner?.chatId}
        data-owner-session-id={focusedOwner?.sessionId}
        data-owner-runtime-epoch={focusedRuntimeEpoch ?? undefined}
        tabIndex={focusOnExpand ? -1 : undefined}
      >
        {focusGuard}
        <header className="agent-artifact-pane__header">
          {hasResources
            ? renderTabStrip({
                views,
                selectedViewId,
                artifacts,
                selectedTarget: otherSelected ? null : selectedTarget,
                changesTab: changesOpen ? (
                  <ChangesTab
                    selected={changesSelected}
                    select={onSelectChanges}
                    close={onCloseChanges}
                  />
                ) : null,
                focusedOwner,
                focusedPage,
                previewSelected,
                previewOpen,
                subagentTabs: openSubagentTabs,
                selectedSubagentKey: activeSubagentTab?.key ?? null,
                subagentSelected,
                onSelectSubagentTab: openSubagentTab,
                onCloseSubagentTab: closeSubagentTab,
                record,
                availableTargets,
                activateTab,
                closeTab,
              })
            : null}
          <AgentArtifactPaneControls
            disabled={!focusedChatId}
            focusedChatId={focusedChatId}
            launcherOpen={launcherOpen}
            onNewTab={() =>
              focusedChatId && showAgentPaneLauncher(focusedChatId)
            }
            maximized={maximized}
            onMaximizedChange={setMaximized}
          />
        </header>
        {activeArtifact && activeArtifact.kind !== "browser" ? (
          <HeaderPart
            part="AgentArtifactHeader"
            key={activeArtifact.id}
            tab={activeArtifact}
            admitted={activeArtifactAdmitted}
            page={focusedOwner ? focusedPage : null}
            position={selectedPosition}
            total={availableTargets.length}
            onStep={stepArtifact}
            onOpenInEditor={() => onOpenInEditor?.(activeArtifact.id)}
          />
        ) : null}
        <div ref={setCanvasNode} className="agent-artifact-pane__canvas">
          <AgentBrowserPaneStatus />
          {changesSelected ? (
            <AgentChangesView
              key={`${projectGeneration}:${focusedChatId}:${focusedOwner?.sessionId}`}
              chatId={focusedChatId}
            />
          ) : null}
          {subagentSelected && focusedPage && subagentTarget ? (
            <Suspense
              fallback={
                <p role="status" className="load-delay">
                  Loading subagent view…
                </p>
              }
            >
              <SubagentPart
                part="SubagentSurface"
                page={focusedPage}
                projectGeneration={String(nativeTransitionEpoch)}
                itemId={subagentTarget.itemId}
                agentKey={subagentTarget.agentKey}
              />
            </Suspense>
          ) : null}
          {!previewSelected && activeArtifact
            ? activeArtifact.kind === "browser"
              ? renderRegisteredCanvas("browser", activeArtifact)
              : renderFileOrDiffCanvas(activeArtifact, PANE_CANVAS)
            : null}
          {selectedView ? (
            <OverviewPart
              part="AgentPaneViewCanvas"
              view={selectedView}
              maximized={maximized}
              onToggleFullView={() => setMaximized(!maximized)}
              onRestorePane={() => setMaximized(false)}
            />
          ) : null}
          {launcherOpen ||
          (!otherSelected && !previewSelected && !activeArtifact) ? (
            <OverviewPart
              part="AgentPaneLauncher"
              chatId={focusedChatId}
              onCloseEmptyPane={
                hasResources ? undefined : () => onExpandedChange?.(false)
              }
            />
          ) : null}
        </div>
        {maximized && focusedChatId ? (
          <OverviewPart
            part="AgentPaneAskPill"
            chatId={focusedChatId}
            onRestore={() => setMaximized(false)}
          />
        ) : null}
        {focusGuard}
      </aside>
    </RetainedActivity>
  );
}

function ChangesTab({
  selected,
  select,
  close,
}: {
  selected: boolean;
  select: () => void;
  close: () => void;
}) {
  return (
    <div
      className={`tab ${selected ? "tab--active" : ""}`}
      role="presentation"
      data-resource-kind="changes"
    >
      <button
        className="tab__activate"
        type="button"
        role="tab"
        aria-selected={selected}
        aria-label="Changes"
        onClick={select}
      >
        <GitCompareArrows size={16} aria-hidden="true" />
        <span className="tab__basename">Changes</span>
      </button>
      <button
        className="tab__close"
        type="button"
        aria-label="Close Changes"
        onClick={close}
      >
        <X size={14} aria-hidden="true" />
      </button>
    </div>
  );
}
