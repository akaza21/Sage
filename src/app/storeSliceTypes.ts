import type {
  AcpCommandFailure,
  CodexAccount,
  CodexAuthResponse,
  CodexAuthScope,
} from "../domain/acp";
import type { AgentDiffRef } from "../domain/agentDiff";
import type {
  AttachedContext,
  ImageAttachedContext,
} from "../domain/attachedContext";
import type { ChatHandoffIntent } from "../domain/chatHandoff";
import type {
  ChatComposerDraft,
  ChatOwnershipEntry,
  ChatOwnershipIntent,
} from "../domain/chatOwnership";
import type { SessionAccessMode } from "../domain/sessionAccessMode";
import type {
  CreateProjectRequest,
  DirectoryListing,
  FileDiff,
  HarnessDefinition,
  ModelOption,
  ProjectLayoutRequest,
  RepositoryRef,
  ResourceRef,
  TrashResourceKind,
  WorkbenchTab,
} from "../domain/workbench";
import type {
  EditorContent,
  EditorContentBase,
} from "../features/files/editorContent";
import type { ActiveEditorState } from "../features/files/fileEditorController";
import type { FileNavigationSelectionIntent } from "../features/files/fileNavigation";

export type ResourceState<T> =
  | { phase: "loading" }
  | { phase: "ready"; value: T }
  | { phase: "error"; message: string };

export type CreateChatResult =
  | { status: "confirmed"; chatId: string }
  | { status: "confirmed-in-other-project" }
  | { status: "not-created" }
  | { status: "unconfirmed"; reconcile?: () => Promise<CreateChatResult> };

export interface BrowserSlice {
  userOpenedBrowserTabId: string | null;
  openBrowser: (
    url?: string,
    ownerChatId?: string | null,
  ) => Promise<void | string>;
  updateBrowserTabTitle: (
    tabId: string,
    url: string,
    documentTitle: string | null | undefined,
    revision: string,
  ) => void;
  updateBrowserTabFavicon: (
    tabId: string,
    dataUrl: string | null | undefined,
    revision: string,
  ) => void;
}

export type ChatRowAction = "archive" | "restore" | "delete";

export interface ChatRowError {
  projectId: string;
  chatId: string;
  action: ChatRowAction;
  message: string;
}

export type ChatActionReport = "row" | "workbench";

export interface ChatArchiveSlice {
  chatRowError: ChatRowError | null;
  archiveChat: (
    chatId: string,
    projectId?: string,
    report?: ChatActionReport,
  ) => Promise<boolean>;
  restoreChat: (
    chatId: string,
    projectId?: string,
    report?: ChatActionReport,
  ) => Promise<boolean>;
  /** Permanent; callers confirm first. */
  deleteChat: (chatId: string, projectId?: string) => Promise<boolean>;
  dismissChatRowError: () => void;
}

export interface ChatHandoffSlice {
  handoffChat: (intent: ChatHandoffIntent) => Promise<boolean>;
}

export interface ChatOwnershipSlice {
  chatOwnershipEpoch: number;
  chatUiById: Record<string, ChatOwnershipEntry>;
  chatError: string | null;
  captureChatOwnership: (
    chatId?: string,
    draft?: object,
  ) => ChatOwnershipIntent | null;
  setChatHarnessSelection: (
    intent: ChatOwnershipIntent,
    selection: { harnessId: string | null; modelId: string | null },
  ) => boolean;
  setChatComposer: (intent: ChatOwnershipIntent, text: string) => boolean;
  attachChatContext: (
    intent: ChatOwnershipIntent,
    context: AttachedContext,
  ) => boolean;
  detachChatContext: (
    intent: ChatOwnershipIntent,
    contextKey: string,
  ) => boolean;
  clearChatComposer: (
    intent: ChatOwnershipIntent,
    expectedPrompt: string,
    expectedContext: readonly AttachedContext[],
  ) => boolean;
  restoreChatComposer: (
    intent: ChatOwnershipIntent,
    prompt: string,
    context: readonly AttachedContext[],
  ) => boolean;
  setChatActionState: (
    intent: ChatOwnershipIntent,
    state: {
      sending: boolean;
      error: string | null;
      errorKind?: AcpCommandFailure["kind"] | null;
      errorUnavailableReason?: ChatOwnershipEntry["errorUnavailableReason"];
      errorBindingId?: string | null;
      errorReceivedAt?: number | null;
      modeError?: string | null;
      modeErrorOwner?: { sessionId: string; runtimeEpoch: string } | null;
      modeChanging?: boolean;
    },
  ) => boolean;
  setComposerText: (text: string) => void;
  sendPrompt: () => Promise<void>;
}

export type DraftCreation =
  | { status: "released" }
  | { status: "created"; chatId: string }
  | {
      status: "unconfirmed";
      chatId: string;
      reconcile: () => Promise<CreateChatResult>;
    };

/** A draft image's chip, with the file the created chat uploads. */
export type DraftImage = ImageAttachedContext & { file: File };

export interface NewChatDraft {
  /** Stable across immutable edits and project ownership recovery. */
  id: object;
  projectId: string | null;
  /** Undefined retains the owner project; null explicitly chooses no project. */
  targetProjectId?: string | null;
  text: string;
  /** Images for the first turn, at most MAX_PROMPT_IMAGES. They stay in the
   * WebView until the handoff uploads them into the created chat's composer. */
  images?: readonly DraftImage[];
  /** Names the draft's native file slot, released when the draft ends. */
  fileToken?: string;
  /** The slot's staged revision while it holds files, as the composer shows. */
  fileRevision?: string | null;
  harnessId: string | null;
  modelId: string | null;
  access: SessionAccessMode | null;
  effort: string | null;
  submission:
    | DraftCreation
    | { status: "submitting"; chatId: string; creation: DraftCreation };
  error: string | null;
}

export interface NewChatDraftOpenOptions {
  /** Automatic continuity must not supersede a later explicit navigation. */
  requestFocus?: boolean;
}

export type PendingFirstSend =
  | { projectId: string | null; chatId: null; ownershipEpoch: number }
  | {
      projectId: string;
      chatId: string;
      ownershipEpoch: number;
      /** The text handed to the chat; a different composer text cancels. */
      text: string;
      /** Sent, and waiting for the session's catalog to run a command. */
      held?: true;
      /** The staged batch the draft's files moved to, sent with it. */
      staged?: { revision: string };
    };

export interface NewChatDraftSlice {
  agentCenter: "chat" | "draft";
  newChatDraft: NewChatDraft | null;
  draftFocusRequest: number;
  newChatDraftOpening: boolean;
  /** Cancellation permits one continuity open; failure requires user retry. */
  newChatDraftOpenOutcome: "cancelled" | "failed" | null;
  /** A first send waiting for its chat, then for that chat's page. */
  pendingFirstSend: PendingFirstSend | null;
  openNewChatDraft: (
    projectId?: string | null,
    options?: NewChatDraftOpenOptions,
  ) => Promise<unknown>;
  updateNewChatDraft: (
    patch: Partial<
      Pick<
        NewChatDraft,
        "text" | "images" | "access" | "effort" | "targetProjectId"
      >
    >,
  ) => void;
  selectDraftHarness: (harnessId: string) => Promise<void>;
  selectDraftModel: (modelId: string) => void;
  sendNewChatDraft: () => Promise<void>;
  reloadNewChatDraft: () => Promise<void>;
  discardNewChatDraft: () => void;
}

export interface ChatSlice {
  setChatProject: (
    targetProjectId: string | null,
    sourceLayout?: ProjectLayoutRequest,
    sourceComposer?: ChatComposerDraft,
  ) => Promise<void>;
  createChat: (
    projectId?: string | null,
    chatId?: string,
  ) => Promise<CreateChatResult>;
  pinChat: (chatId: string, projectId?: string) => Promise<void>;
  moveChat: (
    chatId: string,
    targetProjectId: string,
    sourceProjectId?: string,
  ) => Promise<void>;
  openRailChat: (projectId: string, chatId: string) => Promise<void>;
  activateChat: (
    chatId: string,
    requestedTabs?: WorkbenchTab[],
    submission?: PendingFirstSend,
  ) => Promise<void>;
  renameChat: (
    chatId: string,
    title: string,
    projectId?: string,
  ) => Promise<boolean>;
}

export interface SaveAllFailure {
  resource: ResourceRef;
  message: string;
}

export interface SaveAllReport {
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

export type HarnessDiscoveryPhase =
  "idle" | "checking" | "signInRequired" | "waiting" | "ready" | "error";

export interface HarnessSlice {
  harnesses: HarnessDefinition[];
  selectedHarnessId: string | null;
  models: ModelOption[];
  selectedModelId: string | null;
  harnessRequestGeneration: number;
  harnessDiscoveryPhase: HarnessDiscoveryPhase;
  harnessDiscoveryError: string | null;
  /** Why discovery failed, when the harness reported it as unavailable. */
  harnessDiscoveryFailureReason: string | null;
  harnessAccount: CodexAccount | null;
  // Native epoch ms is comparable with persisted turn terminal times.
  harnessAccountReadStartedAt: number | null;
  pendingHarnessSignIn: CodexAuthScope | null;
  selectHarness: (
    harnessId: string,
    refresh?: boolean,
    preferredModel?: string | null,
  ) => Promise<void>;
  applyHarnessDiscovery: (harnesses: HarnessDefinition[]) => Promise<void>;
  loadHarnessModelsForProjection: (
    harnessId: string,
    selectedModelId: string | null,
    projectGeneration: number,
    projectId: string,
  ) => Promise<void>;
  retryHarnessDiscovery: () => Promise<void>;
  cancelHarnessSignIn: () => Promise<void>;
  logoutHarness: () => Promise<void>;
  signInHarnessWith: (
    call: (scope: CodexAuthScope) => Promise<CodexAuthResponse>,
    pending?: "checking" | "waiting",
  ) => Promise<void>;
  selectModel: (modelId: string) => void;
}

export interface ProjectSlice {
  projectGeneration: number;
  chatLayoutEpoch: number;
  nativeTransitionEpoch: number;
  projectTransitioning: boolean;
  initialize: () => Promise<void>;
  persistLayout: () => Promise<void>;
  closeWorkbench: () => Promise<void>;
  createProject: (request: CreateProjectRequest) => Promise<boolean>;
  ensureLocalProject: () => Promise<void>;
  addProjectRoot: () => Promise<void>;
  switchProject: (projectId: string) => Promise<void>;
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
