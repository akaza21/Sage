export const loadEditorConflictActions = () =>
  import("./state/editorConflictActions");
export const loadFileSurface = () => import("./FileSurface");
export const loadSaveAllNotice = () => import("./SaveAllNotice");
export const loadExplorerSurface = () => import("./explorer/ExplorerSurface");
export const loadCodeMirrorEditorRuntime = () =>
  import("./editor/CodeMirrorEditorRuntime");
export const loadEditorTextReplace = () => import("./editor/editorTextReplace");
export const loadEditorHistory = () => import("./state/editorHistory");
export const loadSnapshotProjection = () =>
  import("./state/snapshotProjection");
