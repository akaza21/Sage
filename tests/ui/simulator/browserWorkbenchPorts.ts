import { browserDesktop } from "./browserDesktop";
import { browserEditor } from "./browserEditor";
import type {
  ChatDeleteRequest,
  ChatLifecycleRequest,
  MoveChatRequest,
  PinChatRequest,
  ProjectLayoutRequest,
  RenameChatRequest,
} from "../../../src/domain/chat";
import type { EditorWatchSubscription } from "../../../src/domain/editorWatch";
import type {
  ProjectSwitchRequest,
  ProjectTransitionResult,
} from "../../../src/domain/project";
import type { ResourceRef } from "../../../src/domain/resource";
import type {
  AgentPort,
  ChatPort,
  EditorPort,
  ProjectPort,
  RepositoryPort,
  SettingsPort,
  WorkbenchPorts,
} from "../../../src/ports/workbenchPorts";
import {
  admitEditorSetting,
  admitEditorSettings,
  EDITOR_SETTINGS,
  type EditorSettings,
} from "../../../src/domain/editorSettingsCatalogue";
import {
  admitSessionAccessModes,
  type SessionAccessModes,
} from "../../../src/domain/sessionAccessMode";
import {
  DEFAULT_UI_APPEARANCE,
  admitUiAppearance,
  type UiAppearance,
} from "../../../src/domain/uiAppearance";

function uncommittedTransition(
  expectedTransitionEpoch: number,
): ProjectTransitionResult {
  return {
    committed: false,
    transitionEpoch: expectedTransitionEpoch,
    snapshot: null,
    recoveryError: null,
  };
}

const project: ProjectPort = {
  getBootstrapSnapshot: () => browserDesktop.getBootstrapSnapshot(),
  getProjectChatQueuedPrompts: async () => ({}),
  replaceChatQueuedPrompts: async () => {},
  pickProjectSourceFolder: () => Promise.resolve(null),
  createProject: (request, expectedActiveProjectId, expectedTransitionEpoch) =>
    browserDesktop.createProject(
      request,
      expectedActiveProjectId,
      expectedTransitionEpoch,
    ),
  addProjectRootFromPicker: (_projectId, expectedTransitionEpoch) =>
    Promise.resolve(uncommittedTransition(expectedTransitionEpoch)),
  persistProjectLayout: (request, expectedTransitionEpoch) =>
    browserDesktop.persistProjectLayout(request, expectedTransitionEpoch),
  persistProjectLayoutAndClose: (request, expectedTransitionEpoch) =>
    request
      ? browserDesktop.persistProjectLayout(request, expectedTransitionEpoch)
      : Promise.resolve(),
  switchProject: (request: ProjectSwitchRequest, expectedTransitionEpoch) =>
    browserDesktop.switchProject(request, expectedTransitionEpoch),
  ensureLocalProject: (expectedTransitionEpoch) =>
    browserDesktop.ensureLocalProject(expectedTransitionEpoch),
  listDirectory: (resource) => browserDesktop.listDirectory(resource),
  createProjectFile: (request) => browserDesktop.createProjectFile(request),
  createProjectFolder: (request) => browserDesktop.createProjectFolder(request),
  renameProjectFile: (request) => browserDesktop.renameProjectFile(request),
  renameProjectFolder: () =>
    Promise.reject(
      new Error("Folder rename is not available in the browser adapter"),
    ),
  trashProjectResource: (request) =>
    browserDesktop.trashProjectResource(request),
  watchWorkspaceNotify: () =>
    Promise.reject(
      new Error("workspace notify is not available in the browser adapter"),
    ),
  unwatchWorkspaceNotify: () =>
    Promise.reject(
      new Error("workspace notify is not available in the browser adapter"),
    ),
};

const settle = <T>(run: () => T): Promise<T> =>
  new Promise((resolve) => resolve(run()));

const editor: EditorPort = {
  readTextFile: (resource) =>
    settle(() => browserDesktop.readTextFile(resource)),
  openEditorDocument: (resource) =>
    settle(() => browserDesktop.openEditorDocument(resource)),
  snapshotEditorBuffer: (request) =>
    settle(() => browserDesktop.snapshotEditorBuffer(request)),
  saveEditorDocument: (resource) =>
    settle(() => browserDesktop.saveEditorDocument(resource)),
  discardEditorBuffer: (resource, keepIfAbsent) =>
    settle(() => browserDesktop.discardEditorBuffer(resource, keepIfAbsent)),
  rebaseEditorBuffer: (request) => settle(() => browserEditor.rebase(request)),
  watchEditorDocument: async (
    resource: ResourceRef,
  ): Promise<EditorWatchSubscription> => browserEditor.watch(resource),
};

const repository: RepositoryPort = {
  getRepositoryStatus: () => browserDesktop.getRepositoryStatus(),
  getRepositoryChangeStamp: async () => "browser",
  getFileDiff: (resource, scope) =>
    scope
      ? Promise.reject(
          new Error("Scoped Git diffs require the native Git backend."),
        )
      : browserDesktop.getFileDiff(resource),
  getFileGitBase: (resource, knownOid) =>
    browserDesktop.getFileGitBase(resource, knownOid),
  mutateGitFile: (request, expectedTransitionEpoch) =>
    browserDesktop.mutateGitFile(request, expectedTransitionEpoch),
  stageGitPaths: (request, epoch) =>
    browserDesktop.stageGitPaths(request, epoch),
  unstageGitPaths: (request, epoch) =>
    browserDesktop.unstageGitPaths(request, epoch),
  discardGitPaths: (request, epoch) =>
    browserDesktop.discardGitPaths(request, epoch),
  abortGitInProgress: (request, expectedTransitionEpoch) =>
    browserDesktop.abortGitInProgress(request, expectedTransitionEpoch),
  commitGitRepository: (request, expectedTransitionEpoch) =>
    browserDesktop.commitGitRepository(request, expectedTransitionEpoch),
  checkoutGitLocalBranch: (request, expectedTransitionEpoch) =>
    browserDesktop.checkoutGitLocalBranch(request, expectedTransitionEpoch),
  continueGitCherryPick: (request, expectedTransitionEpoch) =>
    browserDesktop.continueGitCherryPick(request, expectedTransitionEpoch),
  continueGitRebase: (request, expectedTransitionEpoch) =>
    browserDesktop.continueGitRebase(request, expectedTransitionEpoch),
  continueGitRevert: (request, expectedTransitionEpoch) =>
    browserDesktop.continueGitRevert(request, expectedTransitionEpoch),
  createGitLocalBranch: (request, expectedTransitionEpoch) =>
    browserDesktop.createGitLocalBranch(request, expectedTransitionEpoch),
  deleteGitLocalBranch: (request, expectedTransitionEpoch) =>
    browserDesktop.deleteGitLocalBranch(request, expectedTransitionEpoch),
  fetchGitRemote: (request, expectedTransitionEpoch) =>
    browserDesktop.fetchGitRemote(request, expectedTransitionEpoch),
  pullGitRepository: (request, expectedTransitionEpoch) =>
    browserDesktop.pullGitRepository(request, expectedTransitionEpoch),
  discoverProjectRepositories: async (request) => ({
    projectId: request.projectId,
    transitionEpoch: request.expectedTransitionEpoch,
    refs: [],
    truncated: false,
  }),
  resolveResourceRepository: async (request) => ({
    projectId: request.projectId,
    transitionEpoch: request.expectedTransitionEpoch,
    repository: { rootId: request.resource.rootId, relativePath: "" },
  }),
  getNestedRepositoryStatus: () =>
    Promise.reject(new Error("nested repository status is not implemented")),
  getNestedRepositoryFileDiff: () =>
    Promise.reject(new Error("nested repository Diff is not implemented")),
  pushGitRemote: (request, expectedTransitionEpoch) =>
    browserDesktop.pushGitRemote(request, expectedTransitionEpoch),
  renameGitLocalBranch: (request, expectedTransitionEpoch) =>
    browserDesktop.renameGitLocalBranch(request, expectedTransitionEpoch),
};

// cleanUp is fixture-only; the native app invokes its Tauri commands.
const chat: ChatPort & { cleanUp: typeof browserDesktop.cleanUp } = {
  setChatProject: (...args) => browserDesktop.setChatProject(...args),
  createChat: (
    currentLayout: ProjectLayoutRequest | null,
    expectedTransitionEpoch: number,
    projectId?: string | null,
    chatId?: string,
  ) =>
    browserDesktop.createChat(
      currentLayout,
      expectedTransitionEpoch,
      projectId,
      chatId,
    ),
  activateChat: (
    currentLayout: ProjectLayoutRequest,
    expectedTransitionEpoch: number,
  ) => browserDesktop.activateChat(currentLayout, expectedTransitionEpoch),
  renameChat: (request: RenameChatRequest, expectedTransitionEpoch: number) =>
    browserDesktop.renameChat(request, expectedTransitionEpoch),
  archiveChat: (
    request: ChatLifecycleRequest,
    expectedTransitionEpoch: number,
  ) => browserDesktop.archiveChat(request, expectedTransitionEpoch),
  restoreChat: (
    request: ChatLifecycleRequest,
    expectedTransitionEpoch: number,
  ) => browserDesktop.restoreChat(request, expectedTransitionEpoch),
  deleteChat: (request: ChatDeleteRequest, expectedTransitionEpoch: number) =>
    browserDesktop.deleteChat(request, expectedTransitionEpoch),
  cleanUp: browserDesktop.cleanUp,
  moveChat: (request: MoveChatRequest, expectedTransitionEpoch: number) =>
    browserDesktop.moveChat(request, expectedTransitionEpoch),
  pinChat: (request: PinChatRequest, expectedTransitionEpoch: number) =>
    browserDesktop.pinChat(request, expectedTransitionEpoch),
};

const listBrowserHarnesses = () =>
  browserDesktop.getBootstrapSnapshot().then((snapshot) => snapshot.harnesses);

const agent: AgentPort = {
  listHarnesses: listBrowserHarnesses,
  refreshHarnesses: listBrowserHarnesses,
  listHarnessModels: (harnessId) => browserDesktop.listHarnessModels(harnessId),
  sendPrompt: (request) => browserDesktop.sendPrompt(request),
};

// The browser lane keeps Editor settings for the tab's session, so a reload
// stands in for the desktop app's restart. The desktop app stores them in
// SQLite instead.
const EDITOR_SETTINGS_STORAGE_KEY = "sage.browser.editorSettings";

function readBrowserEditorSettings(): EditorSettings {
  try {
    const stored = sessionStorage.getItem(EDITOR_SETTINGS_STORAGE_KEY);
    return admitEditorSettings(stored ? JSON.parse(stored) : null);
  } catch {
    return admitEditorSettings(null);
  }
}

function writeBrowserEditorSettings(settings: EditorSettings) {
  try {
    sessionStorage.setItem(
      EDITOR_SETTINGS_STORAGE_KEY,
      JSON.stringify(settings),
    );
  } catch {
    // Storage can be unavailable; the values still last for this page.
  }
}

let editorSettings: EditorSettings = readBrowserEditorSettings();
let sessionAccessModes: SessionAccessModes = {};
let uiAppearance: UiAppearance = DEFAULT_UI_APPEARANCE;

const settings: SettingsPort = {
  getEditorSettings: () => Promise.resolve(editorSettings),
  setEditorSettings: (changes) => {
    // Match the desktop store: a value of the wrong type refuses the change.
    const wrongType = EDITOR_SETTINGS.find(
      (spec) =>
        spec.key in changes &&
        admitEditorSetting(spec, changes[spec.key]) === undefined,
    );
    if (wrongType) {
      return Promise.reject(new Error(`Invalid value for ${wrongType.key}.`));
    }
    editorSettings = admitEditorSettings({ ...editorSettings, ...changes });
    writeBrowserEditorSettings(editorSettings);
    return Promise.resolve(editorSettings);
  },
  getNewChatDefaults: () =>
    Promise.reject(
      new Error("New chat defaults are not available in the browser adapter"),
    ),
  setNewChatDefaults: () =>
    Promise.reject(
      new Error("New chat defaults are not available in the browser adapter"),
    ),
  getSessionAccessModes: () => Promise.resolve(sessionAccessModes),
  setSessionAccessModes: (modes) => {
    sessionAccessModes = admitSessionAccessModes(modes);
    return Promise.resolve(sessionAccessModes);
  },
  getUiAppearance: () => Promise.resolve(uiAppearance),
  setUiAppearance: (appearance) => {
    uiAppearance = admitUiAppearance(appearance);
    return Promise.resolve(uiAppearance);
  },
};

export function createBrowserWorkbenchPorts(): WorkbenchPorts {
  return { project, editor, repository, chat, agent, settings };
}
