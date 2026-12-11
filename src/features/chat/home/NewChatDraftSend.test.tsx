import { useAgentSettingsState } from "../../../shared/state/agentSettingsState";
import { StrictMode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../../app/store";
import { clearAgentChatOwner } from "../../../shared/state/agentChatOwner";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../acp/state/acpProjectionRegistry";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useChatAccessDrafts } from "../state/chatAccessDrafts";
import { useChatEffortDraft } from "../state/chatEffortDraft";
import { useChatAccessStore } from "../state/sessionAccessActions";
import type {
  AcpChatPage,
  StartAcpSessionRequest,
  SendAcpTurnRequest,
  AcpItem,
} from "../../../domain/acp";
import { agentSessionFixture } from "../../../domain/acp/acpProjection.fixture";
import type {
  BootstrapSnapshot,
  ProjectTransitionResult,
} from "../../../domain/project";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { acpDesktop } from "../../../services/acpDesktop";
import { desktop } from "../../../services/desktop";
import { resetBrowserDesktopForTests } from "../../../../tests/ui/simulator/browserDesktop";
import { settleLazyModules } from "../../../test/settleLazyModules";
import { AgentChatRuntimeHarness } from "../../../test/AgentChatRuntimeHarness";
import { registerWorkbenchSurfaces } from "../../../shell/registeredSurfaces";
import { AgentChatPanes } from "../../../shell/agent/AgentChatPanes";
import { resetHarnessModelCache } from "../../harness/state/harnessModelCache";
import { useInheritedStore } from "../harness-controls/inheritedComposerModelState";
import { useSideChatState } from "../../../shared/state/sideChatState";
import { harness as makeHarness } from "../../../test/__tests__/factories";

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

it.each([
  ["unavailable", "Submit", "allowPending", "permission"],
  ["removed", "Skip", "declinePending", "permission"],
  ["removed", "Cancel turn", "cancelled", "permission"],
  ["unavailable", "Cancel turn", "cancelled", "none"],
  ["removed", "Submit", "allowPending", "question"],
] as const)(
  "keeps live controls after discovery reports the harness %s (%s)",
  async (discovery, action, expected, pending) => {
    const chatId = await existingSessionlessChat();
    const state = useWorkbenchStore.getState();
    const session = agentSessionFixture({
      bindingId: harness.bindingId as never,
      modelId: "model-a" as never,
      runtimeEpoch: "1" as never,
      state: "active",
      residency: "hot",
    });
    const permission = {
      id: "permission-a",
      projectId: state.project!.id,
      chatId,
      sessionId: session.id,
      turnId: "turn-a",
      runtimeEpoch: "1",
      ordinal: 0,
      revision: "1",
      origin: "primary",
      activityId: null,
      lifecycle: "streaming",
      createdAt: 1,
      updatedAt: 1,
      terminalAt: null,
      kind: "permissionRequest",
      toolState: "waitingForApproval",
      payload: {
        requestId: "request-a",
        state: "received",
        label: "Permission request",
        summary: "Run a command",
        category: "execute",
        offeredOptionKinds: ["allow_once", "reject_once"],
        ...(pending === "question"
          ? {
              userInput: {
                questions: [
                  {
                    id: "scope",
                    header: "Scope",
                    question: "Which files?",
                    allowsOther: false,
                    secret: false,
                    kind: "text",
                    multiSelect: false,
                    optional: false,
                  },
                ],
              },
            }
          : {}),
      },
    } as Extract<AcpItem, { kind: "permissionRequest" }>;
    const page: AcpChatPage = {
      ...emptyPage(state.project!.id, chatId),
      currentSessionId: session.id,
      sessions: [session],
      turns: [
        {
          id: permission.turnId,
          sessionId: session.id,
          runtimeEpoch: permission.runtimeEpoch,
          ordinal: 0,
          state: "running",
          revision: permission.revision,
          createdAt: 1,
          updatedAt: 1,
          terminalAt: null,
          items: pending === "none" ? [] : [permission],
          activities: [],
          browserOperations: [],
          browserOperationsCollapsed: 0,
        },
      ],
    };
    pages.set(chatId, page);
    const settle = (next: "allowPending" | "declinePending") => {
      pages.set(chatId, {
        ...page,
        projectionRevision: "2" as never,
        turns: page.turns.map((turn) => ({
          ...turn,
          items: [
            { ...permission, payload: { ...permission.payload, state: next } },
          ],
        })),
      });
      acpProjectionStoreFor(chatId).getState().requestReload();
    };
    vi.spyOn(acpDesktop, "resolvePermissionDecision").mockImplementation(
      async (request) => {
        const next =
          request.decision === "deny" ? "declinePending" : "allowPending";
        settle(next);
        return { ...request, state: next };
      },
    );
    vi.spyOn(acpDesktop, "answerUserInput").mockImplementation(
      async (request) => {
        if (request.answers[0]?.text !== "Only tests")
          throw new Error("Answer was lost.");
        settle("allowPending");
        return { ...request, decision: "answer", state: "allowPending" };
      },
    );
    vi.spyOn(acpDesktop, "cancelTurn").mockImplementation(async () => ({
      projection: {
        ...page,
        projectionRevision: "2" as never,
        turns: page.turns.map((turn) => ({
          ...turn,
          state: "cancelled",
          terminalAt: 2,
        })),
      },
    }));
    mount();
    await settleLazyModules();
    // Stop stays in the composer, which an approval no longer replaces.
    const stopLabel = "Cancel turn";
    expect(
      await screen.findByRole("button", { name: stopLabel }),
    ).toBeEnabled();
    await act(async () =>
      state.applyHarnessDiscovery(
        discovery === "removed"
          ? []
          : [{ ...harness, installState: "unavailable" }],
      ),
    );
    expect(screen.getByRole("button", { name: stopLabel })).toBeEnabled();
    if (pending === "question")
      fireEvent.input(screen.getByRole("textbox", { name: "Answer: Scope" }), {
        target: { value: "Only tests" },
      });
    fireEvent.click(screen.getByRole("button", { name: new RegExp(action) }));
    await waitFor(() => {
      const dock = document.querySelector<HTMLElement>(".chat-dock");
      expect(
        dock &&
          within(dock).queryByRole("group", { name: "Permission request" }),
      ).toBeNull();
      expect(
        dock && within(dock).queryByRole("group", { name: "Agent question" }),
      ).toBeNull();
      if (expected === "cancelled")
        expect(screen.queryByRole("button", { name: stopLabel })).toBeNull();
    });
    const result = acpProjectionStoreFor(chatId).getState().page!;
    if (expected === "cancelled") {
      expect(result.turns[0].state).toBe(expected);
      fireEvent.click(
        screen.getByRole("button", { name: "Harness and model" }),
      );
      const picker = await screen.findByRole("dialog", {
        name: "Harness and model",
      });
      expect(await within(picker).findByRole("alert")).toHaveTextContent(
        "Draft harness can't start yet.",
      );
      expect(
        within(picker).getByRole("button", { name: "Continue in a new chat" }),
      ).toBeEnabled();
    } else {
      expect(result.turns[0].items[0].payload).toMatchObject({
        state: expected,
      });
      expect(screen.getByRole("button", { name: "Cancel turn" })).toBeEnabled();
      expect(composer()).toBeDisabled();
    }
  },
);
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

it("silently replaces an inherited unavailable harness in catalog order", async () => {
  const expected = "draft-harness";
  const unavailable = {
    ...harness,
    id: "removed-harness",
    installState: "unavailable" as const,
  };
  useWorkbenchStore.setState({
    agentCenter: "chat",
    newChatDraft: null,
    harnesses: [harness, otherHarness, unavailable],
    selectedHarnessId: unavailable.id,
    selectedModelId: "old-model",
    models: [],
  });
  await useWorkbenchStore.getState().openNewChatDraft();
  mount();
  await settleLazyModules();
  await waitFor(() =>
    expect(useWorkbenchStore.getState().selectedHarnessId).toBe(expected),
  );
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    harnessId: expected,
    error: null,
  });
  expect(composer()).toHaveAttribute(
    "placeholder",
    "Ask anything, @ to mention, / for commands",
  );
  expect(document.querySelector("[data-new-chat-draft]")).toHaveClass(
    "agent-chat-center--bare",
  );
  expect(screen.queryByRole("region", { name: "Composer notices" })).toBeNull();
  expect(
    screen.queryByText(
      /can't start this harness|reviewed local binding|selected harness is unavailable/,
    ),
  ).toBeNull();
});

it("uses an available harness for a draft after detecting bootstrap harnesses settle", async () => {
  const snapshot = await ports.project.getBootstrapSnapshot();
  vi.spyOn(ports.project, "getBootstrapSnapshot").mockResolvedValue({
    ...snapshot,
    harnesses: [harness, otherHarness].map((candidate) => ({
      ...candidate,
      installState: "detecting",
      bindingId: null,
    })),
    selectedHarnessId: harness.id,
    selectedModelId: null,
  });
  useWorkbenchStore.setState({ newChatDraft: null });
  await useWorkbenchStore.getState().initialize();
  expect(
    useWorkbenchStore
      .getState()
      .harnesses.map((candidate) => candidate.installState),
  ).toEqual(["detecting", "detecting"]);
  // The restored harness is held while it is detected...
  expect(useWorkbenchStore.getState().selectedHarnessId).toBe(harness.id);
  await useWorkbenchStore
    .getState()
    .applyHarnessDiscovery([
      { ...harness, installState: "unavailable" },
      otherHarness,
    ]);
  // ...and gives way once discovery found it unavailable.
  expect(useWorkbenchStore.getState().selectedHarnessId).toBe(otherHarness.id);
  await useWorkbenchStore.getState().openNewChatDraft();
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    harnessId: otherHarness.id,
    error: null,
  });
});

it("keeps a native refusal visible when the frontend catalog is still available", async () => {
  const chatId = await existingSessionlessChat();
  const state = useWorkbenchStore.getState();
  const session = agentSessionFixture({
    bindingId: harness.bindingId as never,
    state: "closed",
    runtimeEpoch: null,
    residency: "cold",
  });
  pages.set(chatId, {
    ...emptyPage(state.project!.id, chatId),
    sessions: [session],
  });
  useWorkbenchStore.setState({ agentCenter: "chat", newChatDraft: null });
  state.setChatActionState(state.captureChatOwnership(chatId)!, {
    sending: false,
    error: "The project root is no longer available.",
    errorKind: "unavailable",
    errorUnavailableReason: "bindingUnavailable",
  });
  mount();
  await settleLazyModules();
  expect(
    screen.getAllByText("The project root is no longer available."),
  ).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  await screen.findByRole("dialog", { name: "Harness and model" });
  expect(
    screen.getAllByText("The project root is no longer available."),
  ).toHaveLength(1);
  expect(useWorkbenchStore.getState().harnesses).toEqual([
    harness,
    otherHarness,
  ]);
});

it("explains an unavailable draft in the picker and opens harness settings", async () => {
  useWorkbenchStore.setState({
    agentCenter: "chat",
    newChatDraft: null,
    harnesses: [{ ...harness, installState: "unavailable" }],
    selectedHarnessId: harness.id,
    models: [],
  });
  await useWorkbenchStore.getState().openNewChatDraft();
  mount();
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const notice = await screen.findByRole("alert");
  expect(screen.getAllByRole("alert")).toHaveLength(1);
  expect(notice).toHaveTextContent("Choose a harness.");
  fireEvent.click(
    within(notice).getByRole("button", { name: "Open Settings" }),
  );
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  useAgentSettingsState.getState().close();
  expect(
    screen.getByPlaceholderText(
      "Choose an available harness before starting a session",
    ),
  ).toBeDisabled();
  expect(
    screen.queryByText(
      /can't start this harness|reviewed local binding|selected harness is unavailable/,
    ),
  ).toBeNull();
});

it.each([
  ["bindingUnavailable", false],
  ["capabilityUnavailable", false],
  ["bindingUnavailable", true],
] as const)(
  "keeps unavailable chat history, errors and project on recovery (%s, projectless: %s)",
  async (reason, projectless) => {
    const chatId = await existingSessionlessChat();
    const originalProjectId = useWorkbenchStore.getState().project!.id;
    if (projectless) await useWorkbenchStore.getState().setChatProject(null);
    const state = useWorkbenchStore.getState();
    const targetProjectId = projectless ? null : state.project!.id;
    const unavailable = { ...harness, installState: "unavailable" as const };
    const session = agentSessionFixture({
      bindingId:
        harness.bindingId as AcpChatPage["sessions"][number]["bindingId"],
      state: "closed",
      runtimeEpoch: null,
      residency: "cold",
    });
    pages.set(chatId, {
      ...emptyPage(state.project!.id, chatId),
      sessions: [session],
    });
    await state.openNewChatDraft(projectless ? originalProjectId : null);
    useWorkbenchStore.setState({
      harnesses: [unavailable, otherHarness],
      selectedHarnessId: harness.id,
      agentCenter: "chat",
      error: "Project refresh failed.",
    });
    state.setChatActionState(state.captureChatOwnership(chatId)!, {
      sending: false,
      error: "Native availability failure.",
      errorKind: "unavailable",
      errorUnavailableReason: reason,
    });
    mount();
    await settleLazyModules();
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const picker = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(await within(picker).findByRole("alert")).toHaveTextContent(
      "Draft harness can't start yet.",
    );
    expect(screen.getAllByText("Draft harness can't start yet.")).toHaveLength(
      1,
    );
    expect(screen.getByText("Project refresh failed.")).toBeVisible();
    expect(screen.getByText("Native availability failure.")).toBeVisible();
    expect(
      screen.queryByText(
        /can't start this harness|reviewed local binding|selected harness is unavailable/,
      ),
    ).toBeNull();
    expect(
      screen.getByPlaceholderText(
        "Choose an available harness before starting a session",
      ),
    ).toBeDisabled();
    fireEvent.click(
      within(picker).getByRole("button", { name: "Continue in a new chat" }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
        targetProjectId,
        harnessId: otherHarness.id,
        error: null,
      }),
    );
    expect(pages.get(chatId)?.sessions[0].bindingId).toBe(harness.bindingId);
    fireEvent.change(composer(), {
      target: { value: "Continue work with the available harness" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(prompts).toHaveLength(1));
    const snapshot = await ports.project.getBootstrapSnapshot();
    const newChatId = prompts[0].chatId;
    expect(newChatId).not.toBe(chatId);
    expect(snapshot.tabs).toContainEqual(
      expect.objectContaining({ id: newChatId, kind: "chat" }),
    );
    if (projectless) {
      expect(snapshot.project?.isInternal).toBe(true);
      expect(
        useWorkbenchStore
          .getState()
          .unscopedChats.flatMap((scope) => scope.railChats ?? [])
          .map((chat) => chat.id),
      ).toContain(newChatId);
    } else {
      expect(snapshot.project?.id).toBe(targetProjectId);
    }
    expect(prompts[0]).toMatchObject({
      projectId: snapshot.project!.id,
      prompt: "Continue work with the available harness",
    });
    if (projectless) {
      // The browser fixture reset retains root selection across tests.
      cleanup();
      await useWorkbenchStore.getState().switchProject(originalProjectId);
    }
  },
);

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

it.each([
  "Codex discovery is already running; retry it.",
  "Account unavailable.",
])(
  "says in one visible line, with Retry, why a failed discovery blocks the Home draft (%s)",
  async (reason) => {
    useWorkbenchStore.setState({
      models: [],
      harnessDiscoveryPhase: "error",
      harnessDiscoveryError: reason,
    });
    mount();
    await settleLazyModules();
    fireEvent.change(composer(), { target: { value: "Keep my first prompt" } });
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.getAllByText(reason)).toHaveLength(1);
    // The one visible line is the draft notice, with a Retry that asks again.
    expect(screen.getByRole("button", { name: "Retry" })).toBeEnabled();
    fireEvent.keyDown(composer(), { key: "Enter" });
    expect(prompts).toEqual([]);
    expect(composer()).toHaveValue("Keep my first prompt");
    act(() =>
      useWorkbenchStore.setState({
        models,
        harnessDiscoveryPhase: "ready",
        harnessDiscoveryError: null,
      }),
    );
    expect(screen.queryByText(reason)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  },
);

it("labels a session-less existing chat with its default and starts with the model picked before sending", async () => {
  const chatId = await existingSessionlessChat();
  useWorkbenchStore.setState({ models: [...models].reverse() });
  mount();
  await settleLazyModules();
  const model = screen.getByRole("button", { name: "Harness and model" });
  expect(model).toHaveTextContent(/^Model A·Default$/);
  expect(model).toBeEnabled();
  fireEvent.click(model);
  fireEvent.click(await screen.findByRole("option", { name: /Model B/ }));
  expect(model).toHaveTextContent(/^Model B$/);
  fireEvent.change(composer(), { target: { value: "Use my chosen model" } });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([
    { chatId, bindingId: harness.bindingId, modelId: "model-b" },
  ]);
  expect(prompts[0]).toMatchObject({ chatId, prompt: "Use my chosen model" });
});

it("replaces a pre-session label with the harness's confirmed model even when it differs from the request", async () => {
  const chatId = useWorkbenchStore
    .getState()
    .tabs.find((tab) => tab.kind === "chat")!.id;
  await useWorkbenchStore.getState().activateTab(chatId);
  const start = vi.mocked(acpDesktop.startSession).getMockImplementation()!;
  vi.mocked(acpDesktop.startSession).mockImplementation(async (request) => {
    const result = await start(request);
    result.projection.sessionConfig = {
      sageAgentSessionId: result.projection.currentSessionId!,
      runtimeEpoch: "1" as never,
      configRevision: "1" as never,
      confirmedModel: { id: "model-b", name: "Model B" },
      modes: null,
      configOptions: [],
    };
    return result;
  });
  mount();
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Model A·Default$/);
  fireEvent.change(composer(), {
    target: { value: "Confirm the effective model" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([{ chatId, modelId: "model-a" }]);
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Model B$/);
});

it("starts an existing session-less chat with its inherited model before falling back to the catalog default", async () => {
  const chatId = await existingSessionlessChat();
  useInheritedStore.setState(
    { [chatId]: { id: "model-b", model: "Model B", effort: null } },
    true,
  );
  mount();
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Model B$/);
  fireEvent.change(composer(), {
    target: { value: "Keep the inherited model" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([{ chatId, modelId: "model-b" }]);
});

it.each(["checking", "idle"] as const)(
  "keeps a session-less chat's model pending while its catalog loads (%s)",
  async (phase) => {
    await existingSessionlessChat();
    useWorkbenchStore.setState({
      selectedModelId: null,
      models: [],
      harnessDiscoveryPhase: phase,
    });
    mount();
    await settleLazyModules();
    const model = screen.getByRole("button", { name: "Harness and model" });
    expect(model).toHaveTextContent("Loading");
    fireEvent.click(model);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(within(dialog).getByText("Loading models…")).toBeVisible();
    expect(within(dialog).queryByRole("option")).toBeNull();
    fireEvent.keyDown(dialog, { key: "Escape" });
    act(() =>
      useWorkbenchStore.setState({ models, harnessDiscoveryPhase: "ready" }),
    );
    expect(model).toHaveTextContent(/^Model A·Default$/);
    expect(model).toBeEnabled();
  },
);

it("shares a pinned chat's rediscovered default, effort and access after a catalog reset with its first native start", async () => {
  const chatId = await existingSessionlessChat();
  resetHarnessModelCache();
  useWorkbenchStore.setState({
    selectedHarnessId: otherHarness.id,
    models: [],
  });
  let publish!: (value: typeof models) => void;
  let publishOld!: (value: typeof models) => void;
  const oldCatalog = new Promise<typeof models>((resolve) => {
    publishOld = resolve;
  });
  const nextCatalog = new Promise<typeof models>((resolve) => {
    publish = resolve;
  });
  vi.mocked(desktop.listHarnessModels)
    .mockReturnValueOnce(oldCatalog)
    .mockReturnValue(nextCatalog);
  mount();
  await settleLazyModules();
  const model = screen.getByRole("button", { name: "Harness and model" });
  expect(model).toHaveTextContent("Loading");
  act(() => resetHarnessModelCache());
  await settleLazyModules();
  await act(async () =>
    publishOld([{ ...models[0], id: "old-model", name: "Old account model" }]),
  );
  expect(model).toHaveTextContent("Loading");
  await act(async () => publish([...models].reverse()));
  await settleLazyModules();
  await waitFor(() => expect(model).toHaveTextContent(/^Model A·Default$/));
  expect(model).toBeEnabled();
  fireEvent.keyDown((await chooseEffort("High")).dialog, { key: "Escape" });
  fireEvent.click(screen.getByRole("button", { name: "Access options" }));
  fireEvent.click(
    await screen.findByRole("menuitemradio", { name: "Ask each time" }),
  );
  fireEvent.change(composer(), {
    target: { value: "Use the discovered default" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([
    {
      chatId,
      bindingId: harness.bindingId,
      modelId: "model-a",
      effort: "high",
    },
  ]);
  expect(
    useChatAccessStore.getState().modes[pages.get(chatId)!.currentSessionId!],
  ).toBe("ask");
});

it("drops the inherited model when switching a session-less chat to a harness with no catalog", async () => {
  const chatId = await existingSessionlessChat();
  useInheritedStore.setState(
    { [chatId]: { id: "model-b", model: "Model B", effort: null } },
    true,
  );
  vi.mocked(desktop.listHarnessModels).mockResolvedValue([]);
  mount();
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Model B$/);
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const dialog = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  fireEvent.click(within(dialog).getByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  const model = screen.getByRole("button", { name: "Harness and model" });
  expect(model).toHaveTextContent(/^Other harness$/);
  expect(model).not.toHaveAttribute("data-selected-id");
  expect(
    within(dialog).getByText("Models load when the chat starts"),
  ).toBeVisible();
  fireEvent.keyDown(dialog, { key: "Escape" });
  fireEvent.change(composer(), {
    target: { value: "Use the new harness default" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts).toMatchObject([
    { chatId, bindingId: otherHarness.bindingId, modelId: null },
  ]);
});

it("creates one durable chat and sends once through its real scoped page, including across remount", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  const view = mount(true);
  await settleLazyModules();
  fireEvent.change(composer(), {
    target: { value: "Build a focused workbench" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  fireEvent.click(await screen.findByRole("tab", { name: "Other harness" }));
  await settleLazyModules();
  fireEvent.click(await screen.findByRole("option", { name: /Model B/ }));
  fireEvent.submit(screen.getByRole("form"));
  fireEvent.submit(screen.getByRole("form"));
  await waitFor(() => expect(prompts).toHaveLength(1));
  await settleLazyModules();
  const after = await ports.project.getBootstrapSnapshot();
  expect(after.tabs.length).toBe(before.tabs.length + 1);
  expect(after.activeTabId).not.toBe(before.activeTabId);
  expect(starts).toMatchObject([
    {
      chatId: after.activeTabId,
      bindingId: otherHarness.bindingId,
      modelId: "model-b",
    },
  ]);
  expect(prompts).toMatchObject([
    {
      chatId: after.activeTabId,
      projectId: before.project!.id,
      prompt: "Build a focused workbench",
    },
  ]);
  expect(composer()).toHaveValue("");
  expect(screen.queryByRole("region", { name: "New chat draft" })).toBeNull();
  expect(screen.getByRole("region", { name: /^Chat pane/ })).toBeVisible();
  view.unmount();
  mount();
  await settleLazyModules();
  expect(prompts).toHaveLength(1);
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(after.tabs);
});

it("shows where the unsaved draft will run on a tab above its composer", async () => {
  mount();
  await settleLazyModules();
  const projectName = useWorkbenchStore.getState().project!.name;
  const draft = screen.getByRole("region", { name: "New chat draft" });
  const strip = within(draft).getByRole("group", { name: "Chat location" });
  expect(strip).toHaveTextContent(`This computer${projectName}`);
  expect(strip.closest(".chat-dock")).toBe(draft.querySelector(".chat-dock"));
});

it("notCreated keeps the draft and allows a retry that creates exactly one chat", async () => {
  const before = await ports.project.getBootstrapSnapshot();
  vi.mocked(ports.chat.createChat).mockResolvedValueOnce({
    committed: false,
    snapshot: null,
    transitionEpoch: before.transitionEpoch,
    recoveryError: "Rejected",
  });
  mount();
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Keep this request" } });
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  fireEvent.click(await screen.findByRole("option", { name: /Model B/ }));
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  expect(composer()).toBeDisabled();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toBeDisabled();
  await waitFor(() =>
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Could not create the chat",
    ),
  );
  expect(composer()).toHaveValue("Keep this request");
  expect(composer()).toBeEnabled();
  expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveAttribute("data-selected-id", "model-b");
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual(
    before.tabs,
  );
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  expect(starts[0]?.modelId).toBe("model-b");
  expect(prompts[0]?.prompt).toBe("Keep this request");
  expect((await ports.project.getBootstrapSnapshot()).tabs.length).toBe(
    before.tabs.length + 1,
  );
});

it("sends with Pi's default when discovery returns its empty pre-session catalog", async () => {
  // Native HarnessCatalog::models_for returns [] for Pi's ACP binding.
  const pi = makeHarness({
    id: "pi",
    name: "Pi",
    description: "Local Pi RPC harness",
    bindingId: "pi-rpc",
    accessModes: [],
  });
  resetHarnessModelCache();
  vi.mocked(desktop.listHarnessModels).mockResolvedValue([]);
  useWorkbenchStore.setState({ harnesses: [harness, pi] });
  await useWorkbenchStore.getState().selectDraftHarness(pi.id);
  const create = vi.mocked(ports.chat.createChat).getMockImplementation()!;
  vi.mocked(ports.chat.createChat).mockImplementation(async (...args) => {
    const result = await create(...args);
    if (result.snapshot)
      result.snapshot = {
        ...result.snapshot,
        harnesses: [pi],
        selectedHarnessId: pi.id,
        selectedModelId: null,
      };
    return result;
  });
  const before = await ports.project.getBootstrapSnapshot();
  mount(true);
  await settleLazyModules();
  fireEvent.change(composer(), { target: { value: "Use Pi's default" } });
  const trigger = screen.getByRole("button", { name: "Harness and model" });
  expect(trigger).toHaveTextContent(/^Pi$/);
  expect(trigger).not.toHaveAttribute("data-selected-id");
  expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  fireEvent.click(screen.getByRole("button", { name: "Send message" }));
  await waitFor(() => expect(prompts).toHaveLength(1));
  await settleLazyModules();
  const after = await ports.project.getBootstrapSnapshot();
  expect(after.tabs).toHaveLength(before.tabs.length + 1);
  expect(starts).toMatchObject([
    { chatId: after.activeTabId, bindingId: "pi-rpc", modelId: null },
  ]);
  expect(prompts).toMatchObject([
    { chatId: after.activeTabId, prompt: "Use Pi's default" },
  ]);
  expect(composer()).toHaveValue("");
});
