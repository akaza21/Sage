export type {
  CodeSpan,
  highlightCodeSource,
} from "./editor/CodeMirrorEditorRuntime";
export { MarkdownBlocks } from "./markdown/MarkdownBlocks";
export { contentText, type EditorContent } from "./editor/editorContent";
export { isDeletedOnDisk } from "./editor/editorDisk";
export {
  editorLanguageForPath,
  loadEditorLanguage,
  type EditorLanguage,
} from "./editor/editorLanguage";
export {
  getFileEditorController,
  type EditorStateBridge,
} from "./editor/fileEditorController";
export {
  loadCodeMirrorEditorRuntime,
  loadEditorConflictActions,
  loadEditorHistory,
  loadEditorTextReplace,
  loadExplorerSurface,
  loadFileSurface,
  loadSaveAllNotice,
  loadSnapshotProjection,
} from "./featureLoaders";
export {
  fileSurfaceCommandAvailable,
  runFileSurfaceCommand,
  type FileSurfaceCommand,
} from "./fileSurfaceCommandBus";
export {
  admitHttpWebUrl,
  renderMarkdownPreview,
  type InlineFormat,
  type MarkdownPreviewBlock,
  type MarkdownPreviewDocument,
} from "./markdown/markdownPreview";
export {
  renderMarkdownStream,
  type MarkdownStream,
} from "./markdown/markdownStream";
export {
  markdownListMarkerWidth,
  markdownTextLocations,
  markdownTextTail,
} from "./markdown/markdownTextLocations";
export { FileKindIcon } from "./explorer/FileKindIcon";
export {
  caretStatusLabel,
  useEditorCaretStore,
} from "./state/editorCaretStore";
export {
  canGoBack,
  canGoForward,
  goBack,
  goForward,
  recentEditorFiles,
} from "./state/editorHistory";
export {
  enqueueEditorOperation,
  tabsWithEditorUpdate,
} from "./state/editorOperations";
export { snapshotProjectionRevision } from "./state/snapshotProjection";
