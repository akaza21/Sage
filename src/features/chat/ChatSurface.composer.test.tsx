import {
  act,
  createEvent,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import { preloadSearchablePicker } from "../../ui/searchablePickerLoad";

import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "./acp/state/acpProjectionRegistry";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useAcpProjectionStore } from "./acp/state/acpProjectionStore";
import { useSessionAccessModeStore } from "../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import type { ResourceRef } from "../../domain/resource";
import { desktop } from "../../services/desktop";
import { settleLazyModules } from "../../test/settleLazyModules";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import type * as AcpModule from "./acp";
import type * as ChatSignInRecovery from "./harness-controls/chatSignInRecovery";

beforeAll(() => preloadSearchablePicker());
const hooks = vi.hoisted(() => ({
  page: null as AcpChatPage | null,
  actions: {
    busy: false,
    error: null as string | null,
    errorKind: null as string | null,
    cancellableTurnId: null as string | null,
    submit: vi.fn(),
    runSessionAction: vi.fn(),
    steer: vi.fn(),
    cancel: vi.fn(),
    close: vi.fn(),
    setSessionMode: vi.fn(),
    clearError: vi.fn(),
    modeError: null as string | null,
    modeChanging: false,
    pendingPrompt: null as string | null,
  },
}));

vi.mock("./acp", async () => {
  const actual = await vi.importActual<typeof AcpModule>("./acp");
  return {
    ...actual,
    useAcpChatProjection: () => hooks.page,
    useAcpChatActions: () => ({ ...hooks.actions }),
  };
});

vi.mock("./harness-controls/chatSignInRecovery", async (importOriginal) => {
  const actual = await importOriginal<typeof ChatSignInRecovery>();
  return {
    clearChatSignInError: (
      ...args: Parameters<typeof actual.clearChatSignInError>
    ) => {
      actual.clearChatSignInError(...args);
      hooks.actions.clearError();
    },
  };
});

import { ChatSurface as ChatPresentation } from "./ChatSurface";
import { ChatQueueOwner } from "./ChatQueueOwner";
// The chunks the first Chat, approval, Handoff and Workbench tests load
// lazily, transformed and evaluated with the file so that a cold import
// does not run inside a test's one-second query or its timeout.
import "./acp/AcpChatPresentation";
import "./acp/controls/PermissionPrompt";
import "./acp/turns/TurnEditSummary";
import "./transcript/ChatNavigation";
import "./conversation/ChatHandoffDialog";
import "../../shell/agent/AgentWorkbenchBody";
import "../../shell/navigation/LeftSidebar";
import "../../shell/navigation/AgentRailSections";
import "../../shell/navigation/ProjectChatNavigation";
import "../../shell/navigation/AgentProjectMenu";
import "../../shell/artifacts/AgentChangesViews";
import "../settings/AgentSettingsSurface";
import "../settings/AgentAppearanceSettings";
import "../settings/AgentArchivedSettings";
import "../settings/AgentChatSettings";
import "../settings/AgentHarnessSettings";
import {
  harness as makeHarness,
  chatTab,
  tab as makeTab,
} from "../../test/__tests__/factories";

function ChatSurface(props: { chatId?: string }) {
  const pending = useWorkbenchStore((state) => {
    const chat = state.chatUiById[props.chatId ?? state.activeTabId ?? ""];
    return Boolean(chat?.queuedPrompts?.length || chat?.queuedTurnBarrier);
  });
  return (
    <>
      {pending ? <ChatQueueOwner chatId={props.chatId} /> : null}
      <ChatPresentation {...props} />
    </>
  );
}

const initialState = useWorkbenchStore.getState();
const nativeReadOnly = [
  {
    id: "readOnly" as const,
    label: "Read-only",
    description: "Read workspace files; no writes or network.",
    fallback: true,
  },
];

function itemBase(id: string) {
  return {
    id,
    projectId: "project-a",
    chatId: "chat-a",
    sessionId: "session-a",
    turnId: "turn-a",
    runtimeEpoch: "1",
    ordinal: 0,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 1,
    updatedAt: 1,
    terminalAt: 1,
  };
}

function projection(): AcpChatPage {
  const items = [
    {
      ...itemBase("item-file"),
      kind: "toolCall",
      lifecycle: "streaming",
      terminalAt: null,
      toolState: "inProgress",
      payload: {
        presentation: {
          kind: "read",
          label: "Read file",
          resources: [
            {
              kind: "resource",
              resource: { rootId: "root-a", relativePath: "src/main.ts" },
            },
          ],
        },
        inputSummary: null,
      },
    },
    {
      ...itemBase("item-diff"),
      kind: "fileChangeDiff",
      toolState: null,
      payload: {
        changes: [
          {
            resource: {
              kind: "resource",
              resource: { rootId: "root-b", relativePath: "src/main.ts" },
            },
            operation: "updated",
            originalResource: null,
            summary: "Updated duplicate path",
            additions: 2,
            deletions: 1,
            pairState: "available",
            snapshotRevision: "1",
            oldBytes: 4,
            newBytes: 4,
            contentDigest: "a".repeat(64),
          },
        ],
        truncated: false,
      },
    },
  ] as unknown as AcpItem[];
  return {
    projectId: "project-a",
    chatId: "chat-a",
    title: "Durable chat",
    projectionRevision: "2",
    currentSessionId: "session-a",
    sessions: [{ id: "session-a", ordinal: 0 }] as never,
    turns: [
      {
        id: "turn-a",
        sessionId: "session-a",
        runtimeEpoch: "1",
        ordinal: 0,
        state: "running",
        revision: "1",
        createdAt: 1,
        updatedAt: 1,
        terminalAt: null,
        items,
        activities: [],
      },
    ],
    nextCursor: null,
  } as unknown as AcpChatPage;
}

function matchConfiguredSession() {
  hooks.page = {
    ...hooks.page!,
    sessions: [
      {
        id: "session-a",
        ordinal: 0,
        runtimeEpoch: "1",
        state: "active",
        legacy: false,
        bindingId: "codex-app-server",
        modelId: useWorkbenchStore.getState().selectedModelId,
        capabilities: { prompt: true, closeSession: true },
      },
    ] as never,
  };
}

function setTurnState(state: AcpChatPage["turns"][number]["state"]) {
  const page = hooks.page!;
  hooks.page = {
    ...page,
    projectionRevision: `${Number(page.projectionRevision) + 1}` as never,
    turns: page.turns.map((turn, index) =>
      index === 0
        ? {
            ...turn,
            state,
            terminalAt: [
              "completed",
              "interrupted",
              "cancelled",
              "failed",
              "deliveryUnknown",
            ].includes(state)
              ? 3
              : null,
          }
        : turn,
    ),
  };
}

beforeEach(() => {
  useSessionAccessModeStore.setState({ modes: {}, ready: true, error: null });
  useAcpProjectionStore.setState({ retentionIncomplete: false });
  hooks.page = projection();
  hooks.actions.busy = false;
  hooks.actions.error = null;
  hooks.actions.errorKind = null;
  hooks.actions.cancellableTurnId = null;
  hooks.actions.modeError = null;
  hooks.actions.modeChanging = false;
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.scrollTo = vi.fn();
  useWorkbenchStore.setState({
    harnesses: [
      makeHarness({
        id: "codex",
        name: "Codex",
        accountModelDiscovery: true,
        accessModes: nativeReadOnly,
      }),
    ],
    selectedHarnessId: "codex",
    harnessDiscoveryPhase: "ready",
    harnessDiscoveryError: null,
  });
});

afterEach(() => {
  resetHarnessSignInForTest();
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(initialState, true);
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  vi.unstubAllGlobals();
});

describe("ChatSurface ACP resource integration", () => {
  it("keeps edited files and their Diff tabs available when the chat harness is unavailable", async () => {
    matchConfiguredSession();
    setTurnState("completed");
    useWorkbenchStore.setState({
      project: {
        id: "project-a",
        name: "Project A",
        roots: ["a", "b"].map((id, ordinal) => ({
          id: `root-${id}`,
          name: id.toUpperCase(),
          ordinal,
          availability: "available",
          message: null,
        })),
      },
      projectGeneration: 0,
      harnesses: useWorkbenchStore.getState().harnesses.map((harness) => ({
        ...harness,
        installState: "unavailable",
      })),
      projectTransitioning: false,
    });
    acpProjectionStoreFor("chat-a").setState({
      scope: {
        projectId: "project-a",
        projectGeneration: "0",
        chatId: "chat-a",
      } as never,
      page: hooks.page,
    });
    render(<ChatSurface />);
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeDisabled();
    fireEvent.click(
      await screen.findByRole("button", { name: /file changed/ }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Open diff B / src/main.ts" }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().tabs).toContainEqual(
        expect.objectContaining({
          kind: "diff",
          resource: { rootId: "root-b", relativePath: "src/main.ts" },
        }),
      ),
    );
  });

  it("passes frontend retention incompleteness into the ACP edit summary", async () => {
    useAcpProjectionStore.setState({ retentionIncomplete: true });

    render(<ChatSurface />);

    const editPill = await screen.findByRole("button", {
      name: /Showing 1 changed file/,
    });
    fireEvent.click(editPill);
    const boundary = screen
      .getByText(/Some chat history was discarded/)
      .closest<HTMLElement>("[data-notice-identity]")!;
    fireEvent.click(within(boundary).getByRole("button", { name: "Details" }));
    expect(
      screen.getByText(/discarded to stay within memory limits/i),
    ).toBeVisible();
  });

  it("does not mix the global legacy edit summary into an ACP Chat", () => {
    const resource: ResourceRef = {
      rootId: "root-c",
      relativePath: "legacy/change.ts",
    };
    const openDiff = vi.fn().mockResolvedValue(undefined);
    useWorkbenchStore.setState({
      projectTransitioning: false,
      openDiff,
      turnChanges: [
        {
          resource,
          indexStatus: "unchanged",
          worktreeStatus: "modified",
          additions: 2,
          deletions: 1,
        },
      ],
    });

    render(<ChatSurface />);
    expect(
      screen.queryByRole("button", {
        name: "Open diff for legacy/change.ts",
      }),
    ).toBeNull();
    expect(openDiff).not.toHaveBeenCalled();
  });

  it("keeps the bounded global edit summary for the development simulator", async () => {
    const resource: ResourceRef = {
      rootId: "root-c",
      relativePath: "legacy/change.ts",
    };
    const openDiff = vi.fn().mockResolvedValue(undefined);
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "sage-simulator",
          name: "Simulator",
          description: "Legacy simulator",
          source: "development",
          transport: "legacySimulator",
        }),
      ],
      selectedHarnessId: "sage-simulator",
      openDiff,
      turnChanges: [
        {
          resource,
          indexStatus: "unchanged",
          worktreeStatus: "modified",
          additions: 2,
          deletions: 1,
        },
      ],
    });

    render(<ChatSurface />);
    fireEvent.click(
      await screen.findByRole("button", {
        name: "Open diff for legacy/change.ts",
      }),
    );
    expect(openDiff).toHaveBeenCalledWith(resource);
  });

  it("hides ACP and legacy resource actions during project transition", () => {
    useWorkbenchStore.setState({
      projectTransitioning: true,
      turnChanges: [
        {
          resource: { rootId: "root-c", relativePath: "legacy/change.ts" },
          indexStatus: "unchanged",
          worktreeStatus: "modified",
          additions: 2,
          deletions: 1,
        },
      ],
    });

    render(<ChatSurface />);
    expect(screen.getByRole("status")).toHaveTextContent(
      "Loading the authoritative project",
    );
    expect(
      screen.queryByRole("button", { name: /open (?:file|diff)/i }),
    ).toBeNull();
  });
});

describe("ChatSurface per-chat composer", () => {
  it("restores a failed Codex chat from durable history instead of the simulator", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      tabs: [chatTab("chat-a")],
      activeTabId: "chat-a",
      chatUiById: {},
      harnesses: [
        makeHarness({
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          source: "development",
          transport: "legacySimulator",
        }),
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
      ],
      selectedHarnessId: "sage-simulator",
      selectedModelId: null,
      harnessDiscoveryPhase: "ready",
    });
    const failedPage = {
      ...projection(),
      currentSessionId: null,
      sessions: [
        {
          id: "session-a",
          ordinal: 0,
          bindingId: "codex-app-server",
          modelId: "gpt-6-astra",
          state: "failed",
          residency: "cold",
          legacy: false,
          runtimeEpoch: null,
          capabilities: { protocolVersion: "pending", prompt: false },
        },
      ] as never,
      turns: [
        {
          ...projection().turns[0],
          state: "failed",
          items: [
            {
              ...itemBase("user-prompt"),
              kind: "text",
              payload: { role: "user", text: "Design a small task manager" },
            } as AcpItem,
            {
              ...itemBase("partial-answer"),
              ordinal: 1,
              kind: "text",
              lifecycle: "cancelled",
              payload: { role: "assistant", text: "Start with durable tasks" },
            } as AcpItem,
          ],
        },
      ],
    } as AcpChatPage;

    hooks.page = null;
    const view = render(<ChatSurface chatId="chat-a" />);
    expect(
      useWorkbenchStore.getState().chatUiById["chat-a"]?.harnessId,
    ).toBeUndefined();
    hooks.page = failedPage;
    view.rerender(<ChatSurface chatId="chat-a" />);
    await settleLazyModules();

    expect(useWorkbenchStore.getState().chatUiById["chat-a"]?.harnessId).toBe(
      "codex",
    );
    expect(screen.getByText("Design a small task manager")).toBeVisible();
    expect(screen.getByText("Start with durable tasks")).toBeVisible();
    expect(screen.queryByText("Development simulator")).toBeNull();
  });

  it("keeps harness selection and prompt routing with the owning mounted Chat", async () => {
    vi.spyOn(desktop, "listHarnessModels").mockImplementation(
      async (harnessId) =>
        harnessId === "claude"
          ? [{ id: "claude-model", name: "Claude model", isDefault: true }]
          : [{ id: "codex-model", name: "Codex model", isDefault: true }],
    );
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      chatOwnershipEpoch: 0,
      tabs: [
        chatTab("chat-a", { title: "A" }),
        chatTab("chat-b", { title: "B", position: 1 }),
      ],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          harnessId: null,
          modelId: null,
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
        "chat-b": {
          composerText: "",
          attachedContext: [],
          harnessId: null,
          modelId: null,
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      composerText: "",
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accessModes: nativeReadOnly,
        }),
        makeHarness({
          id: "claude",
          name: "Claude",
          bindingId: "claude-agent-acp",
          accessModes: [
            {
              id: "ask",
              label: "Ask each time",
              description: "Review permission requests.",
              fallback: true,
            },
          ],
        }),
      ],
      selectedHarnessId: "codex",
      selectedModelId: "codex-model",
      models: [{ id: "codex-model", name: "Codex model", isDefault: true }],
      harnessDiscoveryPhase: "ready",
    });
    hooks.page = { ...projection(), turns: [] };
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    const [left, right] = screen.getAllByRole("region", {
      name: "Agent chat",
    });
    if (!left || !right) throw new Error("Missing mounted Chats");

    fireEvent.click(
      within(right).getByRole("button", { name: "Harness and model" }),
    );
    fireEvent.click(await screen.findByRole("tab", { name: "Claude" }));
    await waitFor(() =>
      expect(
        within(right).getByRole("button", { name: "Harness and model" }),
      ).toHaveAttribute("data-selected-harness-id", "claude"),
    );
    expect(
      within(right).getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/Claude/);
    expect(
      within(left).getByRole("button", { name: "Harness and model" }),
    ).toHaveAttribute("data-selected-harness-id", "codex");
    expect(
      within(left).getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/Codex/);

    fireEvent.change(
      within(left).getByRole("combobox", { name: "Message agent" }),
      {
        target: { value: "left only" },
      },
    );
    fireEvent.click(within(left).getByRole("button", { name: "Send message" }));
    expect(hooks.actions.submit).toHaveBeenCalledWith(
      "left only",
      [],
      "codex-app-server",
      "codex-model",
    );
  });

  it("keeps an existing account-backed session selected while its models load", () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      tabs: [chatTab("chat-a", { title: "A" })],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          harnessId: null,
          modelId: null,
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
      ],
      selectedHarnessId: "codex",
      selectedModelId: null,
      models: [],
      harnessDiscoveryPhase: "checking",
    });
    hooks.page = {
      ...projection(),
      turns: [],
      sessions: [
        {
          id: "session-a",
          ordinal: 0,
          runtimeEpoch: "1",
          nextRuntimeEpoch: null,
          state: "active",
          residency: "hot",
          legacy: false,
          bindingId: "codex-app-server",
          modelId: "gpt-x",
          capabilities: { prompt: true, closeSession: true },
          revision: "1",
          projectionRevision: "1",
        },
      ],
    } as unknown as AcpChatPage;
    render(<ChatSurface chatId="chat-a" />);

    expect(screen.getByLabelText("Harness status: Live")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Message agent"), {
      target: { value: "continue the existing session" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(hooks.actions.submit).toHaveBeenCalledWith(
      "continue the existing session",
      [],
      "codex-app-server",
      "gpt-x",
    );
  });

  it("adopts the chosen harness model after sign-in completes", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      tabs: [chatTab("chat-a", { title: "A" })],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          harnessId: "claude",
          modelId: null,
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      harnesses: [
        makeHarness({
          id: "claude",
          name: "Claude",
          accountModelDiscovery: true,
          bindingId: "claude-agent-acp",
          accessModes: [
            {
              id: "ask",
              label: "Ask each time",
              description: "Review permission requests.",
              fallback: true,
            },
          ],
        }),
      ],
      selectedHarnessId: "claude",
      selectedModelId: null,
      models: [],
      harnessDiscoveryPhase: "signInRequired",
    });
    hooks.page = {
      ...projection(),
      currentSessionId: null,
      sessions: [],
      turns: [],
    } as AcpChatPage;
    render(<ChatSurface chatId="chat-a" />);

    act(() =>
      useWorkbenchStore.setState({
        selectedModelId: "claude-model",
        models: [{ id: "claude-model", name: "Claude model" }],
        harnessDiscoveryPhase: "ready",
      }),
    );

    await waitFor(() =>
      expect(useWorkbenchStore.getState().chatUiById["chat-a"]?.modelId).toBe(
        "claude-model",
      ),
    );
    fireEvent.change(screen.getByLabelText("Message agent"), {
      target: { value: "start after sign-in" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(hooks.actions.submit).toHaveBeenCalledWith(
      "start after sign-in",
      [],
      "claude-agent-acp",
      "claude-model",
    );
  });

  it("does not borrow a global model when the owning Chat has none", () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      tabs: [chatTab("chat-a", { title: "A" })],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          harnessId: "codex",
          modelId: null,
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accessModes: nativeReadOnly,
        }),
        makeHarness({
          id: "claude",
          name: "Claude",
          bindingId: "claude-agent-acp",
          accessModes: [
            {
              id: "ask",
              label: "Ask each time",
              description: "Review permission requests.",
              fallback: true,
            },
          ],
        }),
      ],
      selectedHarnessId: "claude",
      selectedModelId: "claude-model",
      models: [{ id: "claude-model", name: "Claude model" }],
      harnessDiscoveryPhase: "ready",
    });
    hooks.page = { ...projection(), turns: [] };
    render(<ChatSurface chatId="chat-a" />);

    fireEvent.change(screen.getByLabelText("Message agent"), {
      target: { value: "use the harness default" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(hooks.actions.submit).toHaveBeenCalledWith(
      "use the harness default",
      [],
      "codex-app-server",
      null,
    );
  });

  it("keeps an unrelated Chat ready while another harness needs sign-in", () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      tabs: [chatTab("chat-a", { title: "A" })],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          harnessId: "codex",
          modelId: "codex-model",
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accessModes: nativeReadOnly,
        }),
        makeHarness({
          id: "claude",
          name: "Claude",
          accountModelDiscovery: true,
          bindingId: "claude-agent-acp",
          accessModes: [
            {
              id: "ask",
              label: "Ask each time",
              description: "Review permission requests.",
              fallback: true,
            },
          ],
        }),
      ],
      selectedHarnessId: "claude",
      selectedModelId: null,
      models: [],
      harnessDiscoveryPhase: "signInRequired",
    });
    hooks.page = { ...projection(), turns: [] };
    render(<ChatSurface chatId="chat-a" />);

    expect(screen.getByLabelText("Harness status: Ready")).toBeInTheDocument();
    expect(screen.getByLabelText("Message agent")).toBeEnabled();
    expect(
      screen.queryByText(/sign in to the account required by claude/i),
    ).toBeNull();
  });

  it("keeps each mounted Chat composer bound to its chat id", () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      chatOwnershipEpoch: 0,
      tabs: [
        chatTab("chat-a", { title: "A" }),
        chatTab("chat-b", { title: "B", position: 1 }),
      ],
      activeTabId: "chat-a",
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
        "chat-b": {
          composerText: "",
          attachedContext: [],
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      composerText: "",
      harnesses: [
        makeHarness({
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          source: "development",
          transport: "legacySimulator",
        }),
      ],
      selectedHarnessId: "sage-simulator",
    });
    hooks.page = null;
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    const composers = screen.getAllByPlaceholderText(
      "Ask anything, @ to mention, / for commands",
    );
    fireEvent.change(composers[0], { target: { value: "Draft A" } });
    fireEvent.change(composers[1], { target: { value: "Draft B" } });
    expect(composers[0]).toHaveValue("Draft A");
    expect(composers[1]).toHaveValue("Draft B");
    expect(useWorkbenchStore.getState().chatUiById["chat-a"].composerText).toBe(
      "Draft A",
    );
    expect(useWorkbenchStore.getState().chatUiById["chat-b"].composerText).toBe(
      "Draft B",
    );
  });
});

describe("ChatSurface A11Y-2 singleton chrome", () => {
  function announcementCountInChat(chatId: string) {
    const composer = document.getElementById(`prompt-${chatId}`);
    return (
      composer
        ?.closest(".chat-surface")
        ?.querySelectorAll('[data-acp-announcement]:not([aria-live="off"])')
        .length ?? 0
    );
  }

  it("keeps one announcement pair when two ACP panes are mounted", () => {
    pinAgentChatOwner("chat-a");
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [
        chatTab("chat-a", { title: "A" }),
        chatTab("chat-b", { title: "B", position: 1 }),
      ],
      activeTabId: "chat-a",
    });
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    expect(
      document.querySelectorAll(
        '[data-acp-announcement]:not([aria-live="off"])',
      ),
    ).toHaveLength(2);
    expect(screen.getAllByText("Durable chat")).toHaveLength(2);
  });

  it("keeps the pinned Agent chat as a11y owner when a File tab is active", () => {
    pinAgentChatOwner("chat-a");
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [
        chatTab("chat-a", { title: "A" }),
        chatTab("chat-b", { title: "B", position: 1 }),
        makeTab({
          id: "file:main",
          title: "main.ts",
          position: 2,
          resource: { rootId: "root-a", relativePath: "src/main.ts" },
        }),
      ],
      activeTabId: "file:main",
    });
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    expect(
      document.querySelectorAll(
        '[data-acp-announcement]:not([aria-live="off"])',
      ),
    ).toHaveLength(2);
    expect(screen.getAllByText("Durable chat")).toHaveLength(2);
    expect(announcementCountInChat("chat-a")).toBe(2);
    expect(announcementCountInChat("chat-b")).toBe(0);
  });
});

describe("ChatSurface embedded chrome", () => {
  it("leaves the session title to the pane header instead of repeating it as a tab", () => {
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-a", { title: "Chat: Review" })],
      activeTabId: "chat-a",
    });
    render(<ChatSurface chatId="chat-a" />);

    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.queryByText("Sage workbench")).toBeNull();
    expect(screen.queryByText("Persistent agent session")).toBeNull();
  });

  it("does not restore embedded chrome when a stored title is invalid", () => {
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-bad", { title: "Chat: bad\ntitle" })],
      activeTabId: "chat-bad",
    });
    render(<ChatSurface chatId="chat-bad" />);

    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.queryByText("Sage workbench")).toBeNull();
  });
});

describe("ChatSurface composer focus hotkey", () => {
  it("focuses the enabled composer on Ctrl+L", () => {
    useWorkbenchStore.setState({
      tabs: [chatTab("chat-hotkey", { title: "Chat: Hotkey" })],
      activeTabId: "chat-hotkey",
      harnesses: [
        makeHarness({
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          source: "development",
          transport: "legacySimulator",
        }),
      ],
      selectedHarnessId: "sage-simulator",
    });
    render(<ChatSurface />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    expect(composer).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "Voice input unavailable" }),
    ).toBeDisabled();
    expect(
      screen.queryByRole("button", { name: "Composer options" }),
    ).toBeDisabled();
    expect(composer).toHaveAttribute(
      "placeholder",
      "Ask anything, @ to mention, / for commands",
    );
    composer.blur();
    expect(composer).not.toHaveFocus();
    fireEvent.keyDown(window, { key: "l", ctrlKey: true });
    expect(composer).toHaveFocus();
    fireEvent.change(composer, { target: { value: "Send this" } });
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  });

  it("does not steal Ctrl+L when the composer is disabled", () => {
    useWorkbenchStore.setState({
      composerText: "Pending draft",
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          installState: "notInstalled",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
      ],
      selectedHarnessId: "codex",
    });
    hooks.page = null;
    render(<ChatSurface />);
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    const focused = document.activeElement;
    fireEvent.keyDown(window, { key: "l", ctrlKey: true });
    expect(document.activeElement).toBe(focused);
  });
});

describe("ChatSurface attached context", () => {
  it("renders a removable diff comment chip for the bound Chat", async () => {
    const chatId = "chat-context";
    hooks.page = { ...projection(), chatId: chatId as never };
    useWorkbenchStore.setState({
      tabs: [chatTab({ id: chatId, title: "Context", pinned: true })],
      activeTabId: chatId,
      project: { id: "project-a", name: "A", roots: [] },
      chatOwnershipEpoch: 1,
      chatUiById: {
        [chatId]: {
          composerText: "Fix this",
          attachedContext: [
            {
              kind: "diffLineComment",
              diffRef: {
                projectId: "project-a",
                chatId,
                sessionId: "session-a",
                runtimeEpoch: "1",
                turnId: "turn-a",
                itemId: "item-a",
                diffOrdinal: 0,
                snapshotRevision: "1",
                rootId: "root-a",
                relativePath: "src/AgentView.tsx",
                contentDigest: "a".repeat(64),
              } as never,
              side: "new",
              startLine: "27",
              endLine: "31",
              note: "Keep the selection explicit",
            },
          ],
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
      composerText: "Fix this",
    });

    render(<ChatSurface chatId={chatId} />);
    const attachmentRow = document.querySelector(".composer__attachment-row");
    expect(attachmentRow).not.toBeNull();
    expect(
      await within(attachmentRow as HTMLElement).findByLabelText(
        "Attached context",
      ),
    ).toHaveTextContent("Comment · src/AgentView.tsx:27-31");
    fireEvent.click(
      screen.getByRole("button", {
        name: "Remove Comment · src/AgentView.tsx:27-31 context",
      }),
    );
    expect(
      useWorkbenchStore.getState().chatUiById[chatId].attachedContext,
    ).toEqual([]);
  });
});

describe("ChatSurface composer context", () => {
  it("keeps the composer hook order when offline voice readiness changes", async () => {
    const { useVoiceStatusStore } = await import("./voice/voiceStatusStore");
    setTurnState("completed");
    useWorkbenchStore.setState({ composerText: "" });
    useVoiceStatusStore.setState({
      loaded: true,
      supported: true,
      ready: true,
    });
    const view = render(<ChatSurface chatId="chat-a" />);
    expect(
      screen.getByRole("button", { name: "Start dictation" }),
    ).toBeVisible();
    act(() =>
      useVoiceStatusStore.setState({
        loaded: true,
        supported: false,
        ready: false,
      }),
    );
    expect(() => view.rerender(<ChatSurface chatId="chat-a" />)).not.toThrow();
    expect(
      screen.getByRole("button", { name: "Voice input unavailable" }),
    ).toBeDisabled();
  });

  it("keeps the microphone affordance visible when offline voice is unavailable", async () => {
    const { useVoiceStatusStore } = await import("./voice/voiceStatusStore");
    setTurnState("completed");
    useWorkbenchStore.setState({ composerText: "" });
    useVoiceStatusStore.setState({
      loaded: true,
      supported: false,
      ready: false,
    });
    render(<ChatSurface chatId="chat-a" />);
    expect(
      screen.getByRole("button", { name: "Voice input unavailable" }),
    ).toBeDisabled();
  });

  it("keeps the mic visually unready and opens the offline model setup popover before download", async () => {
    const { useVoiceStatusStore } = await import("./voice/voiceStatusStore");
    setTurnState("completed");
    useWorkbenchStore.setState({ composerText: "" });
    useVoiceStatusStore.setState({
      loaded: true,
      supported: true,
      ready: false,
      downloading: false,
    });
    render(<ChatSurface chatId="chat-a" />);
    const mic = screen.getByRole("button", {
      name: "Offline voice model required",
    });
    const mouseDown = createEvent.mouseDown(mic);
    fireEvent(mic, mouseDown);
    expect(mouseDown.defaultPrevented).toBe(true);
    expect(mic).toHaveAttribute("data-voice-ready", "false");
    expect(mic).not.toHaveAttribute("aria-disabled");
    expect(mic).toHaveAttribute(
      "data-tooltip",
      expect.stringMatching(/offline voice model required/i),
    );
    fireEvent.click(mic);
    expect(
      await screen.findByRole("dialog", {
        name: "Offline voice model required",
      }),
    ).toBeVisible();
  });
  it("omits an inert plus action when no context chips are attached", async () => {
    const chatId = "chat-empty-context";
    hooks.page = { ...projection(), chatId: chatId as never };
    useWorkbenchStore.setState({
      tabs: [chatTab({ id: chatId, title: "Context", pinned: true })],
      activeTabId: chatId,
      project: { id: "project-a", name: "A", roots: [] },
    });

    render(<ChatSurface chatId={chatId} />);

    expect(document.querySelector(".composer__attachment-row")).toBeNull();
    expect(screen.queryByLabelText("Composer actions")).toBeNull();
    // The running turn leaves "+" for attaching to a queued follow-up.
    fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
    expect(
      await screen.findByRole("menuitem", { name: "Attach" }),
    ).toBeInTheDocument();
  });

  it("shows Working for nonterminal ACP turns but hides it during project transition", async () => {
    render(<ChatSurface />);
    expect(screen.getByText("1 Working")).toBeVisible();
    expect(
      screen.getByRole("status", { name: "1 working turn" }),
    ).toBeVisible();

    await act(async () => {
      useWorkbenchStore.setState({ projectTransitioning: true });
    });
    expect(screen.queryByText("1 Working")).toBeNull();
    expect(screen.queryByRole("status", { name: "1 working turn" })).toBeNull();
  });
});
