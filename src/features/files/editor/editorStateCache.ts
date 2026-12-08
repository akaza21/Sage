import type { EditorState, Text } from "@codemirror/state";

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
export function matchingViewport(
  viewport: CachedEditorViewportState | undefined,
  next: { path: string; documentIdentity?: string },
): CachedEditorViewportState | undefined {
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
    { value: CachedEditorTabState; bytes: number }
  >();
  private readonly viewportOnly = new Map<string, CachedEditorViewportState>();
  private bytes = 0;
  private readonly maxEntryBytes: number;

  constructor(
    private readonly maxEntries = MAX_CACHED_EDITOR_STATES,
    private readonly maxBytes = MAX_CACHED_EDITOR_BYTES,
    maxEntryBytes?: number,
    private readonly maxViewportEntries = MAX_VIEWPORT_ONLY_ENTRIES,
  ) {
    this.maxEntryBytes = Math.min(
      maxEntryBytes ?? MAX_CACHED_EDITOR_ENTRY_BYTES,
      maxBytes,
    );
  }

  get(key: string): CachedEditorTabState | undefined {
    const hit = this.entries.get(key);
    if (!hit) return undefined;
    this.entries.delete(key);
    this.entries.set(key, hit);
    return hit.value;
  }

  getViewport(key: string): CachedEditorViewportState | undefined {
    const hit = this.viewportOnly.get(key);
    if (!hit) return undefined;
    this.viewportOnly.delete(key);
    this.viewportOnly.set(key, hit);
    return hit;
  }

  set(key: string, value: CachedEditorTabState): void {
    const prev = this.entries.get(key);
    if (prev) {
      this.bytes -= prev.bytes;
      this.entries.delete(key);
    }
    const bytes = estimateEditorTabStateBytes(value);
    if (bytes > this.maxEntryBytes) {
      const main = value.state.selection.main;
      this.viewportOnly.delete(key);
      this.viewportOnly.set(key, {
        anchor: main.anchor,
        head: main.head,
        scrollTop: value.scrollTop,
        scrollLeft: value.scrollLeft,
        documentIdentity: value.documentIdentity,
        path: value.path,
      });
      while (this.viewportOnly.size > this.maxViewportEntries) {
        const oldest = this.viewportOnly.keys().next().value;
        if (oldest === undefined) break;
        this.viewportOnly.delete(oldest);
      }
      return;
    }
    this.viewportOnly.delete(key);
    this.entries.set(key, { value, bytes });
    this.bytes += bytes;
    while (this.entries.size > this.maxEntries || this.bytes > this.maxBytes) {
      const oldest = this.entries.entries().next().value;
      if (!oldest) break;
      this.entries.delete(oldest[0]);
      this.bytes -= oldest[1].bytes;
    }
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
