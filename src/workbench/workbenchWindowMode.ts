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
  return !firstChatTabId(tabs);
}

export function firstChatTabId(
  tabs: ReadonlyArray<AgentCenterScanTab>,
): string | null {
  return collectChatTabIds(tabs)[0] ?? null;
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
}

let modeSetter: ((mode: WorkbenchWindowMode) => void) | null = null;
let returnAnchor: AgentChatReturnAnchor | null = null;
let settingsOpenPending = false;

export function pendingSettingsOpen(next?: boolean) {
  if (next !== undefined) settingsOpenPending = next;
  return settingsOpenPending;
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
