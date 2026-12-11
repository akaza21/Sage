import {
  Compartment,
  type EditorState,
  type Extension,
  type Text,
} from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import {
  enforceRendererCacheBudget,
  nextRendererCacheTouch,
  registerRendererCache,
} from "../../../shared/state/rendererCacheBudget";
import { bindEditorCachePurge } from "../../../shared/state/settingWriteQueue";
import type { EditorContent } from "./editorContent";

export const editorCompartments = [
  new Compartment(), // callbacks
  new Compartment(), // editable
  new Compartment(), // appearance
  new Compartment(), // editing
  new Compartment(), // themeMode
  new Compartment(), // language
] as const;

export const gitGutterCompartment = new Compartment();

export function reconfigureRestoredView(
  view: EditorView,
  ...exts: [Extension, Extension, Extension, Extension, Extension]
): void {
  view.dispatch({
    effects: [
      ...exts.map((ext, i) => editorCompartments[i]!.reconfigure(ext)),
      gitGutterCompartment.reconfigure([]),
    ],
  });
}

const MAX_CACHED_EDITOR_STATES = 16;
const MAX_CACHED_EDITOR_BYTES = 24 * 1024 * 1024;
const MAX_CACHED_EDITOR_ENTRY_BYTES = 12 * 1024 * 1024;
const MAX_VIEWPORT_ONLY_ENTRIES = 32;

export interface CachedEditorDocumentBase {
  content: string;
  document: Text;
}

export interface CachedEditorTabState {
  state: EditorState;
  scrollTop: number;
  scrollLeft: number;
  documentIdentity?: string;
  path: string;
  base: CachedEditorDocumentBase | null;
}

export interface CachedEditorViewportState {
  anchor: number;
  head: number;
  scrollTop: number;
  scrollLeft: number;
  documentIdentity?: string;
  path: string;
}

/**
 * The viewport-only entry for `next` while it still describes the same path
 * and, when both sides know it, the same document; otherwise undefined.
 */
export function matchingViewport<
  T extends { path: string; documentIdentity?: string },
>(
  viewport: T | undefined,
  next: { path: string; documentIdentity?: string },
): T | undefined {
  return viewport &&
    viewport.path === next.path &&
    (next.documentIdentity === undefined ||
      viewport.documentIdentity === undefined ||
      viewport.documentIdentity === next.documentIdentity)
    ? viewport
    : undefined;
}

/** The cached selection clamped to `state`'s document, or null at the start. */
export function clampedSelection(
  viewport: Pick<CachedEditorViewportState, "anchor" | "head">,
  state: EditorState,
): { anchor: number; head: number } | null {
  const clamp = (at: number) => Math.max(0, Math.min(at, state.doc.length));
  const anchor = clamp(viewport.anchor);
  const head = clamp(viewport.head);
  return anchor !== 0 || head !== 0 ? { anchor, head } : null;
}

const estimateEditorTabStateBytes = (v: CachedEditorTabState) =>
  (v.state.doc.length +
    (v.base?.content.length ?? 0) +
    v.path.length +
    (v.documentIdentity?.length ?? 0)) *
  2;

/**
 * Count- and byte-bounded LRU cache of CodeMirror EditorStates + scroll offsets
 * per tab, with a lightweight viewport-only side-map for documents exceeding
 * `maxEntryBytes` so large files keep selection and scroll across tab switches.
 */
export class EditorStateCache {
  private readonly entries = new Map<
    string,
    { value: CachedEditorTabState; bytes: number; touchedAt: number }
  >();
  private readonly viewportOnly = new Map<string, CachedEditorViewportState>();
  private bytes = 0;
  private readonly maxEntryBytes: number;

  constructor(
    private readonly maxEntries = MAX_CACHED_EDITOR_STATES,
    private readonly maxBytes = MAX_CACHED_EDITOR_BYTES,
    maxEntryBytes?: number,
    private readonly maxViewportEntries = MAX_VIEWPORT_ONLY_ENTRIES,
    private readonly onChange?: () => void,
  ) {
    this.maxEntryBytes = Math.min(
      maxEntryBytes ?? MAX_CACHED_EDITOR_ENTRY_BYTES,
      maxBytes,
    );
  }

  private touch<T>(map: Map<string, T>, key: string): T | undefined {
    const hit = map.get(key);
    if (hit !== undefined) {
      map.delete(key);
      map.set(key, hit);
    }
    return hit;
  }

  get(key: string): CachedEditorTabState | undefined {
    const hit = this.touch(this.entries, key);
    if (hit) hit.touchedAt = nextRendererCacheTouch();
    return hit?.value;
  }

  getViewport(key: string): CachedEditorViewportState | undefined {
    return this.touch(this.viewportOnly, key);
  }

  set(key: string, value: CachedEditorTabState): void {
    const prev = this.entries.get(key);
    if (prev) {
      this.bytes -= prev.bytes;
      this.entries.delete(key);
    }
    const bytes = estimateEditorTabStateBytes(value);
    if (bytes > this.maxEntryBytes) {
      const { anchor, head } = value.state.selection.main;
      const { scrollTop, scrollLeft, documentIdentity, path } = value;
      this.viewportOnly.delete(key);
      this.viewportOnly.set(key, {
        anchor,
        head,
        scrollTop,
        scrollLeft,
        documentIdentity,
        path,
      });
      while (this.viewportOnly.size > this.maxViewportEntries)
        this.viewportOnly.delete(this.viewportOnly.keys().next().value!);
      return;
    }
    this.viewportOnly.delete(key);
    this.entries.set(key, {
      value,
      bytes,
      touchedAt: nextRendererCacheTouch(),
    });
    this.bytes += bytes;
    while (this.entries.size > this.maxEntries || this.bytes > this.maxBytes) {
      this.evictOldest();
    }
    this.onChange?.();
  }

  oldestTouchedAt(): number | null {
    return this.entries.values().next().value?.touchedAt ?? null;
  }

  evictOldest(): boolean {
    const oldest = this.entries.entries().next().value;
    if (!oldest) return false;
    this.entries.delete(oldest[0]);
    this.bytes = Math.max(0, this.bytes - oldest[1].bytes);
    return true;
  }

  clear(): void {
    this.entries.clear();
    this.viewportOnly.clear();
    this.bytes = 0;
  }

  get size(): number {
    return this.entries.size;
  }

  get viewportSize(): number {
    return this.viewportOnly.size;
  }

  get totalBytes(): number {
    return this.bytes;
  }
}

const IDLE_PURGE_MS = 5 * 60 * 1000;
const sharedEditorStateCache = new EditorStateCache(
  MAX_CACHED_EDITOR_STATES,
  MAX_CACHED_EDITOR_BYTES,
  MAX_CACHED_EDITOR_ENTRY_BYTES,
  MAX_VIEWPORT_ONLY_ENTRIES,
  enforceRendererCacheBudget,
);
registerRendererCache({
  id: "editorStates",
  bytes: () => sharedEditorStateCache.totalBytes,
  oldestTouchedAt: () => sharedEditorStateCache.oldestTouchedAt(),
  evictOldest: () => sharedEditorStateCache.evictOldest(),
  clear: () => sharedEditorStateCache.clear(),
});
let activeEditorRuntimes = 0;
let idlePurgeTimer: ReturnType<typeof setTimeout> | null = null;
const clearPurgeTimer = () => {
  if (idlePurgeTimer !== null) {
    clearTimeout(idlePurgeTimer);
    idlePurgeTimer = null;
  }
};

export function acquireEditorStateCache(): EditorStateCache {
  activeEditorRuntimes += 1;
  clearPurgeTimer();
  return sharedEditorStateCache;
}

export function releaseEditorStateCache(): void {
  activeEditorRuntimes = Math.max(0, activeEditorRuntimes - 1);
  if (activeEditorRuntimes === 0 && idlePurgeTimer === null) {
    idlePurgeTimer = setTimeout(() => {
      idlePurgeTimer = null;
      if (activeEditorRuntimes === 0) sharedEditorStateCache.clear();
    }, IDLE_PURGE_MS);
  }
}

export function matchingCachedState(
  cache: EditorStateCache,
  props: {
    stateKey?: string;
    path: string;
    documentIdentity?: string;
    content: EditorContent;
  },
): CachedEditorTabState | undefined {
  const hit =
    props.stateKey !== undefined
      ? matchingViewport(cache.get(props.stateKey), props)
      : undefined;
  const len = props.content.length;
  if (!hit || hit.state.doc.length !== len) return undefined;
  return props.documentIdentity !== undefined &&
    hit.documentIdentity !== undefined &&
    len > 65_536
    ? hit
    : typeof props.content !== "string"
      ? hit.state.doc.eq(props.content)
        ? hit
        : undefined
      : hit.state.doc.toString() === props.content
        ? hit
        : undefined;
}

export function restoreViewScroll(
  view: EditorView,
  { scrollTop, scrollLeft }: { scrollTop: number; scrollLeft: number },
  stillActive: () => boolean,
): void {
  const apply = () => {
    view.scrollDOM.scrollTop = scrollTop;
    view.scrollDOM.scrollLeft = scrollLeft;
  };
  apply();
  view.requestMeasure({
    read: () => undefined,
    write: () => stillActive() && apply(),
  });
}

bindEditorCachePurge(() => {
  clearPurgeTimer();
  sharedEditorStateCache.clear();
});
