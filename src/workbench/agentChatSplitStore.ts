import { create } from "zustand";
import { createSettingWriter } from "../app/settingWriteQueue";
import { invokeNative, isTauriRuntime } from "../ports/nativeInvoke";
import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  isPersistentChatId,
  publishActiveSplitSnapshot,
  type PersistentChatSplit,
} from "./agentChatSplit";

export { isPersistentChatId, type PersistentChatSplit };
export const AGENT_CHAT_SPLIT_STORAGE_KEY = "sage.agent.chatSplit.v1";

type StoredMap = Record<string, PersistentChatSplit & { updatedAt: number }>;
const clampPct = (v: unknown) =>
  typeof v === "number" && Number.isFinite(v)
    ? Math.min(
        AGENT_CHAT_SPLIT_MAX,
        Math.max(AGENT_CHAT_SPLIT_MIN, Math.round(v)),
      )
    : 50;

function normalizeSplit(v: unknown): PersistentChatSplit | null {
  if (!v || typeof v !== "object") return null;
  const c = v as Record<string, unknown>;
  if (
    typeof c.projectId !== "string" ||
    !c.projectId ||
    c.projectId.length > 512 ||
    !isPersistentChatId(c.primaryChatId as string) ||
    !isPersistentChatId(c.secondaryChatId as string) ||
    c.primaryChatId === c.secondaryChatId
  )
    return null;
  return {
    projectId: c.projectId,
    primaryChatId: c.primaryChatId as string,
    secondaryChatId: c.secondaryChatId as string,
    splitPercent: clampPct(c.splitPercent),
  };
}

const trimStored = (
  entries: [string, PersistentChatSplit & { updatedAt: number }][],
) =>
  Object.fromEntries(
    entries.sort((a, b) => b[1].updatedAt - a[1].updatedAt).slice(0, 32),
  );

function readLocal(): StoredMap {
  try {
    const raw = JSON.parse(
      localStorage.getItem(AGENT_CHAT_SPLIT_STORAGE_KEY) || "null",
    ) as Record<string, Record<string, unknown>> | null;
    if (!raw || typeof raw !== "object") return {};
    return trimStored(
      Object.entries(raw).flatMap(([k, v]) => {
        const n = normalizeSplit(v);
        return n && n.projectId === k
          ? [
              [
                k,
                {
                  ...n,
                  updatedAt: typeof v?.updatedAt === "number" ? v.updatedAt : 0,
                },
              ],
            ]
          : [];
      }),
    );
  } catch {
    return {};
  }
}

const writer = createSettingWriter<PersistentChatSplit | null>(null);
let hydrateSeq = 0;
let ratioTimer: ReturnType<typeof setTimeout> | null = null;
const cancelRatio = () => {
  if (ratioTimer !== null) {
    clearTimeout(ratioTimer);
    ratioTimer = null;
  }
};

function persist(projectId: string, record: PersistentChatSplit | null) {
  cancelRatio();
  if (!isTauriRuntime()) {
    try {
      const map = readLocal();
      if (record) map[projectId] = { ...record, updatedAt: Date.now() };
      else delete map[projectId];
      localStorage.setItem(
        AGENT_CHAT_SPLIT_STORAGE_KEY,
        JSON.stringify(trimStored(Object.entries(map))),
      );
    } catch {
      // Ignore unavailable localStorage.
    }
    return;
  }
  writer.write(
    record,
    async (next) => {
      await invokeNative(
        next ? "set_agent_chat_split" : "clear_agent_chat_split",
        next ? { record: next } : { projectId },
      );
    },
    () => undefined,
  );
}

export interface AgentChatSplitState {
  persistentPair: PersistentChatSplit | null;
  hydratedProjectId: string | null;
  pendingSplitOriginChatId: string | null;
  hydrateForProject: (projectId: string | null) => Promise<void>;
  openChatToSide: (
    projectId: string,
    focusedChatId: string | null,
    targetChatId: string,
  ) => PersistentChatSplit | null;
  replaceFocusedSlot: (
    projectId: string,
    focusedChatId: string | null,
    nextChatId: string,
  ) => boolean;
  swapSplitPanes: (projectId: string) => void;
  setSplitPercent: (projectId: string, splitPercent: number) => void;
  closeSplitSlot: (projectId: string, closingChatId: string) => string | null;
  clearChatSplit: (projectId: string) => void;
  setPendingSplitOrigin: (originChatId: string | null) => void;
  consumePendingSplitOrigin: (projectId: string, newChatId: string) => boolean;
  resetForTest: () => void;
}

export const useAgentChatSplitStore = create<AgentChatSplitState>(
  (set, get) => ({
    persistentPair: null,
    hydratedProjectId: null,
    pendingSplitOriginChatId: null,
    async hydrateForProject(projectId) {
      const seq = ++hydrateSeq;
      if (!projectId)
        return set({ persistentPair: null, hydratedProjectId: null });
      let next: PersistentChatSplit | null = null;
      if (!isTauriRuntime()) {
        const s = readLocal()[projectId];
        if (s) next = normalizeSplit(s);
      } else {
        try {
          const n = normalizeSplit(
            await invokeNative<PersistentChatSplit | null>(
              "get_agent_chat_split",
              { projectId },
            ),
          );
          if (seq !== hydrateSeq) return;
          writer.persisted(n);
          if (n?.projectId === projectId) next = n;
        } catch {
          // Ignore unavailable localStorage.
        }
      }
      if (seq === hydrateSeq)
        set({ persistentPair: next, hydratedProjectId: projectId });
    },
    openChatToSide(projectId, focusedChatId, targetChatId) {
      if (
        !projectId ||
        !isPersistentChatId(focusedChatId) ||
        !isPersistentChatId(targetChatId) ||
        focusedChatId === targetChatId
      )
        return null;
      const cur = get().persistentPair;
      if (isChatInSplitPair(cur, projectId, targetChatId)) return cur;
      const next: PersistentChatSplit =
        cur?.projectId === projectId
          ? focusedChatId === cur.secondaryChatId
            ? { ...cur, primaryChatId: targetChatId }
            : { ...cur, secondaryChatId: targetChatId }
          : {
              projectId,
              primaryChatId: focusedChatId,
              secondaryChatId: targetChatId,
              splitPercent: 50,
            };
      set({ persistentPair: next, hydratedProjectId: projectId });
      persist(projectId, next);
      return next;
    },
    replaceFocusedSlot(projectId, focusedChatId, nextChatId) {
      const cur = get().persistentPair;
      if (cur?.projectId !== projectId || !isPersistentChatId(nextChatId))
        return false;
      if (isChatInSplitPair(cur, projectId, nextChatId)) return true;
      const next =
        focusedChatId === cur.secondaryChatId
          ? { ...cur, secondaryChatId: nextChatId }
          : { ...cur, primaryChatId: nextChatId };
      set({ persistentPair: next });
      persist(projectId, next);
      return true;
    },
    swapSplitPanes(projectId) {
      const cur = get().persistentPair;
      if (cur?.projectId !== projectId) return;
      const next = {
        projectId,
        primaryChatId: cur.secondaryChatId,
        secondaryChatId: cur.primaryChatId,
        splitPercent: clampPct(100 - cur.splitPercent),
      };
      set({ persistentPair: next });
      persist(projectId, next);
    },
    setSplitPercent(projectId, splitPercent) {
      const cur = get().persistentPair;
      const clamped = clampPct(splitPercent);
      if (cur?.projectId !== projectId || clamped === cur.splitPercent) return;
      set({ persistentPair: { ...cur, splitPercent: clamped } });
      cancelRatio();
      ratioTimer = setTimeout(() => {
        ratioTimer = null;
        const latest = get().persistentPair;
        if (latest?.projectId === projectId) persist(projectId, latest);
      }, 150);
    },
    closeSplitSlot(projectId, closingChatId) {
      const cur = get().persistentPair;
      if (cur?.projectId !== projectId) return null;
      const survivor =
        closingChatId === cur.primaryChatId
          ? cur.secondaryChatId
          : cur.primaryChatId;
      get().clearChatSplit(projectId);
      return survivor;
    },
    clearChatSplit(projectId) {
      if (get().persistentPair?.projectId === projectId)
        set({ persistentPair: null });
      persist(projectId, null);
    },
    setPendingSplitOrigin: (pendingSplitOriginChatId) =>
      set({ pendingSplitOriginChatId }),
    consumePendingSplitOrigin(projectId, newChatId) {
      const origin = get().pendingSplitOriginChatId;
      if (!origin) return false;
      set({ pendingSplitOriginChatId: null });
      return Boolean(get().openChatToSide(projectId, origin, newChatId));
    },
    resetForTest() {
      cancelRatio();
      hydrateSeq += 1;
      writer.persisted(null);
      set({
        persistentPair: null,
        hydratedProjectId: null,
        pendingSplitOriginChatId: null,
      });
      publishActiveSplitSnapshot(null, null);
    },
  }),
);

useAgentChatSplitStore.subscribe((s) =>
  publishActiveSplitSnapshot(s.persistentPair, s.hydratedProjectId),
);

export const isChatInSplitPair = (
  pair: PersistentChatSplit | null,
  projectId: string,
  chatId: string,
) =>
  Boolean(
    pair?.projectId === projectId &&
    (pair.primaryChatId === chatId || pair.secondaryChatId === chatId),
  );
