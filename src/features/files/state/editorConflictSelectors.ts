import { useWorkbenchStore } from "../../../app/store";
import type { SaveAllFailure, WorkbenchState } from "../../../app/storeTypes";
import { callAction, readField } from "../../../app/workbenchReads";
import type { ResourceRef } from "../../../domain/resource";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { EditorStateBridge } from "../editor/fileEditorController";
import { tabsWithEditorUpdate } from "./editorOperations";

export const useActiveEditor = /*#__PURE__*/ readField("activeEditor");
export const useEditorCompareKey = /*#__PURE__*/ readField("editorCompareKey");
export const setEditorCompareKey = (editorCompareKey: string | null): void =>
  useWorkbenchStore.setState({ editorCompareKey });

export const useEditorConflictBusy = (): boolean =>
  useWorkbenchStore(
    (state) =>
      state.projectTransitioning ||
      (state.activeEditor?.phase === "ready" && state.activeEditor.saving),
  );

export const useActiveSaveAllReport = (): WorkbenchState["saveAllReport"] =>
  useWorkbenchStore((state) =>
    state.saveAllReport?.projectId === state.project?.id
      ? state.saveAllReport
      : null,
  );

export const setSaveAllReport = (
  saveAllReport: WorkbenchState["saveAllReport"],
): void => useWorkbenchStore.setState({ saveAllReport });

export function pruneSaveAllReport(
  filterUnsaved: (
    failures: readonly SaveAllFailure[],
    tabs: WorkbenchState["tabs"],
  ) => SaveAllFailure[],
): void {
  useWorkbenchStore.setState(({ saveAllReport, tabs }) => {
    if (!saveAllReport) return {};
    const left = filterUnsaved(saveAllReport.failures, tabs);
    return {
      saveAllReport: left.length ? { ...saveAllReport, failures: left } : null,
    };
  });
}

export const conflictEditorBridge: EditorStateBridge = {
  getActiveEditor: () => useWorkbenchStore.getState().activeEditor,
  setActiveEditor: (next, update) => {
    useWorkbenchStore.setState((state) => ({
      activeEditor: next,
      tabs: tabsWithEditorUpdate(state.tabs, next.resource, update),
    }));
  },
};

export const updateFileTabStatus = (
  resource: ResourceRef,
  update: { dirty?: boolean; tabStatus: "failed" | null },
): void =>
  useWorkbenchStore.setState((state) => ({
    tabs: tabsWithEditorUpdate(state.tabs, resource, update),
  }));

export function invalidateSavedFilesCache(
  parentKeys: Iterable<string>,
  savedResources: readonly ResourceRef[],
): void {
  useWorkbenchStore.setState((state) => {
    const directoryListings = { ...state.directoryListings };
    const diffs = { ...state.diffs };
    for (const key of parentKeys) delete directoryListings[key];
    for (const resource of savedResources) delete diffs[resourceKey(resource)];
    return { directoryListings, diffs };
  });
}

export const dispatchReportEditorFailure = /*#__PURE__*/ callAction(
  "reportEditorFailure",
);
export const dispatchDiscardActiveEditor = /*#__PURE__*/ callAction(
  "discardActiveEditor",
);
export const dispatchSaveActiveEditorForConflict =
  /*#__PURE__*/ callAction("saveActiveEditor");

export function subscribeGitGutterRepository(
  resource: ResourceRef,
  onReload: () => void,
) {
  const rootOf = (state: WorkbenchState) =>
    state.repositories.roots.find((root) => root.rootId === resource.rootId);
  return useWorkbenchStore.subscribe((state, previous) => {
    const nextRoot = rootOf(state);
    if (nextRoot !== rootOf(previous)) {
      onReload();
      return;
    }
    if (
      previous.repositoryRefreshing &&
      !state.repositoryRefreshing &&
      sameResource(state.activeEditor?.resource, resource)
    ) {
      const entry = nextRoot?.changes.find(
        (change) => change.resource.relativePath === resource.relativePath,
      );
      if (!entry || entry.blobHash == null) onReload();
    }
  });
}
