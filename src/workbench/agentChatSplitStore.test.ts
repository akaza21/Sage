import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
});
