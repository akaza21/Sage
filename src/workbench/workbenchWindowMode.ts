import type { TabKind } from "../domain/chat";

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
  const scanLimit = Math.min(tabs.length, AGENT_CENTER_CHAT_SCAN_LIMIT);
  for (let index = 0; index < scanLimit; index += 1) {
    if (tabs[index]?.kind === "chat") return false;
  }
  return true;
}

export function firstChatTabId(
  tabs: ReadonlyArray<AgentCenterScanTab>,
): string | null {
  const ids = collectChatTabIds(tabs);
  return ids[0] ?? null;
}

export function collectChatTabIds(
  tabs: ReadonlyArray<AgentCenterScanTab>,
): string[] {
  const ids: string[] = [];
  const scanLimit = Math.min(tabs.length, AGENT_CENTER_CHAT_SCAN_LIMIT);
  for (let index = 0; index < scanLimit; index += 1) {
    const tab = tabs[index];
    if (tab?.kind === "chat") {
      ids.push(tab.id);
    }
  }
  return ids;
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
  const scanLimit = Math.min(tabs.length, AGENT_CENTER_CHAT_SCAN_LIMIT);
  if (preferredId) {
    for (let index = 0; index < scanLimit; index += 1) {
      const tab = tabs[index];
      if (tab?.id === preferredId && isAgentArtifactTabKind(tab.kind)) {
        return preferredId;
      }
    }
  }
  let found: string | null = null;
  for (let index = 0; index < scanLimit; index += 1) {
    const tab = tabs[index];
    if (tab && isAgentArtifactTabKind(tab.kind)) {
      found = tab.id;
    }
  }
  return found;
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
}

let modeSetter: ((mode: WorkbenchWindowMode) => void) | null = null;
let returnAnchor: AgentChatReturnAnchor | null = null;
let settingsOpenPending = false;

export function markSettingsOpenPending() {
  settingsOpenPending = true;
}

export function isSettingsOpenPending() {
  return settingsOpenPending;
}

export function clearSettingsOpenPending() {
  settingsOpenPending = false;
}

export function agentChatMessageList(chatId: string): HTMLElement | null {
  if (typeof document === "undefined") return null;
  for (const pane of document.querySelectorAll<HTMLElement>(
    ".agent-chat-pane",
  )) {
    if (pane.dataset.chatId === chatId) {
      return pane.querySelector<HTMLElement>(".message-list");
    }
  }
  return null;
}

export function registerWorkbenchModeSetter(
  setter: ((mode: WorkbenchWindowMode) => void) | null,
) {
  modeSetter = setter;
  return () => {
    if (modeSetter === setter) modeSetter = null;
  };
}

export function enterEditorModeFromChat(projectId: string, chatId: string) {
  const list = agentChatMessageList(chatId);
  const scrollTop = list?.scrollTop ?? 0;
  returnAnchor = {
    projectId,
    chatId,
    scrollTop,
    pauseFollow: Boolean(
      list && list.scrollHeight - scrollTop - list.clientHeight > 64,
    ),
  };
  modeSetter?.("editor");
}

export function takeAgentChatReturnAnchor(projectId: string | null) {
  const anchor = returnAnchor;
  returnAnchor = null;
  return anchor && anchor.projectId === projectId ? anchor : null;
}
