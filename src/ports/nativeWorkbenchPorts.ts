import type {
  AgentPort,
  ChatPort,
  EditorPort,
  ProjectPort,
  RepositoryPort,
  SendPromptRequest,
  SettingsPort,
  WorkbenchPorts,
} from "./workbenchPorts";
import { invokeNative } from "./nativeInvoke";

const toSnake = (name: string) =>
  name.replace(/[A-Z]/g, (ch) => `_${ch.toLowerCase()}`);

const bareCommand = (command: string) => () => invokeNative(command);

const fieldCommand = (command: string, field: string) => (value: unknown) =>
  invokeNative(command, { [field]: value });

const resourceCommand = (command: string) => fieldCommand(command, "resource");
const requestCommand = (command: string) => fieldCommand(command, "request");

/** A request that runs only in the transition epoch its caller saw. */
const epochCommand =
  (command: string) => (request: unknown, expectedTransitionEpoch: number) =>
    invokeNative(command, { request, expectedTransitionEpoch });

const mapCommands = (
  names: string,
  make: (command: string) => (...args: never[]) => Promise<unknown>,
) =>
  Object.fromEntries(
    names.split(" ").map((name) => [name, make(toSnake(name))]),
  );

const mapFields = (entries: Record<string, string>) =>
  Object.fromEntries(
    Object.entries(entries).map(([name, field]) => [
      name,
      fieldCommand(toSnake(name), field),
    ]),
  );

const project = {
  ...mapCommands("getBootstrapSnapshot pickProjectSourceFolder", bareCommand),
  ...mapFields({
    getProjectChatQueuedPrompts: "projectId",
    ensureLocalProject: "expectedTransitionEpoch",
    watchWorkspaceNotify: "value",
    unwatchWorkspaceNotify: "value",
  }),
  ...mapCommands("listDirectory", resourceCommand),
  ...mapCommands(
    "createProjectFile createProjectFolder renameProjectFile renameProjectFolder trashProjectResource",
    requestCommand,
  ),
  ...mapCommands(
    "persistProjectLayout persistProjectLayoutAndClose switchProject",
    epochCommand,
  ),
  replaceChatQueuedPrompts: (
    projectId: string,
    chatId: string,
    prompts: unknown,
  ) =>
    invokeNative("replace_chat_queued_prompts", { projectId, chatId, prompts }),
  createProject: (
    request: unknown,
    expectedActiveProjectId: string | null,
    expectedTransitionEpoch: number,
  ) =>
    invokeNative("create_project", {
      request,
      expectedActiveProjectId,
      expectedTransitionEpoch,
    }),
  addProjectRootFromPicker: (
    projectId: string,
    expectedTransitionEpoch: number,
  ) =>
    invokeNative("add_project_root_from_picker", {
      projectId,
      expectedTransitionEpoch,
    }),
} as unknown as ProjectPort;

const editor = {
  ...mapCommands(
    "readTextFile openEditorDocument saveEditorDocument",
    resourceCommand,
  ),
  ...mapCommands("snapshotEditorBuffer rebaseEditorBuffer", requestCommand),
  discardEditorBuffer: (resource: unknown, keepIfAbsent?: boolean) =>
    invokeNative("discard_editor_buffer", { resource, keepIfAbsent }),
  async watchEditorDocument(
    resource: Parameters<EditorPort["watchEditorDocument"]>[0],
  ) {
    const { startNativeEditorWatchSession } =
      await import("./editorWatchSession");
    return startNativeEditorWatchSession(resource);
  },
} as unknown as EditorPort;

const repository = {
  ...mapCommands("getRepositoryStatus getRepositoryChangeStamp", bareCommand),
  ...mapCommands(
    "mutateGitFile stageGitPaths unstageGitPaths discardGitPaths abortGitInProgress commitGitRepository checkoutGitLocalBranch continueGitCherryPick continueGitRebase continueGitRevert createGitLocalBranch deleteGitLocalBranch fetchGitRemote pullGitRepository pushGitRemote renameGitLocalBranch",
    epochCommand,
  ),
  ...mapCommands(
    "discoverProjectRepositories resolveResourceRepository",
    requestCommand,
  ),
  getNestedRepositoryStatus: requestCommand("get_repository_ref_status"),
  getNestedRepositoryFileDiff: requestCommand("get_repository_ref_file_diff"),
  getFileDiff: (resource: unknown, scope?: unknown) =>
    invokeNative("get_file_diff", {
      resource,
      ...(scope ? { scope } : {}),
    }),
  getFileGitBase: (resource: unknown, knownOid?: string | null) =>
    invokeNative("get_file_git_base", { resource, knownOid }),
} as unknown as RepositoryPort;

const chat = {
  ...mapCommands(
    "renameChat archiveChat restoreChat deleteChat moveChat pinChat",
    epochCommand,
  ),
  setChatProject: (
    currentLayout: unknown,
    expectedTransitionEpoch: number,
    chatId: string,
    targetProjectId: string | null,
  ) =>
    invokeNative("set_chat_project", {
      currentLayout,
      expectedTransitionEpoch,
      chatId,
      targetProjectId,
    }),
  forkChat: (request: Record<string, unknown>) =>
    invokeNative("fork_chat", { ...request }),
  createChat: (
    currentLayout: unknown,
    expectedTransitionEpoch: number,
    projectId?: string | null,
    chatId?: string,
  ) =>
    invokeNative("create_chat", {
      currentLayout,
      expectedTransitionEpoch,
      ...(projectId ? { projectId } : {}),
      ...(chatId ? { chatId } : {}),
    }),
  activateChat: (currentLayout: unknown, expectedTransitionEpoch: number) =>
    invokeNative("activate_chat", {
      currentLayout,
      expectedTransitionEpoch,
    }),
} as unknown as ChatPort;

const settings = {
  ...mapCommands(
    "getEditorSettings getNewChatDefaults getSessionAccessModes getUiAppearance",
    bareCommand,
  ),
  ...mapFields({
    setEditorSettings: "changes",
    setNewChatDefaults: "defaults",
    setSessionAccessModes: "modes",
    setUiAppearance: "appearance",
  }),
} as unknown as SettingsPort;

const agent = {
  ...mapCommands("listHarnesses refreshHarnesses", bareCommand),
  ...mapFields({ listHarnessModels: "harnessId" }),
  sendPrompt: (request: SendPromptRequest) =>
    invokeNative("send_simulated_prompt", { ...request }),
} as unknown as AgentPort;

export function createNativeWorkbenchPorts(): WorkbenchPorts {
  return { project, editor, repository, chat, agent, settings };
}
