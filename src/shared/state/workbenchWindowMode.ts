import type { TabKind } from "../../domain/chat";
import type { ResourceRef } from "../../domain/workbench";

export const WORKBENCH_WINDOW_MODES = ["agent", "editor"] as const;

export type WorkbenchWindowMode = (typeof WORKBENCH_WINDOW_MODES)[number];

export const DEFAULT_WORKBENCH_WINDOW_MODE: WorkbenchWindowMode = "agent";

export const AGENT_CENTER_CHAT_SCAN_LIMIT = 64;

export const EDITOR_CANVAS_KINDS = ["file", "diff", "settings"] as const;

export interface AgentCenterScanTab {
  id: string;
  kind: TabKind;
}

const workbenchWindowModes = new Set<string>(WORKBENCH_WINDOW_MODES);

export function isWorkbenchWindowMode(
  value: unknown,
): value is WorkbenchWindowMode {
  return typeof value === "string" && workbenchWindowModes.has(value);
}

export function isAgentArtifactTabKind(kind: TabKind): kind is "file" | "diff" {
  return kind === "file" || kind === "diff";
}

export function agentCenterNeedsDraft(
  tabs: ReadonlyArray<AgentCenterScanTab>,
  _activeTabId: string | null,
): boolean {
  return !collectChatTabIds(tabs)[0];
}

export function collectChatTabIds(
  tabs: ReadonlyArray<AgentCenterScanTab>,
): string[] {
  return tabs
    .slice(0, AGENT_CENTER_CHAT_SCAN_LIMIT)
    .filter((tab) => tab.kind === "chat")
    .map((tab) => tab.id);
}

export function focusedAgentChatId(
  candidates: readonly string[],
  activeTabId: string | null,
  previousFocusedId: string | null,
): string | null {
  return (
    [activeTabId, previousFocusedId, candidates[0]].find((id): id is string =>
      Boolean(id && candidates.includes(id)),
    ) ?? null
  );
}

export function lastArtifactTabId(
  tabs: ReadonlyArray<AgentCenterScanTab>,
  preferredId: string | null,
): string | null {
  const slice = tabs
    .slice(0, AGENT_CENTER_CHAT_SCAN_LIMIT)
    .filter((tab) => isAgentArtifactTabKind(tab.kind));
  if (preferredId && slice.some((tab) => tab.id === preferredId))
    return preferredId;
  return slice.at(-1)?.id ?? null;
}

export function isCompactDrawerOpen(
  compact: boolean,
  sidebarOpen: boolean,
  mode: WorkbenchWindowMode,
): boolean {
  return compact && sidebarOpen && mode === "editor";
}

export interface AgentChatReturnAnchor {
  projectId: string;
  chatId: string;
  scrollTop: number;
  pauseFollow: boolean;
  agentArtifactExpanded: boolean;
  agentArtifactMaximized: boolean;
}

export interface AgentRightPaneSnapshot {
  expanded: boolean;
  maximized: boolean;
}

export interface AgentRightPaneController {
  read: () => AgentRightPaneSnapshot;
  restore: (snapshot: AgentRightPaneSnapshot) => void;
}

export interface EditorReviewReturnBridge {
  readChatId: (projectId: string | null) => string | null;
  clear: () => void;
  notifyActiveResource: (chatId: string, resource: ResourceRef) => void;
}

type ReturnHandler = (
  projectId: string | null,
  fallbackOpenAgent?: () => void,
) => void;

let currentMode: WorkbenchWindowMode = DEFAULT_WORKBENCH_WINDOW_MODE;
const modeListeners = new Set<(mode: WorkbenchWindowMode) => void>();
let modeSetter: ((mode: WorkbenchWindowMode) => void) | null = null;
let settingsOpenPending = false;
let returningToAgent = false;
let rightPaneController: AgentRightPaneController | null = null;
let editorReviewBridge: EditorReviewReturnBridge | null = null;
let returnHandler: ReturnHandler | null = null;

export const currentWorkbenchWindowMode = () => currentMode;
export const subscribeWorkbenchWindowMode = (
  listener: (mode: WorkbenchWindowMode) => void,
) => {
  modeListeners.add(listener);
  return () => {
    modeListeners.delete(listener);
  };
};
export const syncWorkbenchWindowMode = (mode: WorkbenchWindowMode) => {
  const changed = currentMode !== mode;
  currentMode = mode;
  if (changed) {
    for (const listener of modeListeners) listener(mode);
  }
};
export const switchWorkbenchWindowMode = (
  mode: WorkbenchWindowMode,
  fallback?: () => void,
) => {
  syncWorkbenchWindowMode(mode);
  if (modeSetter) modeSetter(mode);
  else fallback?.();
};
export const registerWorkbenchModeSetter = (
  setter: ((mode: WorkbenchWindowMode) => void) | null,
) => {
  modeSetter = setter;
  return () => {
    if (modeSetter === setter) modeSetter = null;
  };
};
export const registerAgentRightPaneController = (
  controller: AgentRightPaneController | null,
) => {
  rightPaneController = controller;
  return () => {
    if (rightPaneController === controller) rightPaneController = null;
  };
};
export const getAgentRightPaneController = () => rightPaneController;
export const registerEditorReviewReturnBridge = (
  bridge: EditorReviewReturnBridge | null,
) => {
  editorReviewBridge = bridge;
};
export const getEditorReviewReturnBridge = () => editorReviewBridge;
export const registerReturnToAgentHandler = (handler: ReturnHandler) => {
  returnHandler = handler;
};
export const notifyEditorReviewActiveResource = (
  chatId: string,
  resource: ResourceRef,
) => editorReviewBridge?.notifyActiveResource(chatId, resource);
export const markReturningToAgent = () => {
  returningToAgent = true;
};
export const consumeReturningToAgent = () => {
  if (!returningToAgent) return false;
  returningToAgent = false;
  return true;
};
export const pendingSettingsOpen = (next?: boolean) =>
  next !== undefined ? (settingsOpenPending = next) : settingsOpenPending;
export const returnToAgentMode = (
  projectId: string | null,
  fallbackOpenAgent?: () => void,
) =>
  returnHandler
    ? returnHandler(projectId, fallbackOpenAgent)
    : switchWorkbenchWindowMode("agent", fallbackOpenAgent);
