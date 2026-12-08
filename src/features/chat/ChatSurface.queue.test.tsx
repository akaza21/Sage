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

import { clearAcpProjectionRegistry } from "./acp/state/acpProjectionRegistry";
import {
  AgentSessionChromeContext,
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useAcpProjectionStore } from "./acp/state/acpProjectionStore";
import { useSessionAccessModeStore } from "../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { settleLazyModules } from "../../test/settleLazyModules";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { useSideChatState } from "../../shared/state/sideChatState";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import type * as AcpModule from "./acp";
import type * as ChatSignInRecovery from "./harness-controls/chatSignInRecovery";

beforeAll(async () => {
  await preloadSearchablePicker();
  await Promise.all([
    import("./composer/ComposerPaste"),
    import("./composer/ComposerQueuedPrompts"),
    import("./ChatQueueRuntime"),
    import("./ChatQueueExecution"),
  ]);
  useSessionAccessModeStore.setState({ modes: {}, ready: true, error: null });
  hooks.page = projection();
  matchConfiguredSession();
  seedChatWorkbench({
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
  const { unmount } = render(<ChatSurface chatId="chat-a" />);
  fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
    target: { value: "warmup" },
  });
  await settleLazyModules();
  unmount();
  useWorkbenchStore.setState(initialState, true);
});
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
import "./composer/ComposerQueuedPrompts";
import "./ChatQueueRuntime";
import "./ChatQueueExecution";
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

function openComposerModel() {
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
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

describe("ChatSurface ACP resource integration", () => {
  it("keeps the draft and reports an error when queue persistence fails", async () => {
    vi.spyOn(
      getWorkbenchPorts().project,
      "replaceChatQueuedPrompts",
    ).mockRejectedValueOnce(new Error("disk full"));
    matchConfiguredSession();
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    fireEvent.change(composer, { target: { value: "Keep this" } });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });

    await waitFor(() =>
      expect(screen.getByText("Could not save queued message.")).toBeVisible(),
    );
    expect(composer).toHaveValue("Keep this");
    expect(
      screen.queryByRole("img", { name: /Queued attachment preview/ }),
    ).toBeNull();
    expect(screen.queryByText("Saving…")).toBeNull();
  });

  it("keeps a queued row visible until native deletion is durable", async () => {
    let acknowledgeDelete!: () => void;
    const deletion = new Promise<void>((resolve) => {
      acknowledgeDelete = resolve;
    });
    const save = vi
      .spyOn(getWorkbenchPorts().project, "replaceChatQueuedPrompts")
      .mockResolvedValueOnce()
      .mockReturnValueOnce(deletion);
    matchConfiguredSession();
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    fireEvent.change(composer, { target: { value: "Remove me" } });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() => expect(composer).toHaveValue(""));

    fireEvent.click(
      screen.getByRole("button", { name: "Delete queued message: Remove me" }),
    );
    expect(save).toHaveBeenLastCalledWith("project-a", "chat-a", []);
    expect(screen.getByText("Remove me")).toBeVisible();
    acknowledgeDelete();
    await waitFor(() => expect(screen.queryByText("Remove me")).toBeNull());
  });

  it("keeps a queued row for retry when native deletion fails", async () => {
    vi.spyOn(getWorkbenchPorts().project, "replaceChatQueuedPrompts")
      .mockResolvedValueOnce()
      .mockRejectedValueOnce(new Error("disk full"));
    matchConfiguredSession();
    seedChatWorkbench();

    render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Keep this row" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(screen.getByText("Queued messages")).toBeVisible(),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Delete queued message: Keep this row",
      }),
    );

    await waitFor(() =>
      expect(
        screen.getByText("Could not remove queued message."),
      ).toBeVisible(),
    );
    expect(screen.getByText("Keep this row")).toBeVisible();
    expect(screen.getByText("Needs retry")).toBeVisible();
  });

  it("does not apply a stale delete failure to a replacement Chat owner", async () => {
    let rejectDelete!: (error: Error) => void;
    vi.spyOn(getWorkbenchPorts().project, "replaceChatQueuedPrompts")
      .mockResolvedValueOnce()
      .mockReturnValueOnce(
        new Promise<void>((_resolve, reject) => {
          rejectDelete = reject;
        }),
      );
    matchConfiguredSession();
    seedChatWorkbench();

    const view = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Old queue row" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(screen.getByText("Queued messages")).toBeVisible(),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Delete queued message: Old queue row",
      }),
    );
    const oldState = useWorkbenchStore.getState();
    const replacementQueue = [
      {
        ...oldState.chatUiById["chat-a"].queuedPrompts![0],
        status: "queued" as const,
        text: "New owner row",
      },
    ];
    view.unmount();
    useWorkbenchStore.setState({
      chatOwnershipEpoch: oldState.chatOwnershipEpoch + 1,
      chatUiById: {
        ...oldState.chatUiById,
        "chat-a": {
          ...oldState.chatUiById["chat-a"],
          queuedPrompts: replacementQueue,
          error: null,
        },
      },
    });
    await act(async () => rejectDelete(new Error("old write failed")));
    expect(
      useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts,
    ).toEqual(replacementQueue);
    expect(useWorkbenchStore.getState().chatUiById["chat-a"].error).toBeNull();
  });

  it("offers Steer only for an active capable session and retains a rejected row", async () => {
    let rejectSteer!: (value: "rejected") => void;
    const delayedRejection = new Promise<"rejected">((resolve) => {
      rejectSteer = resolve;
    });
    hooks.actions.steer
      .mockReturnValueOnce(delayedRejection)
      .mockResolvedValueOnce("applied");
    matchConfiguredSession();
    hooks.page = {
      ...hooks.page!,
      sessions: hooks.page!.sessions.map((session) => ({
        ...session,
        capabilities: { ...session.capabilities, activeTurnSteer: true },
      })),
    };
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Change direction" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toHaveValue(""),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Send now: Change direction",
      }),
    );
    expect(screen.getByText("Change direction")).toBeVisible();
    expect(screen.queryByText("Needs retry")).toBeNull();
    rejectSteer("rejected");
    await waitFor(() => expect(screen.getByText("Needs retry")).toBeVisible());
    expect(screen.getByText("Change direction")).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", {
        name: "Send now: Change direction",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByText("Change direction")).toBeNull(),
    );
    expect(hooks.actions.steer).toHaveBeenCalledTimes(2);
    view.unmount();
  });

  it("keeps a Steer timeout row queued with an explicit retry cue", async () => {
    hooks.actions.steer.mockResolvedValueOnce("outcomeUnknown");
    const persist = vi
      .spyOn(getWorkbenchPorts().project, "replaceChatQueuedPrompts")
      .mockResolvedValue(undefined);
    matchConfiguredSession();
    hooks.page = {
      ...hooks.page!,
      sessions: hooks.page!.sessions.map((session) => ({
        ...session,
        capabilities: { ...session.capabilities, activeTurnSteer: true },
      })),
    };
    seedChatWorkbench();
    render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Check the result" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toHaveValue(""),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Send now: Check the result",
      }),
    );
    await waitFor(() =>
      expect(screen.getByText("May have been delivered")).toBeVisible(),
    );
    expect(screen.getByText("Check the result")).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "Send now: Check the result",
      }),
    ).toHaveAttribute("data-tooltip", "Retry with the same message ID");
    const queuedId =
      useWorkbenchStore.getState().chatUiById["chat-a"].queuedPrompts![0].id;
    expect(hooks.actions.steer).toHaveBeenCalledWith(
      "Check the result",
      [],
      queuedId,
    );
    expect(persist).toHaveBeenCalledWith("project-a", "chat-a", [
      expect.objectContaining({ id: queuedId, status: "outcomeUnknown" }),
    ]);
  });

  it("drains queued messages in order across successive turns", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    for (const message of ["First", "Second"]) {
      fireEvent.change(composer, { target: { value: message } });
      fireEvent.keyDown(
        screen.getByRole("combobox", { name: "Message agent" }),
        { key: "Enter" },
      );
      await waitFor(() => expect(composer).toHaveValue(""));
    }
    expect(screen.getByText("First")).toBeInTheDocument();
    expect(screen.getByText("Second")).toBeInTheDocument();

    setTurnState("completed");
    view.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(1));
    expect(hooks.actions.submit.mock.calls[0]?.[0]).toBe("First");
    view.unmount();
    const completedPage = hooks.page;
    hooks.page = null;
    const returned = render(<ChatSurface chatId="chat-a" />);
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    hooks.page = completedPage;
    returned.rerender(<ChatSurface chatId="chat-a" />);
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    hooks.page = {
      ...hooks.page!,
      turns: [
        ...hooks.page!.turns,
        {
          ...hooks.page!.turns[0],
          id: "turn-b" as never,
          ordinal: 1,
          state: "running",
        },
      ],
    };
    returned.rerender(<ChatSurface chatId="chat-a" />);
    hooks.page = {
      ...hooks.page!,
      turns: hooks.page!.turns.map((turn) =>
        turn.id === "turn-b" ? { ...turn, state: "completed" } : turn,
      ),
    };
    returned.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(2));
    expect(hooks.actions.submit.mock.calls[1]?.[0]).toBe("Second");
  });

  it("does not treat a returning old Turn as the new queued Turn", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    const historicalTurns = Array.from({ length: 18 }, (_, ordinal) => ({
      ...projection().turns[0],
      id: `turn-${ordinal}` as never,
      ordinal,
      state: ordinal === 17 ? ("running" as const) : ("completed" as const),
    }));
    hooks.page = { ...hooks.page!, turns: historicalTurns };
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    for (const message of ["First", "Second"]) {
      fireEvent.change(composer, { target: { value: message } });
      fireEvent.keyDown(
        screen.getByRole("combobox", { name: "Message agent" }),
        { key: "Enter" },
      );
      await waitFor(() => expect(composer).toHaveValue(""));
    }
    hooks.page = { ...hooks.page!, turns: [] };
    view.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(1));
    expect(hooks.actions.submit.mock.calls[0]?.[0]).toBe("First");
    view.unmount();
    const returned = render(<ChatSurface chatId="chat-a" />);
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    hooks.page = {
      ...hooks.page!,
      turns: [{ ...historicalTurns[0], state: "completed" }],
    };
    returned.rerender(<ChatSurface chatId="chat-a" />);
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    hooks.page = {
      ...hooks.page!,
      turns: [
        ...hooks.page!.turns,
        {
          ...projection().turns[0],
          id: "new-turn" as never,
          ordinal: 18,
          state: "completed",
        },
      ],
    };
    returned.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(2));
    expect(hooks.actions.submit.mock.calls[1]?.[0]).toBe("Second");
  });

  it("blocks the next queued prompt if an accepted send never starts a Turn", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000);
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    for (const message of ["First", "Second"]) {
      fireEvent.change(composer, { target: { value: message } });
      fireEvent.keyDown(
        screen.getByRole("combobox", { name: "Message agent" }),
        { key: "Enter" },
      );
      await waitFor(() => expect(composer).toHaveValue(""));
    }
    setTurnState("completed");
    view.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(1));
    now.mockReturnValue(31_001);
    view.unmount();
    render(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(screen.getByText("Needs retry")).toBeVisible());
    expect(screen.getByText("Second")).toBeVisible();
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    now.mockRestore();
  });

  it("caps the per-Chat queue at eight and lets the user delete a message", async () => {
    matchConfiguredSession();
    seedChatWorkbench();
    render(<ChatSurface chatId="chat-a" />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    for (let index = 1; index <= 8; index += 1) {
      fireEvent.change(composer, { target: { value: `Message ${index}` } });
      fireEvent.keyDown(
        screen.getByRole("combobox", { name: "Message agent" }),
        { key: "Enter" },
      );
      await waitFor(() => expect(composer).toHaveValue(""));
    }
    expect(
      screen
        .getByLabelText("Queued messages")
        .querySelectorAll(".composer__queued-row"),
    ).toHaveLength(8);
    expect(composer).toBeEnabled();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    fireEvent.change(composer, { target: { value: "Message beyond the cap" } });
    fireEvent.keyDown(composer, { key: "Enter" });
    expect(
      screen
        .getByLabelText("Queued messages")
        .querySelectorAll(".composer__queued-row"),
    ).toHaveLength(8);
    expect(composer).toHaveValue("Message beyond the cap");
    expect(screen.getByText("Queue is full (8 messages).")).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", { name: "Delete queued message: Message 1" }),
    );
    await waitFor(() => expect(screen.queryByText("Message 1")).toBeNull());
    expect(composer).toBeEnabled();
    expect(hooks.actions.submit).not.toHaveBeenCalled();
  });

  it("shows bounded attachment previews for captured queued context", () => {
    const browserPage = {
      kind: "browserPage" as const,
      tabId: "browser-1",
      url: "https://example.com/report",
      title: "Report",
      text: "Summary",
    };
    const diffComment = {
      kind: "diffLineComment" as const,
      diffRef: {
        projectId: "project-a",
        chatId: "chat-a",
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
      side: "new" as const,
      startLine: "27",
      endLine: "27",
      note: "Keep it explicit",
    };
    seedChatWorkbench({
      chatUiById: {
        "chat-a": {
          composerText: "",
          attachedContext: [],
          queuedPrompts: [
            {
              id: "file",
              text: "Review this",
              attachedContext: [diffComment, browserPage],
              bindingId: "codex-app-server",
              modelId: null,
              status: "blocked",
            },
            {
              id: "page",
              text: "Summarize page",
              attachedContext: [browserPage],
              bindingId: "codex-app-server",
              modelId: null,
              status: "blocked",
            },
          ],
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
    });

    render(<ChatSurface chatId="chat-a" />);

    expect(
      screen.getByRole("img", {
        name: "Queued attachment preview: AgentView.tsx (2 attachments)",
      }),
    ).toHaveTextContent("AgentView.tsx");
    expect(
      screen.getByRole("img", {
        name: "Queued attachment preview: example.com (1 attachment)",
      }),
    ).toHaveTextContent("example.com");
  });

  it("keeps a rejected queued message available for retry", async () => {
    hooks.actions.submit
      .mockResolvedValueOnce("rejected")
      .mockResolvedValueOnce("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Try again" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    setTurnState("completed");
    view.rerender(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(screen.getByText("Needs retry")).toBeVisible());
    expect(screen.getByText("Try again")).toBeVisible();
    expect(hooks.actions.submit).toHaveBeenCalledTimes(1);
    fireEvent.click(
      screen.getByRole("button", { name: "Retry queued message: Try again" }),
    );
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.queryByText("Try again")).toBeNull());
  });

  it("retains a queued message while its Chat surface is unmounted", async () => {
    hooks.actions.submit.mockResolvedValue("applied");
    matchConfiguredSession();
    seedChatWorkbench();
    const view = render(<ChatSurface chatId="chat-a" />);
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "After return" },
    });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Message agent" }), {
      key: "Enter",
    });
    view.unmount();
    expect(
      useWorkbenchStore.getState().chatUiById["chat-a"]?.queuedPrompts,
    ).toHaveLength(1);
    setTurnState("completed");
    render(<ChatSurface chatId="chat-a" />);
    await waitFor(() => expect(hooks.actions.submit).toHaveBeenCalledTimes(1));
    expect(hooks.actions.submit.mock.calls[0]?.[0]).toBe("After return");
  });

  it("publishes session controls to the Agent header without a second row", () => {
    const publish = vi.fn();
    pinAgentChatOwner("chat-a");
    render(
      <AgentSessionChromeContext.Provider value={publish}>
        <ChatSurface chatId="chat-a" />
      </AgentSessionChromeContext.Provider>,
    );
    expect(screen.queryByRole("button", { name: "Hand off chat" })).toBeNull();
    expect(screen.queryByLabelText(/^Harness status:/)).toBeNull();
    expect(document.querySelector(".surface-header")).toBeNull();
    expect(publish).toHaveBeenCalledWith(
      "chat-a",
      expect.objectContaining({ chatId: "chat-a" }),
    );
  });

  it("keeps publishing a parent's session chrome while its side chat is focused", () => {
    const publish = vi.fn();
    useSideChatState.setState({
      sides: [{ id: "side-a", projectId: "project-a", parentChatId: "chat-a" }],
    });
    pinAgentChatOwner("side-a");
    try {
      const view = render(
        <AgentSessionChromeContext.Provider value={publish}>
          <ChatSurface chatId="chat-a" />
        </AgentSessionChromeContext.Provider>,
      );
      expect(publish).toHaveBeenCalledWith(
        "chat-a",
        expect.objectContaining({ chatId: "chat-a" }),
      );
      view.unmount();
      expect(publish).toHaveBeenLastCalledWith("chat-a", null);
      publish.mockClear();
      render(
        <AgentSessionChromeContext.Provider value={publish}>
          <ChatSurface chatId="chat-b" />
        </AgentSessionChromeContext.Provider>,
      );
      expect(publish).not.toHaveBeenCalled();
    } finally {
      useSideChatState.setState({ sides: [] });
    }
  });

  it("renders no header of its own under Agent chrome, side chats included", () => {
    const publish = vi.fn();
    for (const chatId of ["side-chat-a", "chat-a"]) {
      const view = render(
        <AgentSessionChromeContext.Provider value={publish}>
          <ChatSurface chatId={chatId} />
        </AgentSessionChromeContext.Provider>,
      );
      expect(
        document.querySelector("section.chat-surface > header"),
      ).toBeNull();
      view.unmount();
    }
  });

  it("renders only provider-advertised session modes and preserves their order", async () => {
    hooks.page = {
      ...hooks.page!,
      turns: [],
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: {
          currentModeId: "review",
          availableModes: [
            { id: "review", name: "Review changes" },
            { id: "apply", name: "Apply changes" },
          ],
        },
        configOptions: [],
      },
    } as AcpChatPage;
    matchConfiguredSession();
    render(<ChatSurface />);
    await openComposerOptions();

    const modes = screen.getByRole("group", { name: "Model and access" });
    expect(
      within(modes)
        .getAllByRole("menuitemradio")
        .map((option) => option.getAttribute("aria-label")),
    ).toEqual(["Review changes", "Apply changes"]);
    expect(
      within(modes).getByRole("menuitemradio", { name: "Review changes" }),
    ).toHaveAttribute("aria-checked", "true");
    fireEvent.click(
      within(modes).getByRole("menuitemradio", { name: "Apply changes" }),
    );
    expect(hooks.actions.setSessionMode).toHaveBeenCalledExactlyOnceWith(
      "apply",
    );
  });

  it("does not render a session mode picker without advertised modes", async () => {
    render(<ChatSurface />);
    await openComposerOptions();
    expect(screen.queryByRole("button", { name: "Session mode" })).toBeNull();
  });

  it("renders advertised config options without restating the mode picker", async () => {
    hooks.page = {
      ...hooks.page!,
      turns: [],
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: {
          currentModeId: "default",
          availableModes: [
            { id: "default", name: "Manual" },
            { id: "plan", name: "Plan" },
          ],
        },
        configOptions: [
          {
            id: "mode",
            name: "Mode",
            type: "select",
            currentValue: "default",
            options: [
              { value: "default", name: "Manual" },
              { value: "plan", name: "Plan" },
            ],
          },
          {
            id: "model",
            name: "Model",
            category: "model",
            type: "select",
            currentValue: "sonnet",
            options: [
              { value: "sonnet", name: "Sonnet 5" },
              { value: "haiku", name: "Haiku 4.5" },
            ],
          },
          {
            id: "fast",
            name: "Fast mode",
            type: "boolean",
            currentValue: false,
          },
        ],
      },
    } as AcpChatPage;
    matchConfiguredSession();
    render(<ChatSurface />);
    await openComposerOptions();

    const modes = screen.getByRole("group", { name: "Model and access" });
    expect(
      within(modes)
        .getAllByRole("menuitemradio")
        .map((mode) => mode.getAttribute("aria-label")),
    ).toEqual(["Manual", "Plan mode"]);
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(2);
    expect(
      screen.getByRole("menuitemcheckbox", { name: "Session fast mode" }),
    ).not.toBeChecked();
    openComposerModel();
    expect(
      await screen.findByRole("option", { name: /Sonnet 5/ }),
    ).toBeTruthy();
  });

  it("offers no action for an unsupported config option in Add", async () => {
    hooks.page = {
      ...hooks.page!,
      turns: [],
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        configOptions: [
          {
            id: "budget",
            name: "Thinking budget",
            type: "unsupported",
            kind: "integer",
          },
          {
            id: "model",
            name: "Model",
            type: "select",
            currentValue: "sonnet",
            options: [
              { value: "sonnet", name: "Sonnet 5" },
              { value: "other", name: "Other model" },
            ],
          },
        ],
      },
    } as AcpChatPage;
    matchConfiguredSession();
    render(<ChatSurface />);
    await openComposerOptions();

    // An unsupported option is named, never offered as an action.
    expect(screen.getByText("Thinking budget")).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(
      screen
        .getAllByRole("menuitem")
        .map((item) => item.getAttribute("aria-label") ?? item.textContent),
    ).toEqual(["Attach"]);
    // Neither files nor images can be attached here, so Add says why in place.
    expect(screen.getByRole("menuitem", { name: "Attach" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(
      screen.queryByRole("button", { name: "Session thinking budget" }),
    ).toBeNull();
    expect(
      screen.queryByRole("checkbox", { name: "Session thinking budget" }),
    ).toBeNull();
    openComposerModel();
    expect(
      await screen.findByRole("option", { name: /Sonnet 5/ }),
    ).toBeTruthy();
  });

  it("lets a prompt-capable harness without a model catalog use its own default", async () => {
    hooks.page = {
      ...projection(),
      turns: [],
      sessions: [
        {
          id: "session-a",
          bindingId: "claude-agent-acp",
          modelId: null,
          state: "active",
          capabilities: { prompt: true },
        },
      ],
    } as unknown as AcpChatPage;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "claude-code",
          name: "Claude Code",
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
      models: [],
      selectedHarnessId: "claude-code",
      selectedModelId: null,
    });

    render(<ChatSurface />);
    await openComposerOptions();

    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeEnabled();
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    expect(trigger).toBeEnabled();
    expect(trigger).toHaveTextContent(/^Claude Code$/);
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(
      within(dialog).getByText("Models load when the chat starts"),
    ).toBeVisible();
  });

  it("treats an available selected harness without a session as startable", () => {
    hooks.page = {
      ...projection(),
      currentSessionId: null,
      sessions: [],
      turns: [],
    } as AcpChatPage;
    useWorkbenchStore.setState({
      models: [{ id: "gpt-6-astra", name: "GPT-6-Astra" }],
      selectedModelId: "gpt-6-astra",
    });

    render(<ChatSurface />);

    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeEnabled();
    expect(
      screen.queryByText(
        "Choose an available harness before starting a session",
      ),
    ).toBeNull();
    expect(
      screen.queryByText(
        "The selected harness cannot accept prompts in this session.",
      ),
    ).toBeNull();
  });

  it("explains when the selected ready session cannot accept prompts", () => {
    hooks.page = {
      ...projection(),
      turns: [],
      sessions: [
        {
          id: "session-a",
          ordinal: 0,
          runtimeEpoch: "1",
          nextRuntimeEpoch: null,
          state: "ready",
          residency: "hot",
          legacy: false,
          bindingId: "codex-app-server",
          modelId: null,
          capabilities: { prompt: false, closeSession: false },
          revision: "1",
          projectionRevision: "2",
        },
      ],
    } as unknown as AcpChatPage;

    render(<ChatSurface />);

    expect(screen.getByLabelText("Harness status: Ready")).toBeInTheDocument();
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toHaveAttribute("placeholder", "This session cannot accept prompts.");
    expect(
      screen.getByText(
        "The selected harness cannot accept prompts in this session.",
      ),
    ).toBeInTheDocument();
  });

  it("lets a session whose slow first start was abandoned be sent to again", () => {
    // Native abort of a start that timed out before initialize returns the
    // session to created/cold with the pending (all-false) capabilities.
    hooks.page = {
      ...projection(),
      turns: [],
      sessions: [
        {
          id: "session-a",
          ordinal: 0,
          runtimeEpoch: null,
          nextRuntimeEpoch: "2",
          state: "created",
          residency: "cold",
          legacy: false,
          bindingId: "codex-app-server",
          modelId: null,
          capabilities: { prompt: false, closeSession: false },
          revision: "3",
          projectionRevision: "4",
        },
      ],
    } as unknown as AcpChatPage;

    render(<ChatSurface />);

    const composer = screen.getByRole("combobox", { name: "Message agent" });
    expect(composer).toBeEnabled();
    expect(composer).not.toHaveAttribute(
      "placeholder",
      "This session cannot accept prompts.",
    );
    expect(
      screen.queryByText(
        "The selected harness cannot accept prompts in this session.",
      ),
    ).toBeNull();
  });
});
