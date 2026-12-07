import { StrictMode } from "react";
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
import { clearAgentChatOwner } from "../../../app/chat/agentChatOwner";
import * as workspaceNotify from "../../../app/project/workspaceNotifyLifecycle";
import { clearAcpProjectionRegistry } from "../../../app/acp/acpProjectionRegistry";
import { useSessionAccessModeStore } from "../../../app/chat/sessionAccessModeStore";
import { useChatAccessDrafts } from "../../../app/chat/chatAccessDrafts";
import { useChatEffortDraft } from "../../../app/chat/chatEffortDraft";
import { useChatAccessStore } from "../../../app/chat/sessionAccessActions";
import type {
  AcpChatPage,
  StartAcpSessionRequest,
  SendAcpTurnRequest,
} from "../../../domain/acp";
import { agentSessionFixture } from "../../../domain/acp/acpProjection.fixture";
import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../../domain/workbench";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { acpDesktop } from "../../../services/acpDesktop";
import { AcpDesktopError } from "../../../services/acpDesktopCommand";
import { desktop } from "../../../services/desktop";
import { resetBrowserDesktopForTests } from "../../../../tests/ui/simulator/browserDesktop";
import { settleLazyModules } from "../../../test/settleLazyModules";
import { AgentChatRuntimeHarness } from "../../../test/AgentChatRuntimeHarness";
import { registerWorkbenchSurfaces } from "../../../shell/registeredSurfaces";
import { AgentChatPanes } from "../../../shell/agent/AgentChatPanes";
import { resetHarnessModelCache } from "../../../app/harnessModelCache";
import { useInheritedStore } from "../harness-controls/inheritedComposerModelState";
import { LeftSidebar } from "../../../shell/navigation/LeftSidebar";
import { openSideChat } from "../sideChatActions";
import { useSideChatState } from "../../../shared/state/sideChatState";
import {
  harness as makeHarness,
  tab as makeTab,
} from "../../../test/factories";

const nativeAccess = vi.hoisted(() => ({ refuse: false }));

// The browser runtime has no native chat access; this stands in for it.
vi.mock("../../../ports/chatAccessChanges", () => ({
  chatAccessChanges: () => ({
    get: async () => null,
    set: async () => {
      if (nativeAccess.refuse) throw new Error("Chat access refused.");
      return null;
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

beforeEach(async () => {
  nativeAccess.refuse = false;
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

it.each([
  { layout: "created", accessRefused: false, inactiveTarget: false },
  { layout: "created", accessRefused: true, inactiveTarget: false },
  { layout: "unchanged", accessRefused: true, inactiveTarget: false },
  { layout: "created", accessRefused: false, inactiveTarget: true },
])(
  "Reload chats reconciles without losing text or creating twice ($layout layout, access refused: $accessRefused, inactive target: $inactiveTarget)",
  async ({ layout, accessRefused, inactiveTarget }) => {
    nativeAccess.refuse = accessRefused;
    const before = await ports.project.getBootstrapSnapshot();
    const state = useWorkbenchStore.getState();
    const priorId = state.activeTabId!;
    const owner = state.captureChatOwnership(priorId)!;
    state.setChatComposer(owner, "Existing chat's own text");
    state.setChatHarnessSelection(owner, {
      harnessId: otherHarness.id,
      modelId: "model-b",
    });
    const priorChat = useWorkbenchStore.getState().chatUiById[priorId];
    const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
    vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => {
      if (layout === "created")
        return { ...(await create(...args)), snapshot: null };
      throw new Error("Creation response unavailable");
    });
    const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
    const projection = vi
      .spyOn(ports.project, "getBootstrapSnapshot")
      .mockRejectedValue(new Error("Projection unavailable"));
    render(<LeftSidebar />);
    let view = mount();
    await settleLazyModules();
    fireEvent.change(composer(), {
      target: { value: "Keep my unconfirmed request" },
    });
    if (accessRefused) {
      fireEvent.click(screen.getByRole("button", { name: "Access options" }));
      fireEvent.click(
        await screen.findByRole("menuitemradio", { name: "Ask each time" }),
      );
    }
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    const message =
      "Chat creation is unconfirmed. Reload chats before trying again.";
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(message),
    );
    expect(composer()).toHaveValue("Keep my unconfirmed request");
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    fireEvent.submit(screen.getByRole("form"));
    await settleLazyModules();
    const after = await bootstrap();
    expect(after.tabs.length).toBe(
      before.tabs.length + (layout === "created" ? 1 : 0),
    );
    expect(prompts).toEqual([]);
    view.unmount();
    view = mount();
    await settleLazyModules();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
    await settleLazyModules();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(message);
    expect(composer()).toHaveValue("Keep my unconfirmed request");
    expect(screen.getByRole("button", { name: "Reload chats" })).toBeEnabled();
    projection.mockImplementation(async () => {
      const snapshot = await bootstrap();
      return {
        ...snapshot,
        activeTabId: inactiveTarget ? priorId : snapshot.activeTabId,
        harnesses: [harness, otherHarness],
        selectedHarnessId: harness.id,
        selectedModelId: "model-a",
      };
    });
    fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
    fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
    await settleLazyModules();
    if (layout === "unchanged") {
      expect(
        screen.getByRole("region", { name: "New chat draft" }),
      ).toBeVisible();
      expect(composer()).toHaveValue("Keep my unconfirmed request");
      expect(composer()).toBeEnabled();
      expect(
        screen.getByRole("button", { name: "Send message" }),
      ).toBeEnabled();
      expect(
        screen.getByRole("button", { name: "Access options" }),
      ).toHaveTextContent("Ask each time");
      expect(prompts).toEqual([]);
      expect((await bootstrap()).tabs).toEqual(before.tabs);
      fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    }
    if (accessRefused) {
      expect(
        await screen.findByText(/The chosen access was not given to this chat/),
      ).toBeVisible();
      expect(composer()).toHaveValue("Keep my unconfirmed request");
      expect(composer()).toBeEnabled();
      expect(prompts).toEqual([]);
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "Send message" }),
        ).toBeEnabled(),
      );
      fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    }
    await waitFor(() => expect(prompts).toHaveLength(1));
    await settleLazyModules();
    const recovered = await bootstrap();
    expect(recovered.tabs).toHaveLength(before.tabs.length + 1);
    if (layout === "created") expect(recovered.tabs).toEqual(after.tabs);
    expect(
      screen.getAllByRole("button", { name: "Open chat Chat" }),
    ).toHaveLength(1);
    expect(screen.queryByRole("region", { name: "New chat draft" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Reload chats" })).toBeNull();
    expect(composer()).toBeEnabled();
    expect(composer()).toHaveValue("");
    expect(screen.queryByText(message)).toBeNull();
    expect(prompts).toMatchObject([
      { chatId: recovered.activeTabId, prompt: "Keep my unconfirmed request" },
    ]);
    expect(useWorkbenchStore.getState().chatUiById[priorId]).toEqual(priorChat);
    view.unmount();
    mount();
    await settleLazyModules();
    expect(prompts).toHaveLength(1);
    expect((await bootstrap()).tabs).toEqual(recovered.tabs);
  },
);

it("recovers after restoring an archived chat without losing either composer or creating twice", async () => {
  const state = useWorkbenchStore.getState();
  const archivedId = state.activeTabId!;
  const owner = state.captureChatOwnership(archivedId)!;
  state.setChatComposer(owner, "Archived chat's own text");
  state.setChatHarnessSelection(owner, {
    harnessId: otherHarness.id,
    modelId: "model-b",
  });
  await state.createChat();
  expect(await useWorkbenchStore.getState().archiveChat(archivedId)).toBe(true);
  useWorkbenchStore.setState({
    harnesses: [harness, otherHarness],
    selectedHarnessId: harness.id,
    selectedModelId: "model-a",
    models,
    harnessDiscoveryPhase: "ready",
  });
  const archived = useWorkbenchStore.getState().chatUiById[archivedId];
  const before = await ports.project.getBootstrapSnapshot();
  vi.mocked(ports.chat.createChat).mockRejectedValueOnce(
    new Error("Creation response unavailable"),
  );
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), {
    target: { value: "Keep this unsaved draft" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() =>
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Chat creation is unconfirmed. Reload chats before trying again.",
    ),
  );
  projection.mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  await act(async () => {
    expect(await useWorkbenchStore.getState().restoreChat(archivedId)).toBe(
      true,
    );
  });
  await settleLazyModules();
  expect(useWorkbenchStore.getState().tabs).toHaveLength(
    before.tabs.length + 1,
  );
  expect(useWorkbenchStore.getState().chatUiById[archivedId]).toEqual(archived);
  expect(screen.getByRole("region", { name: "New chat draft" })).toBeVisible();
  expect(composer()).toHaveValue("Keep this unsaved draft");
  expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
  await settleLazyModules();
  expect(useWorkbenchStore.getState().chatUiById[archivedId]).toEqual(archived);
  expect(composer()).toHaveValue("Keep this unsaved draft");
  expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  fireEvent.submit(screen.getByRole("form"));
  await waitFor(() => expect(prompts).toHaveLength(1));
  const after = await ports.project.getBootstrapSnapshot();
  expect(after.tabs).toHaveLength(before.tabs.length + 2);
  expect(prompts[0]).toMatchObject({
    chatId: after.activeTabId,
    prompt: "Keep this unsaved draft",
  });
  expect(after.activeTabId).not.toBe(archivedId);
  expect(useWorkbenchStore.getState().chatUiById[archivedId]).toEqual(archived);
});

it("explains non-account model discovery failure and retries without losing the draft", async () => {
  resetHarnessModelCache();
  vi.mocked(desktop.listHarnessModels).mockRejectedValueOnce(
    new Error("Model service unavailable"),
  );
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Keep this model draft" } });
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const picker = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  fireEvent.click(within(picker).getByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  expect(await within(picker).findByRole("alert")).toHaveTextContent(
    "Model service unavailable",
  );
  expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  fireEvent.click(within(picker).getByRole("button", { name: "Retry" }));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled(),
  );
  expect(composer()).toHaveValue("Keep this model draft");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(starts).toEqual([]);
});

it("keeps an intervening side chat's text and session while recovering the draft into its own chat", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  vi.mocked(ports.chat.createChat).mockRejectedValueOnce(
    new Error("Creation response unavailable"),
  );
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  mount(false, true);
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Draft's own request" } });
  fireEvent.submit(screen.getByRole("form"));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Reload chats" })).toBeEnabled(),
  );
  projection.mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  await act(async () => {
    await openSideChat(before.activeTabId!, {
      turnId: "turn",
      itemId: "item",
      text: "Quote",
      startOffset: 0,
      endOffset: 5,
    });
    const state = useWorkbenchStore.getState();
    const sideId = useSideChatState.getState().sides[0].id;
    state.setChatHarnessSelection(state.captureChatOwnership(sideId)!, {
      harnessId: otherHarness.id,
      modelId: "model-b",
    });
    await state.activateTab(sideId);
  });
  await settleLazyModules();
  const sideId = useSideChatState.getState().sides[0].id;
  fireEvent.change(composer(), { target: { value: "Side chat question" } });
  fireEvent.submit(screen.getByRole("form"));
  await waitFor(() => expect(prompts).toHaveLength(1));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().chatUiById[sideId].sending).toBe(false),
  );
  fireEvent.change(composer(), {
    target: { value: "Side chat's next message" },
  });
  const sideUi = useWorkbenchStore.getState().chatUiById[sideId];
  const sidePage = structuredClone(pages.get(sideId));
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await settleLazyModules();
  expect(composer()).toHaveValue("Draft's own request");
  fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
  await settleLazyModules();
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled(),
  );
  expect(composer()).toHaveValue("Draft's own request");
  fireEvent.submit(screen.getByRole("form"));
  await waitFor(() => expect(prompts).toHaveLength(2));
  const after = await ports.project.getBootstrapSnapshot();
  expect(prompts[1]).toMatchObject({
    chatId: after.activeTabId,
    prompt: "Draft's own request",
  });
  expect(after.activeTabId).not.toBe(sideId);
  expect(after.tabs).toHaveLength(before.tabs.length + 2);
  expect(useWorkbenchStore.getState().chatUiById[sideId]).toEqual(sideUi);
  expect(pages.get(sideId)).toEqual(sidePage);
  expect(starts.map((request) => request.chatId)).toEqual([
    sideId,
    after.activeTabId,
  ]);
});

it.each(["open", "close"])(
  "recovers the created chat after an Editor tab %s without losing either composer",
  async (change) => {
    const state = useWorkbenchStore.getState();
    const priorId = state.activeTabId!;
    state.setChatComposer(
      state.captureChatOwnership(priorId)!,
      "Previous chat text",
    );
    const file = makeTab({
      id: "file:example",
      title: "example.ts",
      position: 1,
      resource: {
        rootId: state.project!.roots[0].id,
        relativePath: "src/example.ts",
      },
    });
    if (change === "close") {
      await ports.project.persistProjectLayout(
        {
          projectId: state.project!.id,
          tabs: [...state.tabs, file],
          activeTabId: priorId,
          selectedRootId: state.selectedRootId,
          selectedResource: null,
        },
        state.nativeTransitionEpoch,
      );
      useWorkbenchStore.setState({ tabs: [...state.tabs, file] });
    }
    const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
    vi.mocked(ports.chat.createChat).mockImplementationOnce(
      async (...args) => ({ ...(await create(...args)), snapshot: null }),
    );
    const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
    const projection = vi
      .spyOn(ports.project, "getBootstrapSnapshot")
      .mockRejectedValue(new Error("Projection unavailable"));
    state.updateNewChatDraft({ text: "Recover my draft" });
    await state.sendNewChatDraft();
    const native = await bootstrap();
    const createdId = native.activeTabId!;
    expect(useWorkbenchStore.getState().newChatDraft?.submission.status).toBe(
      "unconfirmed",
    );
    projection.mockImplementation(async () =>
      withHarnessSnapshot(await bootstrap()),
    );
    await ports.project.persistProjectLayout(
      {
        projectId: native.project!.id,
        tabs:
          change === "open"
            ? [...native.tabs, { ...file, position: native.tabs.length }]
            : native.tabs.filter((tab) => tab.id !== file.id),
        activeTabId: change === "open" ? file.id : priorId,
        selectedRootId: native.selectedRootId,
        selectedResource: null,
      },
      native.transitionEpoch,
    );
    await state.reloadNewChatDraft();
    const recovered = useWorkbenchStore.getState();
    expect(recovered.newChatDraft).toBeNull();
    expect(recovered.activeTabId).toBe(createdId);
    expect(recovered.chatUiById[createdId].composerText).toBe(
      "Recover my draft",
    );
    expect(recovered.chatUiById[priorId].composerText).toBe(
      "Previous chat text",
    );
    const after = await bootstrap();
    expect(after.tabs.filter((tab) => tab.kind === "chat")).toHaveLength(2);
    expect(after.archivedChats).toEqual([]);
    expect(after.tabs.some((tab) => tab.kind === "file")).toBe(
      change === "open",
    );
  },
);

it("reattaches the draft's own archived creation instead of creating another chat", async () => {
  const state = useWorkbenchStore.getState();
  const priorId = state.activeTabId!;
  state.setChatComposer(
    state.captureChatOwnership(priorId)!,
    "Previous chat text",
  );
  state.updateNewChatDraft({ text: "Recover the same chat" });
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => ({
    ...(await create(...args)),
    snapshot: null,
  }));
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  await state.sendNewChatDraft();
  const native = await bootstrap();
  const createdId = native.activeTabId!;
  projection.mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  await ports.chat.archiveChat(
    {
      projectId: native.project!.id,
      chatId: createdId,
      currentLayout: {
        projectId: native.project!.id,
        tabs: native.tabs,
        activeTabId: createdId,
        selectedRootId: native.selectedRootId,
        selectedResource: native.selectedResource,
      },
    },
    native.transitionEpoch,
  );
  await state.reloadNewChatDraft();
  const recovered = useWorkbenchStore.getState();
  expect(recovered.newChatDraft).toBeNull();
  expect(recovered.activeTabId).toBe(createdId);
  expect(recovered.chatUiById[createdId].composerText).toBe(
    "Recover the same chat",
  );
  expect(recovered.chatUiById[priorId].composerText).toBe("Previous chat text");
  const after = await bootstrap();
  expect(after.tabs.filter((tab) => tab.kind === "chat")).toHaveLength(2);
  expect(after.archivedChats).toEqual([]);
});

it("lets an unconfirmed draft be edited and reloads its creation with the edited prompt", async () => {
  const state = useWorkbenchStore.getState();
  const before = await ports.project.getBootstrapSnapshot();
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => ({
    ...(await create(...args)),
    snapshot: null,
  }));
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  state.updateNewChatDraft({ text: "Original unconfirmed prompt" });
  await state.sendNewChatDraft();
  const created = await bootstrap();
  mount();
  await settleLazyModules();
  expect(composer()).toBeEnabled();
  fireEvent.change(composer(), {
    target: { value: "Edited while unconfirmed" },
  });
  expect(composer()).toHaveValue("Edited while unconfirmed");
  expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Reload chats" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Discard prompt" })).toBeEnabled();
  const catalog = useWorkbenchStore.getState().harnesses;
  act(() =>
    useWorkbenchStore.setState({
      harnesses: catalog.map((item) => ({
        ...item,
        installState: "unavailable",
      })),
    }),
  );
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const picker = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  expect(await within(picker).findByRole("alert")).toHaveTextContent(
    "Draft harness can't start yet.",
  );
  expect(screen.getByText(/Chat creation is unconfirmed/)).toBeVisible();
  expect(screen.getByRole("button", { name: "Reload chats" })).toBeEnabled();
  expect(composer()).toBeDisabled();
  expect(composer()).toHaveValue("Edited while unconfirmed");
  fireEvent.keyDown(picker, { key: "Escape" });
  act(() => useWorkbenchStore.setState({ harnesses: catalog }));
  expect(composer()).toHaveValue("Edited while unconfirmed");
  projection.mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  fireEvent.click(screen.getByRole("button", { name: "Reload chats" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({
    chatId: created.activeTabId,
    prompt: "Edited while unconfirmed",
  });
  expect((await bootstrap()).tabs).toEqual(created.tabs);
  expect(created.tabs).toHaveLength(before.tabs.length + 1);
});

it("preserves the previous chat composer when Home reload overlaps draft reconciliation", async () => {
  const state = useWorkbenchStore.getState();
  const previousId = state.activeTabId!;
  state.setChatComposer(
    state.captureChatOwnership(previousId)!,
    "Previous chat's next prompt",
  );
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => ({
    ...(await create(...args)),
    snapshot: null,
  }));
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  state.updateNewChatDraft({ text: "Recover this draft" });
  await state.sendNewChatDraft();
  projection.mockImplementation(async () =>
    withHarnessSnapshot(await bootstrap()),
  );
  let release!: () => void;
  vi.spyOn(workspaceNotify, "bindWorkspaceNotifyFromState")
    .mockResolvedValue(undefined)
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
  const reloading = state.reloadNewChatDraft();
  await waitFor(() => expect(release).toBeTypeOf("function"));
  await state.initialize();
  release();
  await reloading;
  expect(useWorkbenchStore.getState().chatUiById[previousId].composerText).toBe(
    "Previous chat's next prompt",
  );
  expect(useWorkbenchStore.getState().newChatDraft).toBeNull();
  expect(useWorkbenchStore.getState().composerText).toBe("Recover this draft");
});

it("keeps draft picker choices separate from the previous chat and its defaults", async () => {
  const state = useWorkbenchStore.getState();
  const priorId = state.activeTabId!;
  const selection = state.chatUiById[priorId];
  mount();
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: "Access options" }));
  fireEvent.click(
    await screen.findByRole("menuitemradio", { name: "Ask each time" }),
  );
  await chooseEffort("High");
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Access options" }),
  ).toHaveTextContent("Ask each time");
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    access: "ask",
    effort: "high",
  });
  expect(useWorkbenchStore.getState().chatUiById[priorId]).toEqual(selection);
  expect(useSessionAccessModeStore.getState().modes).toEqual({});
  // The model list shares the still-open popover with the level.
  fireEvent.click(await screen.findByRole("option", { name: /Model B/ }));
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Model B$/);
  expect(useWorkbenchStore.getState().newChatDraft?.effort).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const picker = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  fireEvent.click(within(picker).getByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  fireEvent.keyDown(picker, { key: "Escape" });
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    harnessId: otherHarness.id,
    access: null,
    effort: null,
  });
  expect(useWorkbenchStore.getState().chatUiById[priorId]).toEqual(selection);
  expect(
    screen.getByRole("button", { name: "Access options" }),
  ).toHaveTextContent("Read only");
  expect(screen.queryByRole("button", { name: /Attach/ })).toBeNull();
  fireEvent.change(composer(), { target: { value: "@file /command" } });
  await settleLazyModules();
  expect(screen.queryByRole("listbox")).toBeNull();
  await act(async () => state.activateTab(priorId));
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveAttribute("data-selected-id", "model-a");
});

it("keeps a confirmed chat recoverable after session-start failure and retries in that chat", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  vi.mocked(acpDesktop.startSession).mockRejectedValueOnce(
    new AcpDesktopError({
      kind: "invalidRequest",
      message: "Session could not start",
    }),
  );
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Retry in this chat" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() =>
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Session could not start",
    ),
  );
  expect(composer()).toHaveValue("Retry in this chat");
  const created = await ports.project.getBootstrapSnapshot();
  expect(created.tabs.length).toBe(before.tabs.length + 1);
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]?.chatId).toBe(created.activeTabId);
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
    created.tabs,
  );
});

it("waits for the scoped page and never replays after leaving and reopening the confirmed chat", async () => {
  const previous = useWorkbenchStore.getState().activeTabId!;
  let release!: (page: AcpChatPage) => void;
  vi.mocked(acpDesktop.getChatPage).mockImplementation(async (request) =>
    request.chatId === previous
      ? emptyPage(request.projectId, request.chatId)
      : new Promise((resolve) => {
          release = resolve;
        }),
  );
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Wait for my own page" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().pendingFirstSend?.chatId).toBeTruthy(),
  );
  const state = useWorkbenchStore.getState();
  const createdId = state.pendingFirstSend!.chatId!;
  expect(prompts).toEqual([]);
  await act(async () => state.activateTab(previous));
  await act(async () => release(emptyPage(state.project!.id, createdId)));
  await act(async () => state.activateTab(createdId));
  vi.mocked(acpDesktop.getChatPage).mockImplementation(async (request) =>
    emptyPage(request.projectId, request.chatId),
  );
  await settleLazyModules();
  expect(composer()).toHaveValue("Wait for my own page");
  expect(prompts).toEqual([]);
  expect(starts).toEqual([]);
});

it("cancels a submission when navigation wins before the send code loads", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), {
    target: { value: "Keep this draft for later" },
  });
  fireEvent.submit(screen.getByRole("form"));
  await act(async () =>
    useWorkbenchStore.getState().activateTab(before.activeTabId!),
  );
  await settleLazyModules();
  expect(prompts).toEqual([]);
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
    before.tabs,
  );
  await act(async () =>
    useWorkbenchStore
      .getState()
      .openNewChatDraft(useWorkbenchStore.getState().project!.id),
  );
  await settleLazyModules();
  expect(composer()).toHaveValue("Keep this draft for later");
  expect(composer()).toBeEnabled();
});

it("cancels a retained draft's retry when the user leaves and returns during its activation", async () => {
  const state = useWorkbenchStore.getState();
  const previousId = state.activeTabId!;
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  vi.mocked(ports.chat.createChat).mockImplementationOnce(async (...args) => ({
    ...(await create(...args)),
    snapshot: null,
  }));
  const bootstrap = ports.project.getBootstrapSnapshot.bind(ports.project);
  const projection = vi
    .spyOn(ports.project, "getBootstrapSnapshot")
    .mockRejectedValue(new Error("Projection unavailable"));
  state.updateNewChatDraft({ text: "Retry only with my permission" });
  await state.sendNewChatDraft();
  const created = await bootstrap();
  projection.mockImplementation(async () => ({
    ...withHarnessSnapshot(await bootstrap()),
    activeTabId: previousId,
  }));
  let release!: () => void;
  const activate = vi.mocked(ports.chat.activateChat).getMockImplementation()!;
  vi.mocked(ports.chat.activateChat).mockImplementationOnce(async (...args) => {
    const result = await activate(...args);
    await new Promise<void>((resolve) => {
      release = resolve;
    });
    return result;
  });
  mount();
  await settleLazyModules();
  let reloading!: Promise<void>;
  act(() => {
    reloading = state.reloadNewChatDraft();
  });
  await waitFor(() => expect(release).toBeTypeOf("function"));
  await act(async () => state.activateTab(previousId));
  await act(async () => state.activateTab(created.activeTabId!));
  await act(async () => {
    release();
    await reloading;
  });
  await settleLazyModules();
  expect(composer()).toHaveValue("Retry only with my permission");
  expect(prompts).toEqual([]);
  expect(starts).toEqual([]);
  expect((await bootstrap()).tabs).toEqual(created.tabs);
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(prompts[0]).toMatchObject({
    chatId: created.activeTabId,
    prompt: "Retry only with my permission",
  });
});
