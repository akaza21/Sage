import { boundedError } from "../../../domain/errors";
import { sameResource } from "../../../domain/resourceIdentity";
import type {
  BufferSnapshotAck,
  BufferSnapshotRequest,
  EditorDocument,
  EditorSaveResult,
} from "../../../domain/editor";
import type { ResourceRef } from "../../../domain/resource";
import type { EditorPort } from "../../../ports/workbenchPorts";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import type { EditorContent, EditorContentBase } from "./editorContent";

export const EDITOR_SNAPSHOT_DELAY_MS = 750;

let formatBeforeSave: ((content: EditorContent) => string | null) | undefined;

export function setSaveContentFormatter(
  formatter: ((content: EditorContent) => string | null) | undefined,
): void {
  formatBeforeSave = formatter;
}

const MAX_SNAPSHOTS_PER_FLUSH = 8;

export type ActiveEditorState =
  | { phase: "loading"; resource: ResourceRef }
  | {
      phase: "error";
      resource: ResourceRef;
      message: string;
      kind?: "mixedLineEndings" | "notFound";
    }
  | {
      phase: "ready";
      resource: ResourceRef;
      document: EditorDocument;
      content: EditorContent;
      revision: number;
      persistedRevision: number;
      persisting: boolean;
      saving: boolean;
      /** A Sage-written operation failure; the disk conflict explains itself. */
      message: string | null;
      /** Native diagnostics, capped at 1024 UTF-16 code units. */
      details?: string;
      /** Numbers each failed operation, so every failure is a new notice. */
      failure?: number;
      /** Why the recovery copy failed; cleared once a copy, save, reload or Keep mine succeeds. */
      unstored?: string;
      unwatched?: string;
    };

export type ReadyEditorState = Extract<ActiveEditorState, { phase: "ready" }>;

export interface EditorStateBridge {
  getActiveEditor(): ActiveEditorState | null;
  setActiveEditor(
    editor: ActiveEditorState,
    update?: { dirty?: boolean; tabStatus?: "failed" | null },
  ): void;
}

export interface EditorLifecycleState {
  phase: "loading" | "error" | "ready";
  resource: ResourceRef;
  revision?: number;
  persistedRevision?: number;
  saving?: boolean;
  message?: string | null;
  unstored?: string;
  document?: { conflict: unknown | null };
}

export interface FileEditorController {
  loading(resource: ResourceRef): ActiveEditorState;
  failLoad(
    resource: ResourceRef,
    error: unknown,
    bridge: EditorStateBridge,
  ): void;
  load(
    resource: ResourceRef,
    bridge?: EditorStateBridge,
    canCommit?: (resource: ResourceRef) => boolean,
  ): Promise<EditorDocument>;
  ready(document: EditorDocument): ActiveEditorState;
  updateContent(
    bridge: EditorStateBridge,
    content: EditorContent,
    base?: EditorContentBase | null,
  ): void;
  snapshot(request: BufferSnapshotRequest): Promise<BufferSnapshotAck>;
  flush(bridge: EditorStateBridge): Promise<void>;
  scheduleSnapshot(flush: () => Promise<unknown>): () => void;
  save(
    bridge: EditorStateBridge,
    canCommit: (resource: ResourceRef) => boolean,
  ): Promise<EditorSaveResult | null>;
  /** Null if nothing was loaded. With `reload`, a File that is gone keeps its
   * edits, and the document is returned for the caller to show rather than shown. */
  discard(
    bridge: EditorStateBridge,
    canCommit: (resource: ResourceRef) => boolean,
    reload?: boolean,
  ): Promise<EditorDocument | null>;
}

function ready(document: EditorDocument): ReadyEditorState {
  return {
    phase: "ready",
    resource: document.resource,
    document,
    content: document.buffer.content,
    revision: document.buffer.revision,
    persistedRevision: document.buffer.revision,
    persisting: false,
    saving: false,
    message: null,
  };
}

function currentReady(bridge: EditorStateBridge): ReadyEditorState | null {
  const editor = bridge.getActiveEditor();
  return editor?.phase === "ready" ? editor : null;
}

function createFileEditorController(editor: EditorPort): FileEditorController {
  let snapshotTimer: number | undefined;

  const cancelScheduledSnapshot = () => {
    if (snapshotTimer !== undefined) {
      window.clearTimeout(snapshotTimer);
      snapshotTimer = undefined;
    }
  };

  const persistLatestEditor = async (bridge: EditorStateBridge) => {
    for (let attempt = 0; attempt < MAX_SNAPSHOTS_PER_FLUSH; attempt += 1) {
      const active = currentReady(bridge);
      if (!active || active.revision <= active.persistedRevision) {
        return;
      }
      const request: BufferSnapshotRequest = {
        resource: active.resource,
        base: active.document.base,
        lineEnding: active.document.lineEnding,
        content: String(active.content),
        revision: active.revision,
      };
      bridge.setActiveEditor({
        ...active,
        persisting: true,
        message: null,
        details: undefined,
      });
      try {
        const ack = await editor.snapshotEditorBuffer(request);
        const current = currentReady(bridge);
        if (!current || !sameResource(current.resource, request.resource)) {
          return;
        }
        const dirty = current.revision > ack.revision || ack.dirty;
        bridge.setActiveEditor(
          {
            ...current,
            persistedRevision: Math.max(
              current.persistedRevision,
              ack.revision,
            ),
            persisting: false,
            // Storage works again; a later edit gets its own copy.
            unstored: undefined,
          },
          { dirty },
        );
      } catch (error) {
        const current = currentReady(bridge);
        if (!current || !sameResource(current.resource, request.resource)) {
          return;
        }
        bridge.setActiveEditor({
          ...current,
          persisting: false,
          unstored: boundedError(error, 1024, "utf16"),
        });
        throw error;
      }
    }
    throw new Error(
      `editor snapshot flush reached its ${MAX_SNAPSHOTS_PER_FLUSH}-revision limit`,
    );
  };

  return {
    loading: (resource) => ({ phase: "loading", resource }),
    failLoad: (resource, error, bridge) => {
      const message = boundedError(error, 1024, "utf16");
      const rawKind = (error as { kind?: unknown } | null)?.kind;
      const kind =
        rawKind === "mixedLineEndings"
          ? "mixedLineEndings"
          : rawKind === "notFound" ||
              /\b(enoent|os error 2|no such file|cannot find the file|cannot find the path|file not found)\b/i.test(
                message,
              )
            ? "notFound"
            : undefined;
      bridge.setActiveEditor({
        phase: "error",
        resource,
        message,
        kind,
      });
    },
    load: async (resource, bridge, canCommit = () => true) => {
      const document = await editor.openEditorDocument(resource);
      if (bridge && canCommit(resource)) {
        bridge.setActiveEditor(ready(document), {
          dirty: document.dirty,
          tabStatus: document.conflict ? "failed" : undefined,
        });
      }
      return document;
    },
    ready,
    updateContent: (bridge, content, base) => {
      const active = currentReady(bridge);
      if (!active) {
        return;
      }
      const bufferContent = active.document.buffer.content;
      // Comparing text is the fallback; the length check spares the string for
      // most edits.
      const unchanged =
        base?.content === bufferContent
          ? base.unchanged
          : content.length === bufferContent.length &&
            String(content) === bufferContent;
      const dirty = unchanged ? active.document.dirty : true;
      bridge.setActiveEditor(
        {
          ...active,
          content,
          revision: active.revision + 1,
          message: null,
          details: undefined,
        },
        { dirty },
      );
    },
    snapshot: (request) => editor.snapshotEditorBuffer(request),
    flush: persistLatestEditor,
    scheduleSnapshot: (flush) => {
      cancelScheduledSnapshot();
      snapshotTimer = window.setTimeout(() => {
        snapshotTimer = undefined;
        void flush().catch(() => undefined);
      }, EDITOR_SNAPSHOT_DELAY_MS);
      return cancelScheduledSnapshot;
    },
    save: async (bridge, canCommit) => {
      cancelScheduledSnapshot();
      const active = currentReady(bridge);
      if (!active || !canCommit(active.resource)) {
        return null;
      }
      const formatted = formatBeforeSave?.(active.content) ?? null;
      bridge.setActiveEditor({
        ...active,
        ...(formatted !== null
          ? { content: formatted, revision: active.revision + 1 }
          : {}),
        saving: true,
        message: null,
        details: undefined,
      });
      await persistLatestEditor(bridge);
      const current = currentReady(bridge);
      if (!current || !canCommit(current.resource)) {
        return null;
      }
      const result = await editor.saveEditorDocument(current.resource);
      if (!canCommit(current.resource)) {
        return null;
      }
      bridge.setActiveEditor(ready(result.document), {
        dirty: result.document.dirty,
        tabStatus: result.document.conflict ? "failed" : null,
      });
      return result;
    },
    discard: async (bridge, canCommit, reload) => {
      cancelScheduledSnapshot();
      const active = currentReady(bridge);
      if (!active || !canCommit(active.resource)) {
        return null;
      }
      const document = await editor.discardEditorBuffer(
        active.resource,
        reload,
      );
      if (!canCommit(active.resource)) {
        return null;
      }
      if (!reload) {
        bridge.setActiveEditor(ready(document), {
          dirty: document.dirty,
          tabStatus: null,
        });
      }
      return document;
    },
  };
}

let sharedEditorPort: EditorPort | undefined;
let sharedFileEditorController: FileEditorController | undefined;

export function getFileEditorController(): FileEditorController {
  const editor = getWorkbenchPorts().editor;
  if (!sharedFileEditorController || sharedEditorPort !== editor) {
    sharedEditorPort = editor;
    sharedFileEditorController = createFileEditorController(editor);
  }
  return sharedFileEditorController;
}
