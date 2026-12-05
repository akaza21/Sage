import { type StateCreator, type StoreApi } from "zustand";
import {
  parentResource,
  resourceKey,
  sameResource,
} from "../domain/resourceIdentity";
import { type ResourceRef } from "../domain/workbench";
import {
  type EditorContent,
  type EditorContentBase,
} from "../features/files/editorContent";
import {
  getFileEditorController,
  type ActiveEditorState,
  type EditorStateBridge,
} from "../features/files/fileEditorController";
import { enqueueEditorOperation } from "./editorOperations";
import {
  issueRequestIntent,
  matchesActiveTabIntent,
  matchesProjectIntent,
  matchesRequestIntent,
} from "./projectIntent";
import { type WorkbenchState } from "./store";

export type { ActiveEditorState } from "../features/files/fileEditorController";

export interface EditorSlice {
  activeEditor: ActiveEditorState | null;
  pendingCloseTabId: string | null;
  cancelCloseTab: () => void;
  saveAndCloseTab: () => Promise<void>;
  discardAndCloseTab: () => Promise<void>;
  loadEditor: (resource: ResourceRef) => Promise<void>;
  updateEditorContent: (
    content: EditorContent,
    base?: EditorContentBase | null,
  ) => void;
  flushActiveEditor: () => Promise<void>;
  saveActiveEditor: () => Promise<boolean>;
  discardActiveEditor: () => Promise<boolean>;
}

export const createEditorSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  EditorSlice
> = (set, get) => {
  const editorController = getFileEditorController();
  const editorState = storeEditorBridge(set, get);
  const reportFailure = async (error: unknown, action: "save" | "discard") => {
    const { actionFailed } =
      await import("../features/files/editorNoticeState");
    set({ error: actionFailed(editorState, error, action) });
  };

  const closePending = async (discard: boolean) => {
    const tabId = get().pendingCloseTabId;
    const tab = get().tabs.find((candidate) => candidate.id === tabId);
    if (!tab?.resource) {
      set({ pendingCloseTabId: null });
      return;
    }
    await get().activateTab(tab.id);
    const completed = discard
      ? await get().discardActiveEditor()
      : await get().saveActiveEditor();
    if (completed) {
      set({ pendingCloseTabId: null });
      get().closeTab(tab.id);
    }
  };

  const activeFileMatches = (
    generation: number,
    projectId: string,
    resource: ResourceRef,
  ) => {
    const s = get();
    return (
      !s.projectTransitioning &&
      matchesProjectIntent(s, generation, projectId) &&
      matchesActiveTabIntent(s, generation, projectId, "file", resource)
    );
  };
  const runEditorTransition = async <T>(
    action: "save" | "discard",
    fallback: T,
    work: (generation: number, projectId: string) => Promise<T>,
  ): Promise<T> => {
    const s = get();
    const generation = s.projectGeneration;
    const projectId = s.project?.id;
    if (!projectId || s.projectTransitioning) return fallback;
    try {
      return await work(generation, projectId);
    } catch (error) {
      if (matchesProjectIntent(get(), generation, projectId))
        await reportFailure(error, action);
      return fallback;
    }
  };

  return {
    activeEditor: null,
    pendingCloseTabId: null,
    cancelCloseTab: () => set({ pendingCloseTabId: null }),
    saveAndCloseTab: () => closePending(false),
    discardAndCloseTab: () => closePending(true),

    loadEditor: async (resource) => {
      const initial = get();
      const generation = initial.projectGeneration;
      const projectId = initial.project?.id;
      if (
        !projectId ||
        !matchesActiveTabIntent(
          initial,
          generation,
          projectId,
          "file",
          resource,
        )
      ) {
        return;
      }
      const active = initial.activeEditor;
      if (
        sameResource(active?.resource, resource) &&
        (active?.phase === "loading" || active?.phase === "ready")
      ) {
        return;
      }
      const requestKey = `editor:${resourceKey(resource)}`;
      let requestGeneration = 0;
      set((state) => {
        const request = issueRequestIntent(
          state.requestGenerations,
          requestKey,
          state.requestIntentSequence,
        );
        requestGeneration = request.token;
        return {
          activeEditor: editorController.loading(resource),
          requestGenerations: request.intents,
          requestIntentSequence: request.sequence,
        };
      });
      const stillLoading = (candidate: ResourceRef) =>
        matchesActiveTabIntent(
          get(),
          generation,
          projectId,
          "file",
          candidate,
        ) && matchesRequestIntent(get(), requestKey, requestGeneration);
      try {
        await editorController.load(resource, editorState, stillLoading);
      } catch (error) {
        if (!stillLoading(resource)) return;
        editorController.failLoad(resource, error, editorState);
      }
    },

    updateEditorContent: (content, base) => {
      const state = get();
      const editor = state.activeEditor;
      if (
        state.projectTransitioning ||
        !editor ||
        editor.phase !== "ready" ||
        editor.saving
      ) {
        return;
      }
      editorController.updateContent(editorState, content, base);
    },

    flushActiveEditor: () =>
      enqueueEditorOperation(() => editorController.flush(editorState)),

    saveActiveEditor: () =>
      runEditorTransition("save", false, async (generation, projectId) => {
        const savedResource = await enqueueEditorOperation(async () => {
          const s = get();
          if (
            s.projectTransitioning ||
            !matchesProjectIntent(s, generation, projectId)
          ) {
            return null;
          }
          const result = await editorController.save(editorState, (resource) =>
            activeFileMatches(generation, projectId, resource),
          );
          return result && result.outcome !== "conflict"
            ? result.document.resource
            : null;
        });
        if (!savedResource) return false;
        const parent = parentResource(savedResource);
        set((state) => {
          const directoryListings = { ...state.directoryListings };
          const diffs = { ...state.diffs };
          delete directoryListings[resourceKey(parent)];
          delete diffs[resourceKey(savedResource)];
          return { directoryListings, diffs };
        });
        const s = get();
        // Return immediately after the disk write; Git status & directory
        // listing refresh in the background so Ctrl+S stays < 30 ms.
        void s.refreshRepository();
        void s.loadDirectory(parent);
        return true;
      }),

    discardActiveEditor: () =>
      runEditorTransition("discard", false, (generation, projectId) =>
        enqueueEditorOperation(async () => {
          const s = get();
          if (
            s.projectTransitioning ||
            !matchesProjectIntent(s, generation, projectId)
          ) {
            return false;
          }
          const document = await editorController.discard(
            editorState,
            (resource) => activeFileMatches(generation, projectId, resource),
          );
          return document !== null;
        }),
      ),
  };
};

export function storeEditorBridge(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
): EditorStateBridge {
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

/**
 * The tabs array keeps its identity when nothing changes, so a keystroke does
 * not re-render every tabs subscriber.
 */
export function tabsWithEditorUpdate(
  tabs: WorkbenchState["tabs"],
  resource: ResourceRef,
  update?: { dirty?: boolean; tabStatus?: "failed" | null },
): WorkbenchState["tabs"] {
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
