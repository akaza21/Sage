import {
  act,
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
import { useAgentArtifactAdmissionStore } from "../../shared/state/agentArtifactAdmissionStore";
import { clearAgentChatOwner } from "../../shared/state/agentChatOwner";
import { useAcpProjectionStore } from "./acp/state/acpProjectionStore";
import { useSessionAccessModeStore } from "../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { acpDesktop } from "../../services/acpDesktop";
import { settleLazyModules } from "../../test/settleLazyModules";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { Workbench } from "../../shell/Workbench";
import { AgentChatRuntimeHarness } from "../../test/AgentChatRuntimeHarness";
import { AgentChatPanes } from "../../shell/agent/AgentChatPanes";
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
  seedChatWorkbench,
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

async function openComposerOptions() {
  const options = screen.queryByRole("button", { name: "Composer options" });
  if (options && !options.hasAttribute("disabled")) {
    fireEvent.click(options);
    await screen.findByRole("menu", { name: "Composer options menu" });
  }
}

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

describe("ChatSurface approval slot", () => {
  function withPermission(state: "received" | "declinePending") {
    const page = projection();
    hooks.page = {
      ...page,
      turns: [
        {
          ...page.turns[0],
          items: [
            ...page.turns[0].items,
            {
              ...itemBase("item-permission"),
              kind: "permissionRequest",
              lifecycle: "streaming",
              terminalAt: null,
              toolState: "waitingForApproval",
              payload: {
                requestId: "request-a",
                state,
                label: "Permission request",
                summary: "curl.exe https://example.com",
                offeredOptionKinds: [
                  "allow_once",
                  "allow_always",
                  "reject_once",
                ],
                category: "execute",
                reason: "May I retry the network check outside the sandbox?",
              },
            } as unknown as AcpItem,
          ],
        },
      ],
    };
  }

  it("shows the pending approval above a composer that keeps its draft and stays usable", async () => {
    matchConfiguredSession();
    seedChatWorkbench();
    const { rerender } = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "keep this draft" },
    });
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "keep this draft",
    );
    withPermission("received");
    rerender(<ChatSurface chatId="chat-a" />);
    await settleLazyModules();
    const prompt = await screen.findByRole("group", {
      name: "Permission request",
    });
    expect(within(prompt).getByRole("button", { name: "Skip" })).toBeVisible();
    expect(
      within(prompt).getByRole("radio", { name: "Allow once" }),
    ).not.toHaveFocus();
    expect(within(prompt).getByRole("status")).toHaveTextContent(
      "Approval needed: Allow this command?",
    );
    // The card sits in the cards above the composer, which stays mounted.
    expect(prompt.parentElement).toHaveClass("chat-dock-cards");
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "keep this draft",
    );
    expect(document.querySelector("form.composer")).not.toHaveAttribute(
      "hidden",
    );
    expect(
      document.querySelector(
        ".message-list [data-acp-item-id='item-permission']",
      ),
    ).toBeNull();

    withPermission("declinePending");
    rerender(<ChatSurface chatId="chat-a" />);
    expect(screen.queryByRole("radio", { name: "Allow once" })).toBeNull();
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    expect(composer).toHaveValue("keep this draft");
    expect(composer).toHaveFocus();
  });
});

describe("ChatSurface ACP resource integration", () => {
  it("keeps failed-history recovery available when no harness can run", async () => {
    useWorkbenchStore.setState({ composerText: "Pending draft" });
    useWorkbenchStore.setState({ harnesses: [], selectedHarnessId: null });
    acpProjectionStoreFor().getState().failRefresh("History read failed.");
    render(<ChatSurface />);
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "This chat failed to load.",
    );
    expect(
      screen.getByRole("button", { name: "Send message" }),
    ).toHaveAccessibleDescription(
      "Choose an available harness before sending.",
    );
    fireEvent.click(screen.getByRole("button", { name: /^Retry$/ }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
  });
  it("keeps a restored unavailable binding selected and blocks sending after discovery", async () => {
    useWorkbenchStore.setState({ composerText: "Pending draft" });
    const current = useWorkbenchStore.getState().harnesses;
    hooks.page = {
      ...projection(),
      turns: [],
      sessions: projection().sessions.map((session) => ({
        ...session,
        bindingId: "absent-binding" as never,
        runtimeEpoch: null,
        state: "created" as const,
        capabilities: { protocolVersion: "pending", prompt: false } as never,
      })),
    };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a", { title: "Older chat" })],
      activeTabId: "chat-a",
      harnesses: [
        ...current,
        makeHarness({
          id: "unavailable-binding:absent-binding",
          name: "Unavailable harness",
          description:
            "The harness bound to this Chat is not available in this build.",
          source: "custom",
          installState: "unavailable",
          bindingId: "absent-binding",
        }),
      ],
    });
    render(<ChatSurface chatId="chat-a" />);
    expect(
      screen.getByLabelText("Harness status: Unavailable"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Unavailable harness can't start yet.",
    );
    act(() =>
      useWorkbenchStore.setState((state) => ({
        chatUiById: {
          ...state.chatUiById,
          "chat-a": {
            ...state.chatUiById["chat-a"],
            composerText: "Pending draft",
          },
        },
      })),
    );
    expect(
      screen.getByRole("button", { name: "Send message" }),
    ).toHaveAccessibleDescription("Unavailable harness is unavailable.");
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeDisabled();
    expect(useWorkbenchStore.getState().chatUiById["chat-a"].harnessId).toBe(
      "unavailable-binding:absent-binding",
    );
    await act(async () => {
      useWorkbenchStore.setState({
        selectedHarnessId: "unavailable-binding:absent-binding",
        harnessDiscoveryPhase: "idle",
      });
      await useWorkbenchStore.getState().applyHarnessDiscovery(current);
    });
    expect(
      screen.getByLabelText("Harness status: Unavailable"),
    ).toBeInTheDocument();
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Unavailable harness can't start yet.",
    );
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeDisabled();
    expect(useWorkbenchStore.getState().selectedHarnessId).toBe("codex");
    expect(useWorkbenchStore.getState().chatUiById["chat-a"].harnessId).toBe(
      "unavailable-binding:absent-binding",
    );
    expect(screen.getByRole("button", { name: "Open Settings" })).toBeEnabled();
  });

  it.each([
    ["claude-code", "Claude Code"],
    ["codex", "Codex"],
    ["pi", "Pi"],
  ])(
    "shows where a new %s chat runs above its composer until the first turn",
    async (id, name) => {
      hooks.page = { ...projection(), turns: [], nextCursor: null };
      useWorkbenchStore.setState({
        project: { id: "project-a", name: "  Sage  ", roots: [] },
        harnesses: [{ ...useWorkbenchStore.getState().harnesses[0], id, name }],
        selectedHarnessId: id,
      });
      const { rerender, container } = render(<ChatSurface />);
      expect(
        screen.getByRole("region", { name: "New chat" }),
      ).toBeInTheDocument();
      const strip = await screen.findByRole("group", { name: "Chat location" });
      const dock = container.querySelector(".chat-dock");
      expect(strip.closest(".chat-dock")).toBe(dock);
      expect(container.querySelector("form.composer")).not.toContainElement(
        strip,
      );
      expect(strip).toHaveTextContent(/^This computerSage$/);
      expect(
        await within(strip).findByRole("button", { name: "Project: Sage" }),
      ).toHaveAttribute("title", "Project: Sage");
      expect(
        within(strip).getByRole("button", { name: "Project: Sage" }),
      ).toBeDisabled();
      expect(
        container.querySelector(".composer__controls .project-scope"),
      ).toBe(null);
      hooks.page = projection();
      rerender(<ChatSurface />);
      expect(screen.queryByRole("region", { name: "New chat" })).toBeNull();
      expect(screen.queryByRole("group", { name: "Chat location" })).toBeNull();
    },
  );

  it("offers files, refused outside the desktop app, and the project from Add in a new chat", async () => {
    hooks.page = { ...projection(), turns: [], nextCursor: null };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Sage", roots: [] },
      projects: [
        { id: "project-a", name: "Sage", rootCount: 0, lastOpenedAt: 1 },
      ],
    });
    render(<ChatSurface />);
    await openComposerOptions();
    const menu = screen.getByRole("menu", { name: "Composer options menu" });
    expect(
      within(menu).getByRole("menuitem", { name: "Work in a project" }),
    ).toHaveAccessibleDescription("Sage");
    // Images can be chosen before the first session, so the attach menu
    // stays reachable and refuses only its file picks.
    expect(
      within(menu).getByRole("menuitem", { name: "Attach" }),
    ).toHaveAttribute("aria-disabled", "false");
  });

  it("gives a side chat no project chip before or after its first turn", () => {
    hooks.page = {
      ...projection(),
      turns: [],
      nextCursor: null,
      chatId: "side-1" as never,
    };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Sage", roots: [] },
    });
    const { rerender } = render(<ChatSurface chatId="side-1" />);
    expect(screen.queryByRole("group", { name: "Chat location" })).toBeNull();
    expect(document.querySelector("form.composer .project-scope")).toBeNull();
    hooks.page = { ...projection(), chatId: "side-1" as never };
    rerender(<ChatSurface chatId="side-1" />);
    expect(document.querySelector("form.composer .project-scope")).toBeNull();
  });

  it("shows no location strip while an empty retained page is not the new-chat home", () => {
    hooks.page = { ...projection(), turns: [], nextCursor: "earlier" as never };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Sage", roots: [] },
    });
    render(<ChatSurface />);
    expect(screen.queryByRole("region", { name: "New chat" })).toBeNull();
    expect(screen.queryByRole("group", { name: "Chat location" })).toBeNull();
  });
  it.each(["primary", "focused"] as const)(
    "explains the existing %s turn guard when the empty home's project action is refused",
    (owner) => {
      const live = projection();
      hooks.page = {
        ...live,
        chatId: "chat-b" as never,
        currentSessionId: null,
        sessions: [],
        turns: [],
      };
      const switchProject = vi.fn();
      useWorkbenchStore.setState({
        project: { id: "project-a", name: "A", roots: [] },
        projects: [
          { id: "project-a", name: "A", rootCount: 0, lastOpenedAt: 1 },
          { id: "project-b", name: "B", rootCount: 0, lastOpenedAt: 1 },
        ],
        activeTabId: "chat-a",
        tabs: ["chat-a", "chat-b"].map((id, position) =>
          chatTab({ id, title: id, position }),
        ),
        switchProject,
      });
      const active =
        owner === "primary"
          ? useAcpProjectionStore
          : acpProjectionStoreFor("chat-a");
      active.setState({ page: live });
      acpProjectionStoreFor("chat-b").setState({ page: hooks.page });
      try {
        render(<ChatSurface chatId="chat-b" />);
        fireEvent.click(
          within(screen.getByRole("region", { name: "New chat" })).getByRole(
            "button",
            { name: "Project: A" },
          ),
        );
        const picker = screen.getByRole("combobox", { name: "Project: A" });
        fireEvent.keyDown(picker, { key: "End" });
        fireEvent.keyDown(picker, { key: "Enter" });
        expect(screen.getByRole("alert")).toHaveTextContent(
          "Finish the active turn before switching projects.",
        );
        expect(switchProject).not.toHaveBeenCalled();
      } finally {
        active.getState().clear();
      }
    },
  );

  it.each([
    "unsupported",
    "unavailable",
    "noGoal",
    "loading",
    "offline",
  ] as const)("omits the %s Goal row from the composer", (kind) => {
    hooks.page = { ...projection(), goal: { kind } };
    matchConfiguredSession();
    render(<ChatSurface />);
    expect(screen.queryByText("Goal", { exact: true })).toBeNull();
    expect(screen.queryByLabelText("Goal details")).toBeNull();
  });

  it.each([true, false])(
    "offers Compact context only to an idle session that negotiated it (%s)",
    async (negotiated) => {
      matchConfiguredSession();
      setTurnState("completed");
      const [session] = hooks.page!.sessions;
      hooks.page = {
        ...hooks.page!,
        sessions: [
          {
            ...session,
            capabilities: {
              ...session.capabilities,
              nativeSessionCompact: negotiated,
            },
          },
        ],
      };
      render(<ChatSurface />);
      await openComposerOptions();
      const compact = screen.queryByRole("menuitem", {
        name: "Compact context",
      });
      if (!negotiated) {
        expect(compact).toBeNull();
        return;
      }
      fireEvent.click(compact!);
      expect(hooks.actions.runSessionAction).toHaveBeenCalledWith({
        kind: "compact",
      });
    },
  );

  it.each([true, false])(
    "retries a session-action Turn only while the session negotiates it (%s)",
    async (negotiated) => {
      matchConfiguredSession();
      setTurnState("completed");
      const [session] = hooks.page!.sessions;
      const action = {
        kind: "review",
        target: { kind: "uncommittedChanges" },
      } as const;
      const [turn] = hooks.page!.turns;
      hooks.page = {
        ...hooks.page!,
        sessions: [
          {
            ...session,
            capabilities: { ...session.capabilities, nativeReview: negotiated },
          },
        ],
        turns: [
          {
            ...turn,
            sessionAction: action,
            items: [
              {
                ...itemBase("action-prompt"),
                kind: "text",
                payload: { role: "user", text: "/review" },
              } as AcpItem,
              {
                ...itemBase("action-findings"),
                ordinal: 1,
                kind: "text",
                payload: { role: "assistant", text: "No issues found." },
              } as AcpItem,
            ],
          },
        ],
      };
      render(<ChatSurface />);
      expect(await screen.findByText("No issues found.")).toBeInTheDocument();
      const retry = screen.queryByRole("button", { name: "Retry" });
      if (!negotiated) {
        expect(retry).toBeNull();
        return;
      }
      fireEvent.click(retry!);
      expect(hooks.actions.runSessionAction).toHaveBeenCalledWith(action);
      expect(hooks.actions.submit).not.toHaveBeenCalled();
    },
  );

  it("offers no Retry for a Turn whose session action it cannot run", async () => {
    matchConfiguredSession();
    setTurnState("completed");
    const [turn] = hooks.page!.turns;
    hooks.page = {
      ...hooks.page!,
      turns: [
        {
          ...turn,
          unrecognizedAction: true,
          items: [
            {
              ...itemBase("action-prompt"),
              kind: "text",
              payload: { role: "user", text: "/review main" },
            } as AcpItem,
            {
              ...itemBase("action-findings"),
              ordinal: 1,
              kind: "text",
              payload: { role: "assistant", text: "No issues found." },
            } as AcpItem,
          ],
        },
      ],
    };
    render(<ChatSurface />);
    expect(await screen.findByText("No issues found.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("opens an earlier-session assistant file link in its owning Chat", async () => {
    const resource = { rootId: "root-a", relativePath: "README.md" };
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue({
      resource,
      lineNumber: null,
    });
    const openFile = vi.fn().mockResolvedValue(undefined);
    hooks.page = {
      ...projection(),
      currentSessionId: "session-new" as never,
      sessions: [
        { id: "session-a", ordinal: 0 },
        { id: "session-new", ordinal: 1 },
      ] as never,
      turns: [
        {
          ...projection().turns[0],
          state: "completed",
          items: [
            {
              ...itemBase("earlier-link"),
              kind: "text",
              payload: {
                role: "assistant",
                text: "See [README.md](README.md)",
              },
            } as AcpItem,
          ],
        },
      ],
    };
    useWorkbenchStore.setState({
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "A",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      projectGeneration: 0,
      projectTransitioning: false,
      tabs: [
        chatTab("chat-a"),
        makeTab({
          id: "file:readme",
          title: "README.md",
          position: 1,
          resource,
        }),
      ],
      activeTabId: "chat-a",
      openFile,
    });
    acpProjectionStoreFor("chat-a").setState({
      scope: {
        projectId: "project-a",
        projectGeneration: "0",
        chatId: "chat-a",
      } as never,
      page: hooks.page,
    });

    render(<ChatSurface chatId="chat-a" />);
    await settleLazyModules();
    fireEvent.click(screen.getByRole("button", { name: "Open README.md" }));

    await waitFor(() => expect(openFile).toHaveBeenCalledWith(resource));
    expect(useAgentArtifactAdmissionStore.getState().admissions).toContainEqual(
      {
        owner: {
          projectId: "project-a",
          chatId: "chat-a",
          sessionId: "session-new",
        },
        tabId: "file:readme",
      },
    );
  });

  it("keeps assistant file links inert when the Chat has no Project root", async () => {
    const resolve = vi.spyOn(acpDesktop, "resolveChatFileReference");
    hooks.page = {
      ...projection(),
      turns: [
        {
          ...projection().turns[0],
          items: [
            {
              ...itemBase("rootless-link"),
              kind: "text",
              payload: {
                role: "assistant",
                text: "See [README.md](README.md)",
              },
            } as AcpItem,
          ],
        },
      ],
    };
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    expect(await screen.findByText("See README.md")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open README.md" })).toBeNull();
    expect(resolve).not.toHaveBeenCalled();
  });

  it("queues a message during a turn and sends it when the turn finishes", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Follow up" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toHaveValue(""),
    );
    expect(await screen.findByText("Follow up")).toBeInTheDocument();
    expect(hooks.actions.submit).not.toHaveBeenCalled();

    setTurnState("completed");
    view.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() =>
      expect(hooks.actions.submit).toHaveBeenCalledWith(
        "Follow up",
        [],
        "codex-app-server",
        null,
      ),
    );
    expect(hooks.actions.submit.mock.calls[0]).toHaveLength(4);
    await waitFor(() => expect(screen.queryByText("Follow up")).toBeNull());
  });

  it("retries the latest message with the files it carried, not a staged paste", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    const base = projection();
    hooks.page = {
      ...base,
      turns: [
        {
          ...base.turns[0],
          state: "failed",
          terminalAt: 2,
          items: [
            {
              ...itemBase("user-prompt"),
              kind: "text",
              payload: { role: "user", text: "Summarise the pasted log" },
            } as AcpItem,
          ],
        },
      ],
    } as AcpChatPage;
    matchConfiguredSession();
    render(<ChatSurface chatId="chat-a" />);
    await settleLazyModules();
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(hooks.actions.submit).toHaveBeenCalledWith(
      "Summarise the pasted log",
      [],
      "codex-app-server",
      null,
      { retryOf: base.turns[0].id },
    );
  });

  it("starts a queued prompt after the active turn finishes with Chat hidden by a maximized artifact", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    vi.spyOn(acpDesktop, "getChatPage").mockImplementation(
      async () => hooks.page!,
    );
    const view = render(
      <AgentChatRuntimeHarness>
        <AgentChatPanes />
      </AgentChatRuntimeHarness>,
    );
    fireEvent.change(
      await screen.findByRole("combobox", { name: "Message agent" }),
      {
        target: { value: "Continue behind the artifact" },
      },
    );
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(
        useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts?.[0]
          ?.status,
      ).toBe("queued"),
    );
    view.rerender(
      <AgentChatRuntimeHarness>
        <AgentChatPanes visible={false} />
      </AgentChatRuntimeHarness>,
    );
    expect(
      screen.queryByRole("combobox", { name: "Message agent" }),
    ).toBeNull();
    setTurnState("completed");
    act(() => {
      const store = acpProjectionStoreFor("chat-a");
      store
        .getState()
        .applyAuthoritativePage(store.getState().scope!, hooks.page!);
    });
    view.rerender(
      <AgentChatRuntimeHarness>
        <AgentChatPanes visible={false} />
      </AgentChatRuntimeHarness>,
    );
    await waitFor(() =>
      expect(
        useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts,
      ).toEqual([]),
    );
    expect(
      screen.queryByRole("combobox", { name: "Message agent" }),
    ).toBeNull();
    view.rerender(
      <AgentChatRuntimeHarness>
        <AgentChatPanes />
      </AgentChatRuntimeHarness>,
    );
    await screen.findByRole("combobox", { name: "Message agent" });
    expect(screen.queryByText("Continue behind the artifact")).toBeNull();
  });

  it.each(["Settings", "Editor", "hidden document"])(
    "drains a queued follow-up while %s sleeps the real Chat surface",
    async (hiddenBy) => {
      localStorage.clear();
      vi.stubGlobal(
        "matchMedia",
        vi.fn(() => ({
          matches: false,
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        })),
      );
      hooks.actions.submit.mockResolvedValue("applied");
      matchConfiguredSession();
      seedChatWorkbench();
      vi.spyOn(acpDesktop, "getChatPage").mockImplementation(
        async () => hooks.page!,
      );
      const view = render(<Workbench />);
      fireEvent.click(screen.getByRole("radio", { name: "Agent" }));
      await settleLazyModules();
      fireEvent.change(
        await screen.findByRole("combobox", { name: "Message agent" }),
        {
          target: { value: "Continue while settings is open" },
        },
      );
      fireEvent.keyDown(
        screen.getByRole("combobox", { name: "Message agent" }),
        { key: "Enter" },
      );
      await waitFor(() =>
        expect(
          useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts?.[0]
            ?.status,
        ).toBe("queued"),
      );
      if (hiddenBy === "Settings") {
        fireEvent.click(screen.getByLabelText("Open settings"));
        await settleLazyModules();
        screen.getByRole("dialog", { name: "Settings" });
      } else if (hiddenBy === "Editor") {
        fireEvent.click(screen.getByRole("radio", { name: "Editor" }));
        await settleLazyModules();
      } else {
        vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
        fireEvent(document, new Event("visibilitychange"));
      }
      expect(
        screen.queryByRole("combobox", { name: "Message agent" }),
      ).toBeNull();
      setTurnState("completed");
      view.rerender(<Workbench />);
      await waitFor(() =>
        expect(hooks.actions.submit).toHaveBeenCalledWith(
          "Continue while settings is open",
          [],
          "codex-app-server",
          null,
        ),
      );
      await waitFor(() =>
        expect(
          useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts,
        ).toEqual([]),
      );
      if (hiddenBy === "Settings") {
        expect(screen.getByRole("dialog", { name: "Settings" })).toBeVisible();
        fireEvent.click(screen.getByLabelText("Close settings"));
      } else if (hiddenBy === "Editor") {
        expect(screen.getByRole("radio", { name: "Editor" })).toBeChecked();
        fireEvent.click(screen.getByRole("radio", { name: "Agent" }));
      } else {
        vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
        fireEvent(document, new Event("visibilitychange"));
      }
      await screen.findByRole("combobox", { name: "Message agent" });
      expect(hooks.actions.submit).toHaveBeenCalledOnce();
    },
  );

  it("keeps Send beside Stop while a cancellable Turn can queue by Enter", async () => {
    hooks.actions.cancellableTurnId = "turn-a";
    matchConfiguredSession();
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    expect(composer).toHaveAccessibleDescription(
      /Enter queues a message while this turn runs\. Shift\+Enter adds a new line\./,
    );
    expect(composer).toHaveAttribute(
      "placeholder",
      "Ask anything, @ to mention, / for commands",
    );
    fireEvent.change(composer, { target: { value: "Follow up" } });
    const stop = screen.getByRole("button", { name: "Cancel turn" });
    expect(stop.closest("form")?.querySelectorAll(".send-button")).toHaveLength(
      2,
    );
    expect(
      screen.getByRole("button", { name: "Send message" }),
    ).toHaveAttribute("data-tooltip", "Queue message");

    fireEvent.keyDown(composer, { key: "Enter" });
    await waitFor(() => expect(screen.getByText("Follow up")).toBeVisible());
    expect(stop.closest("form")?.querySelectorAll(".send-button")).toHaveLength(
      2,
    );
    expect(stop).toBeEnabled();
    fireEvent.click(stop);
    expect(hooks.actions.cancel).toHaveBeenCalledWith("turn-a");
    expect(hooks.actions.submit).not.toHaveBeenCalled();
  });

  it("keeps a queued draft until native persistence acknowledges it", async () => {
    let acknowledge!: () => void;
    const persistence = new Promise<void>((resolve) => {
      acknowledge = resolve;
    });
    const save = vi
      .spyOn(getWorkbenchPorts().project, "replaceChatQueuedPrompts")
      .mockReturnValue(persistence);
    matchConfiguredSession();
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    fireEvent.change(composer, { target: { value: "Follow up" } });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });

    expect(save).toHaveBeenCalledWith("project-a", "chat-a", [
      expect.objectContaining({ text: "Follow up", status: "queued" }),
    ]);
    expect(composer).toHaveValue("Follow up");
    expect(composer).toBeEnabled();
    expect(composer).toHaveFocus();
    expect(await screen.findByText("Saving…")).toBeVisible();
    expect(hooks.actions.submit).not.toHaveBeenCalled();

    acknowledge();
    await waitFor(() => expect(composer).toHaveValue(""));
    expect(screen.getByText("Queued messages")).toBeVisible();
  });

  it("cannot send a draft again when its queue save outlives the active Turn", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    let acknowledge!: () => void;
    vi.spyOn(
      getWorkbenchPorts().project,
      "replaceChatQueuedPrompts",
    ).mockReturnValueOnce(
      new Promise<void>((resolve) => {
        acknowledge = resolve;
      }),
    );
    matchConfiguredSession();
    seedChatWorkbench();

    const view = render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    fireEvent.change(composer, { target: { value: "Once only" } });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    setTurnState("completed");
    view.rerender(<ChatSurface chatId="chat-a" />);

    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(hooks.actions.submit).not.toHaveBeenCalled();
    expect(composer).toBeEnabled();
    expect(composer).toHaveFocus();
    acknowledge();
    await waitFor(() => expect(composer).toHaveValue(""));
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(1));
  });
});
