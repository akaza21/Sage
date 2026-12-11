import { create } from "zustand";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import {
  applyAgentChatSplitIntentNative,
  getAgentChatSplitNative,
} from "../../ports/workbenchNativePort";
import {
  AGENT_CHAT_SPLIT_STORAGE_KEY,
  clampSplitPct as clampPct,
  normalizeSplit,
  readLocalSplits as readLocal,
  writeLocalSplit as writeLocal,
} from "./agentChatSplitLocal";
import {
  isChatInSplitPair,
  isPersistentChatId,
  publishActiveSplitSnapshot,
  type PersistentChatSplit,
} from "./agentChatSplitSnapshot";

export {
  AGENT_CHAT_SPLIT_STORAGE_KEY,
  isPersistentChatId,
  type PersistentChatSplit,
};

type SplitIntent =
  | { kind: "openToSide"; focusedChatId: string; targetChatId: string }
  | { kind: "replaceFocused"; focusedChatId: string | null; nextChatId: string }
  | { kind: "swapPanes" }
  | { kind: "setPercent"; splitPercent: number }
  | { kind: "closeSlot"; closingChatId: string }
  | { kind: "clear" };

type SplitTransition = {
  pair: PersistentChatSplit | null;
  survivor?: string | null;
  changed: boolean;
};

let intentChain: Promise<void> = Promise.resolve();
let intentSeq = 0;
let structuralSeq = 0;
let hydrateSeq = 0;
let ratioTimer: ReturnType<typeof setTimeout> | null = null;
let pendingRatio: { projectId: string; splitPercent: number } | null = null;

const cancelRatio = () => {
  if (ratioTimer !== null) {
    clearTimeout(ratioTimer);
    ratioTimer = null;
  }
  pendingRatio = null;
};

function enqueueNativeIntent(
  projectId: string,
  intent: SplitIntent,
  options?: {
    hydrate?: boolean;
    onOutcome?: (outcome: SplitTransition) => void;
  },
) {
  const mySeq = ++intentSeq;
  const isStructural = intent.kind !== "setPercent";
  const myStructuralSeq = isStructural ? ++structuralSeq : structuralSeq;
  intentChain = intentChain
    .then(async () => {
      const outcome = await applyAgentChatSplitIntentNative<SplitTransition>(
        projectId,
        intent,
      );
      const isCurrentProject =
        options?.hydrate ||
        useAgentChatSplitStore.getState().hydratedProjectId === projectId;
      if (isCurrentProject) {
        if (mySeq === intentSeq) {
          useAgentChatSplitStore.setState(
            options?.hydrate
              ? { persistentPair: outcome.pair, hydratedProjectId: projectId }
              : { persistentPair: outcome.pair },
          );
        } else if (
          isStructural &&
          myStructuralSeq === structuralSeq &&
          pendingRatio?.projectId === projectId &&
          outcome.pair
        ) {
          useAgentChatSplitStore.setState({
            persistentPair: {
              ...outcome.pair,
              splitPercent: pendingRatio.splitPercent,
            },
          });
        }
      }
      options?.onOutcome?.(outcome);
    })
    .catch(() => undefined);
}

/** Flush any debounced local percent drag (including from a previous project). */
function flushPendingRatio(discardForProjectId?: string) {
  const pending = pendingRatio;
  if (!pending) return;
  cancelRatio();
  if (discardForProjectId && pending.projectId === discardForProjectId) return;
  if (isTauriRuntime()) {
    enqueueNativeIntent(pending.projectId, {
      kind: "setPercent",
      splitPercent: pending.splitPercent,
    });
  } else {
    const cur = useAgentChatSplitStore.getState().persistentPair;
    if (cur?.projectId === pending.projectId)
      writeLocal(pending.projectId, cur);
  }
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
  closeSplitSlot: (
    projectId: string,
    closingChatId: string,
    onSurvivor?: (survivor: string) => void,
  ) => string | null;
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
    return {
      persistentPair: null,
      hydratedProjectId: null,
      pendingSplitOriginChatId: null,
      async hydrateForProject(projectId) {
        if (pendingRatio && pendingRatio.projectId !== projectId) {
          flushPendingRatio();
        }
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
            if (n?.projectId === projectId) next = n;
          } catch {
            // Ignore unavailable backend.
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
        flushPendingRatio();
        if (isTauriRuntime()) {
          enqueueNativeIntent(
            projectId,
            { kind: "openToSide", focusedChatId, targetChatId },
            { hydrate: true },
          );
          return get().persistentPair;
        }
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
        writeLocal(projectId, next);
        return next;
      },
      replaceFocusedSlot(projectId, focusedChatId, nextChatId) {
        const cur = currentFor(projectId);
        if (!cur || !isPersistentChatId(nextChatId)) return false;
        if (isChatInSplitPair(cur, projectId, nextChatId)) return true;
        flushPendingRatio();
        if (isTauriRuntime()) {
          enqueueNativeIntent(projectId, {
            kind: "replaceFocused",
            focusedChatId,
            nextChatId,
          });
          return true;
        }
        const next =
          focusedChatId === cur.secondaryChatId
            ? { ...cur, secondaryChatId: nextChatId }
            : { ...cur, primaryChatId: nextChatId };
        set({ persistentPair: next });
        writeLocal(projectId, next);
        return true;
      },
      swapSplitPanes(projectId) {
        const cur = currentFor(projectId);
        if (!cur) return;
        flushPendingRatio();
        if (isTauriRuntime()) {
          enqueueNativeIntent(projectId, { kind: "swapPanes" });
          return;
        }
        const next: PersistentChatSplit = {
          projectId,
          primaryChatId: cur.secondaryChatId,
          secondaryChatId: cur.primaryChatId,
          splitPercent: clampPct(100 - cur.splitPercent),
        };
        set({ persistentPair: next });
        writeLocal(projectId, next);
      },
      setSplitPercent(projectId, splitPercent) {
        const cur = currentFor(projectId);
        const clamped = clampPct(splitPercent);
        if (!cur || clamped === cur.splitPercent) return;
        if (pendingRatio && pendingRatio.projectId !== projectId) {
          flushPendingRatio();
        }
        // Bump intentSeq immediately so any in-flight backend response cannot
        // overwrite a newer local drag before the debounced percent flushes.
        intentSeq += 1;
        set({ persistentPair: { ...cur, splitPercent: clamped } });
        if (ratioTimer !== null) clearTimeout(ratioTimer);
        pendingRatio = { projectId, splitPercent: clamped };
        ratioTimer = setTimeout(() => flushPendingRatio(), 150);
      },
      closeSplitSlot(projectId, closingChatId, onSurvivor) {
        const cur = currentFor(projectId);
        if (!cur) return null;
        flushPendingRatio(projectId);
        if (isTauriRuntime()) {
          enqueueNativeIntent(
            projectId,
            { kind: "closeSlot", closingChatId },
            {
              onOutcome: (o) => {
                if (o.survivor) onSurvivor?.(o.survivor);
              },
            },
          );
          return null;
        }
        if (
          closingChatId !== cur.primaryChatId &&
          closingChatId !== cur.secondaryChatId
        )
          return null;
        const survivor =
          closingChatId === cur.primaryChatId
            ? cur.secondaryChatId
            : cur.primaryChatId;
        set({ persistentPair: null });
        writeLocal(projectId, null);
        onSurvivor?.(survivor);
        return survivor;
      },
      clearChatSplit(projectId) {
        flushPendingRatio(projectId);
        if (isTauriRuntime()) {
          enqueueNativeIntent(projectId, { kind: "clear" });
          return;
        }
        if (currentFor(projectId)) set({ persistentPair: null });
        writeLocal(projectId, null);
      },
      setPendingSplitOrigin: (pendingSplitOriginChatId) =>
        set({ pendingSplitOriginChatId }),
      consumePendingSplitOrigin(projectId, newChatId) {
        const origin = get().pendingSplitOriginChatId;
        if (!origin) return false;
        set({ pendingSplitOriginChatId: null });
        if (isTauriRuntime()) {
          if (
            !projectId ||
            !isPersistentChatId(origin) ||
            !isPersistentChatId(newChatId) ||
            origin === newChatId
          )
            return false;
          get().openChatToSide(projectId, origin, newChatId);
          return true;
        }
        return Boolean(get().openChatToSide(projectId, origin, newChatId));
      },
      resetForTest() {
        cancelRatio();
        intentChain = Promise.resolve();
        hydrateSeq += 1;
        intentSeq += 1;
        structuralSeq += 1;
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
