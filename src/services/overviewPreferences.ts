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

const PR_URL_RE =
  /^https?:\/\/github\.com\/([A-Za-z0-9._-]+)\/([A-Za-z0-9._-]+)\/pull\/([1-9]\d*)(?:[/?#]|$)/i;
const PR_STATES = new Set<PullRequestState>([
  "open",
  "merged",
  "draft",
  "closed",
  "unknown",
]);
const MAX_OVERVIEW_ITEMS = 64;
const MAX_PR_REQUEST_URLS = 32;

export function normalizePrUrl(raw: string): string | null {
  const m = PR_URL_RE.exec(raw.trim());
  return m
    ? `https://github.com/${m[1]!.toLowerCase()}/${m[2]!.toLowerCase()}/pull/${Number(m[3])}`
    : null;
}

function coercePrefs(value: unknown): OverviewSectionPreferences {
  const out = { ...DEFAULT_OVERVIEW_SECTION_PREFERENCES };
  if (!isRecord(value)) return out;
  for (const key of Object.keys(
    DEFAULT_OVERVIEW_SECTION_PREFERENCES,
  ) as (keyof OverviewSectionPreferences)[]) {
    if (typeof value[key] === "boolean") out[key] = value[key];
  }
  return out;
}

export async function getOverviewSectionPreferences(): Promise<OverviewSectionPreferences | null> {
  if (!isTauriRuntime()) return { ...DEFAULT_OVERVIEW_SECTION_PREFERENCES };
  try {
    const raw = await invokeNative<unknown>("get_overview_section_preferences");
    return isRecord(raw) ? coercePrefs(raw) : null;
  } catch {
    return null;
  }
}

export async function setOverviewSectionPreferences(
  preferences: OverviewSectionPreferences,
): Promise<OverviewSectionPreferences> {
  if (!isTauriRuntime()) return preferences;
  const raw = await invokeNative<unknown>("set_overview_section_preferences", {
    preferences,
  });
  return isRecord(raw) ? coercePrefs(raw) : preferences;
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
    const raw = await invokeNative<unknown>("list_chat_goals", { chatId });
    if (!Array.isArray(raw)) return [];
    const out: ChatGoalRecord[] = [];
    for (const entry of raw.slice(0, MAX_OVERVIEW_ITEMS)) {
      if (!isRecord(entry)) continue;
      const id = safeText(entry.id, 128);
      const objective = safeText(entry.objective, 1024);
      const status = safeText(entry.status, 32);
      if (
        !id ||
        !objective ||
        !status ||
        typeof entry.iterations !== "number" ||
        !Number.isFinite(entry.iterations) ||
        typeof entry.createdAtMs !== "number" ||
        !Number.isFinite(entry.createdAtMs)
      )
        continue;
      out.push({
        id,
        objective,
        status,
        iterations: Math.max(0, Math.floor(entry.iterations)),
        createdAtMs: entry.createdAtMs,
        completedAtMs:
          typeof entry.completedAtMs === "number" &&
          Number.isFinite(entry.completedAtMs)
            ? entry.completedAtMs
            : null,
        lastReason:
          typeof entry.lastReason === "string"
            ? safeText(entry.lastReason, 512)
            : null,
      });
    }
    return out;
  } catch {
    return [];
  }
}

export async function resolveChatPullRequests(
  chatId: string,
  urls: readonly string[],
): Promise<ChatPullRequest[]> {
  if (!isTauriRuntime() || !chatId) return [];
  const bounded: string[] = [];
  const seen = new Set<string>();
  for (const rawUrl of urls) {
    const canon = normalizePrUrl(rawUrl);
    if (!canon || seen.has(canon)) continue;
    seen.add(canon);
    bounded.push(canon);
    if (bounded.length >= MAX_PR_REQUEST_URLS) break;
  }
  if (!bounded.length) return [];
  try {
    const raw = await invokeNative<unknown>("resolve_chat_pull_requests", {
      chatId,
      urls: bounded,
    });
    if (!Array.isArray(raw)) return [];
    const out: ChatPullRequest[] = [];
    for (const entry of raw.slice(0, MAX_OVERVIEW_ITEMS)) {
      if (!isRecord(entry)) continue;
      const canonUrl =
        typeof entry.url === "string" ? normalizePrUrl(entry.url) : null;
      const repo = safeText(entry.repo, 128);
      const state =
        typeof entry.state === "string" &&
        PR_STATES.has(entry.state as PullRequestState)
          ? (entry.state as PullRequestState)
          : "unknown";
      if (
        !canonUrl ||
        !repo ||
        typeof entry.number !== "number" ||
        !Number.isSafeInteger(entry.number) ||
        entry.number <= 0
      )
        continue;
      out.push({
        number: entry.number,
        repo,
        url: canonUrl,
        title:
          typeof entry.title === "string" ? safeText(entry.title, 512) : null,
        state,
        headRef:
          typeof entry.headRef === "string"
            ? safeText(entry.headRef, 256)
            : null,
        baseRef:
          typeof entry.baseRef === "string"
            ? safeText(entry.baseRef, 256)
            : null,
        author:
          typeof entry.author === "string" ? safeText(entry.author, 128) : null,
        bodyPreview:
          typeof entry.bodyPreview === "string"
            ? safeText(entry.bodyPreview, 1024)
            : null,
        fetchedAtMs:
          typeof entry.fetchedAtMs === "number" &&
          Number.isFinite(entry.fetchedAtMs)
            ? entry.fetchedAtMs
            : null,
      });
    }
    return out;
  } catch {
    return [];
  }
}

export async function listOverviewTerminals(
  runtime: AcpUsageRequest,
): Promise<OverviewBackgroundTerminal[]> {
  try {
    const raw = await invokeAcp("get_background_terminals", runtime);
    if (!Array.isArray(raw)) return [];
    const out: OverviewBackgroundTerminal[] = [];
    for (const entry of raw.slice(0, 32)) {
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
