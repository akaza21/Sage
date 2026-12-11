import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  isPersistentChatId,
  type PersistentChatSplit,
} from "./agentChatSplitSnapshot";

export const AGENT_CHAT_SPLIT_STORAGE_KEY = "sage.agent.chatSplit.v1";

type StoredMap = Record<string, PersistentChatSplit & { updatedAt: number }>;

export const clampSplitPct = (v: unknown) =>
  typeof v === "number" && Number.isFinite(v)
    ? Math.min(
        AGENT_CHAT_SPLIT_MAX,
        Math.max(AGENT_CHAT_SPLIT_MIN, Math.round(v)),
      )
    : 50;

const isObj = (v: unknown): v is Record<string, unknown> =>
  Boolean(v) && typeof v === "object";

export function normalizeSplit(v: unknown): PersistentChatSplit | null {
  if (
    !isObj(v) ||
    typeof v.projectId !== "string" ||
    !v.projectId ||
    v.projectId.length > 512 ||
    !isPersistentChatId(v.primaryChatId as string) ||
    !isPersistentChatId(v.secondaryChatId as string) ||
    v.primaryChatId === v.secondaryChatId
  )
    return null;
  return {
    projectId: v.projectId,
    primaryChatId: v.primaryChatId as string,
    secondaryChatId: v.secondaryChatId as string,
    splitPercent: clampSplitPct(v.splitPercent),
  };
}

const trimStored = (
  entries: [string, PersistentChatSplit & { updatedAt: number }][],
) =>
  Object.fromEntries(
    entries.sort((a, b) => b[1].updatedAt - a[1].updatedAt).slice(0, 32),
  );

export function readLocalSplits(): StoredMap {
  try {
    const raw = JSON.parse(
      localStorage.getItem(AGENT_CHAT_SPLIT_STORAGE_KEY) || "null",
    );
    if (!isObj(raw)) return {};
    return trimStored(
      Object.entries(raw).flatMap(([k, v]) => {
        const n = normalizeSplit(v);
        if (!n || n.projectId !== k) return [];
        const updatedAt =
          isObj(v) && typeof v.updatedAt === "number" ? v.updatedAt : 0;
        return [[k, { ...n, updatedAt }]];
      }),
    );
  } catch {
    return {};
  }
}

export function writeLocalSplit(
  projectId: string,
  record: PersistentChatSplit | null,
) {
  try {
    const map = readLocalSplits();
    if (record) map[projectId] = { ...record, updatedAt: Date.now() };
    else delete map[projectId];
    localStorage.setItem(
      AGENT_CHAT_SPLIT_STORAGE_KEY,
      JSON.stringify(trimStored(Object.entries(map))),
    );
  } catch {
    // Ignore unavailable localStorage.
  }
}
