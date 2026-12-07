import { create } from "zustand";
import { useAgentChangesState } from "./agentChangesState";
import { agentPaneStores } from "./agentPaneHost";

/**
 * Right-pane views that are not workbench tabs: a Chat's diagrams and, once
 * the backend reports them, a subagent's transcript and a background task's
 * output. They are disposable WebView state derived from the transcript, so
 * they stay bounded (see openAgentPaneView) and are never persisted.
 */
export type AgentPaneViewKind =
  | "artifact"
  | "artifactsList"
  | "diagram"
  | "subagentTranscript"
  | "backgroundTask";
export type AgentPaneView = {
  id: string;
  chatId: string;
  kind: AgentPaneViewKind;
  title: string;
  /** A diagram's source, a task's id, or a subagent's item and agent key. */
  source?: string;
};

export const launcherId = (chatId: string) => `${chatId}\u0000launcher`;

type PaneViews = {
  views: readonly AgentPaneView[];
  /** A view id, a Chat's launcher id, or null for the pane's own choice. */
  selected: string | null;
  /** The workbench tab that was active when `selected` was chosen. */
  tab: string | null;
  opened: number;
};

export const useAgentPaneViews = create<PaneViews>(() => ({
  views: [],
  selected: null,
  tab: null,
  opened: 0,
}));

export function clearPaneOverlays() {
  useAgentChangesState.getState().select(false);
  agentPaneStores.subagent?.getState().select(false);
}

export function selectAgentPaneView(id: string | null, expand?: boolean) {
  if (id) clearPaneOverlays();
  useAgentPaneViews.setState((s) => ({
    selected: id,
    tab: agentPaneStores.workbench?.getState().activeTabId ?? null,
    opened: expand ? s.opened + 1 : s.opened,
  }));
}

export function showAgentPaneLauncher(chatId: string) {
  selectAgentPaneView(launcherId(chatId));
}

export function closeAgentPaneView(id: string) {
  useAgentPaneViews.setState((state) => ({
    views: state.views.filter((view) => view.id !== id),
    selected: state.selected === id ? null : state.selected,
  }));
}
