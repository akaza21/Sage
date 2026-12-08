import {
  dispatchToggleSidebar,
  useOpenProject,
  useProjectTransitioning,
  useSidebarOpen,
} from "../../app/workbenchReads";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  type ComponentProps,
  type ReactNode,
} from "react";
import {
  formatKeymapChords,
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  requestChatSearchInFolder,
} from "../../features/chatSearch";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import {
  ArrowLeft,
  ArrowRight,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
} from "../../ui/leanIcons";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import {
  goBackToPreviousChat,
  goForwardToNextChat,
  noteAgentChatVisit,
  useAgentChatHistory,
} from "../navigation/agentChatHistory";
import {
  captureAgentChatReturnAnchor,
  takeAgentChatReturnAnchor,
} from "../../features/chat";
import { useShownAgentChatId } from "../agent/shownAgentChat";
import {
  WORKBENCH_WINDOW_MODES,
  registerWorkbenchModeSetter,
  returnToAgentMode,
  syncWorkbenchWindowMode,
  type WorkbenchWindowMode,
} from "../../shared/state/workbenchWindowMode";

const loadTitleBarEditorSlot = () => import("./TitleBarEditorControls");
const TitleBarEditorSlot = lazy(loadTitleBarEditorSlot);

const modeLabels: Record<WorkbenchWindowMode, string> = {
  agent: "Agent",
  editor: "Editor",
};

export function TitleBar({
  inert = false,
  mode,
  onModeChange,
  onPreloadMode,
  agentNavigationCollapsed = false,
  onToggleAgentNavigation,
  chatSlotRef,
  artifactSlotRef,
  notices,
}: {
  inert?: boolean;
  mode: WorkbenchWindowMode;
  onModeChange: (mode: WorkbenchWindowMode) => void;
  onPreloadMode?: (mode: WorkbenchWindowMode) => void;
  agentNavigationCollapsed?: boolean;
  onToggleAgentNavigation?: () => void;
  /** Agent only: where the shown chat's header renders. */
  chatSlotRef?: (node: HTMLDivElement | null) => void;
  /** Agent only: where the right-pane toggle renders, for any chat. */
  artifactSlotRef?: (node: HTMLDivElement | null) => void;
  /** Agent only: what the status bar carries in Editor. */
  notices?: ReactNode;
}) {
  const project = useOpenProject();
  const projectTransitioning = useProjectTransitioning();
  const editorSidebarOpen = useSidebarOpen();
  const toggleEditorSidebar = dispatchToggleSidebar;
  const isAgent = mode === "agent";
  const chatSearchRef = useRef<HTMLButtonElement | null>(null);
  const modeRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const chatSearchDisabled = !project || projectTransitioning;
  const sidebarExpanded = isAgent
    ? !agentNavigationCollapsed
    : editorSidebarOpen;
  const SidebarIcon = sidebarExpanded ? PanelLeftClose : PanelLeftOpen;
  const openChatSearch = useCallback(() => {
    if (!project) return;
    useAgentSettingsState.getState().close();
    requestChatSearchInFolder(CHAT_SEARCH_ALL_FOLDERS_ID, () =>
      chatSearchRef.current?.focus(),
    );
  }, [project]);
  const apple = usesMetaModifier();
  useEffect(() => {
    if (inert || !isAgent || chatSearchDisabled) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // Control+K on macOS is the text fields' kill-line, so only Command.
      if (matchesPlatformChord(keymapBinding("chatSearch"), event, apple)) {
        event.preventDefault();
        openChatSearch();
      } else if (
        !event.defaultPrevented &&
        !event.isComposing &&
        !event.repeat &&
        !document.querySelector("dialog[open]") &&
        matchesPlatformChord(keymapBinding("agent.splitChat"), event, apple)
      ) {
        event.preventDefault();
        window.dispatchEvent(
          new CustomEvent("sage:agent-command", { detail: "splitChat" }),
        );
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [inert, chatSearchDisabled, isAgent, openChatSearch, apple]);
  const focusedId = useShownAgentChatId();
  const projectId = project?.id ?? null;
  useEffect(() => {
    syncWorkbenchWindowMode(mode);
  }, [mode]);
  useEffect(() => registerWorkbenchModeSetter(onModeChange), [onModeChange]);
  useEffect(
    () => () => {
      takeAgentChatReturnAnchor(null);
    },
    [],
  );
  const selectMode = useCallback(
    (value: WorkbenchWindowMode) => {
      if (value === "agent") {
        returnToAgentMode(projectId, () => onModeChange("agent"));
        return;
      }
      if (mode === "agent" && projectId && focusedId) {
        captureAgentChatReturnAnchor(projectId, focusedId);
      }
      syncWorkbenchWindowMode("editor");
      onModeChange("editor");
    },
    [focusedId, mode, onModeChange, projectId],
  );
  useEffect(() => {
    const onSwitchMode = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      if (detail === "agent" || detail === "editor") selectMode(detail);
    };
    window.addEventListener("sage:switch-window-mode", onSwitchMode);
    return () =>
      window.removeEventListener("sage:switch-window-mode", onSwitchMode);
  }, [selectMode]);
  useEffect(() => {
    if (!isAgent || !projectId || !focusedId || projectTransitioning) return;
    noteAgentChatVisit({ projectId, chatId: focusedId });
  }, [isAgent, projectId, focusedId, projectTransitioning]);
  const canGoBack = useAgentChatHistory((state) => state.canGoBack);
  const canGoForward = useAgentChatHistory((state) => state.canGoForward);
  const chord = (id: string) => formatKeymapChords(keymapBinding(id), apple)[0];
  const mod = apple ? "Meta+" : "Control+";
  const modeChord = chord("toggleWindowMode");
  const navigationLabel = isAgent
    ? agentNavigationCollapsed
      ? "Show projects and chats"
      : "Hide projects and chats"
    : "Toggle Left Sidebar";

  const modes = (
    <div
      className="title-bar__modes"
      role="radiogroup"
      aria-label="Window mode"
    >
      {WORKBENCH_WINDOW_MODES.map((value, idx) => {
        const active = mode === value;
        const warm = () => {
          if (value === "editor") void loadTitleBarEditorSlot().catch(() => {});
          onPreloadMode?.(value);
        };
        return (
          <button
            key={value}
            ref={(el) => {
              modeRefs.current[idx] = el;
            }}
            type="button"
            role="radio"
            aria-checked={active}
            tabIndex={active ? 0 : -1}
            aria-keyshortcuts={`${mod}Shift+E`}
            data-tooltip={`${modeLabels[value]} mode (${modeChord})`}
            className={`title-bar__mode${
              active ? " title-bar__mode--active" : ""
            }`}
            onPointerEnter={warm}
            onFocus={warm}
            onClick={() => selectMode(value)}
            onKeyDown={(e) => {
              if (!e.key.startsWith("Arrow")) return;
              e.preventDefault();
              const nextIdx = 1 - idx;
              selectMode(WORKBENCH_WINDOW_MODES[nextIdx]!);
              modeRefs.current[nextIdx]?.focus();
            }}
          >
            {modeLabels[value]}
          </button>
        );
      })}
    </div>
  );

  const editorSlot = (slotProps: ComponentProps<typeof TitleBarEditorSlot>) => (
    <Suspense fallback={null}>
      <TitleBarEditorSlot {...slotProps} />
    </Suspense>
  );

  // Agent & Editor share identical left (8px) and right (viewportRight - 8px) anchors.
  return (
    <header
      is="sage-titlebar"
      className={`title-bar${isAgent ? " title-bar--agent" : ""}`}
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <div className="title-bar__start">
        {!isAgent || onToggleAgentNavigation ? (
          <button
            className="pill-button"
            type="button"
            aria-label={navigationLabel}
            aria-expanded={isAgent ? !agentNavigationCollapsed : undefined}
            aria-pressed={isAgent ? undefined : editorSidebarOpen}
            data-tooltip={`${navigationLabel} (${chord("toggleSidebar")})`}
            onClick={isAgent ? onToggleAgentNavigation : toggleEditorSidebar}
          >
            <SidebarIcon size={16} aria-hidden="true" />
          </button>
        ) : null}
        {isAgent ? (
          <>
            {(
              [
                [
                  "Back",
                  "navigateBack",
                  !canGoBack,
                  goBackToPreviousChat,
                  ArrowLeft,
                ],
                [
                  "Forward",
                  "navigateForward",
                  !canGoForward,
                  goForwardToNextChat,
                  ArrowRight,
                ],
              ] as const
            ).map(([label, id, empty, go, Icon]) => (
              <button
                key={label}
                className="pill-button"
                type="button"
                aria-label={label}
                data-tooltip={`${label} (${chord(id)})`}
                disabled={empty || projectTransitioning}
                onClick={() => void go()}
              >
                <Icon size={16} aria-hidden="true" />
              </button>
            ))}
            {agentNavigationCollapsed ? (
              <button
                ref={chatSearchRef}
                className="pill-button"
                type="button"
                data-tooltip=""
                aria-label="Search chats"
                aria-keyshortcuts={`${mod}K`}
                disabled={chatSearchDisabled}
                onClick={openChatSearch}
              >
                <Search size={16} aria-hidden="true" />
              </button>
            ) : null}
          </>
        ) : (
          editorSlot({ slot: "history", apple, disabled: projectTransitioning })
        )}
      </div>
      {/* Kept mounted in Editor so the Agent chat header portal never remounts. */}
      <div
        key="chat"
        className="title-bar__chat"
        ref={chatSlotRef}
        hidden={!isAgent}
      />
      {!isAgent ? (
        <div key="center" className="title-bar__center">
          {editorSlot({ slot: "center", apple })}
        </div>
      ) : null}
      <div className="title-bar__end">
        {isAgent
          ? notices
          : editorSlot({
              slot: "layout",
              apple,
              inert,
              disabled: projectTransitioning,
            })}
        {/* Kept mounted in Editor so the sleeping Agent body keeps its props. */}
        {artifactSlotRef ? (
          <div
            className="agent-artifact-header-slot"
            ref={artifactSlotRef}
            hidden={!isAgent}
          />
        ) : null}
        {modes}
      </div>
    </header>
  );
}
