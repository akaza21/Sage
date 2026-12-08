import { useWorkbenchStore } from "../../app/store";
import { callAction, getField, readField } from "../../app/workbenchReads";

export const readPendingCloseTabId =
  /*#__PURE__*/ getField("pendingCloseTabId");
export const useRepositoryMutationError = /*#__PURE__*/ readField(
  "repositoryMutationError",
);

export function useSourceControlSidebarOpen(): boolean {
  return useWorkbenchStore(
    (state) => state.sidebarOpen && state.sidebarView === "sourceControl",
  );
}

export function useSaveAllFailedForCurrentProject(): boolean {
  return useWorkbenchStore((state) =>
    Boolean(
      state.saveAllReport &&
      state.saveAllReport.projectId === state.project?.id,
    ),
  );
}

export function useActiveFileLineEnding() {
  return useWorkbenchStore((state) => {
    const tab = state.tabs.find((item) => item.id === state.activeTabId);
    return tab?.kind === "file" && state.activeEditor?.phase === "ready"
      ? state.activeEditor.document.lineEnding
      : null;
  });
}

export function usePendingCloseTab() {
  return useWorkbenchStore((state) =>
    state.tabs.find((candidate) => candidate.id === state.pendingCloseTabId),
  );
}

export const dispatchCancelCloseTab =
  /*#__PURE__*/ callAction("cancelCloseTab");
export const dispatchSaveAndCloseTab =
  /*#__PURE__*/ callAction("saveAndCloseTab");
export const dispatchDiscardAndCloseTab =
  /*#__PURE__*/ callAction("discardAndCloseTab");
