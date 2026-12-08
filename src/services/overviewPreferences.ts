import { invokeNative, isTauriRuntime } from "../ports/nativeInvoke";
import type { AcpUsageRequest } from "../domain/acp/acpUsage";
import { invokeAcp } from "./acpDesktopCommand";
import { isRecord, safeText } from "./acpDesktopGuards";

export interface OverviewBackgroundTerminal {
  handle: string;
  command: string;
}

export interface OverviewSectionPreferences {
  progress: boolean;
  pullRequests: boolean;
  subagents: boolean;
  backgroundTasks: boolean;
  goals: boolean;
  artifacts: boolean;
  changedFiles: boolean;
  outputs: boolean;
  sources: boolean;
  sessionDetails: boolean;
  uploads: boolean;
  showActiveTasksFooter: boolean;
}

export const DEFAULT_OVERVIEW_SECTION_PREFERENCES: OverviewSectionPreferences =
  {
    progress: true,
    pullRequests: true,
    subagents: true,
    backgroundTasks: true,
    goals: true,
    artifacts: true,
    changedFiles: true,
    outputs: true,
    sources: true,
    sessionDetails: true,
    uploads: false,
    showActiveTasksFooter: true,
  };

export type PullRequestState =
  "open" | "merged" | "draft" | "closed" | "unknown";

export interface ChatPullRequest {
  number: number;
  repo: string;
  url: string;
  title?: string | null;
  state: PullRequestState;
  headRef?: string | null;
  baseRef?: string | null;
  author?: string | null;
  bodyPreview?: string | null;
  fetchedAtMs?: number | null;
}

export interface ChatGoalRecord {
  id: string;
  objective: string;
  status: string;
  iterations: number;
  createdAtMs: number;
  completedAtMs?: number | null;
  lastReason?: string | null;
}

function coercePrefs(value: unknown): OverviewSectionPreferences {
  if (!isRecord(value)) return DEFAULT_OVERVIEW_SECTION_PREFERENCES;
  const out = { ...DEFAULT_OVERVIEW_SECTION_PREFERENCES };
  for (const key of Object.keys(
    DEFAULT_OVERVIEW_SECTION_PREFERENCES,
  ) as (keyof OverviewSectionPreferences)[]) {
    if (typeof value[key] === "boolean") out[key] = value[key];
  }
  return out;
}

export async function getOverviewSectionPreferences(): Promise<OverviewSectionPreferences> {
  if (!isTauriRuntime()) return DEFAULT_OVERVIEW_SECTION_PREFERENCES;
  try {
    return coercePrefs(
      await invokeNative<unknown>("get_overview_section_preferences"),
    );
  } catch {
    return DEFAULT_OVERVIEW_SECTION_PREFERENCES;
  }
}

export async function setOverviewSectionPreferences(
  preferences: OverviewSectionPreferences,
): Promise<OverviewSectionPreferences> {
  if (!isTauriRuntime()) return preferences;
  return coercePrefs(
    await invokeNative<unknown>("set_overview_section_preferences", {
      preferences,
    }),
  );
}

export async function getAgentOverviewOpen(
  chatId: string,
): Promise<boolean | null> {
  if (!isTauriRuntime() || !chatId) return null;
  try {
    const value = await invokeNative<unknown>("get_agent_overview_open", {
      chatId,
    });
    return typeof value === "boolean" ? value : null;
  } catch {
    return null;
  }
}

export async function setAgentOverviewOpen(
  chatId: string,
  open: boolean,
): Promise<boolean> {
  if (!isTauriRuntime() || !chatId) return open;
  try {
    const value = await invokeNative<unknown>("set_agent_overview_open", {
      chatId,
      open,
    });
    return typeof value === "boolean" ? value : open;
  } catch {
    return open;
  }
}

export async function listChatGoals(chatId: string): Promise<ChatGoalRecord[]> {
  if (!isTauriRuntime() || !chatId) return [];
  try {
    const value = await invokeNative<unknown>("list_chat_goals", { chatId });
    return Array.isArray(value) ? (value as ChatGoalRecord[]) : [];
  } catch {
    return [];
  }
}

export async function resolveChatPullRequests(
  chatId: string,
  urls: readonly string[],
): Promise<ChatPullRequest[]> {
  if (!isTauriRuntime() || !chatId) return [];
  try {
    const value = await invokeNative<unknown>("resolve_chat_pull_requests", {
      chatId,
      urls: [...urls],
    });
    return Array.isArray(value) ? (value as ChatPullRequest[]) : [];
  } catch {
    return [];
  }
}

export async function listOverviewTerminals(
  runtime: AcpUsageRequest,
): Promise<OverviewBackgroundTerminal[]> {
  try {
    const raw = await invokeAcp("get_background_terminals", runtime);
    if (!Array.isArray(raw) || raw.length > 32) return [];
    const out: OverviewBackgroundTerminal[] = [];
    for (const entry of raw) {
      if (!isRecord(entry)) continue;
      const handle = safeText(entry.handle, 128);
      const command = safeText(entry.command, 4_096);
      if (handle && command !== null) out.push({ handle, command });
    }
    return out;
  } catch {
    return [];
  }
}

export async function stopOverviewTerminal(
  runtime: AcpUsageRequest,
  handle: string,
): Promise<void> {
  await invokeAcp("stop_background_terminals", { runtime, handle });
}
