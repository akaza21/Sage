import { useWorkbenchStore } from "../../../app/store";
import type { SaveAllFailure, WorkbenchState } from "../../../app/storeTypes";
import {
  resourceKey,
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/resource";
import type { EditorStateBridge } from "../editor/fileEditorController";
import { tabsWithEditorUpdate } from "./editorOperations";

/** The open file's editor document, or null when no file tab is active. */
export function useActiveFileDocument(): WorkbenchState["activeEditor"] {
  return useWorkbenchStore((state) => state.activeEditor);
}

/** Loaded Explorer directory listings, keyed by root-relative directory. */
export function useDirectoryListings(): WorkbenchState["directoryListings"] {
  return useWorkbenchStore((state) => state.directoryListings);
}

/** Which Explorer directories are expanded. */
export function useExpandedDirectories(): WorkbenchState["expandedDirectories"] {
  return useWorkbenchStore((state) => state.expandedDirectories);
}

/** The Explorer's selected file or folder, or null. */
export function useSelectedResource(): WorkbenchState["selectedResource"] {
  return useWorkbenchStore((state) => state.selectedResource);
}

export function useEditorCompareKey(): string | null {
  return useWorkbenchStore((state) => state.editorCompareKey);
}

export function setEditorCompareKey(editorCompareKey: string | null): void {
  useWorkbenchStore.setState({ editorCompareKey });
}

export function useEditorConflictBusy(): boolean {
  return useWorkbenchStore(
    (state) =>
      state.projectTransitioning ||
      (state.activeEditor?.phase === "ready" && state.activeEditor.saving),
  );
}

export function useActiveSaveAllReport(): WorkbenchState["saveAllReport"] {
  return useWorkbenchStore((state) =>
    state.saveAllReport?.projectId === state.project?.id
      ? state.saveAllReport
      : null,
  );
}

export function setSaveAllReport(
  saveAllReport: WorkbenchState["saveAllReport"],
): void {
  useWorkbenchStore.setState({ saveAllReport });
}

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

export function useRootRepositoryState(rootId: string | undefined) {
  return useWorkbenchStore((state) =>
    rootId
      ? state.repositories.roots.find((root) => root.rootId === rootId)?.state
      : undefined,
  );
}

export function useActiveEditorResource(): ResourceRef | null {
  return useWorkbenchStore((state) => state.activeEditor?.resource ?? null);
}

export function collapseAllExpandedDirectories(): void {
  useWorkbenchStore.setState({ expandedDirectories: {} });
}

export const useFileCreateNotice = () =>
  useWorkbenchStore((state) => state.fileCreateNotice);
export const useFolderCreateNotice = () =>
  useWorkbenchStore((state) => state.folderCreateNotice);
export const useFileRenameNotice = () =>
  useWorkbenchStore((state) => state.fileRenameNotice);
export const useResourceTrashNotice = () =>
  useWorkbenchStore((state) => state.resourceTrashNotice);
export const useFileRenameInFlight = () =>
  useWorkbenchStore((state) => state.fileRenameInFlight);
export const useFileRenameError = () =>
  useWorkbenchStore((state) => state.fileRenameError);
export const useResourceTrashInFlight = () =>
  useWorkbenchStore((state) => state.resourceTrashInFlight);
export const useResourceTrashError = () =>
  useWorkbenchStore((state) => state.resourceTrashError);

export function useResourceCreateInFlight(kind: "file" | "folder"): boolean {
  return useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateInFlight : state.folderCreateInFlight,
  );
}

export function useResourceCreateError(kind: "file" | "folder"): string | null {
  return useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateError : state.folderCreateError,
  );
}

export function useClearResourceCreateError(kind: "file" | "folder") {
  return useWorkbenchStore((state) =>
    kind === "file" ? state.clearFileCreateError : state.clearFolderCreateError,
  );
}

export function useResourceHasOpenTabState(
  source: ResourceRef | null,
  includeDescendants: boolean,
  releasesOpenFile: boolean,
  checkActiveEditor = false,
): boolean {
  return useWorkbenchStore((state) =>
    source && !releasesOpenFile
      ? state.tabs.some(
          (tab) =>
            (tab.kind === "file" || tab.kind === "diff") &&
            (includeDescendants
              ? sameOrDescendantResource(tab.resource, source)
              : sameResource(tab.resource, source)),
        ) ||
        (checkActiveEditor &&
          sameOrDescendantResource(state.activeEditor?.resource, source))
      : false,
  );
}

export const filesEditorBridge: EditorStateBridge = {
  getActiveEditor: () => useWorkbenchStore.getState().activeEditor,
  setActiveEditor: (next, update) => {
    useWorkbenchStore.setState((state) => ({
      activeEditor: next,
      tabs: tabsWithEditorUpdate(state.tabs, next.resource, update),
    }));
  },
};

export function updateFileTabStatus(
  resource: ResourceRef,
  update: { dirty?: boolean; tabStatus: "failed" | null },
): void {
  useWorkbenchStore.setState((state) => ({
    tabs: tabsWithEditorUpdate(state.tabs, resource, update),
  }));
}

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

export const dispatchUpdateEditorContent: WorkbenchState["updateEditorContent"] =
  (...args) => useWorkbenchStore.getState().updateEditorContent(...args);
export const dispatchSaveActiveEditor: WorkbenchState["saveActiveEditor"] = (
  ...args
) => useWorkbenchStore.getState().saveActiveEditor(...args);
export const dispatchDiscardActiveEditor: WorkbenchState["discardActiveEditor"] =
  (...args) => useWorkbenchStore.getState().discardActiveEditor(...args);
export const dispatchReportEditorFailure: WorkbenchState["reportEditorFailure"] =
  (...args) => useWorkbenchStore.getState().reportEditorFailure(...args);
export const dispatchConsumeFileNavigationTarget: WorkbenchState["consumeFileNavigationTarget"] =
  (...args) =>
    useWorkbenchStore.getState().consumeFileNavigationTarget(...args);
export const dispatchCreateProjectFile: WorkbenchState["createProjectFile"] = (
  ...args
) => useWorkbenchStore.getState().createProjectFile(...args);
export const dispatchCreateProjectFolder: WorkbenchState["createProjectFolder"] =
  (...args) => useWorkbenchStore.getState().createProjectFolder(...args);
export const dispatchRenameProjectFile: WorkbenchState["renameProjectFile"] = (
  ...args
) => useWorkbenchStore.getState().renameProjectFile(...args);
export const dispatchRenameProjectFolder: WorkbenchState["renameProjectFolder"] =
  (...args) => useWorkbenchStore.getState().renameProjectFolder(...args);
export const dispatchSelectRoot: WorkbenchState["selectRoot"] = (...args) =>
  useWorkbenchStore.getState().selectRoot(...args);

export function readFilesExplorerSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    projectGeneration: s.projectGeneration,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
    tabs: s.tabs,
    activeTabId: s.activeTabId,
    activeEditor: s.activeEditor,
    fileNavigationTarget: s.fileNavigationTarget,
    selectedResource: s.selectedResource,
    directoryListings: s.directoryListings,
    fileCreateInFlight: s.fileCreateInFlight,
    folderCreateInFlight: s.folderCreateInFlight,
    fileRenameInFlight: s.fileRenameInFlight,
    resourceTrashInFlight: s.resourceTrashInFlight,
  };
}

export function subscribeFilesExplorerState(
  listener: (state: ReturnType<typeof readFilesExplorerSnapshot>) => void,
) {
  return useWorkbenchStore.subscribe(() =>
    listener(readFilesExplorerSnapshot()),
  );
}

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
