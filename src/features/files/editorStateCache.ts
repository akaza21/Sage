import type { EditorState, Text } from "@codemirror/state";

export const MAX_CACHED_EDITOR_STATES = 24;
const MAX_CACHED_EDITOR_BYTES = 64 * 1024 * 1024;
const MAX_CACHED_EDITOR_ENTRY_BYTES = 32 * 1024 * 1024;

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

const estimateEditorTabStateBytes = (v: CachedEditorTabState) =>
  (v.state.doc.length +
    (v.base?.content.length ?? 0) +
    v.path.length +
    (v.documentIdentity?.length ?? 0)) *
  2;

/** Count- and byte-bounded LRU cache of CodeMirror EditorStates + scroll offsets per tab. */
export class EditorStateCache {
  private readonly entries = new Map<
    string,
    { value: CachedEditorTabState; bytes: number }
  >();
  private bytes = 0;
  private readonly maxEntryBytes: number;

  constructor(
    private readonly maxEntries = MAX_CACHED_EDITOR_STATES,
    private readonly maxBytes = MAX_CACHED_EDITOR_BYTES,
    maxEntryBytes?: number,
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

  set(key: string, value: CachedEditorTabState): void {
    const prev = this.entries.get(key);
    if (prev) {
      this.bytes -= prev.bytes;
      this.entries.delete(key);
    }
    const bytes = estimateEditorTabStateBytes(value);
    if (bytes > this.maxEntryBytes) return;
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
    this.bytes = 0;
  }

  get size(): number {
    return this.entries.size;
  }

  get totalBytes(): number {
    return this.bytes;
  }
}
