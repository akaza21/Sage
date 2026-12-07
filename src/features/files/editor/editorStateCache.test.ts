import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import {
  EditorStateCache,
  clampedSelection,
  matchingViewport,
  type CachedEditorTabState,
} from "./editorStateCache";

function entry(
  path: string,
  text: string,
  withBase = false,
  options?: {
    anchor?: number;
    head?: number;
    scrollTop?: number;
    scrollLeft?: number;
    documentIdentity?: string;
  },
): CachedEditorTabState {
  const state = EditorState.create({
    doc: text,
    selection:
      options?.anchor !== undefined || options?.head !== undefined
        ? { anchor: options.anchor ?? 0, head: options.head ?? 0 }
        : undefined,
  });
  return {
    state,
    scrollTop: options?.scrollTop ?? 0,
    scrollLeft: options?.scrollLeft ?? 0,
    documentIdentity: options?.documentIdentity,
    path,
    base: withBase ? { content: text, document: state.doc } : null,
  };
}

describe("EditorStateCache", () => {
  it("evicts least-recently-used entries when total bytes exceed maxBytes", () => {
    const e1 = entry("a.ts", "a".repeat(200));
    const e2 = entry("b.ts", "b".repeat(200));
    const e3 = entry("c.ts", "c".repeat(200));
    const probe = new EditorStateCache(24, 1_000_000, 1_000_000);
    probe.set("probe", e1);
    const single = probe.totalBytes;

    const cache = new EditorStateCache(24, single * 2 + 10, single * 2);
    cache.set("a", e1);
    cache.set("b", e2);
    expect(cache.size).toBe(2);
    expect(cache.totalBytes).toBe(single * 2);

    // Touch "a" so "b" becomes oldest LRU.
    expect(cache.get("a")).toBe(e1);

    cache.set("c", e3);
    expect(cache.size).toBe(2);
    expect(cache.get("b")).toBeUndefined();
    expect(cache.get("a")).toBe(e1);
    expect(cache.get("c")).toBe(e3);
    expect(cache.totalBytes).toBeLessThanOrEqual(single * 2 + 10);
  });

  it("refuses entries exceeding maxEntryBytes without evicting existing entries", () => {
    const small = entry("small.ts", "x".repeat(50));
    const huge = entry("huge.ts", "y".repeat(500), true);
    const probe = new EditorStateCache(24, 1_000_000, 1_000_000);
    probe.set("small", small);
    const smallBytes = probe.totalBytes;

    const cache = new EditorStateCache(24, smallBytes * 10, smallBytes * 3);
    cache.set("small", small);
    cache.set("huge", huge);

    expect(cache.size).toBe(1);
    expect(cache.get("small")).toBe(small);
    expect(cache.get("huge")).toBeUndefined();
    expect(cache.totalBytes).toBe(smallBytes);
  });

  it("updates totalBytes accurately when overwriting an existing key and on clear", () => {
    const v1 = entry("a.ts", "a".repeat(100));
    const v2 = entry("a.ts", "a".repeat(300));
    const cache = new EditorStateCache(24, 100_000, 100_000);

    cache.set("a", v1);
    const bytes1 = cache.totalBytes;
    expect(bytes1).toBeGreaterThan(200);
    cache.set("a", v2);
    expect(cache.size).toBe(1);
    expect(cache.totalBytes).toBeGreaterThan(bytes1);

    cache.clear();
    expect(cache.size).toBe(0);
    expect(cache.viewportSize).toBe(0);
    expect(cache.totalBytes).toBe(0);
  });

  it("preserves lightweight viewport selection and scroll for oversized entries outside the full-state byte budget", () => {
    const small = entry("small.ts", "x".repeat(50));
    const huge = entry("huge.ts", "y".repeat(500), true, {
      anchor: 120,
      head: 145,
      scrollTop: 4200,
      scrollLeft: 32,
      documentIdentity: "tab:huge\0r1\0fp1",
    });
    const probe = new EditorStateCache(24, 1_000_000, 1_000_000);
    probe.set("small", small);
    const smallBytes = probe.totalBytes;

    const cache = new EditorStateCache(24, smallBytes * 10, smallBytes * 3);
    cache.set("small", small);
    cache.set("huge", huge);

    expect(cache.size).toBe(1);
    expect(cache.totalBytes).toBe(smallBytes);
    expect(cache.get("huge")).toBeUndefined();
    expect(cache.viewportSize).toBe(1);
    expect(cache.getViewport("huge")).toEqual({
      anchor: 120,
      head: 145,
      scrollTop: 4200,
      scrollLeft: 32,
      documentIdentity: "tab:huge\0r1\0fp1",
      path: "huge.ts",
    });

    // If the same key later shrinks within maxEntryBytes, the viewport-only slot is cleared.
    cache.set("huge", entry("huge.ts", "tiny"));
    expect(cache.viewportSize).toBe(0);
    expect(cache.getViewport("huge")).toBeUndefined();
    expect(cache.get("huge")).toBeDefined();
  });

  it("bounds viewport-only entries with LRU eviction", () => {
    const defaultCapCache = new EditorStateCache(24, 1_000, 100);
    for (let i = 0; i < 36; i += 1) {
      defaultCapCache.set(`d${i}`, entry(`${i}.ts`, "z".repeat(200)));
    }
    expect(defaultCapCache.viewportSize).toBe(32);

    const cache = new EditorStateCache(24, 1_000, 100, 2);
    const oversized = (name: string, scrollTop: number) =>
      entry(name, "z".repeat(200), false, { scrollTop });

    cache.set("k1", oversized("1.ts", 100));
    cache.set("k2", oversized("2.ts", 200));
    expect(cache.viewportSize).toBe(2);
    expect(cache.totalBytes).toBe(0);

    // Promote k1 so k2 becomes oldest.
    expect(cache.getViewport("k1")?.scrollTop).toBe(100);
    cache.set("k3", oversized("3.ts", 300));

    expect(cache.viewportSize).toBe(2);
    expect(cache.getViewport("k2")).toBeUndefined();
    expect(cache.getViewport("k1")?.scrollTop).toBe(100);
    expect(cache.getViewport("k3")?.scrollTop).toBe(300);

    cache.clear();
    expect(cache.viewportSize).toBe(0);
  });
});

describe("viewport-only restore helpers", () => {
  const viewport = {
    anchor: 40,
    head: 4,
    scrollTop: 900,
    scrollLeft: 12,
    documentIdentity: "doc-1",
    path: "big.log",
  };

  it("reuses a viewport only for the same path and a compatible document", () => {
    expect(matchingViewport(viewport, { path: "big.log" })).toBe(viewport);
    expect(
      matchingViewport(viewport, {
        path: "big.log",
        documentIdentity: "doc-1",
      }),
    ).toBe(viewport);
    expect(
      matchingViewport(viewport, {
        path: "big.log",
        documentIdentity: "doc-2",
      }),
    ).toBeUndefined();
    expect(matchingViewport(viewport, { path: "other.log" })).toBeUndefined();
    expect(matchingViewport(undefined, { path: "big.log" })).toBeUndefined();
  });

  it("clamps the cached selection to the reloaded document", () => {
    const short = EditorState.create({ doc: "0123456789" });
    expect(clampedSelection(viewport, short)).toEqual({ anchor: 10, head: 4 });
    expect(clampedSelection({ anchor: 0, head: 0 }, short)).toBeNull();
    expect(clampedSelection({ anchor: -3, head: 2 }, short)).toEqual({
      anchor: 0,
      head: 2,
    });
  });
});
