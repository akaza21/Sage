import { useWorkbenchStore } from "../../../app/store";
import { callAction, readField } from "../../../app/workbenchReads";
import type { EditorStateBridge } from "../editor/fileEditorController";
import { tabsWithEditorUpdate } from "./editorOperations";

export const useActiveFileDocument = /*#__PURE__*/ readField("activeEditor");
export const useOpenProjectName = (): string | undefined => {
  return useWorkbenchStore((s) => s.project?.name);
};
export const useFileNavigationTarget = /*#__PURE__*/ readField(
  "fileNavigationTarget",
);

export const useRootRepositoryState = (rootId: string | undefined) =>
  useWorkbenchStore((state) =>
    rootId
      ? state.repositories.roots.find((root) => root.rootId === rootId)?.state
      : undefined,
  );

export const filesEditorBridge: EditorStateBridge = {
  getActiveEditor: () => useWorkbenchStore.getState().activeEditor,
  setActiveEditor: (next, update) => {
    useWorkbenchStore.setState((state) => ({
      activeEditor: next,
      tabs: tabsWithEditorUpdate(state.tabs, next.resource, update),
    }));
  },
};

export const dispatchUpdateEditorContent = /*#__PURE__*/ callAction(
  "updateEditorContent",
);
export const dispatchSaveActiveEditor =
  /*#__PURE__*/ callAction("saveActiveEditor");
export const dispatchConsumeFileNavigationTarget = /*#__PURE__*/ callAction(
  "consumeFileNavigationTarget",
);
export const dispatchLoadEditor = /*#__PURE__*/ callAction("loadEditor");
