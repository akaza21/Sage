import type { CreateProjectRequest } from "../domain/project";
import type { ResourceState } from "../domain/resourceIdentity";
import type { SettingsPageId } from "../domain/settingsNavigation";
import type {
  ArchivedChatSummary,
  ChatMessage,
  WorkbenchTab,
} from "../domain/chat";
import type { ProjectListItem, ProjectSummary } from "../domain/project";
import type { FileChange, ProjectRepositoryStatus } from "../domain/repository";
import type { ResourceRef } from "../domain/resource";
import type { BrowserSlice } from "../features/browser/state/types";
import type {
  ChatActionReport,
  ChatArchiveSlice,
  ChatHandoffSlice,
  ChatOwnershipSlice,
  ChatRowAction,
  ChatSlice,
  CreateChatResult,
  DraftCreation,
  NewChatDraft,
  NewChatDraftSlice,
  PendingFirstSend,
} from "../features/chat/state/types";
import type {
  EditorConflictSlice,
  EditorSlice,
  FileCreateSlice,
  FileNavigationSlice,
  FileNavigationTarget,
  FileRenameSlice,
  ResourceSlice,
  ResourceTrashSlice,
  SaveAllFailure,
} from "../features/files/state/types";
import type {
  RepositoryCheckoutSlice,
  RepositoryCommitSlice,
  RepositoryInventorySlice,
  RepositoryMutationSlice,
  RepositoryRemoteSlice,
} from "../features/git/state/types";
import type { HarnessSlice } from "../features/harness/state/types";

export type ChatFeatureSlice = ChatSlice &
  NewChatDraftSlice &
  ChatArchiveSlice &
  ChatHandoffSlice &
  ChatOwnershipSlice;
export type FilesFeatureSlice = EditorSlice &
  EditorConflictSlice &
  FileCreateSlice &
  FileNavigationSlice &
  FileRenameSlice &
  ResourceSlice &
  ResourceTrashSlice;
export type GitFeatureSlice = RepositoryInventorySlice &
  RepositoryCheckoutSlice &
  RepositoryCommitSlice &
  RepositoryMutationSlice &
  RepositoryRemoteSlice;

export type {
  BrowserSlice,
  ChatActionReport,
  ChatRowAction,
  CreateChatResult,
  DraftCreation,
  FileNavigationTarget,
  HarnessSlice,
  NewChatDraft,
  NewChatDraftSlice,
  ResourceState,
  SaveAllFailure,
};

export type SidebarView =
  "explorer" | "search" | "sourceControl" | "preview" | "outline";

/**
 * One pending request to open a chat's project terminal holding unrun input.
 * The composer stores it; only the dock showing that chat and project takes
 * it, opens a new tab and runs it with that tab's keystroke writer, or with
 * null when no tab can open. Left unset at startup: no startup code.
 */
export type TerminalHandoff = {
  projectId: string;
  projectGeneration: string;
  chatId: string;
  run: (type: ((text: string) => Promise<void>) | null) => void;
};

export interface WorkbenchState
  extends
    ChatSlice,
    NewChatDraftSlice,
    ChatArchiveSlice,
    ChatHandoffSlice,
    ChatOwnershipSlice,
    EditorSlice,
    EditorConflictSlice,
    FileCreateSlice,
    FileRenameSlice,
    HarnessSlice,
    ProjectSlice,
    BrowserSlice,
    RepositoryCommitSlice,
    RepositoryCheckoutSlice,
    RepositoryRemoteSlice,
    RepositoryInventorySlice,
    RepositoryMutationSlice,
    ResourceSlice,
    ResourceTrashSlice,
    FileNavigationSlice {
  phase: "booting" | "ready" | "error";
  error: string | null;
  browserClearNotice: string | null;
  terminalHandoff?: TerminalHandoff | null;
  projects: ProjectListItem[];
  unscopedChats: ProjectListItem[];
  project: ProjectSummary | null;
  tabs: WorkbenchTab[];
  archivedChats: ArchivedChatSummary[];
  activeTabId: string | null;
  selectedRootId: string | null;
  selectedResource: ResourceRef | null;
  sidebarOpen: boolean;
  sidebarView: SidebarView;
  sessionId: string | null;
  messages: ChatMessage[];
  repositories: ProjectRepositoryStatus;
  turnChanges: FileChange[];
  recoveryNotice: string | null;
  /** The stored workbench layout the native bootstrap carried; read once, at
   *  the workbench's first paint (workbenchLayoutStorage). */
  bootstrapWorkbenchLayout?: unknown;
  composerText: string;
  sending: boolean;
  sendRequestGeneration: number;
  repositoryRefreshing: boolean;
  repositoryRefreshSuperseded: boolean;
  repositoryRequestGeneration: number;
  selectRoot: (rootId: string) => void;
  activateTab: (tabId: string, submission?: PendingFirstSend) => Promise<void>;
  closeTab: (tabId: string) => void;
  refreshRepository: () => Promise<void>;
  setSidebarView: (view: SidebarView) => void;
  toggleSidebar: () => void;
  openSettings: (page?: SettingsPageId) => Promise<void>;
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

/**
 * A feature-scoped view of the one workbench store. Each feature's
 * `state/selectors.ts` binds the Zustand hook to the keys it declares, so a
 * feature can only read, write or subscribe to the workbench fields its
 * selector module lists. Same store, same subscriptions; narrower surface.
 */
export type ScopedWorkbenchView<K extends keyof WorkbenchState> = Pick<
  WorkbenchState,
  K
>;
export interface ScopedWorkbenchStore<K extends keyof WorkbenchState> {
  <T>(selector: (state: ScopedWorkbenchView<K>) => T): T;
  getState(): ScopedWorkbenchView<K>;
  setState(
    partial:
      | Partial<ScopedWorkbenchView<K>>
      | ((state: ScopedWorkbenchView<K>) => Partial<ScopedWorkbenchView<K>>),
  ): void;
  subscribe(
    listener: (
      state: ScopedWorkbenchView<K>,
      previous: ScopedWorkbenchView<K>,
    ) => void,
  ): () => void;
}
