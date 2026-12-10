import { afterEach, describe, expect, it } from "vitest";
import {
  clearAllRendererCaches,
  enforceRendererCacheBudget,
  nextRendererCacheTouch,
  registerRendererCache,
  rendererCacheBreakdown,
  resetRendererCacheBudgetForTest,
  setRendererCacheBudgetForTest,
  totalRendererCacheBytes,
} from "./rendererCacheBudget";
import {
  clearCachedAcpPages,
  peekCachedAcpPage,
  writeCachedAcpPage,
} from "../features/chat/acp/state/acpProjectionCache";
import {
  clearChangesFileDiffCacheForTest,
  readCachedDiff,
  writeCachedDiff,
} from "../features/diff/changesFileDiffCache";
import type { AcpChatPage } from "../domain/acp";
import type { FileDiff } from "../domain/editor";

function stubPage(chatId: string): AcpChatPage {
  return {
    projectId: "proj-1" as never,
    chatId: chatId as never,
    title: chatId,
    projectionRevision: "1" as never,
    currentSessionId: "sess-1" as never,
    sessions: [],
    turns: [],
    nextCursor: null,
  };
}

function stubDiff(path: string, lineChars: number): FileDiff {
  return {
    resource: { rootId: "root-1", relativePath: path },
    hunks: [
      {
        header: "@@ -1,1 +1,1 @@",
        lines: [
          {
            kind: "added",
            text: "x".repeat(lineChars),
            oldLine: null,
            newLine: 1,
          },
        ],
      },
    ],
  } as unknown as FileDiff;
}

describe("rendererCacheBudget unified cross-cache LRU", () => {
  afterEach(() => {
    resetRendererCacheBudgetForTest();
    clearCachedAcpPages();
    clearChangesFileDiffCacheForTest();
  });

  it("evicts globally oldest entries across ACP pages and diffs when combined bytes exceed cap", () => {
    setRendererCacheBudgetForTest(5_000);

    writeCachedAcpPage({
      page: stubPage("chat-old"),
      retainedBytes: 2_500,
      retentionIncomplete: false,
    });
    writeCachedDiff("diff-mid", stubDiff("a.ts", 1_000)); // ~2170 bytes
    expect(totalRendererCacheBytes()).toBeLessThanOrEqual(5_000);
    expect(peekCachedAcpPage("proj-1", "chat-old")).not.toBeNull();
    // Touching chat-old made diff-mid the oldest across both caches.

    writeCachedAcpPage({
      page: stubPage("chat-new"),
      retainedBytes: 2_000,
      retentionIncomplete: false,
    });
    expect(totalRendererCacheBytes()).toBeLessThanOrEqual(5_000);
    expect(readCachedDiff("diff-mid")).toBeUndefined();
    expect(peekCachedAcpPage("proj-1", "chat-old")).not.toBeNull();
    expect(peekCachedAcpPage("proj-1", "chat-new")).not.toBeNull();
  });

  it("evicts across arbitrary registered caches and clears all cleanly", () => {
    setRendererCacheBudgetForTest(100);
    const itemsA = new Map<string, { bytes: number; touchedAt: number }>();
    let bytesA = 0;
    const unregister = registerRendererCache({
      id: "customTestCache",
      bytes: () => bytesA,
      oldestTouchedAt: () => itemsA.values().next().value?.touchedAt ?? null,
      evictOldest: () => {
        const oldest = itemsA.entries().next().value;
        if (!oldest) return false;
        itemsA.delete(oldest[0]);
        bytesA -= oldest[1].bytes;
        return true;
      },
      clear: () => {
        itemsA.clear();
        bytesA = 0;
      },
    });
    try {
      itemsA.set("a1", { bytes: 60, touchedAt: nextRendererCacheTouch() });
      bytesA += 60;
      itemsA.set("a2", { bytes: 60, touchedAt: nextRendererCacheTouch() });
      bytesA += 60;
      enforceRendererCacheBudget();
      expect(totalRendererCacheBytes()).toBeLessThanOrEqual(100);
      expect(itemsA.has("a1")).toBe(false);
      expect(itemsA.has("a2")).toBe(true);
      expect(rendererCacheBreakdown().customTestCache).toBe(60);

      clearAllRendererCaches();
      expect(totalRendererCacheBytes()).toBe(0);
    } finally {
      unregister();
    }
  });
});
