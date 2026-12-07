import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { pinnedAgentChatOwner } from "../app/chat/agentChatOwner";
import { useEditorSettingsStore } from "../app/editor/editorSettingsStore";
import { useSessionAccessModeStore } from "../app/chat/sessionAccessModeStore";
import { useWorkbenchStore } from "../app/store";
import { useUiAppearanceStore } from "../app/uiAppearanceStore";
import { usePreviewTargetLifetime } from "../features/preview/usePreviewTargetLifetime";
import { useQuickOpenStore } from "../features/quickOpen/quickOpenState";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { assertFeatureAdaptersRegistered } from "../shared/state/featureAdapters";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { useDocumentVisible } from "../ui/useRetainedElement";
import { useRetainedElement } from "../ui/useRetainedElement";
import { whenIdle } from "../ui/useRetainedElement";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import "./agent/harness-browser-mode.css";
import { registerWorkbenchSurfaces } from "./registeredSurfaces";
import { registerShellWorkbenchSlots } from "./registerShellWorkbenchSlots";
import { AgentChatToolbarContext } from "./agent/AgentChatRuntimeContext";
import { WorkbenchNotices } from "./chrome/StatusBar";
import { StatusBar } from "./chrome/StatusBar";
import { TitleBar } from "./chrome/TitleBar";
import { useAgentDesktopSidebarWidths } from "./agent/useAgentDesktopSidebarWidths";
import { useCompactWorkbenchLayout } from "./useCompactWorkbenchLayout";
import { useHistoryKeys } from "./chrome/useHistoryKeys";
import { useRepositoryAutoRefresh } from "./useRepositoryAutoRefresh";
import { useNotificationNavigation } from "./useTurnNotifications";
import { useWorkbenchKeys, useTerminalDock } from "./useWorkbenchKeys";
import "./workbench-window-mode.css";
import {
  AgentCenterKeeper,
  EditorContinuityKeeper,
  RendererRecreationPacketCollector,
} from "./WorkbenchContinuity";
import {
  readWorkbenchLayout,
  writeWorkbenchLayout,
} from "./workbenchLayoutStorage";
import { EDITOR_ACTIVITY_BAR_WIDTH } from "./workbenchSidebarResize";
import { WorkbenchEditorBody } from "./WorkbenchEditorBody";
import {
  DEFAULT_WORKBENCH_WINDOW_MODE,
  EDITOR_CANVAS_KINDS,
  isCompactDrawerOpen,
  registerAgentRightPaneController,
  syncWorkbenchWindowMode,
  type WorkbenchWindowMode,
} from "../shared/state/workbenchWindowMode";

registerWorkbenchSurfaces();
registerShellWorkbenchSlots();
assertFeatureAdaptersRegistered();

const loadAgentWorkbenchBody = () => import("./agent/AgentWorkbenchBody");
const loadRailStatus = () => import("./navigation/useAgentRailStatus");
const loadQuickOpenHost = () => import("../features/quickOpen/QuickOpenHost");
const loadDirtyTabDialog = () => import("./tabs/DirtyTabDialog");
const loadTerminalDock = () => import("./terminal/TerminalDockShell");
const loadAgentSettings = () =>
  import("../features/settings/AgentSettingsSurface");

const workbenchGeometryStyle = {
  "--editor-activity-width": `${EDITOR_ACTIVITY_BAR_WIDTH}px`,
} as CSSProperties;

export function Workbench() {
  const onPreviewTargetChange = usePreviewTargetLifetime();
  const agentSettingsPage = useAgentSettingsState(
    (state) => state.page !== null,
  );
  const sidebarOpen = useWorkbenchStore((state) => state.sidebarOpen);
  const pendingClose = useWorkbenchStore((state) => state.pendingCloseTabId);
  const hasEditorTabs = useWorkbenchStore((state) =>
    state.tabs.some((tab) =>
      (EDITOR_CANVAS_KINDS as readonly string[]).includes(tab.kind),
    ),
  );
  const compact = useCompactWorkbenchLayout();
  const [initialLayout] = useState(readWorkbenchLayout);
  const [windowMode, setWindowMode] = useState<WorkbenchWindowMode>(
    initialLayout.windowMode ?? DEFAULT_WORKBENCH_WINDOW_MODE,
  );
  const [agentVisited, setAgentVisited] = useState(windowMode === "agent");
  if (windowMode === "agent" && !agentVisited) setAgentVisited(true);
  const documentVisible = useDocumentVisible();
  const [agentArtifactExpanded, changeAgentArtifact] = useState(false);
  const [artifactMaximized, setArtifactMaximized] = useState(false);
  if (!agentArtifactExpanded && artifactMaximized) setArtifactMaximized(false);
  const rightPaneStateRef = useRef({
    expanded: agentArtifactExpanded,
    maximized: artifactMaximized,
  });
  useEffect(() => {
    rightPaneStateRef.current = {
      expanded: agentArtifactExpanded,
      maximized: artifactMaximized,
    };
  }, [agentArtifactExpanded, artifactMaximized]);
  useEffect(() => syncWorkbenchWindowMode(windowMode), [windowMode]);
  useEffect(
    () =>
      registerAgentRightPaneController({
        read: () => rightPaneStateRef.current,
        restore: ({ expanded, maximized }) => {
          changeAgentArtifact(expanded);
          setArtifactMaximized(expanded && maximized);
        },
      }),
    [],
  );
  // The docked preference survives the auto-hidden band; the overlay does not.
  const [navigationCollapsed, setNavigationCollapsed] = useState(false);
  const [navigationOverlayOpen, setNavigationOverlayOpen] = useState(false);
  const {
    changeWidth: changeAgentSidebarWidth,
    previewWidth: previewAgentSidebarWidth,
    layout: agentLayout,
  } = useAgentDesktopSidebarWidths(
    agentArtifactExpanded,
    navigationCollapsed,
    navigationOverlayOpen,
    initialLayout.agentSidebarWidth,
  );
  if (navigationOverlayOpen && !agentLayout.navigationAutoHidden)
    setNavigationOverlayOpen(false);
  const agentNavigationShown =
    !agentLayout.navigationCollapsed || agentLayout.navigationOverlay;
  const quickOpenOpen = useQuickOpenStore((state) => state.open);
  const toggleAgentNavigation = useCallback(() => {
    if (agentLayout.navigationAutoHidden) {
      if (!agentLayout.navigationOverlay && agentLayout.artifactOverlay)
        changeAgentArtifact(false);
      setNavigationOverlayOpen(!agentLayout.navigationOverlay);
      return;
    }
    if (agentLayout.navigationCollapsed && !agentLayout.navigationFits)
      changeAgentArtifact(false);
    setNavigationCollapsed(!agentLayout.navigationCollapsed);
  }, [agentLayout]);
  useEffect(() => {
    const onToggle = () => {
      if (windowMode === "agent") toggleAgentNavigation();
      else useWorkbenchStore.getState().toggleSidebar();
    };
    window.addEventListener("sage:toggle-left-sidebar", onToggle);
    return () =>
      window.removeEventListener("sage:toggle-left-sidebar", onToggle);
  }, [toggleAgentNavigation, windowMode]);
  const agentVisible = windowMode === "agent" && !agentSettingsPage;
  const agentKeepWarm =
    windowMode === "editor" && !agentSettingsPage && documentVisible;
  const agentCenterVisible = !agentLayout.artifactOverlay && !artifactMaximized;
  const resourceModal = agentVisible && agentLayout.artifactModal;
  const terminal = useTerminalDock(resourceModal);
  const [terminalVisited, setTerminalVisited] = useState(false);
  if (terminal.visible && !terminalVisited) setTerminalVisited(true);
  const [editorToolRailWidth, setEditorToolRailWidth] = useState(
    initialLayout.editorToolRailWidth,
  );
  useEffect(() => {
    void useEditorSettingsStore.getState().restore();
    void useSessionAccessModeStore.getState().restore();
    void useUiAppearanceStore.getState().restore();
  }, []);
  // The shared tooltip is not needed to paint the first frame.
  useEffect(
    () => whenIdle(() => void import("../ui/tooltips").catch(() => {})),
    [],
  );
  useWorkbenchKeys({
    resourceModal,
    windowMode,
    toggleAgentNavigation,
    setWindowMode,
  });
  useHistoryKeys(agentSettingsPage ? null : windowMode);
  useRepositoryAutoRefresh();
  useEffect(() => {
    const t = setTimeout(
      () => writeWorkbenchLayout({ editorToolRailWidth, windowMode }),
      150,
    );
    return () => clearTimeout(t);
  }, [editorToolRailWidth, windowMode]);
  const enterEditor = useCallback(() => {
    syncWorkbenchWindowMode("editor");
    setWindowMode("editor");
  }, []);
  const enterNotificationChat = useCallback(() => {
    setArtifactMaximized(false);
    changeAgentArtifact(false);
    setWindowMode("agent");
  }, []);
  useNotificationNavigation(enterNotificationChat);
  const [chatToolbar, chatToolbarRef] = useRetainedElement<HTMLDivElement>();
  const [artifactToggleSlot, artifactToggleRef] =
    useRetainedElement<HTMLDivElement>();
  const [agentTerminalContainer, agentTerminalSlotRef] =
    useRetainedElement<HTMLDivElement>();
  const [editorTerminalContainer, editorTerminalSlotRef] =
    useRetainedElement<HTMLDivElement>();
  const agentTerminalDockSlot = useMemo(
    () =>
      terminalVisited ? (
        <div className="center-region__dock" ref={agentTerminalSlotRef} />
      ) : null,
    [terminalVisited, agentTerminalSlotRef],
  );
  const editorTerminalDockSlot = useMemo(
    () =>
      terminalVisited ? (
        <div className="center-region__dock" ref={editorTerminalSlotRef} />
      ) : null,
    [terminalVisited, editorTerminalSlotRef],
  );
  const terminalContainer =
    windowMode === "agent" ? agentTerminalContainer : editorTerminalContainer;
  // Keep the sleeping presentation's props stable across visibility changes.
  const agentBodyProps = useMemo(
    () => ({
      bottomPanel: agentTerminalDockSlot,
      artifactToggleSlot,
      onPreviewTargetChange,
      layout: agentLayout,
      style: { gridTemplateColumns: agentLayout.gridTemplateColumns },
      drawerOpen: agentLayout.artifactOverlay,
      navigationCollapsed: agentLayout.navigationCollapsed,
      onExpandNavigation: toggleAgentNavigation,
      centerVisible: agentCenterVisible,
      artifactMaximized,
      onArtifactMaximizedChange: setArtifactMaximized,
      artifactExpanded: agentArtifactExpanded,
      onArtifactExpandedChange: changeAgentArtifact,
      onAgentLeftRailWidthChange: (width: number) =>
        changeAgentSidebarWidth("left", width),
      onAgentLeftRailWidthPreview: (width: number, splitter: HTMLDivElement) =>
        previewAgentSidebarWidth("left", width, splitter.parentElement),
      onOpenTerminal: terminal.open,
      onAgentArtifactWidthChange: (width: number) =>
        changeAgentSidebarWidth("artifact", width),
      onAgentArtifactWidthPreview: (width: number, splitter: HTMLDivElement) =>
        previewAgentSidebarWidth("artifact", width, splitter.parentElement),
      onEnterEditor: enterEditor,
    }),
    [
      agentArtifactExpanded,
      artifactMaximized,
      artifactToggleSlot,
      agentCenterVisible,
      agentLayout,
      changeAgentArtifact,
      changeAgentSidebarWidth,
      previewAgentSidebarWidth,
      enterEditor,
      onPreviewTargetChange,
      terminal.open,
      toggleAgentNavigation,
      agentTerminalDockSlot,
    ],
  );
  const editorToolMode = compact ? "overlay" : "docked";
  const drawerOpen = isCompactDrawerOpen(compact, sidebarOpen, windowMode);
  const terminalVisible =
    terminal.visible &&
    documentVisible &&
    !agentSettingsPage &&
    (windowMode === "agent" ? agentCenterVisible : !drawerOpen);
  return (
    <main
      className={`workbench workbench--${windowMode}${compact ? " workbench--compact" : ""}${agentLayout.navigationCollapsed ? " workbench--navigation-collapsed" : ""}`}
      style={workbenchGeometryStyle}
    >
      <TitleBar
        mode={windowMode}
        onModeChange={setWindowMode}
        inert={resourceModal}
        agentNavigationCollapsed={!agentNavigationShown}
        onToggleAgentNavigation={toggleAgentNavigation}
        chatSlotRef={chatToolbarRef}
        artifactSlotRef={artifactToggleRef}
        notices={<WorkbenchNotices />}
      />
      {isTauriRuntime() ? (
        <LazyModuleBoundary
          label="Chat status"
          load={loadRailStatus}
          fallback={null}
          render={(Observer) => (
            <Observer visible={agentVisible && agentNavigationShown} />
          )}
        />
      ) : null}
      <AgentCenterKeeper
        windowMode={agentSettingsPage ? "editor" : windowMode}
      />
      <EditorContinuityKeeper windowMode={windowMode} />
      <RendererRecreationPacketCollector windowMode={windowMode} />
      {agentVisited ? (
        <LazyModuleBoundary
          label="Agent workspace"
          load={loadAgentWorkbenchBody}
          render={(Host) => (
            <AgentChatToolbarContext value={chatToolbar}>
              <Host
                {...agentBodyProps}
                visible={agentVisible && documentVisible}
                keepWarm={agentKeepWarm}
              />
            </AgentChatToolbarContext>
          )}
        />
      ) : null}
      {agentSettingsPage ? (
        <LazyModuleBoundary
          label="Agent settings"
          load={loadAgentSettings}
          render={(AgentSettingsSurface) => (
            <AgentSettingsSurface chatRuntimeOwned={agentVisited} />
          )}
        />
      ) : null}
      {windowMode === "editor" && !agentSettingsPage ? (
        <WorkbenchEditorBody
          compact={compact}
          documentVisible={documentVisible}
          drawerOpen={drawerOpen}
          editorToolMode={editorToolMode}
          editorToolRailWidth={editorToolRailWidth}
          hasEditorTabs={hasEditorTabs}
          sidebarOpen={sidebarOpen}
          onEditorToolRailWidthChange={setEditorToolRailWidth}
          onOpenAgent={() => setWindowMode("agent")}
          terminalDockSlot={editorTerminalDockSlot}
        />
      ) : null}
      {(windowMode === "editor" || quickOpenOpen) && !agentSettingsPage ? (
        <LazyModuleBoundary
          label="Quick Open controller"
          load={loadQuickOpenHost}
          fallback={null}
          render={(QuickOpenHost) => <QuickOpenHost windowMode={windowMode} />}
        />
      ) : null}
      {terminalVisited ? (
        <LazyModuleBoundary
          label="Terminal"
          load={loadTerminalDock}
          render={(TerminalDock) => (
            <TerminalDock
              container={terminalContainer}
              setOpen={terminal.setOpen}
              visible={terminalVisible}
              open={terminal.visible}
              inert={resourceModal}
              pinnedChatId={pinnedAgentChatOwner()}
              windowMode={windowMode}
            />
          )}
        />
      ) : null}
      {windowMode === "editor" && (
        <StatusBar terminalControls={terminal.controls} />
      )}
      {pendingClose && (
        <LazyModuleBoundary
          label="Unsaved file confirmation"
          load={loadDirtyTabDialog}
          render={(DirtyTabDialog) => <DirtyTabDialog />}
        />
      )}
    </main>
  );
}

export default Workbench;
