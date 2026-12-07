import type { EditorSlice } from "./types";
import { type StateCreator } from "zustand";
import {
  parentResource,
  resourceKey,
  sameResource,
} from "../../../domain/resourceIdentity";
import { type ResourceRef } from "../../../domain/workbench";
import type { FileEditorController } from "../editor/fileEditorController";
import {
  enqueueEditorOperation,
  storeEditorBridge,
} from "../../../app/editor/editorOperations";
import {
  issueRequestIntent,
  matchesActiveTabIntent,
  matchesProjectIntent,
  matchesRequestIntent,
} from "../../../app/project/projectIntent";
import { featureLoaders } from "../../../shared/state/featureAdapters";
import type { WorkbenchState } from "../../../app/storeTypes";

export const createEditorSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  EditorSlice
> = (set, get) => {
  let loadedController: FileEditorController | undefined;
  const loadEditorController = async (): Promise<FileEditorController> => {
    if (loadedController) return loadedController;
    const { getFileEditorController } =
      await import("../editor/fileEditorController");
    loadedController = getFileEditorController();
    return loadedController;
  };
  featureLoaders.editorCtrl = loadEditorController as never;
  const editorState = storeEditorBridge(set, get);
  const reportFailure = async (
    error: unknown,
    action: "save" | "discard" | "keep" | "reload",
  ) => {
    const { actionFailed } = await import("../editor/editorNoticeState");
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
    reportEditorFailure: reportFailure,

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
          activeEditor: { phase: "loading", resource },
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
      let editorController: FileEditorController | undefined;
      try {
        editorController = await loadEditorController();
        if (!stillLoading(resource)) return;
        await editorController.load(resource, editorState, stillLoading);
      } catch (error) {
        if (!stillLoading(resource)) return;
        if (editorController) {
          editorController.failLoad(resource, error, editorState);
        } else {
          set({
            activeEditor: {
              phase: "error",
              resource,
              message: String(error),
            },
          });
        }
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
      if (loadedController) {
        loadedController.updateContent(editorState, content, base);
        return;
      }
      const bufferContent = editor.document.buffer.content;
      const unchanged =
        base?.content === bufferContent
          ? base.unchanged
          : content.length === bufferContent.length &&
            String(content) === bufferContent;
      editorState.setActiveEditor(
        {
          ...editor,
          content,
          revision: editor.revision + 1,
          message: null,
          details: undefined,
        },
        { dirty: unchanged ? editor.document.dirty : true },
      );
    },

    flushActiveEditor: () =>
      enqueueEditorOperation(async () => {
        const active = get().activeEditor;
        if (!loadedController && (!active || active.phase !== "ready")) return;
        const ctrl = loadedController ?? (await loadEditorController());
        await ctrl.flush(editorState);
      }),

    saveActiveEditor: () =>
      runEditorTransition("save", false, async (generation, projectId) => {
        const editorController = await loadEditorController();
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
      runEditorTransition("discard", false, async (generation, projectId) => {
        const editorController = await loadEditorController();
        return enqueueEditorOperation(async () => {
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
        });
      }),
  };
};
