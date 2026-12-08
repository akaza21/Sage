import { useDraftShown } from "./shownAgentChat";
import { useEffect, useRef, type CSSProperties, type ReactNode } from "react";
import type { PreviewTargetRef } from "../../domain/previewProjection";

import { AgentChatOwnerScopeContext } from "../../shared/state/agentChatOwner";
import { AgentArtifactPane } from "../artifacts/AgentArtifactPane";
import { AgentChatPanes } from "./AgentChatPanes";
import { AgentToolsProvider } from "./AgentToolsProvider";
import { LeftSidebar } from "../navigation/LeftSidebar";
import { WorkbenchSidebarSplitter } from "../WorkbenchSidebarSplitter";
import {
  useNavigationFocusCarry,
  useNavigationOverlayDismiss,
} from "../navigation/useNavigationFocusCarry";
import { AgentNavigationPart } from "./agentTaskHeaderLazy";
import type { agentWorkbenchLayout } from "./agentWorkbenchLayout";

export default function AgentWorkbenchBodyView({
  layout,
  style,
  navigationCollapsed = false,
  onExpandNavigation,
  artifactExpanded,
  artifactMaximized,
  centerVisible,
  onArtifactMaximizedChange,
  onArtifactExpandedChange,
  onAgentLeftRailWidthChange,
  onAgentLeftRailWidthPreview,
  onAgentArtifactWidthChange,
  onAgentArtifactWidthPreview,
  onOpenArtifactInEditor,
  onOpenTerminal,
  onPreviewTargetChange,
  bottomPanel,
  artifactToggleSlot = null,
}: {
  /** The toolbar cell the right-pane toggle renders into. */
  artifactToggleSlot?: HTMLElement | null;
  layout: ReturnType<typeof agentWorkbenchLayout>;
  style: CSSProperties | undefined;
  drawerOpen: boolean;
  navigationCollapsed?: boolean;
  onExpandNavigation: () => void;
  artifactExpanded: boolean;
  artifactMaximized: boolean;
  centerVisible: boolean;
  onArtifactMaximizedChange: (maximized: boolean) => void;
  onArtifactExpandedChange: (expanded: boolean) => void;
  onAgentLeftRailWidthChange: (width: number) => void;
  onAgentLeftRailWidthPreview?: (
    width: number,
    splitter: HTMLDivElement,
  ) => void;
  onAgentArtifactWidthChange: (width: number) => void;
  onAgentArtifactWidthPreview?: (
    width: number,
    splitter: HTMLDivElement,
  ) => void;
  onOpenArtifactInEditor: (tabId: string) => void;
  onOpenTerminal?: () => void;
  bottomPanel?: ReactNode;
  onPreviewTargetChange?: (target: PreviewTargetRef | null) => void;
}) {
  const backgroundInert =
    layout.artifactModal || (artifactExpanded && artifactMaximized);
  const navigationOverlay = layout.navigationOverlay;
  const railDocked = navigationCollapsed && !navigationOverlay;
  const railRef = useNavigationFocusCarry(railDocked);
  useNavigationOverlayDismiss(navigationOverlay, onExpandNavigation);
  const draftShown = useDraftShown();
  // Opening a new-chat draft hides the right pane once; the toolbar toggle or
  // an explicit resource open can still show it afterward.
  const draftWasShown = useRef(draftShown);
  useEffect(() => {
    const opened = draftShown && !draftWasShown.current;
    draftWasShown.current = draftShown;
    if (opened) onArtifactExpandedChange(false);
  }, [draftShown, onArtifactExpandedChange]);
  return (
    <AgentChatOwnerScopeContext.Provider value>
      <AgentToolsProvider onOpenTerminal={onOpenTerminal}>
        <div
          className={`workbench__body${layout.artifactOverlay ? " workbench__body--artifact-overlay" : ""}${navigationOverlay ? " workbench__body--navigation-overlay" : ""}`}
          style={
            {
              ...style,
              "--agent-artifact-overlay-width": `${layout.artifactOverlayWidth}px`,
              "--agent-navigation-overlay-width": `${layout.navigationOverlayWidth}px`,
            } as CSSProperties
          }
        >
          {railDocked ? (
            <AgentNavigationPart
              part="AgentCollapsedNavigation"
              fallback={<div className="project-sidebar" aria-hidden="true" />}
              inert={backgroundInert}
              onExpand={onExpandNavigation}
              railRef={railRef}
            />
          ) : (
            <LeftSidebar inert={backgroundInert} railRef={railRef} />
          )}
          {layout.navigationResizable ? (
            <WorkbenchSidebarSplitter
              ariaLabel="Resize project and chat rail"
              side="leading"
              value={layout.leftRailWidth}
              width={layout.leftRailBounds}
              onPreview={onAgentLeftRailWidthPreview}
              onChange={onAgentLeftRailWidthChange}
            />
          ) : null}
          <div
            className="center-region"
            inert={!centerVisible}
            aria-hidden={!centerVisible || undefined}
          >
            <AgentChatPanes
              visible={centerVisible}
              compact={layout.compact}
              navigationCollapsed={navigationCollapsed}
            />
            {bottomPanel}
          </div>
          {!layout.artifactOverlay && artifactExpanded ? (
            <WorkbenchSidebarSplitter
              ariaLabel="Resize files & preview"
              side="trailing"
              value={layout.artifactWidth}
              width={layout.artifactBounds}
              onPreview={onAgentArtifactWidthPreview}
              onChange={onAgentArtifactWidthChange}
            />
          ) : null}
          {layout.artifactModal ? (
            <button
              className="agent-artifact-backdrop"
              type="button"
              tabIndex={-1}
              aria-label="Dismiss files & preview"
              onClick={() => onArtifactExpandedChange(false)}
            />
          ) : null}
          <AgentArtifactPane
            onPreviewTargetChange={onPreviewTargetChange}
            maximized={artifactMaximized}
            onMaximizedChange={onArtifactMaximizedChange}
            expanded={artifactExpanded}
            focusOnExpand={layout.artifactOverlay}
            modal={layout.artifactModal}
            overlayOnExpand={layout.artifactOverlayOnExpand}
            headerNode={artifactToggleSlot}
            onExpandedChange={onArtifactExpandedChange}
            onOpenInEditor={onOpenArtifactInEditor}
          />
        </div>
      </AgentToolsProvider>
    </AgentChatOwnerScopeContext.Provider>
  );
}
