import type { StoreApi } from "zustand";
import { sameResource } from "../../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../../domain/chat";
import type { ResourceRef } from "../../../domain/resource";
import type { WorkbenchState } from "../../../app/storeTypes";

const MAX_QUEUED_EDITOR_OPERATIONS = 8;

let editorOperationPipeline: Promise<void> = Promise.resolve();

let queuedEditorOperations = 0;

export function enqueueEditorOperation<T>(
  operation: () => Promise<T>,
): Promise<T> {
  if (queuedEditorOperations >= MAX_QUEUED_EDITOR_OPERATIONS) {
    return Promise.reject(
      new Error(
        `editor operation queue reached its ${MAX_QUEUED_EDITOR_OPERATIONS}-operation limit`,
      ),
    );
  }
  queuedEditorOperations += 1;
  const result = editorOperationPipeline.then(operation, operation);
  editorOperationPipeline = result.then(
    () => undefined,
    () => undefined,
  );
  void result.then(
    () => {
      queuedEditorOperations -= 1;
    },
    () => {
      queuedEditorOperations -= 1;
    },
  );
  return result;
}

export interface EditorTabUpdate {
  dirty?: boolean;
  tabStatus?: "failed" | null;
}

/**
 * The tabs array keeps its identity when nothing changes, so a keystroke does
 * not re-render every tabs subscriber.
 */
export function tabsWithEditorUpdate(
  tabs: WorkbenchTab[],
  resource: ResourceRef,
  update?: EditorTabUpdate,
): WorkbenchTab[] {
  if (!update) return tabs;
  // Every tab on the resource, since a File and its Diff can both be open.
  const next = tabs.map((tab) => {
    if (!sameResource(tab.resource, resource)) return tab;
    const dirty = update.dirty ?? tab.dirty;
    const status =
      update.tabStatus === undefined
        ? tab.status
        : (update.tabStatus ?? undefined);
    return dirty === tab.dirty && status === tab.status
      ? tab
      : { ...tab, dirty, status };
  });
  return next.some((tab, index) => tab !== tabs[index]) ? next : tabs;
}

export function storeEditorBridge(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
): {
  getActiveEditor: () => WorkbenchState["activeEditor"];
  setActiveEditor: (
    editor: NonNullable<WorkbenchState["activeEditor"]>,
    update?: EditorTabUpdate,
  ) => void;
} {
  return {
    getActiveEditor: () => get().activeEditor,
    setActiveEditor: (editor, update) => {
      set((state) => ({
        activeEditor: editor,
        tabs: tabsWithEditorUpdate(state.tabs, editor.resource, update),
      }));
    },
  };
}
