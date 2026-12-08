import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/resource";
import { tabsWithEditorUpdate, type EditorStateBridge } from "../../files";

export function readReadyEditorFor(file: ResourceRef) {
  const editor = useWorkbenchStore.getState().activeEditor;
  return editor?.phase === "ready" && sameResource(editor.resource, file)
    ? editor
    : null;
}

export function readUnsavedEdits(
  file: ResourceRef,
): "editor" | "buffer" | null {
  const { tabs, activeEditor } = useWorkbenchStore.getState();
  const tab = tabs.find(
    (candidate) =>
      candidate.kind === "file" &&
      !!candidate.resource &&
      sameResource(candidate.resource, file),
  );
  if (!tab?.dirty) return null;
  return activeEditor?.phase === "ready" &&
    sameResource(activeEditor.resource, file)
    ? "editor"
    : "buffer";
}

export function readSearchProjectFence(): Pick<
  WorkbenchState,
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "tabs"
  | "activeTabId"
> {
  return useWorkbenchStore.getState();
}

export function evictReplacedDiffs(files: readonly ResourceRef[]): void {
  useWorkbenchStore.setState((state) => {
    const diffs = { ...state.diffs };
    for (const file of files) delete diffs[resourceKey(file)];
    return { diffs };
  });
}

export const searchEditorBridge: EditorStateBridge = {
  getActiveEditor: () => useWorkbenchStore.getState().activeEditor,
  setActiveEditor: (editor, update) =>
    useWorkbenchStore.setState((state) => ({
      activeEditor: editor,
      tabs: tabsWithEditorUpdate(state.tabs, editor.resource, update),
    })),
};
