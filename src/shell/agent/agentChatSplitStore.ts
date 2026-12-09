import { create } from "zustand";
import { createSettingWriter } from "../../shared/state/settingWriteQueue";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import {
  clearAgentChatSplitNative,
  getAgentChatSplitNative,
  setAgentChatSplitNative,
} from "../../ports/workbenchNativePort";
import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  isPersistentChatId,
  publishActiveSplitSnapshot,
  type PersistentChatSplit,
} from "./agentChatSplitSnapshot";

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

const isObj = (v: unknown): v is Record<string, unknown> =>
  Boolean(v) && typeof v === "object";

function normalizeSplit(v: unknown): PersistentChatSplit | null {
  if (!isObj(v)) return null;
  if (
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
    splitPercent: clampPct(v.splitPercent),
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
    );
    if (!isObj(raw)) return {};
    return trimStored(
      Object.entries(raw).flatMap(([k, v]) => {
        const n = normalizeSplit(v);
        return n && n.projectId === k
          ? [
              [
                k,
                {
                  ...n,
                  updatedAt:
                    isObj(v) && typeof v.updatedAt === "number"
                      ? v.updatedAt
                      : 0,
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
      if (next) await setAgentChatSplitNative(next);
      else await clearAgentChatSplitNative(projectId);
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
  (set, get) => {
    const currentFor = (projectId: string) => {
      const cur = get().persistentPair;
      return cur?.projectId === projectId ? cur : null;
    };
    const save = (
      projectId: string,
      next: PersistentChatSplit,
      hydrate?: boolean,
    ) => {
      set(
        hydrate
          ? { persistentPair: next, hydratedProjectId: projectId }
          : { persistentPair: next },
      );
      persist(projectId, next);
    };
    return {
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
              await getAgentChatSplitNative<PersistentChatSplit>(projectId),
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
        save(projectId, next, true);
        return next;
      },
      replaceFocusedSlot(projectId, focusedChatId, nextChatId) {
        const cur = currentFor(projectId);
        if (!cur || !isPersistentChatId(nextChatId)) return false;
        if (isChatInSplitPair(cur, projectId, nextChatId)) return true;
        save(
          projectId,
          focusedChatId === cur.secondaryChatId
            ? { ...cur, secondaryChatId: nextChatId }
            : { ...cur, primaryChatId: nextChatId },
        );
        return true;
      },
      swapSplitPanes(projectId) {
        const cur = currentFor(projectId);
        if (!cur) return;
        save(projectId, {
          projectId,
          primaryChatId: cur.secondaryChatId,
          secondaryChatId: cur.primaryChatId,
          splitPercent: clampPct(100 - cur.splitPercent),
        });
      },
      setSplitPercent(projectId, splitPercent) {
        const cur = currentFor(projectId);
        const clamped = clampPct(splitPercent);
        if (!cur || clamped === cur.splitPercent) return;
        set({ persistentPair: { ...cur, splitPercent: clamped } });
        cancelRatio();
        ratioTimer = setTimeout(() => {
          ratioTimer = null;
          const latest = currentFor(projectId);
          if (latest) persist(projectId, latest);
        }, 150);
      },
      closeSplitSlot(projectId, closingChatId) {
        const cur = currentFor(projectId);
        if (!cur) return null;
        const survivor =
          closingChatId === cur.primaryChatId
            ? cur.secondaryChatId
            : cur.primaryChatId;
        get().clearChatSplit(projectId);
        return survivor;
      },
      clearChatSplit(projectId) {
        if (currentFor(projectId)) set({ persistentPair: null });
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
      },
    };
  },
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

export function resizeAgentChatSplit({
  containerWidth,
  pointerOffset,
}: {
  containerWidth: number;
  pointerOffset: number;
}): number {
  return Number.isFinite(containerWidth) && containerWidth > 0
    ? clampPct((pointerOffset / containerWidth) * 100)
    : 50;
}

const SPLIT_VAR = "--agent-chat-split";
const splitHost = (panes: HTMLDivElement) =>
  panes.closest<HTMLElement>(".agent-chat-center") ?? panes;

export function previewAgentChatSplit(
  panes: HTMLDivElement,
  splitter: HTMLDivElement,
  value: number,
): void {
  splitter.setAttribute("aria-valuenow", String(value));
  splitHost(panes).style.setProperty(SPLIT_VAR, `${value}%`);
}

export function clearAgentChatSplitPreview(
  panes: HTMLDivElement | null,
  restore?: number,
  splitter?: HTMLDivElement | null,
): void {
  if (panes) {
    const host = splitHost(panes);
    if (restore !== undefined) host.style.setProperty(SPLIT_VAR, `${restore}%`);
    else host.style.removeProperty(SPLIT_VAR);
  }
  if (restore !== undefined)
    splitter?.setAttribute("aria-valuenow", String(restore));
}
