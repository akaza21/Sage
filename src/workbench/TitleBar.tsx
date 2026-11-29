import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  type ReactNode,
} from "react";
import { useWorkbenchStore } from "../app/store";
import {
  formatKeymapChords,
  keymapBinding,
  matchesPlatformChord,
} from "../domain/keymapRegistry";
import {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  requestChatSearchInFolder,
} from "../features/chatSearch/chatSearchScope";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import {
  ArrowLeft,
  ArrowRight,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
  Settings,
} from "../ui/leanIcons";
import { usesMetaModifier } from "../ui/shortcutLabel";
import {
  goBackToPreviousChat,
  goForwardToNextChat,
  noteAgentChatVisit,
  useAgentChatHistory,
} from "./agentChatHistory";
import { useShownAgentChatId } from "./shownAgentChat";
import {
  WORKBENCH_WINDOW_MODES,
  agentChatMessageList,
  registerWorkbenchModeSetter,
  takeAgentChatReturnAnchor,
  type WorkbenchWindowMode,
} from "./workbenchWindowMode";

const TitleBarEditorSlot = lazy(() => import("./TitleBarEditorControls"));

function restoreAgentChatOnReturn(projectId: string | null) {
  const anchor = takeAgentChatReturnAnchor(projectId);
  if (!anchor) return;
  const state = useWorkbenchStore.getState();
  if (
    state.tabs.some((tab) => tab.id === anchor.chatId && tab.kind === "chat")
  ) {
    void state.activateTab(anchor.chatId);
  }
  const apply = () => {
    const list = agentChatMessageList(anchor.chatId);
    if (!list) return;
    if (anchor.pauseFollow) {
      list.dispatchEvent(new Event("sage-chat-navigation"));
    }
    list.scrollTop = anchor.scrollTop;
  };
  queueMicrotask(apply);
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => {
      apply();
      requestAnimationFrame(apply);
    });
  }
}

const modeLabels: Record<WorkbenchWindowMode, string> = {
  agent: "Agent",
  editor: "Editor",
};

export function TitleBar({
  inert = false,
  mode,
  onModeChange,
  agentNavigationCollapsed = false,
  onToggleAgentNavigation,
  chatSlotRef,
  artifactSlotRef,
  notices,
}: {
  inert?: boolean;
  mode: WorkbenchWindowMode;
  onModeChange: (mode: WorkbenchWindowMode) => void;
  agentNavigationCollapsed?: boolean;
  onToggleAgentNavigation?: () => void;
  /** Agent only: where the shown chat's header renders. */
  chatSlotRef?: (node: HTMLDivElement | null) => void;
  /** Agent only: where the right-pane toggle renders, for any chat. */
  artifactSlotRef?: (node: HTMLDivElement | null) => void;
  /** Agent only: what the status bar carries in Editor. */
  notices?: ReactNode;
}) {
  const project = useWorkbenchStore((state) => state.project);
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const isAgent = mode === "agent";
  const chatSearchRef = useRef<HTMLButtonElement | null>(null);
  const chatSearchDisabled = !project || projectTransitioning;
  const navigationLabel = agentNavigationCollapsed
    ? "Show projects and chats"
    : "Hide projects and chats";
  const NavigationIcon = agentNavigationCollapsed
    ? PanelLeftOpen
    : PanelLeftClose;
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
      if (!matchesPlatformChord(keymapBinding("chatSearch"), event, apple))
        return;
      event.preventDefault();
      openChatSearch();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [inert, chatSearchDisabled, isAgent, openChatSearch, apple]);
  const focusedId = useShownAgentChatId();
  const projectId = project?.id ?? null;
  useEffect(() => registerWorkbenchModeSetter(onModeChange), [onModeChange]);
  useEffect(() => {
    if (!isAgent || !projectId || !focusedId || projectTransitioning) return;
    noteAgentChatVisit({ projectId, chatId: focusedId });
  }, [isAgent, projectId, focusedId, projectTransitioning]);
  const canGoBack = useAgentChatHistory((state) => state.canGoBack);
  const canGoForward = useAgentChatHistory((state) => state.canGoForward);
  const chord = (id: string) => formatKeymapChords(keymapBinding(id), apple)[0];
  const backLabel = `Back (${chord("navigateBack")})`;
  const forwardLabel = `Forward (${chord("navigateForward")})`;

  const modes = (
    <div
      className="title-bar__modes"
      role="radiogroup"
      aria-label="Window mode"
    >
      {WORKBENCH_WINDOW_MODES.map((value) => (
        <label
          key={value}
          className={`title-bar__mode${
            mode === value ? " title-bar__mode--active" : ""
          }`}
        >
          <input
            checked={mode === value}
            name="workbench-window-mode"
            onChange={() => {
              onModeChange(value);
              if (value === "agent") restoreAgentChatOnReturn(projectId);
            }}
            type="radio"
            value={value}
          />
          {modeLabels[value]}
        </label>
      ))}
    </div>
  );

  // Agent: one 40 px toolbar row. The shown chat's header (title, status,
  // more and resources) is portaled into its slot; the right-pane toggle
  // has its own slot so it is there for drafts too.
  return (
    <header
      is="sage-titlebar"
      className={`title-bar${isAgent ? " title-bar--agent" : ""}`}
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <div className="title-bar__start">
        {isAgent ? (
          <>
            {onToggleAgentNavigation ? (
              <button
                className="pill-button"
                type="button"
                aria-label={navigationLabel}
                data-tooltip=""
                aria-expanded={!agentNavigationCollapsed}
                onClick={onToggleAgentNavigation}
              >
                <NavigationIcon size={16} aria-hidden="true" />
              </button>
            ) : null}
            <button
              className="pill-button"
              type="button"
              aria-label="Back"
              data-tooltip={backLabel}
              disabled={!canGoBack || projectTransitioning}
              onClick={() => void goBackToPreviousChat()}
            >
              <ArrowLeft size={16} aria-hidden="true" />
            </button>
            <button
              className="pill-button"
              type="button"
              aria-label="Forward"
              data-tooltip={forwardLabel}
              disabled={!canGoForward || projectTransitioning}
              onClick={() => void goForwardToNextChat()}
            >
              <ArrowRight size={16} aria-hidden="true" />
            </button>
            <button
              ref={chatSearchRef}
              className="pill-button"
              type="button"
              data-tooltip=""
              aria-label="Search chats"
              aria-keyshortcuts={apple ? "Meta+K" : "Control+K"}
              disabled={chatSearchDisabled}
              onClick={openChatSearch}
            >
              <Search size={16} aria-hidden="true" />
            </button>
          </>
        ) : (
          <Suspense fallback={null}>
            <TitleBarEditorSlot
              slot="history"
              apple={apple}
              disabled={projectTransitioning}
            />
          </Suspense>
        )}
      </div>
      {isAgent ? (
        // Keyed so Editor never reuses this node for its own center slot.
        <div key="chat" className="title-bar__chat" ref={chatSlotRef} />
      ) : (
        <div key="center" className="title-bar__center">
          <Suspense fallback={null}>
            <TitleBarEditorSlot slot="center" apple={apple} />
          </Suspense>
        </div>
      )}
      <div className="title-bar__end">
        {isAgent ? (
          <>
            {notices}
            {modes}
          </>
        ) : (
          <>
            <Suspense fallback={null}>
              <TitleBarEditorSlot
                slot="layout"
                apple={apple}
                inert={inert}
                disabled={projectTransitioning}
                onModeChange={onModeChange}
              />
            </Suspense>
            {modes}
            <button
              className="pill-button"
              type="button"
              data-tooltip=""
              aria-label="Open settings"
              onClick={() => void useWorkbenchStore.getState().openSettings()}
            >
              <Settings size={14} aria-hidden="true" />
            </button>
          </>
        )}
      </div>
      {/* Kept mounted in Editor so the sleeping Agent body keeps its props. */}
      {artifactSlotRef ? (
        <div
          className="agent-artifact-header-slot"
          ref={artifactSlotRef}
          hidden={!isAgent}
        />
      ) : null}
    </header>
  );
}
