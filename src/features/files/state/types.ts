import type { AgentDiffRef } from "../../../domain/agentDiff";
import type { ResourceState } from "../../../domain/resourceIdentity";
import type { FileDiff } from "../../../domain/editor";
import type {
  DirectoryListing,
  TrashResourceKind,
} from "../../../domain/project";
import type { RepositoryRef } from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import type { EditorContent, EditorContentBase } from "../editor/editorContent";
import type { ActiveEditorState } from "../editor/fileEditorController";
import type { FileNavigationSelectionIntent } from "../editor/fileNavigation";

export interface SaveAllFailure {
  resource: ResourceRef;
  message: string;
}

interface SaveAllReport {
  projectId: string;
  failures: SaveAllFailure[];
}

export interface EditorConflictSlice {
  saveAllReport: SaveAllReport | null;
  editorCompareKey: string | null;
}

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
  reportEditorFailure: (
    error: unknown,
    action: "save" | "discard" | "keep" | "reload",
  ) => Promise<void>;
}

export interface FileCreateSlice {
  fileCreateInFlight: boolean;
  fileCreateError: string | null;
  fileCreateNotice: string | null;
  fileCreateRequestGeneration: number;
  clearFileCreateError: () => void;
  createProjectFile: (
    parent: ResourceRef,
    basename: string,
  ) => Promise<boolean>;
  folderCreateInFlight: boolean;
  folderCreateError: string | null;
  folderCreateNotice: string | null;
  folderCreateRequestGeneration: number;
  clearFolderCreateError: () => void;
  createProjectFolder: (
    parent: ResourceRef,
    basename: string,
  ) => Promise<boolean>;
}

export interface FileLocationNavigationRequest {
  projectId: string;
  transitionEpoch: number;
  resource: ResourceRef;
  lineNumber: number;
  columnNumber: number;
  selection: FileNavigationSelectionIntent;
}

export interface FileNavigationTarget extends FileLocationNavigationRequest {
  projectGeneration: number;
}

export interface FileNavigationSlice {
  fileNavigationTarget: FileNavigationTarget | null;
  consumeFileNavigationTarget: (target: FileNavigationTarget) => void;
  openFileLocation: (request: FileLocationNavigationRequest) => Promise<void>;
}

export interface FileRenameSlice {
  fileRenameInFlight: boolean;
  fileRenameError: string | null;
  fileRenameNotice: string | null;
  fileRenameRequestGeneration: number;
  clearFileRenameError: () => void;
  renameProjectFile: (
    source: ResourceRef,
    basename: string,
    releaseOpenFile?: boolean,
  ) => Promise<boolean>;
  renameProjectFolder: (
    source: ResourceRef,
    basename: string,
  ) => Promise<boolean>;
}

export interface ResourceSlice {
  directoryListings: Record<string, ResourceState<DirectoryListing>>;
  expandedDirectories: Record<string, boolean>;
  diffs: Record<string, ResourceState<FileDiff>>;
  requestGenerations: Record<string, number>;
  requestIntentSequence: number;
  openDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
    diffRef?: AgentDiffRef,
  ) => Promise<void>;
  openFile: (resource: ResourceRef) => Promise<void>;
  loadDirectory: (resource: ResourceRef, refresh?: boolean) => Promise<void>;
  toggleDirectory: (resource: ResourceRef) => void;
  selectDirectory: (resource: ResourceRef) => void;
  revealFile: (resource: ResourceRef) => Promise<void>;
  loadDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
    diffRef?: AgentDiffRef,
  ) => Promise<void>;
}

export interface ResourceTrashSlice {
  resourceTrashInFlight: boolean;
  resourceTrashError: string | null;
  resourceTrashNotice: string | null;
  resourceTrashRequestGeneration: number;
  clearResourceTrashError: () => void;
  trashProjectResource: (
    source: ResourceRef,
    kind: TrashResourceKind,
    releaseOpenFile?: boolean,
  ) => Promise<boolean>;
}
