import type { EditorState, Text } from "@codemirror/state";

export const MAX_CACHED_EDITOR_STATES = 24;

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

/** Bounded LRU cache of CodeMirror EditorStates + scroll offsets per tab. */
export class EditorStateCache {
  private readonly entries = new Map<string, CachedEditorTabState>();

  constructor(private readonly maxEntries = MAX_CACHED_EDITOR_STATES) {}

  get(key: string): CachedEditorTabState | undefined {
    const hit = this.entries.get(key);
    if (!hit) return undefined;
    this.entries.delete(key);
    this.entries.set(key, hit);
    return hit;
  }

  set(key: string, value: CachedEditorTabState): void {
    if (this.entries.has(key)) this.entries.delete(key);
    this.entries.set(key, value);
    while (this.entries.size > this.maxEntries) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
  }

  clear(): void {
    this.entries.clear();
  }

  get size(): number {
    return this.entries.size;
  }
}
