import { afterEach, describe, expect, it } from "vitest";
import {
  createManagedLruMap,
  enforceRendererCacheBudget,
  nextRendererCacheTouch,
  registerRendererCache,
} from "./rendererCacheBudget";
import {
  clearCachedAcpPages,
  peekCachedAcpPage,
  writeCachedAcpPage,
} from "../../features/chat/acp/state/acpProjectionCache";
import {
  clearChangesFileDiffCacheForTest,
  readCachedDiff,
  writeCachedDiff,
} from "../../features/diff/changesFileDiffCache";
import type { AcpChatPage } from "../../domain/acp";
import type { FileDiff } from "../../domain/editor";

const MIB = 1024 * 1024;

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

describe("rendererCacheBudget unified 40 MiB cross-cache LRU", () => {
  afterEach(() => {
    clearCachedAcpPages();
    clearChangesFileDiffCacheForTest();
  });

  it("evicts globally oldest entries across ACP pages and diffs when combined bytes exceed 40 MiB", () => {
    const pressure = createManagedLruMap<string>("testPressureCache", 4);
    try {
      writeCachedAcpPage({
        page: stubPage("chat-old"),
        retainedBytes: 8 * MIB,
        retentionIncomplete: false,
      });
      writeCachedDiff("diff-mid", stubDiff("a.ts", 1_500_000)); // ~3 MiB
      expect(peekCachedAcpPage("proj-1", "chat-old")).not.toBeNull();
      // Touching chat-old made diff-mid the oldest across all caches.

      // 8 MiB + ~3 MiB + 32 MiB = ~43 MiB > 40 MiB -> evicts diff-mid (~3 MiB)
      pressure.set("p-new", "payload", 32 * MIB);
      expect(readCachedDiff("diff-mid")).toBeUndefined();
      expect(peekCachedAcpPage("proj-1", "chat-old")).not.toBeNull();
      expect(pressure.get("p-new")).toBe("payload");

      // Re-reading chat-old then p-new made chat-old the oldest; adding a 6 MiB page pushes to 46 MiB > 40 MiB.
      writeCachedAcpPage({
        page: stubPage("chat-new"),
        retainedBytes: 6 * MIB,
        retentionIncomplete: false,
      });
      expect(peekCachedAcpPage("proj-1", "chat-old")).toBeNull();
      expect(peekCachedAcpPage("proj-1", "chat-new")).not.toBeNull();
      expect(pressure.get("p-new")).toBe("payload");
    } finally {
      pressure.clear();
    }
  });

  it("evicts oldest entries across custom registered caches when combined bytes exceed 40 MiB", () => {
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
    const managed = createManagedLruMap<string>("customManagedTestCache", 4);
    try {
      itemsA.set("a1", {
        bytes: 25 * MIB,
        touchedAt: nextRendererCacheTouch(),
      });
      bytesA += 25 * MIB;
      itemsA.set("a2", {
        bytes: 20 * MIB,
        touchedAt: nextRendererCacheTouch(),
      });
      bytesA += 20 * MIB;

      enforceRendererCacheBudget();
      expect(bytesA).toBe(20 * MIB);
      expect(itemsA.has("a1")).toBe(false);
      expect(itemsA.has("a2")).toBe(true);

      // Adding 25 MiB in a separate managed LRU cache (45 MiB total) evicts older a2.
      managed.set("m1", "fresh", 25 * MIB);
      expect(itemsA.has("a2")).toBe(false);
      expect(bytesA).toBe(0);
      expect(managed.get("m1")).toBe("fresh");
    } finally {
      managed.clear();
      unregister();
    }
  });
});
