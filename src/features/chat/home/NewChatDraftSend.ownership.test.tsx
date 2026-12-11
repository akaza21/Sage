import { HarnessAccountMenu } from "../../harness/HarnessSignInStatus";
import { EditorContinuityKeeper } from "../../../shell/WorkbenchContinuity";
import { StrictMode, useState } from "react";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../../app/store";
import {
  pinAgentChatOwner,
  clearAgentChatOwner,
} from "../../../shared/state/agentChatOwner";
import * as workspaceNotify from "../../project/state/workspaceNotifyLifecycle";
import { clearAcpProjectionRegistry } from "../acp/state/acpProjectionRegistry";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useChatAccessDrafts } from "../state/chatAccessDrafts";
import { useChatEffortDraft } from "../state/chatEffortDraft";
import { useChatAccessStore } from "../state/sessionAccessActions";
import type {
  AcpChatPage,
  StartAcpSessionRequest,
  SendAcpTurnRequest,
} from "../../../domain/acp";
import { agentSessionFixture } from "../../../domain/acp/acpProjection.fixture";
import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../../domain/project";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { acpDesktop } from "../../../services/acpDesktop";
import { desktop } from "../../../services/desktop";
import { acpHarnessDesktop } from "../../../services/acpHarnessDesktop";
import { resetBrowserDesktopForTests } from "../../../../tests/ui/simulator/browserDesktop";
import { settleLazyModules } from "../../../test/settleLazyModules";
import { AgentChatRuntimeHarness } from "../../../test/AgentChatRuntimeHarness";
import { registerWorkbenchSurfaces } from "../../../shell/registeredSurfaces";
import { AgentChatPanes } from "../../../shell/agent/AgentChatPanes";
import { ChatSurface } from "../ChatSurface";
import { useInheritedStore } from "../harness-controls/inheritedComposerModelState";
import { LeftSidebar } from "../../../shell/navigation/LeftSidebar";
import { useSideChatState } from "../../../shared/state/sideChatState";
import {
  harness as makeHarness,
  tab as makeTab,
} from "../../../test/__tests__/factories";

const nativeAccess = vi.hoisted(() => ({
  refuse: false,
  modes: new Map<string, string>(),
}));

// The browser runtime has no native chat access; this stands in for it.
vi.mock("../../../ports/chatAccessChanges", () => ({
  chatAccessChanges: () => ({
    get: async (sessionId: string) => nativeAccess.modes.get(sessionId) ?? null,
    set: async (sessionId: string, mode: string) => {
      if (nativeAccess.refuse) throw new Error("Chat access refused.");
      nativeAccess.modes.set(sessionId, mode);
      return mode;
    },
    prepare: () => Promise.reject(new Error("Not confirmed in tests.")),
    grant: () => Promise.reject(new Error("Not confirmed in tests.")),
  }),
}));

const initialState = useWorkbenchStore.getState();
const ports = getWorkbenchPorts();
const models = [
  {
    id: "model-a",
    name: "Model A",
    isDefault: true,
    effortLevels: ["low", "high"],
  },
  { id: "model-b", name: "Model B", isDefault: false },
];
const harness = makeHarness({
  id: "draft-harness",
  name: "Draft harness",
  description: "Fixture ACP harness",
  bindingId: "draft-binding",
  accessModes: [
    {
      id: "readOnly" as const,
      label: "Read only",
      description: "Read files",
      fallback: true,
    },
    {
      id: "ask" as const,
      label: "Ask each time",
      description: "Ask before acting",
    },
  ],
});
const otherHarness = {
  ...harness,
  id: "other-draft-harness",
  name: "Other harness",
  bindingId: "other-binding",
};
let starts: StartAcpSessionRequest[];
let prompts: SendAcpTurnRequest[];
let pages: Map<string, AcpChatPage>;

function withHarnessCatalog(result: ProjectTransitionResult) {
  if (result.snapshot) result.snapshot = withHarnessSnapshot(result.snapshot);
  return result;
}

function withHarnessSnapshot(snapshot: BootstrapSnapshot): BootstrapSnapshot {
  return {
    ...snapshot,
    harnesses: [harness, otherHarness],
    selectedHarnessId: harness.id,
    selectedModelId: "model-a",
  };
}

function emptyPage(projectId: string, chatId: string): AcpChatPage {
  return {
    projectId,
    chatId,
    title: "New chat",
    projectionRevision: "1",
    currentSessionId: null,
    sessions: [],
    turns: [],
    nextCursor: null,
  } as unknown as AcpChatPage;
}
function mount(strict = false, compact = false) {
  registerWorkbenchSurfaces();
  const content = (
    <AgentChatRuntimeHarness>
      <AgentChatPanes compact={compact} />
    </AgentChatRuntimeHarness>
  );
  return render(strict ? <StrictMode>{content}</StrictMode> : content);
}

const composer = () => screen.getByRole("combobox", { name: "Message agent" });
// Thinking effort pills live inline inside the unified Harness and model
// popover; the popover closes with Escape afterwards.
async function chooseEffort(level: string) {
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const dialog = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  const row = await within(dialog).findByRole("radiogroup", {
    name: "Thinking effort",
  });
  fireEvent.click(
    within(row).getByRole("radio", { name: new RegExp(`^${level}`) }),
  );
  return { dialog, row };
}

async function existingSessionlessChat() {
  const chatId = useWorkbenchStore
    .getState()
    .tabs.find((tab) => tab.kind === "chat")!.id;
  await useWorkbenchStore.getState().activateTab(chatId);
  const state = useWorkbenchStore.getState();
  state.setChatHarnessSelection(state.captureChatOwnership(chatId)!, {
    harnessId: harness.id,
    modelId: null,
  });
  useWorkbenchStore.setState({ selectedModelId: null });
  return chatId;
}

beforeEach(async () => {
  nativeAccess.refuse = false;
  nativeAccess.modes.clear();
  useSideChatState.setState({ sides: [], pairedId: null, pendingClose: null });
  resetBrowserDesktopForTests();
  useWorkbenchStore.setState(initialState, true);
  await useWorkbenchStore.getState().initialize();
  useSessionAccessModeStore.setState({ ready: true, modes: {}, error: null });
  useChatAccessDrafts.setState({ drafts: {} });
  useChatEffortDraft.setState({ draft: null });
  useInheritedStore.setState({}, true);
  useChatAccessStore.setState({ modes: {}, error: null });
  starts = [];
  prompts = [];
  pages = new Map();
  vi.spyOn(desktop, "listHarnessModels").mockResolvedValue(models);
  useWorkbenchStore.setState({
    harnesses: [harness, otherHarness],
    selectedHarnessId: harness.id,
    selectedModelId: "model-a",
    models,
    harnessDiscoveryPhase: "ready",
  });
  const create = ports.chat.createChat.bind(ports.chat);
  vi.spyOn(ports.chat, "createChat").mockImplementation(async (...args) =>
    withHarnessCatalog(await create(...args)),
  );
  const chooseProject = ports.chat.setChatProject.bind(ports.chat);
  vi.spyOn(ports.chat, "setChatProject").mockImplementation(async (...args) =>
    withHarnessCatalog(await chooseProject(...args)),
  );
  const activate = ports.chat.activateChat.bind(ports.chat);
  vi.spyOn(ports.chat, "activateChat").mockImplementation(async (...args) =>
    withHarnessCatalog(await activate(...args)),
  );
  const restore = ports.chat.restoreChat.bind(ports.chat);
  vi.spyOn(ports.chat, "restoreChat").mockImplementation(async (...args) =>
    withHarnessCatalog(await restore(...args)),
  );
  vi.spyOn(acpDesktop, "getChatPage").mockImplementation(
    async (request) =>
      pages.get(request.chatId) ?? emptyPage(request.projectId, request.chatId),
  );
  vi.spyOn(acpDesktop, "startSession").mockImplementation(async (request) => {
    starts.push(request);
    const session = agentSessionFixture({
      bindingId: request.bindingId,
      modelId: request.modelId,
      runtimeEpoch: "1" as never,
      residency: "hot",
      state: "active",
    });
    const page = {
      ...emptyPage(request.projectId, request.chatId),
      projectionRevision: "2" as never,
      sessions: [session],
      currentSessionId: session.id,
    };
    pages.set(request.chatId, page);
    return { projection: page };
  });
  vi.spyOn(acpDesktop, "sendTurn").mockImplementation(async (request) => {
    prompts.push(request);
    const page = {
      ...pages.get(request.chatId)!,
      projectionRevision: "3" as never,
    };
    pages.set(request.chatId, page);
    return { projection: page };
  });
  await useWorkbenchStore
    .getState()
    .openNewChatDraft(useWorkbenchStore.getState().project!.id);
});
afterEach(() => {
  clearAgentChatOwner();
  clearAcpProjectionRegistry();
  useSideChatState.setState({ sides: [], pairedId: null, pendingClose: null });
  useChatAccessDrafts.setState({ drafts: {} });
  useChatEffortDraft.setState({ draft: null });
  useInheritedStore.setState({}, true);
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
});

async function createdDraft(
  patch: Parameters<
    ReturnType<typeof useWorkbenchStore.getState>["updateNewChatDraft"]
  >[0],
) {
  const previousId = (await ports.project.getBootstrapSnapshot()).activeTabId!;
  let release!: () => void;
  vi.spyOn(workspaceNotify, "bindWorkspaceNotifyFromState")
    .mockResolvedValue(undefined)
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
  mount();
  await settleLazyModules();
  act(() => useWorkbenchStore.getState().updateNewChatDraft(patch));
  let sending!: Promise<void>;
  act(() => {
    sending = useWorkbenchStore.getState().sendNewChatDraft();
  });
  await waitFor(() => expect(release).toBeTypeOf("function"));
  const chatId = (await ports.project.getBootstrapSnapshot()).activeTabId!;
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  vi.spyOn(ports.project, "getBootstrapSnapshot").mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  vi.spyOn(ports.project, "switchProject").mockRejectedValueOnce(
    new Error("Switch refused"),
  );
  await act(async () =>
    useWorkbenchStore.getState().switchProject("missing-project"),
  );
  await act(async () => {
    release();
    await sending;
  });
  await settleLazyModules();
  expect(useWorkbenchStore.getState().newChatDraft?.submission).toEqual({
    status: "created",
    chatId,
  });
  return { chatId, previousId };
}

const draftRegion = () =>
  screen.queryByRole("region", { name: "New chat draft" });

it("shows the draft, not its chat, while the chat it is creating is opened", async () => {
  let release!: () => void;
  vi.spyOn(workspaceNotify, "bindWorkspaceNotifyFromState")
    .mockResolvedValue(undefined)
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Draft prompt" } });
  let sending!: Promise<void>;
  act(() => {
    sending = useWorkbenchStore.getState().sendNewChatDraft();
  });
  await waitFor(() => expect(release).toBeTypeOf("function"));
  const chatId = (await ports.project.getBootstrapSnapshot()).activeTabId!;
  expect(useWorkbenchStore.getState().activeTabId).toBe(chatId);
  await settleLazyModules();
  expect(draftRegion()).toBeVisible();
  expect(composer()).toHaveValue("Draft prompt");
  expect(composer()).toBeDisabled();
  expect(
    useWorkbenchStore.getState().chatUiById[chatId]?.composerText ?? "",
  ).toBe("");
  await act(async () => {
    release();
    await sending;
  });
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({ chatId, prompt: "Draft prompt" });
});

it.each(["tab strip", "archived neighbour", "closed neighbour"] as const)(
  "shows the draft when its created chat is reached through the %s",
  async (path) => {
    const { chatId, previousId } = await createdDraft({
      text: "Owned prompt",
    });
    await act(async () => useWorkbenchStore.getState().activateTab(previousId));
    await settleLazyModules();
    expect(draftRegion()).toBeNull();
    await act(async () => {
      const state = useWorkbenchStore.getState();
      if (path === "tab strip") await state.activateTab(chatId);
      else if (path === "archived neighbour")
        await state.archiveChat(previousId);
      else state.closeTab(previousId);
    });
    await settleLazyModules();
    await waitFor(() =>
      expect(useWorkbenchStore.getState().activeTabId).toBe(chatId),
    );
    expect(draftRegion()).toBeVisible();
    expect(composer()).toHaveValue("Owned prompt");
    expect(screen.getByRole("alert")).toHaveTextContent(/retry/i);
    expect(
      useWorkbenchStore.getState().chatUiById[chatId]?.composerText ?? "",
    ).toBe("");
    expect(prompts).toEqual([]);
  },
);

it("shows the draft and its error when the handoff fails after opening its chat", async () => {
  const { chatId, previousId } = await createdDraft({ text: "Owned prompt" });
  await act(async () => useWorkbenchStore.getState().activateTab(previousId));
  const created = await ports.project.getBootstrapSnapshot();
  vi.mocked(ports.chat.activateChat).mockResolvedValueOnce({
    committed: false,
    snapshot: null,
    transitionEpoch: created.transitionEpoch,
    recoveryError: "Activation refused",
  });
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await settleLazyModules();
  expect(draftRegion()).toBeVisible();
  expect(composer()).toHaveValue("Owned prompt");
  expect(screen.getByRole("alert")).toHaveTextContent(/retry/i);
  expect(useWorkbenchStore.getState().newChatDraft?.submission).toEqual({
    status: "created",
    chatId,
  });
  expect(prompts).toEqual([]);
});

it("retargets a created draft without losing its unsent prompt on global New chat", async () => {
  const originalProjectId = useWorkbenchStore.getState().project!.id;
  const { chatId } = await createdDraft({ text: "Owned prompt" });
  render(<LeftSidebar />);
  // While inside a folder-backed project, sidebar New chat keeps that project.
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await settleLazyModules();
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    targetProjectId: originalProjectId,
    text: "Owned prompt",
    submission: { status: "created", chatId },
  });
  // Clearing the project target retargets the created draft to a private folder.
  await act(async () => useWorkbenchStore.getState().openNewChatDraft(null));
  await settleLazyModules();
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    targetProjectId: null,
    text: "Owned prompt",
    submission: { status: "created", chatId },
  });
  expect(screen.getByRole("button", { name: "Choose project" })).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({ chatId, prompt: "Owned prompt" });
  expect(useWorkbenchStore.getState().project?.isInternal).toBe(true);
  await act(async () =>
    useWorkbenchStore.getState().switchProject(originalProjectId),
  );
  expect(useWorkbenchStore.getState().tabs).not.toContainEqual(
    expect.objectContaining({ id: chatId }),
  );
});

it("opens the created chat normally once its draft is discarded", async () => {
  const { chatId, previousId } = await createdDraft({ text: "Owned prompt" });
  fireEvent.click(screen.getByRole("button", { name: "Discard prompt" }));
  await act(async () => useWorkbenchStore.getState().activateTab(previousId));
  await act(async () => useWorkbenchStore.getState().activateTab(chatId));
  await settleLazyModules();
  expect(draftRegion()).toBeNull();
  expect(screen.getByRole("region", { name: /^Chat pane/ })).toBeVisible();
  fireEvent.change(composer(), { target: { value: "Typed in the chat" } });
  expect(useWorkbenchStore.getState().chatUiById[chatId].composerText).toBe(
    "Typed in the chat",
  );
});

it("keeps the draft shown for its chat while its text is cleared and retyped", async () => {
  const { chatId, previousId } = await createdDraft({ text: "Owned prompt" });
  await act(async () => useWorkbenchStore.getState().activateTab(previousId));
  await act(async () => useWorkbenchStore.getState().activateTab(chatId));
  await settleLazyModules();
  const field = composer();
  fireEvent.change(field, { target: { value: "" } });
  await settleLazyModules();
  expect(draftRegion()).toBeVisible();
  expect(composer()).toBe(field);
  fireEvent.change(field, { target: { value: "Retyped" } });
  expect(useWorkbenchStore.getState().newChatDraft?.text).toBe("Retyped");
  expect(
    screen.getByRole("button", { name: "Discard prompt" }),
  ).toHaveAccessibleDescription("The chat it created stays in your chats.");
  expect(
    useWorkbenchStore.getState().chatUiById[chatId]?.composerText ?? "",
  ).toBe("");
});

it("never re-owns a chat once its draft is discarded and a new draft is typed", async () => {
  const { chatId } = await createdDraft({ text: "Owned prompt" });
  fireEvent.click(screen.getByRole("button", { name: "Discard prompt" }));
  await act(async () => useWorkbenchStore.getState().activateTab(chatId));
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Kept in the chat" } });
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "A new chat" } });
  expect(useWorkbenchStore.getState().newChatDraft?.submission).toEqual({
    status: "released",
  });
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0].chatId).not.toBe(chatId);
  expect(useWorkbenchStore.getState().chatUiById[chatId].composerText).toBe(
    "Kept in the chat",
  );
});

it("keeps the draft in place of its chat while a non-chat tab is active", async () => {
  const { chatId, previousId } = await createdDraft({ text: "Owned prompt" });
  await act(async () => useWorkbenchStore.getState().activateTab(previousId));
  await act(async () => useWorkbenchStore.getState().activateTab(chatId));
  await settleLazyModules();
  expect(draftRegion()).toBeVisible();
  act(() => {
    const { tabs } = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      tabs: [
        ...tabs,
        makeTab({ id: "file-1", title: "File", position: tabs.length }),
      ],
      activeTabId: "file-1",
    });
  });
  await settleLazyModules();
  expect(draftRegion()).toBeVisible();
  expect(composer()).toHaveValue("Owned prompt");
  expect(screen.queryByRole("region", { name: /^Chat pane/ })).toBeNull();
});

it("refuses a Chat Handoff into the chat its draft owns", async () => {
  const { chatId, previousId } = await createdDraft({ text: "Owned prompt" });
  await act(async () => useWorkbenchStore.getState().activateTab(previousId));
  const state = useWorkbenchStore.getState();
  expect(state.captureChatOwnership(chatId)).toBeNull();
  let committed!: boolean;
  await act(async () => {
    committed = await state.handoffChat({
      projectId: state.project!.id,
      projectGeneration: state.projectGeneration,
      transitionEpoch: state.nativeTransitionEpoch,
      sourceChatId: previousId,
      targetChatId: chatId,
      draft: "Handoff text",
    });
  });
  expect(committed).toBe(false);
  expect(
    useWorkbenchStore.getState().chatUiById[chatId]?.composerText ?? "",
  ).toBe("");
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({ chatId, prompt: "Owned prompt" });
});

it("releases the draft when its created chat is deleted, and sends into a new chat", async () => {
  const { chatId } = await createdDraft({ text: "Owned prompt" });
  const archive = ports.chat.archiveChat.bind(ports.chat);
  vi.spyOn(ports.chat, "archiveChat").mockImplementation(async (...args) =>
    withHarnessCatalog(await archive(...args)),
  );
  const remove = ports.chat.deleteChat.bind(ports.chat);
  vi.spyOn(ports.chat, "deleteChat").mockImplementation(async (...args) =>
    withHarnessCatalog(await remove(...args)),
  );
  await act(async () => {
    await useWorkbenchStore.getState().archiveChat(chatId);
    expect(await useWorkbenchStore.getState().deleteChat(chatId)).toBe(true);
  });
  expect(useWorkbenchStore.getState().archivedChats).not.toContainEqual(
    expect.objectContaining({ id: chatId }),
  );
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await settleLazyModules();
  expect(screen.queryByRole("button", { name: "Discard prompt" })).toBeNull();
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0].chatId).not.toBe(chatId);
  expect(prompts[0].prompt).toBe("Owned prompt");
});

it("hands a retried draft's model, access and effort to the chat it created", async () => {
  const { chatId } = await createdDraft({
    text: "Draft prompt",
    access: "ask",
    effort: "high",
  });
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({ chatId, prompt: "Draft prompt" });
  expect(starts).toMatchObject([
    {
      chatId,
      bindingId: harness.bindingId,
      modelId: "model-a",
      effort: "high",
    },
  ]);
  expect(useWorkbenchStore.getState().chatUiById[chatId]).toMatchObject({
    harnessId: harness.id,
    modelId: "model-a",
  });
  const sessionId = pages.get(chatId)!.currentSessionId!;
  expect(useChatAccessStore.getState().modes[sessionId]).toBe("ask");
});

it("does not auto-send a handed-off prompt the user edits before the chat's page loads", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  let releasePage!: () => void;
  const pageReady = new Promise<void>((resolve) => {
    releasePage = resolve;
  });
  const getPage = vi.mocked(acpDesktop.getChatPage).getMockImplementation()!;
  vi.mocked(acpDesktop.getChatPage).mockImplementation(async (request) => {
    if (!before.tabs.some((tab) => tab.id === request.chatId)) await pageReady;
    return getPage(request);
  });
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Draft prompt" } });
  await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
  await settleLazyModules();
  const chatId = useWorkbenchStore.getState().activeTabId!;
  expect(useWorkbenchStore.getState().pendingFirstSend).toMatchObject({
    chatId,
  });
  expect(composer()).toHaveValue("Draft prompt");
  fireEvent.change(composer(), { target: { value: "Draft prompt, reworded" } });
  await act(async () => {
    releasePage();
    await pageReady;
  });
  await settleLazyModules();
  expect(composer()).toHaveValue("Draft prompt, reworded");
  expect(prompts).toEqual([]);
  expect(useWorkbenchStore.getState().pendingFirstSend).toBeNull();
});

it.each([false, true])(
  "retries the same created chat after a refused project switch during watcher binding (reopen refused: %s)",
  async (refuseReopen) => {
    const before = await ports.project.getBootstrapSnapshot();
    let release!: () => void;
    vi.spyOn(workspaceNotify, "bindWorkspaceNotifyFromState")
      .mockResolvedValue(undefined)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            release = resolve;
          }),
      );
    mount();
    await settleLazyModules();
    fireEvent.change(composer(), { target: { value: "Keep my created chat" } });
    fireEvent.submit(screen.getByRole("form"));
    await waitFor(() => expect(release).toBeTypeOf("function"));
    const created = await ports.project.getBootstrapSnapshot();
    const epoch = useWorkbenchStore.getState().chatOwnershipEpoch;
    const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
    vi.spyOn(ports.project, "getBootstrapSnapshot").mockImplementation(
      async () => withHarnessSnapshot(await bootstrap()),
    );
    vi.spyOn(ports.project, "switchProject").mockRejectedValueOnce(
      new Error("Switch refused"),
    );
    await act(async () =>
      useWorkbenchStore.getState().switchProject("missing-project"),
    );
    expect(useWorkbenchStore.getState().chatOwnershipEpoch).toBeGreaterThan(
      epoch,
    );
    await act(async () => release());
    await act(async () =>
      useWorkbenchStore
        .getState()
        .openNewChatDraft(useWorkbenchStore.getState().project!.id),
    );
    await settleLazyModules();
    expect(composer()).toBeEnabled();
    expect(composer()).toHaveValue("Keep my created chat");
    expect(screen.getByRole("alert")).toHaveTextContent(/retry/i);
    expect(prompts).toEqual([]);
    if (refuseReopen) {
      await act(async () =>
        useWorkbenchStore.getState().activateTab(before.activeTabId!),
      );
      await act(async () =>
        useWorkbenchStore
          .getState()
          .openNewChatDraft(useWorkbenchStore.getState().project!.id),
      );
      vi.mocked(ports.chat.activateChat).mockResolvedValueOnce({
        committed: false,
        snapshot: null,
        transitionEpoch: created.transitionEpoch,
        recoveryError: "Activation refused",
      });
      await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
      await act(async () =>
        useWorkbenchStore
          .getState()
          .openNewChatDraft(useWorkbenchStore.getState().project!.id),
      );
      await settleLazyModules();
      expect(composer()).toBeEnabled();
      expect(composer()).toHaveValue("Keep my created chat");
      expect(screen.getByRole("alert")).toHaveTextContent(/retry/i);
      expect(prompts).toEqual([]);
    }
    fireEvent.change(composer(), {
      target: { value: "Edited after recovery" },
    });
    fireEvent.submit(screen.getByRole("form"));
    await waitFor(() => expect(prompts).toHaveLength(1));
    expect(prompts[0]).toMatchObject({
      chatId: created.activeTabId,
      prompt: "Edited after recovery",
    });
    expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
      created.tabs,
    );
    expect(created.tabs).toHaveLength(before.tabs.length + 1);
    await settleLazyModules();
    expect(composer()).toHaveValue("");
    expect(prompts).toHaveLength(1);
  },
);

it("keeps effort selectable in the model popover when the narrow toolbar exhausts its compaction steps", async () => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      return {
        width: 100,
        height: 20,
        left: 0,
        right: this.classList.contains("composer__controls") ? 40 : 100,
        top: 0,
        bottom: 20,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      };
    },
  );
  mount();
  await settleLazyModules();
  const { row } = await chooseEffort("High");
  expect(within(row).getByRole("radio", { name: "High" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  expect(useWorkbenchStore.getState().newChatDraft?.effort).toBe("high");
});

it("does not create a chat while the chosen catalog is unavailable", async () => {
  useWorkbenchStore.setState({ models: [], harnessDiscoveryPhase: "error" });
  const before = await ports.project.getBootstrapSnapshot();
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Wait for the catalog" } });
  expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  fireEvent.keyDown(composer(), { key: "Enter" });
  await settleLazyModules();
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
    before.tabs,
  );
  expect(composer()).toHaveValue("Wait for the catalog");
  expect(prompts).toEqual([]);
});

it.each(["sign-in", "discovery retry"] as const)(
  "preserves draft text and selections through harness %s",
  async (recovery) => {
    const before = await ports.project.getBootstrapSnapshot();
    const accountHarness = { ...otherHarness, accountModelDiscovery: true };
    useWorkbenchStore.setState({ harnesses: [harness, accountHarness] });
    const discover = vi
      .spyOn(acpHarnessDesktop, "discoverCodex")
      .mockImplementation(async (request) => ({
        ...request,
        rootId: before.project!.roots[0].id,
        runtimeEpoch: "1" as never,
        account: "managedChatgpt",
        accountReadStartedAt: 100,
        models: models.map((model) => ({ ...model, id: model.id as never })),
        defaultModelId: "model-a" as never,
      }));
    if (recovery === "sign-in") {
      const signedIn = discover.getMockImplementation()!;
      discover.mockImplementationOnce(async (request) => ({
        ...(await signedIn(request)),
        account: "signedOut",
        accountReadStartedAt: 100,
        models: [],
        defaultModelId: null,
      }));
      vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockImplementation(
        async (request) => ({
          ...request,
          phase: "signedIn",
          revision: "1",
        }),
      );
    } else {
      discover.mockRejectedValueOnce(
        new Error("Account discovery unavailable"),
      );
    }
    mount();
    await settleLazyModules();
    fireEvent.change(composer(), {
      target: { value: "Keep this account draft" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
    await settleLazyModules();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    fireEvent.click(
      await screen.findByRole("menuitemradio", { name: "Ask each time" }),
    );
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(composer()).toHaveValue("Keep this account draft");
    if (recovery === "sign-in") {
      expect(screen.queryByText("Other harness isn't signed in")).toBeNull();
      render(<HarnessAccountMenu avatar="W" />);
      fireEvent.click(
        await screen.findByRole("button", { name: "Account: sign-in needed" }),
      );
      fireEvent.click(
        await screen.findByRole("menuitem", {
          name: "Sign in to Other harness",
        }),
      );
      expect(composer()).toHaveValue("Keep this account draft");
    } else {
      fireEvent.click(
        screen.getByRole("button", { name: "Harness and model" }),
      );
      const picker = await screen.findByRole("dialog", {
        name: "Harness and model",
      });
      expect(await within(picker).findByRole("alert")).toHaveTextContent(
        "Account discovery unavailable",
      );
      fireEvent.click(within(picker).getByRole("button", { name: "Retry" }));
      fireEvent.keyDown(picker, { key: "Escape" });
    }
    await settleLazyModules();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Send message" }),
      ).toBeEnabled(),
    );
    expect(composer()).toHaveValue("Keep this account draft");
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    expect(trigger).toHaveAttribute(
      "data-selected-harness-id",
      otherHarness.id,
    );
    expect(trigger).toHaveAttribute("data-selected-id", "model-a");
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Ask each time");
    expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
      before.tabs,
    );
    expect(starts).toEqual([]);
    expect(prompts).toEqual([]);
  },
);

it("starts the first session with the effort chosen in the unsaved draft", async () => {
  mount();
  await settleLazyModules();
  fireEvent.keyDown((await chooseEffort("High")).dialog, { key: "Escape" });
  fireEvent.change(composer(), { target: { value: "Think carefully" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([
    { effort: "high", modelId: "model-a", bindingId: harness.bindingId },
  ]);
  expect(composer()).toHaveValue("");
});

it("keeps the confirmed chat owned by the draft after an Editor round trip during creation, without sending", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  let release!: () => void;
  vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => {
    await new Promise<void>((resolve) => {
      release = resolve;
    });
    return create(...args);
  });
  function Modes() {
    const [mode, setMode] = useState<"agent" | "editor">("agent");
    return (
      <>
        <button onClick={() => setMode("editor")}>Editor</button>
        <button onClick={() => setMode("agent")}>Agent</button>
        <EditorContinuityKeeper windowMode={mode} />
        {mode === "agent" ? (
          <AgentChatRuntimeHarness>
            <AgentChatPanes />
          </AgentChatRuntimeHarness>
        ) : null}
      </>
    );
  }
  registerWorkbenchSurfaces();
  render(<Modes />);
  await settleLazyModules();
  fireEvent.change(composer(), {
    target: { value: "Keep this confirmed request" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(release).toBeTypeOf("function"));
  fireEvent.click(screen.getByRole("button", { name: "Editor" }));
  await act(async () => release());
  await waitFor(() =>
    expect(useWorkbenchStore.getState().projectTransitioning).toBe(false),
  );
  fireEvent.click(screen.getByRole("button", { name: "Agent" }));
  await settleLazyModules();
  const created = await ports.project.getBootstrapSnapshot();
  expect(created.tabs.length).toBe(before.tabs.length + 1);
  expect(useWorkbenchStore.getState().newChatDraft?.submission).toMatchObject({
    status: "created",
  });
  expect(screen.getByRole("region", { name: "New chat draft" })).toBeVisible();
  expect(composer()).toHaveValue("Keep this confirmed request");
  expect(prompts).toEqual([]);
  expect(starts).toEqual([]);
});

it("sends a top-level new chat in its private scope without changing the public project list", async () => {
  const real = useWorkbenchStore.getState().project!.id;
  useWorkbenchStore.getState().discardNewChatDraft();
  await useWorkbenchStore.getState().openNewChatDraft();
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Work without a project" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  const state = useWorkbenchStore.getState();
  expect(state.project?.isInternal).toBe(true);
  expect(state.project?.id).not.toBe(real);
  expect(state.projects.map((project) => project.id)).toEqual([real]);
  expect(prompts[0]).toMatchObject({
    projectId: state.project!.id,
    chatId: state.activeTabId,
    prompt: "Work without a project",
  });
  expect(
    state.unscopedChats
      .flatMap((scope) => scope.railChats ?? [])
      .map((chat) => chat.id),
  ).toEqual([state.activeTabId]);
});

it.each([false, true])(
  "preserves a dirty right-pane editor when retrying a draft in another project (flush refused: %s)",
  async (refuseFlush) => {
    const { chatId } = await createdDraft({
      text: "Move only my owned prompt",
    });
    const state = useWorkbenchStore.getState();
    const sourceProject = state.project!.id;
    const resource = {
      rootId: state.project!.roots[0].id,
      relativePath: `draft-notes-${crypto.randomUUID()}.txt`,
    };
    await act(async () => {
      await state.openFile(resource);
      await state.loadEditor(resource);
    });
    act(() => state.updateEditorContent("Keep my unsaved editor work"));
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      content: "Keep my unsaved editor work",
      revision: 1,
      persistedRevision: 0,
    });
    if (refuseFlush)
      vi.spyOn(ports.editor, "snapshotEditorBuffer").mockRejectedValueOnce(
        new Error("Editor storage unavailable"),
      );
    act(() => {
      useWorkbenchStore.setState({
        agentCenter: "draft",
      });
      state.updateNewChatDraft({ targetProjectId: null });
    });
    await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
    if (refuseFlush) {
      expect(prompts).toEqual([]);
      expect(useWorkbenchStore.getState()).toMatchObject({
        project: { id: sourceProject },
        projectTransitioning: false,
        activeEditor: { content: "Keep my unsaved editor work" },
        newChatDraft: { submission: { status: "created", chatId } },
      });
      expect((await ports.project.getBootstrapSnapshot()).project!.id).toBe(
        sourceProject,
      );
      await act(async () => useWorkbenchStore.getState().sendNewChatDraft());
    }
    await waitFor(() => expect(prompts).toHaveLength(1));
    expect(
      (await ports.editor.openEditorDocument(resource)).buffer.content,
    ).toBe("Keep my unsaved editor work");
    expect(useWorkbenchStore.getState().activeTabId).toBe(chatId);
    expect(useWorkbenchStore.getState().project?.isInternal).toBe(true);
    expect(prompts[0]).toMatchObject({
      chatId,
      prompt: "Move only my owned prompt",
    });
  },
);

it("changes the visible chat's project while a right-pane File is active", async () => {
  useWorkbenchStore.getState().discardNewChatDraft();
  const chatId = await existingSessionlessChat();
  pinAgentChatOwner(chatId);
  render(<ChatSurface chatId={chatId} />);
  await settleLazyModules();
  const state = useWorkbenchStore.getState();
  const resource = {
    rootId: state.project!.roots[0].id,
    relativePath: "notes.txt",
  };
  await act(async () => state.openFile(resource));
  expect(useWorkbenchStore.getState().activeTabId).not.toBe(chatId);
  const location = within(screen.getByRole("group", { name: "Chat location" }));
  fireEvent.click(location.getByRole("button", { name: /^Project:/ }));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().projectTransitioning).toBe(false),
  );
  fireEvent.click(
    await screen.findByRole("option", { name: "Don't work in a project" }),
  );
  await settleLazyModules();
  expect(useWorkbenchStore.getState().error).toBeNull();
  await waitFor(() =>
    expect(useWorkbenchStore.getState()).toMatchObject({
      activeTabId: chatId,
      project: { isInternal: true },
    }),
  );
  expect((await ports.project.getBootstrapSnapshot()).activeTabId).toBe(chatId);
});

it("switches the new-chat draft's harness from its pill", async () => {
  mount();
  await settleLazyModules();
  const pill = () => screen.getByRole("button", { name: "Harness and model" });
  expect(pill()).toHaveAttribute("data-selected-harness-id", harness.id);
  fireEvent.click(pill());
  fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  expect(pill()).toHaveAttribute("data-selected-harness-id", otherHarness.id);
  expect(useWorkbenchStore.getState().newChatDraft?.harnessId).toBe(
    otherHarness.id,
  );
});

it("switches a just-created chat to another harness from its pill after the first send", async () => {
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "First prompt" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  await settleLazyModules();
  const chatId = (await ports.project.getBootstrapSnapshot()).activeTabId!;
  const pill = () => screen.getByRole("button", { name: "Harness and model" });
  expect(pill()).toHaveTextContent("Draft harness");
  expect(pill()).toHaveAttribute("data-selected-harness-id", harness.id);
  fireEvent.click(pill());
  fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  await waitFor(() =>
    expect(pill()).toHaveAttribute("data-selected-harness-id", otherHarness.id),
  );
  expect(pill()).toHaveTextContent("Model A");
  expect(useWorkbenchStore.getState().chatUiById[chatId]?.harnessId).toBe(
    otherHarness.id,
  );
});

it("switches a just-created project-less chat to another harness from its pill", async () => {
  await act(async () => useWorkbenchStore.getState().openNewChatDraft(null));
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "First prompt" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  await settleLazyModules();
  const chatId = prompts[0]!.chatId;
  const pill = () => screen.getByRole("button", { name: "Harness and model" });
  expect(pill()).toHaveTextContent("Draft harness");
  expect(pill()).toHaveAttribute("data-selected-harness-id", harness.id);
  fireEvent.click(pill());
  fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  await waitFor(() =>
    expect(pill()).toHaveAttribute("data-selected-harness-id", otherHarness.id),
  );
  expect(pill()).toHaveTextContent("Model A");
  expect(useWorkbenchStore.getState().chatUiById[chatId]?.harnessId).toBe(
    otherHarness.id,
  );
});

it("says plainly why the draft's harness cannot run, offers the ways out, and clears once another harness is chosen", async () => {
  const project = useWorkbenchStore.getState().project!;
  useWorkbenchStore.setState({
    project: { ...project, roots: [] },
    models: [],
    harnessDiscoveryPhase: "error",
    harnessDiscoveryError:
      "Draft harness beta requires one unchanged Project root.",
    harnessDiscoveryFailureReason: "capabilityUnavailable",
  });
  mount();
  await settleLazyModules();
  const reason = "Draft harness needs a project folder to run in.";
  expect(screen.getAllByText(reason).length).toBeGreaterThan(0);
  expect(
    screen.queryByText(/cannot accept prompts|requires one unchanged/),
  ).toBeNull();
  expect(
    screen.getByRole("button", { name: "Add a project folder" }),
  ).toBeEnabled();
  fireEvent.click(screen.getByRole("button", { name: "Switch harness" }));
  fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  await waitFor(() => expect(screen.queryByText(reason)).toBeNull());
  expect(screen.queryByRole("button", { name: "Switch harness" })).toBeNull();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveAttribute("data-selected-harness-id", otherHarness.id);
});
