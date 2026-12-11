import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  clearTauriInternals,
  createTauriCallbackBridge,
} from "../../test/__tests__/tauri";
import {
  AGENT_CHAT_SPLIT_STORAGE_KEY,
  useAgentChatSplitStore,
} from "./agentChatSplitStore";

describe("agentChatSplitStore", () => {
  beforeEach(() => {
    localStorage.removeItem(AGENT_CHAT_SPLIT_STORAGE_KEY);
    useAgentChatSplitStore.getState().resetForTest();
  });

  afterEach(() => {
    clearTauriInternals();
    vi.useRealTimers();
  });

  it("opens explicit persistent pairs, rejects ephemeral or equal ids, and persists across rehydration", async () => {
    const store = useAgentChatSplitStore.getState();

    expect(store.openChatToSide("proj-1", "chat:a", "chat:a")).toBeNull();
    expect(store.openChatToSide("proj-1", "chat:a", "side-1")).toBeNull();
    expect(store.openChatToSide("proj-1", "sub-1", "chat:b")).toBeNull();
    expect(useAgentChatSplitStore.getState().persistentPair).toBeNull();

    const opened = store.openChatToSide("proj-1", "chat:a", "chat:b");
    expect(opened).toEqual({
      projectId: "proj-1",
      primaryChatId: "chat:a",
      secondaryChatId: "chat:b",
      splitPercent: 50,
    });

    useAgentChatSplitStore.getState().resetForTest();
    expect(useAgentChatSplitStore.getState().persistentPair).toBeNull();

    await useAgentChatSplitStore.getState().hydrateForProject("proj-1");
    expect(useAgentChatSplitStore.getState().persistentPair).toEqual({
      projectId: "proj-1",
      primaryChatId: "chat:a",
      secondaryChatId: "chat:b",
      splitPercent: 50,
    });
  });

  it("replaces the unfocused slot on openChatToSide and replaces the focused slot on sidebar click", () => {
    const store = useAgentChatSplitStore.getState();
    store.openChatToSide("proj-1", "chat:a", "chat:b");

    // Focused is chat:a -> openChatToSide(chat:c) replaces unfocused secondary slot
    const replacedUnfocused = store.openChatToSide(
      "proj-1",
      "chat:a",
      "chat:c",
    );
    expect(replacedUnfocused).toMatchObject({
      primaryChatId: "chat:a",
      secondaryChatId: "chat:c",
    });

    // Normal click on chat:d while chat:c (secondary) is focused replaces secondary slot
    expect(store.replaceFocusedSlot("proj-1", "chat:c", "chat:d")).toBe(true);
    expect(useAgentChatSplitStore.getState().persistentPair).toMatchObject({
      primaryChatId: "chat:a",
      secondaryChatId: "chat:d",
    });

    // Clicking an already-paired chat leaves the pair intact
    expect(store.replaceFocusedSlot("proj-1", "chat:d", "chat:a")).toBe(true);
    expect(useAgentChatSplitStore.getState().persistentPair).toMatchObject({
      primaryChatId: "chat:a",
      secondaryChatId: "chat:d",
    });
  });

  it("swaps panes with mirrored split ratio, debounces ratio persistence, and returns survivor on close", () => {
    vi.useFakeTimers();
    const store = useAgentChatSplitStore.getState();
    store.openChatToSide("proj-1", "chat:a", "chat:b");

    store.setSplitPercent("proj-1", 62);
    expect(useAgentChatSplitStore.getState().persistentPair?.splitPercent).toBe(
      62,
    );
    vi.advanceTimersByTime(160);

    store.swapSplitPanes("proj-1");
    expect(useAgentChatSplitStore.getState().persistentPair).toEqual({
      projectId: "proj-1",
      primaryChatId: "chat:b",
      secondaryChatId: "chat:a",
      splitPercent: 38,
    });

    const survivor = store.closeSplitSlot("proj-1", "chat:b");
    expect(survivor).toBe("chat:a");
    expect(useAgentChatSplitStore.getState().persistentPair).toBeNull();
  });

  it("bounds localStorage fallback to 32 projects LRU", () => {
    const store = useAgentChatSplitStore.getState();
    for (let i = 0; i <= 34; i += 1) {
      store.openChatToSide(`proj-${i}`, "chat:a", "chat:b");
    }
    const raw = JSON.parse(
      localStorage.getItem(AGENT_CHAT_SPLIT_STORAGE_KEY) ?? "{}",
    ) as Record<string, unknown>;
    expect(Object.keys(raw).length).toBeLessThanOrEqual(32);
  });

  it("flushes debounced percent before swap and protects live drags from stale in-flight native replies", async () => {
    let stored = {
      projectId: "proj-1",
      primaryChatId: "chat:a",
      secondaryChatId: "chat:b",
      splitPercent: 50,
    };
    const calls: Array<Record<string, unknown>> = [];
    let swapGate: Promise<void> | null = null;
    let releaseSwap!: () => void;
    createTauriCallbackBridge(async (cmd, args) => {
      if (cmd === "get_agent_chat_split") return stored;
      if (cmd === "apply_agent_chat_split_intent") {
        const intent = args?.intent as Record<string, unknown>;
        calls.push(intent);
        if (intent.kind === "setPercent") {
          stored = { ...stored, splitPercent: intent.splitPercent as number };
          return { pair: { ...stored }, changed: true };
        }
        if (intent.kind === "swapPanes") {
          if (swapGate) await swapGate;
          stored = {
            ...stored,
            primaryChatId: stored.secondaryChatId,
            secondaryChatId: stored.primaryChatId,
            splitPercent: 100 - stored.splitPercent,
          };
          return { pair: { ...stored }, changed: true };
        }
        if (intent.kind === "closeSlot") {
          const survivor =
            intent.closingChatId === stored.primaryChatId
              ? stored.secondaryChatId
              : stored.primaryChatId;
          return { pair: null, survivor, changed: true };
        }
      }
      return null;
    });

    const flush = async () => {
      await vi.dynamicImportSettled();
      for (let i = 0; i < 10; i += 1) await Promise.resolve();
    };
    const store = useAgentChatSplitStore.getState();
    await store.hydrateForProject("proj-1");
    expect(useAgentChatSplitStore.getState().persistentPair).toEqual(stored);
    vi.useFakeTimers();

    // 1. Drag to 65 then swap within 150ms: must flush setPercent(65) before swapPanes -> 35.
    store.setSplitPercent("proj-1", 65);
    store.swapSplitPanes("proj-1");
    await flush();
    expect(calls.map((c) => c.kind)).toEqual(["setPercent", "swapPanes"]);
    expect(useAgentChatSplitStore.getState().persistentPair).toEqual({
      projectId: "proj-1",
      primaryChatId: "chat:b",
      secondaryChatId: "chat:a",
      splitPercent: 35,
    });

    // 2. Local drag while an earlier swap is in flight adopts swapped orientation
    //    without losing the dragged splitPercent.
    swapGate = new Promise<void>((resolve) => {
      releaseSwap = resolve;
    });
    store.swapSplitPanes("proj-1");
    await flush();
    store.setSplitPercent("proj-1", 68);
    releaseSwap();
    swapGate = null;
    await flush();
    expect(useAgentChatSplitStore.getState().persistentPair).toEqual({
      projectId: "proj-1",
      primaryChatId: "chat:a",
      secondaryChatId: "chat:b",
      splitPercent: 68,
    });
    await vi.advanceTimersByTimeAsync(160);
    await flush();
    expect(calls.at(-1)).toEqual({ kind: "setPercent", splitPercent: 68 });

    // 3. CloseSlot resolves survivor from backend transition.
    let closedSurvivor: string | null = null;
    store.closeSplitSlot("proj-1", "chat:a", (s) => {
      closedSurvivor = s;
    });
    await flush();
    expect(closedSurvivor).toBe("chat:b");
    expect(useAgentChatSplitStore.getState().persistentPair).toBeNull();
  });

  it("flushes a pending ratio drag for the previous project when switching or acting on another project", async () => {
    const flushed: Array<{
      projectId: string;
      intent: Record<string, unknown>;
    }> = [];
    createTauriCallbackBridge(async (cmd, args) => {
      if (cmd === "get_agent_chat_split") {
        const pid = args?.projectId as string;
        return {
          projectId: pid,
          primaryChatId: "chat:a",
          secondaryChatId: "chat:b",
          splitPercent: 50,
        };
      }
      if (cmd === "apply_agent_chat_split_intent") {
        const projectId = args?.projectId as string;
        const intent = args?.intent as Record<string, unknown>;
        flushed.push({ projectId, intent });
        return {
          pair: {
            projectId,
            primaryChatId: "chat:a",
            secondaryChatId: "chat:b",
            splitPercent:
              typeof intent.splitPercent === "number"
                ? intent.splitPercent
                : 50,
          },
          changed: true,
        };
      }
      return null;
    });

    const flush = async () => {
      await vi.dynamicImportSettled();
      for (let i = 0; i < 10; i += 1) await Promise.resolve();
    };
    const store = useAgentChatSplitStore.getState();
    await store.hydrateForProject("proj-1");
    vi.useFakeTimers();

    // Drag proj-1 ratio, then immediately act on proj-2 before the 150ms debounce fires.
    store.setSplitPercent("proj-1", 64);
    store.openChatToSide("proj-2", "chat:x", "chat:y");
    await flush();

    expect(flushed).toEqual([
      { projectId: "proj-1", intent: { kind: "setPercent", splitPercent: 64 } },
      {
        projectId: "proj-2",
        intent: {
          kind: "openToSide",
          focusedChatId: "chat:x",
          targetChatId: "chat:y",
        },
      },
    ]);
  });
});
