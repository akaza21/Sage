import {
  dispatchToggleSidebar,
  usePendingCloseTabId,
  useProjectTransitioning,
  useSidebarOpen,
} from "../app/workbenchReads";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { pinnedAgentChatOwner } from "../shared/state/agentChatOwner";
import { useEditorSettingsStore } from "../shared/state/editorSettingsStore";
import { useUiAppearanceStore } from "../shared/state/uiAppearanceStore";
import { useSessionAccessModeStore } from "../shared/state/sessionAccessModeStore";
import { useHasEditorTabs } from "./state/selectors";
import { usePreviewTargetLifetime } from "../features/preview";
import { loadQuickOpenHost, useQuickOpenStore } from "../features/quickOpen";
import { loadAgentSettingsSurface } from "../features/settings";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { assertFeatureAdaptersRegistered } from "../shared/state/featureAdapters";
import { isTauriRuntime } from "../ports/nativeInvoke";
import {
  bindWindowBlurPause,
  useDocumentVisible,
  useRetainedElement,
  whenIdle,
} from "../ui/useRetainedElement";
import {
  LazyModuleBoundary,
  preloadLazyModule,
} from "../ui/LazyModuleBoundary";
import "./agent/harness-browser-mode.css";
import { registerWorkbenchSurfaces } from "./registeredSurfaces";
import { registerShellWorkbenchSlots } from "./registerShellWorkbenchSlots";
import { AgentChatToolbarContext } from "./agent/AgentChatRuntimeContext";
import { StatusBar, WorkbenchNotices } from "./chrome/StatusBar";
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
} from "./WorkbenchContinuity";
import {
  readWorkbenchLayout,
  writeWorkbenchLayout,
} from "./workbenchLayoutStorage";
import { EDITOR_ACTIVITY_BAR_WIDTH } from "./workbenchSidebarResize";
import { WorkbenchEditorBody, preloadEditorBody } from "./WorkbenchEditorBody";
import {
  DEFAULT_WORKBENCH_WINDOW_MODE,
  isCompactDrawerOpen,
  registerAgentRightPaneController,
  syncWorkbenchWindowMode,
  type WorkbenchWindowMode,
} from "../shared/state/workbenchWindowMode";

registerWorkbenchSurfaces();
registerShellWorkbenchSlots();
assertFeatureAdaptersRegistered();
bindWindowBlurPause();

const loadAgentWorkbenchBody = () => import("./agent/AgentWorkbenchBody");
const loadRailStatus = () => import("./navigation/useAgentRailStatus");
const loadDirtyTabDialog = () => import("./tabs/DirtyTabDialog");
const loadTerminalDock = () => import("./terminal/TerminalDockShell");
const preloadWindowMode = (next: WorkbenchWindowMode) =>
  next === "editor"
    ? preloadEditorBody()
    : preloadLazyModule(loadAgentWorkbenchBody);

const workbenchGeometryStyle = {
  "--editor-activity-width": `${EDITOR_ACTIVITY_BAR_WIDTH}px`,
} as CSSProperties;

export function Workbench() {
  const onPreviewTargetChange = usePreviewTargetLifetime();
  const agentSettingsPage = useAgentSettingsState(
    (state) => state.page !== null,
  );
  const sidebarOpen = useSidebarOpen();
  const projectTransitioning = useProjectTransitioning();
  const pendingClose = usePendingCloseTabId();
  const hasEditorTabs = useHasEditorTabs();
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
  const rightPaneStateRef = useRef({ expanded: false, maximized: false });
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
      else dispatchToggleSidebar();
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
  if (terminal.visible && !terminalVisited) {
    setTerminalVisited(true);
    preloadLazyModule(loadTerminalDock);
  }
  const [editorToolRailWidth, setEditorToolRailWidth] = useState(
    initialLayout.editorToolRailWidth,
  );
  useEffect(() => {
    void useEditorSettingsStore.getState().restore();
    void useSessionAccessModeStore.getState().restore();
    void useUiAppearanceStore.getState().restore();
    return whenIdle(() => {
      void import("../ui/tooltips").catch(() => {});
      preloadLazyModule(loadAgentSettingsSurface);
    });
  }, []);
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
  const editorToolMode = compact ? "overlay" : "docked";
  const drawerOpen = isCompactDrawerOpen(compact, sidebarOpen, windowMode);
  const terminalVisible =
    terminal.visible &&
    documentVisible &&
    !agentSettingsPage &&
    (windowMode === "agent" ? agentCenterVisible : !drawerOpen);
  const dockSlotClass = `center-region__dock${terminalVisible ? " center-region__dock--open" : ""}`;
  const [agentTerminalDockSlot, editorTerminalDockSlot] = useMemo(
    () =>
      terminalVisited
        ? [
            <div className={dockSlotClass} ref={agentTerminalSlotRef} />,
            <div className={dockSlotClass} ref={editorTerminalSlotRef} />,
          ]
        : [null, null],
    [
      terminalVisited,
      dockSlotClass,
      agentTerminalSlotRef,
      editorTerminalSlotRef,
    ],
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
      onAgentLeftRailWidthChange: (w: number) =>
        changeAgentSidebarWidth("left", w),
      onAgentLeftRailWidthPreview: (w: number, el: HTMLDivElement) =>
        previewAgentSidebarWidth("left", w, el.parentElement),
      onOpenTerminal: terminal.open,
      onAgentArtifactWidthChange: (w: number) =>
        changeAgentSidebarWidth("artifact", w),
      onAgentArtifactWidthPreview: (w: number, el: HTMLDivElement) =>
        previewAgentSidebarWidth("artifact", w, el.parentElement),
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
  return (
    <main
      className={`workbench workbench--${windowMode}${compact ? " workbench--compact" : ""}${agentLayout.navigationCollapsed ? " workbench--navigation-collapsed" : ""}`}
      data-window-hidden={documentVisible ? undefined : "true"}
      style={workbenchGeometryStyle}
    >
      {projectTransitioning && (
        <div
          className="workbench__transition-bar"
          role="progressbar"
          aria-label="Switching project"
        />
      )}
      <TitleBar
        mode={windowMode}
        onModeChange={setWindowMode}
        onPreloadMode={preloadWindowMode}
        inert={resourceModal}
        agentNavigationCollapsed={!agentNavigationShown}
        onToggleAgentNavigation={toggleAgentNavigation}
        chatSlotRef={chatToolbarRef}
        artifactSlotRef={artifactToggleRef}
        notices={<WorkbenchNotices />}
      />
      {isTauriRuntime() && (
        <LazyModuleBoundary
          label="Chat status"
          load={loadRailStatus}
          fallback={null}
          render={(Observer) => (
            <Observer visible={agentVisible && agentNavigationShown} />
          )}
        />
      )}
      <AgentCenterKeeper
        windowMode={agentSettingsPage ? "editor" : windowMode}
      />
      <EditorContinuityKeeper windowMode={windowMode} />
      {agentVisited && (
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
      )}
      {agentSettingsPage && (
        <LazyModuleBoundary
          label="Agent settings"
          load={loadAgentSettingsSurface}
          render={(AgentSettingsSurface) => (
            <AgentSettingsSurface chatRuntimeOwned={agentVisited} />
          )}
        />
      )}
      {windowMode === "editor" && !agentSettingsPage && (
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
      )}
      {(windowMode === "editor" || quickOpenOpen) && !agentSettingsPage && (
        <LazyModuleBoundary
          label="Quick Open controller"
          load={loadQuickOpenHost}
          fallback={null}
          render={(QuickOpenHost) => <QuickOpenHost windowMode={windowMode} />}
        />
      )}
      {terminalVisited && (
        <LazyModuleBoundary
          label="Terminal"
          load={loadTerminalDock}
          fallback={null}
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
      )}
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
