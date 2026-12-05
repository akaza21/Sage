import type { SettingsPageId } from "../domain/settingsNavigation";
import type {
  ArchivedChatSummary,
  ChatMessage,
  FileChange,
  ProjectListItem,
  ProjectRepositoryStatus,
  ProjectSummary,
  ResourceRef,
  WorkbenchTab,
} from "../domain/workbench";
import type {
  RepositoryCheckoutSlice,
  RepositoryCommitSlice,
  RepositoryInventorySlice,
  RepositoryMutationSlice,
  RepositoryRemoteSlice,
} from "./storeRepositorySliceTypes";
import type {
  BrowserSlice,
  ChatArchiveSlice,
  ChatHandoffSlice,
  ChatOwnershipSlice,
  ChatSlice,
  EditorConflictSlice,
  EditorSlice,
  FileCreateSlice,
  FileNavigationSlice,
  FileRenameSlice,
  HarnessSlice,
  NewChatDraftSlice,
  PendingFirstSend,
  ProjectSlice,
  ResourceSlice,
  ResourceState,
  ResourceTrashSlice,
} from "./storeSliceTypes";

export type { ResourceState };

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
