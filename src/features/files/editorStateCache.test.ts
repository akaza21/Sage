import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import {
  EditorStateCache,
  type CachedEditorTabState,
} from "./editorStateCache";

function entry(
  path: string,
  text: string,
  withBase = false,
): CachedEditorTabState {
  const state = EditorState.create({ doc: text });
  return {
    state,
    scrollTop: 0,
    scrollLeft: 0,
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
    expect(cache.totalBytes).toBe(0);
  });
});
