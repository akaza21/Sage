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
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useAcpProjectionStore } from "./acp/state/acpProjectionStore";
import { useSessionAccessModeStore } from "../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { acpDesktop } from "../../services/acpDesktop";
import { harnessSignInFailures } from "../../services/acpHarnessDesktop";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import type * as AcpModule from "./acp";
import type * as ChatSignInRecovery from "./harness-controls/chatSignInRecovery";

beforeAll(() => preloadSearchablePicker());

let nativeTime = 100;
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

function measureTranscript({ scrollTop }: { scrollTop: number }): Element {
  const transcript = document.querySelector(".message-list");
  expect(transcript).not.toBeNull();
  Object.defineProperties(transcript!, {
    clientHeight: { configurable: true, value: 400 },
    scrollHeight: { configurable: true, value: 1_000 },
    scrollTop: { configurable: true, value: scrollTop, writable: true },
  });
  return transcript!;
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
  it("shows the selected harness even when the current session uses another", () => {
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
          bindingId: "claude-agent-acp",
          modelId: null,
          capabilities: { prompt: true, closeSession: true },
          revision: "1",
          projectionRevision: "2",
        },
      ],
    } as unknown as AcpChatPage;
    useWorkbenchStore.setState({
      harnesses: [
        ...useWorkbenchStore.getState().harnesses,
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
    });

    render(<ChatSurface />);
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("Codex");
  });

  it("removes a withdrawn session mode picker and returns focus to the composer", async () => {
    hooks.page = {
      ...hooks.page!,
      turns: [],
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: {
          currentModeId: "review",
          availableModes: [{ id: "review", name: "Review changes" }],
        },
        configOptions: [],
      },
    } as AcpChatPage;
    matchConfiguredSession();
    const { rerender } = render(<ChatSurface />);
    await openComposerOptions();
    const modeInput = screen.getByRole("menuitemradio", {
      name: "Review changes",
    });
    await waitFor(() => expect(modeInput).toHaveFocus());
    hooks.page = {
      ...hooks.page!,
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "2",
        removed: true,
        modes: null,
        configOptions: [],
      },
    } as AcpChatPage;
    rerender(<ChatSurface />);

    expect(screen.queryByRole("group", { name: "Session mode" })).toBeNull();
    expect(
      screen.queryByRole("menu", { name: "Composer options menu" }),
    ).toBeNull();
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toHaveFocus(),
    );
  });

  it("does not move focus when an unfocused Chat withdraws its mode picker", () => {
    pinAgentChatOwner("chat-a");
    hooks.page = {
      ...hooks.page!,
      turns: [],
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: {
          currentModeId: "review",
          availableModes: [{ id: "review", name: "Review changes" }],
        },
        configOptions: [],
      },
    } as AcpChatPage;
    const { rerender } = render(
      <>
        <textarea aria-label="Foreground draft" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    const foregroundDraft = screen.getByRole("textbox", {
      name: "Foreground draft",
    });
    foregroundDraft.focus();
    hooks.page = {
      ...hooks.page!,
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "2",
        removed: true,
        modes: null,
        configOptions: [],
      },
    } as AcpChatPage;
    rerender(
      <>
        <textarea aria-label="Foreground draft" />
        <ChatSurface chatId="chat-b" />
      </>,
    );

    expect(foregroundDraft).toHaveFocus();
  });

  it("announces pending mode state and errors outside the action menu", async () => {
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
    hooks.actions.modeChanging = true;
    hooks.actions.modeError = "Mode change was rejected";
    hooks.actions.error = "Prompt dispatch failed";
    render(<ChatSurface />);
    await openComposerOptions();

    const modeTrigger = screen.getByRole("menuitemradio", {
      name: "Review changes",
    });
    expect(modeTrigger).toHaveAttribute("aria-checked", "true");
    expect(modeTrigger).toBeDisabled();
    const pending = screen.getByText("Changing session settings…");
    expect(pending).toHaveAttribute("role", "status");
    const menu = screen.getByRole("menu", { name: "Composer options menu" });
    expect(menu).not.toContainElement(pending);
    expect(
      screen.getByText("Prompt dispatch failed").closest(".notice"),
    ).toHaveAttribute("role", "alert");
    const error = screen.getByText("Mode change was rejected");
    expect(error).toHaveAttribute("role", "alert");
    expect(menu).not.toContainElement(error);
  });

  it("offers shared login and an explicit recheck after a protocol auth refusal", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a", { title: "A" })],
      activeTabId: "chat-a",
    });
    const start = vi
      .spyOn(acpDesktop, "startClaudeAuthLogin")
      .mockResolvedValue();
    const status = vi
      .spyOn(acpDesktop, "getClaudeAuthStatus")
      .mockImplementation(async () => ({
        loggedIn: true,
        accountReadStartedAt: ++nativeTime,
      }));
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
          signIn: {
            command: "claude auth login",
            hint: "Complete sign-in in the terminal.",
            statusCheck: "claudeCli",
          },
        }),
      ],
      selectedHarnessId: "claude-code",
      harnessDiscoveryPhase: "ready",
    });
    hooks.actions.error =
      "The harness requires sign-in before it can continue.";
    hooks.actions.errorKind = "signInRequired";
    // The mocked action hook's command error retains its submitted binding.
    useWorkbenchStore
      .getState()
      .setChatActionState(
        useWorkbenchStore.getState().captureChatOwnership()!,
        {
          sending: false,
          error: hooks.actions.error,
          errorKind: "signInRequired",
          errorBindingId: "claude-agent-acp",
        },
      );
    // A refusal reads the account at once; that read stays pending here so
    // the refused state's recovery can be exercised.
    status.mockImplementationOnce(() => new Promise(() => {}));
    harnessSignInFailures.command?.({
      bindingId: "claude-agent-acp",
      busy: true,
      error: {
        failure: {
          kind: "signInRequired",
          terminalAt: ++nativeTime,
          message: "Sign in.",
        },
      },
    });
    const { rerender } = render(<ChatSurface />);

    expect(
      await screen.findByText("Recheck Claude Code sign-in"),
    ).toBeVisible();
    expect(start).not.toHaveBeenCalled();
    fireEvent.click(
      await screen.findByRole("button", { name: "Sign in to Claude Code" }),
    );
    await waitFor(() => expect(start).toHaveBeenCalledOnce());
    let finishCheck: (value: {
      loggedIn: boolean;
      accountReadStartedAt: number;
    }) => void = () => {};
    status.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishCheck = resolve;
        }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Check sign-in" }));
    act(() => {
      useWorkbenchStore.setState({
        nativeTransitionEpoch:
          useWorkbenchStore.getState().nativeTransitionEpoch + 1,
      });
    });
    await act(async () =>
      finishCheck({ loggedIn: true, accountReadStartedAt: ++nativeTime }),
    );
    expect(hooks.actions.clearError).not.toHaveBeenCalled();
    status.mockResolvedValueOnce({
      loggedIn: false,
      accountReadStartedAt: ++nativeTime,
    });
    fireEvent.click(screen.getByRole("button", { name: "Check sign-in" }));
    expect(
      await screen.findByText("Claude Code is still signed out."),
    ).toBeInTheDocument();
    status.mockRejectedValueOnce(new Error("secret detail"));
    fireEvent.click(screen.getByRole("button", { name: "Check sign-in" }));
    expect(
      await screen.findByText(
        "Could not check sign-in. Run claude auth login in a terminal.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("secret detail")).not.toBeInTheDocument();

    hooks.actions.clearError.mockImplementationOnce(() => {
      hooks.actions.error = null;
      hooks.actions.errorKind = null;
    });
    fireEvent.click(screen.getByRole("button", { name: "Check sign-in" }));
    await waitFor(() =>
      expect(hooks.actions.clearError).toHaveBeenCalledOnce(),
    );
    rerender(<ChatSurface />);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Check sign-in" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toBeEnabled();
  });

  it("keeps sign-in dismissal across chat remounts and preserves unrelated foreground errors", async () => {
    const status = vi
      .spyOn(acpDesktop, "getClaudeAuthStatus")
      .mockImplementation(async () => ({
        loggedIn: true,
        accountReadStartedAt: ++nativeTime,
      }));
    const harness = useWorkbenchStore.getState().harnesses[0];
    useWorkbenchStore.setState({
      harnesses: [
        harness,
        {
          ...harness,
          id: "claude-code",
          name: "Claude Code",
          transport: "acp",
          bindingId: "claude-agent-acp",
          accountModelDiscovery: false,
          signIn: {
            command: "claude auth login",
            hint: "",
            statusCheck: "claudeCli",
          },
        },
      ],
      selectedHarnessId: "claude-code",
      project: { id: "project-a", name: "A", roots: [] },
      tabs: ["chat-a", "chat-b"].map((id, position) =>
        chatTab({ id, title: id, position }),
      ),
      activeTabId: "chat-a",
    });
    matchConfiguredSession();
    const page = hooks.page!;
    const failedTurn = {
      ...page.turns[0],
      state: "failed" as const,
      terminalAt: 3,
      terminalReason: {
        kind: "authRequired" as const,
        message: "Authentication required",
      },
      items: [],
    };
    hooks.page = {
      ...page,
      sessions: page.sessions.map((session) => ({
        ...session,
        bindingId: "claude-agent-acp" as never,
      })),
      turns: [failedTurn],
    };
    // A refusal reads the account at once; that read stays pending here so
    // the refused state's recovery can be exercised.
    status.mockImplementationOnce(() => new Promise(() => {}));
    harnessSignInFailures.command?.({
      bindingId: "claude-agent-acp",
      busy: true,
      error: {
        failure: {
          kind: "signInRequired",
          terminalAt: ++nativeTime,
          message: "Sign in.",
        },
      },
    });
    const { rerender } = render(<ChatSurface key="chat-a" chatId="chat-a" />);

    expect(
      within(
        await screen.findByRole("group", { name: "Turn failed" }),
      ).getByText("Authentication required"),
    ).toBeVisible();
    fireEvent.click(
      within(screen.getByRole("group", { name: "Turn failed" })).getByRole(
        "button",
        { name: "Details" },
      ),
    );
    expect(
      await screen.findByRole("button", { name: "Check sign-in" }),
    ).toBeVisible();

    const claudePage = hooks.page;
    hooks.page = { ...claudePage, sessions: page.sessions };
    harnessSignInFailures.command?.({
      bindingId: "codex-app-server",
      busy: true,
      error: {
        failure: {
          kind: "signInRequired",
          terminalAt: ++nativeTime,
          message: "Sign in.",
        },
      },
    });
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    expect(screen.getByText("Codex isn't signed in")).toBeVisible();
    expect(screen.getByRole("button", { name: "Check sign-in" })).toBeVisible();
    hooks.page = claudePage;
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);

    const nextTurn = {
      ...failedTurn,
      id: "turn-b" as typeof failedTurn.id,
      ordinal: 1,
      state: "running" as const,
      terminalAt: null,
      terminalReason: undefined,
    };
    hooks.page = { ...hooks.page, turns: [failedTurn, nextTurn] };
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    expect(screen.queryByRole("button", { name: "Check sign-in" })).toBeNull();
    // A new turn removes inline recovery; persistent account status belongs
    // to the sidebar rather than the composer or an older turn.
    expect(
      screen.queryByRole("button", { name: "Sign in to Claude Code" }),
    ).toBeNull();

    hooks.page = {
      ...hooks.page,
      turns: [
        failedTurn,
        {
          ...nextTurn,
          state: "failed",
          terminalAt: 4,
          terminalReason: failedTurn.terminalReason,
        },
      ],
    };
    harnessSignInFailures.page?.(hooks.page);
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    fireEvent.click(
      within(
        screen.getAllByRole("group", { name: "Turn failed" }).at(-1)!,
      ).getByRole("button", { name: "Details" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Check sign-in" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Check sign-in" }),
      ).toBeNull(),
    );
    expect(
      screen.queryByRole("button", { name: "Sign in to Claude Code" }),
    ).toBeNull();
    const dismissedPage = hooks.page;
    hooks.page = { ...dismissedPage, chatId: "chat-b" as never, turns: [] };
    act(() =>
      useWorkbenchStore.setState((state) => ({
        activeTabId: "chat-b",
        nativeTransitionEpoch: state.nativeTransitionEpoch + 1,
      })),
    );
    rerender(<ChatSurface key="chat-b" chatId="chat-b" />);
    expect(screen.queryByRole("button", { name: "Check sign-in" })).toBeNull();
    hooks.page = dismissedPage;
    act(() =>
      useWorkbenchStore.setState((state) => ({
        activeTabId: "chat-a",
        nativeTransitionEpoch: state.nativeTransitionEpoch + 1,
      })),
    );
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    fireEvent.click(
      within(
        screen.getAllByRole("group", { name: "Turn failed" }).at(-1)!,
      ).getByRole("button", { name: "Details" }),
    );
    expect(screen.queryByRole("button", { name: "Check sign-in" })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Sign in to Claude Code" }),
    ).toBeNull();
    expect(screen.getAllByRole("group", { name: "Turn failed" })).toHaveLength(
      2,
    );
    hooks.page = {
      ...dismissedPage,
      turns: [
        ...dismissedPage.turns,
        {
          ...dismissedPage.turns[1],
          id: "turn-c" as never,
          ordinal: 2,
          terminalAt: ++nativeTime,
        },
      ],
    };
    // The re-read this refusal starts stays pending, as above.
    status.mockImplementationOnce(() => new Promise(() => {}));
    act(() => harnessSignInFailures.page?.(hooks.page!));
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    fireEvent.click(
      within(
        screen.getAllByRole("group", { name: "Turn failed" }).at(-1)!,
      ).getByRole("button", { name: "Details" }),
    );
    expect(
      await screen.findByRole("button", { name: "Check sign-in" }),
    ).toBeVisible();
    hooks.actions.error = "Send failed before a turn could be created.";
    hooks.actions.errorKind = "invalidRequest";
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Send failed before a turn could be created.",
    );
    expect(
      screen.getByRole("button", { name: "Sign in to Claude Code" }),
    ).toBeVisible();
    hooks.actions.error = "The harness requires sign-in.";
    hooks.actions.errorKind = "signInRequired";
    // The mocked action hook's command error retains its submitted binding.
    useWorkbenchStore
      .getState()
      .setChatActionState(
        useWorkbenchStore.getState().captureChatOwnership()!,
        {
          sending: false,
          error: hooks.actions.error,
          errorKind: "signInRequired",
          errorBindingId: "claude-agent-acp",
        },
      );
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    let finishCheck: (value: {
      loggedIn: boolean;
      accountReadStartedAt: number;
    }) => void = () => {};
    status.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishCheck = resolve;
        }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Check sign-in" }));
    hooks.actions.error = "Send failed before a turn could be created.";
    hooks.actions.errorKind = "invalidRequest";
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Send failed before a turn could be created.",
    );
    await act(async () =>
      finishCheck({ loggedIn: true, accountReadStartedAt: ++nativeTime }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Check sign-in" }),
      ).toBeNull(),
    );
    expect(hooks.actions.clearError).not.toHaveBeenCalled();
    rerender(<ChatSurface key="chat-a" chatId="chat-a" />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Send failed before a turn could be created.",
    );
  });

  it("shows the Harness control in a focused Agent chat pane", async () => {
    hooks.page = {
      ...projection(),
      currentSessionId: null,
      sessions: [],
      turns: [],
    };
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          version: "codex 0.167.0",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
      ],
      models: [{ id: "gpt-5.6", name: "gpt-5.6" }],
      selectedModelId: "gpt-5.6",
    });
    render(
      <main className="workbench workbench--agent">
        <div role="radiogroup" aria-label="Window mode">
          <input type="radio" name="workbench-window-mode" value="editor" />
          <input
            type="radio"
            name="workbench-window-mode"
            value="agent"
            defaultChecked
          />
        </div>
        <section className="agent-chat-pane agent-chat-pane--focused">
          <ChatSurface />
        </section>
      </main>,
    );
    await openComposerOptions();

    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toBeVisible();
  });

  it("follows an advancing ACP streaming projection to its latest content", () => {
    const scrollTo = vi.mocked(Element.prototype.scrollTo);
    const { rerender } = render(<ChatSurface />);
    measureTranscript({ scrollTop: 600 });
    scrollTo.mockClear();

    hooks.page = {
      ...hooks.page!,
      projectionRevision: "3" as never,
      turns: hooks.page!.turns.map((turn) => ({
        ...turn,
        items: turn.items.map((item) =>
          item.kind === "toolCall"
            ? {
                ...item,
                payload: {
                  ...item.payload,
                  inputSummary: "Streaming the next retained update",
                },
              }
            : item,
        ),
      })),
    };
    rerender(<ChatSurface />);

    expect(scrollTo).toHaveBeenCalledWith({ behavior: "auto", top: 600 });
  });

  it("follows without smooth motion when reduced motion is requested", () => {
    vi.stubGlobal(
      "matchMedia",
      vi.fn(
        (query) =>
          ({
            matches: query === "(prefers-reduced-motion: reduce)",
          }) as MediaQueryList,
      ),
    );
    const scrollTo = vi.mocked(Element.prototype.scrollTo);
    const { rerender } = render(<ChatSurface />);
    measureTranscript({ scrollTop: 600 });
    scrollTo.mockClear();

    hooks.actions.pendingPrompt = "Reduced motion send";
    rerender(<ChatSurface />);

    expect(scrollTo).toHaveBeenCalledWith({ behavior: "auto", top: 600 });
    hooks.actions.pendingPrompt = null;
  });

  it("stops following when the reader scrolls away and offers a return to latest", () => {
    // Synchronous frames 16 ms apart, so the timed jump runs to its end.
    let clock = 0;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      callback((clock += 16));
      return 1;
    });
    const scrollTo = vi.mocked(Element.prototype.scrollTo);
    const { rerender } = render(<ChatSurface />);
    const transcript = measureTranscript({ scrollTop: 100 });

    fireEvent.scroll(transcript);
    scrollTo.mockClear();
    hooks.page = {
      ...hooks.page!,
      projectionRevision: "4" as never,
    };
    rerender(<ChatSurface />);

    expect(scrollTo).not.toHaveBeenCalled();
    const returnToLatest = screen.getByRole("button", {
      name: "Jump to latest",
    });
    fireEvent.click(returnToLatest);
    expect(scrollTo).toHaveBeenCalledWith({ behavior: "auto", top: 600 });
  });

  it("coalesces a scroll burst and cancels pending follow work on owner change or unmount", () => {
    const request = vi.fn((_: FrameRequestCallback) => 17);
    const cancel = vi.fn();
    vi.stubGlobal("requestAnimationFrame", request);
    vi.stubGlobal("cancelAnimationFrame", cancel);
    const { rerender, unmount } = render(<ChatSurface chatId="chat-a" />);
    const transcript = document.querySelector(".message-list");
    expect(transcript).not.toBeNull();
    for (let index = 0; index < 24; index += 1) fireEvent.scroll(transcript!);
    expect(request).toHaveBeenCalledTimes(1);
    rerender(<ChatSurface chatId="chat-b" />);
    expect(cancel).toHaveBeenCalledWith(17);
    fireEvent.scroll(document.querySelector(".message-list")!);
    expect(request).toHaveBeenCalledTimes(2);
    unmount();
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("lists not-installed harnesses after an available harness's options, each with Install", async () => {
    hooks.page = null;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          installState: "notInstalled",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
        makeHarness({
          id: "pi",
          name: "Pi",
          description: "Later harness",
          installState: "notInstalled",
          bindingId: null,
        }),
        makeHarness({
          id: "claude-code",
          name: "Claude Code",
          description: "Later harness",
          installState: "notInstalled",
          bindingId: null,
        }),
        makeHarness({
          id: "oh-my-pi",
          name: "Oh My Pi",
          description: "Later harness",
          installState: "notInstalled",
          bindingId: null,
        }),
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
    await openComposerOptions();

    expect(screen.getByText("Test simulator")).toBeInTheDocument();
    expect(screen.queryByText("Live")).toBeNull();
    expect(screen.queryByRole("button", { name: "Attach context" })).toBeNull();
    const harness = screen.getByRole("button", { name: "Harness and model" });
    expect(
      screen.queryByRole("button", { name: "Permission mode" }),
    ).toBeNull();
    fireEvent.click(harness);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tabs = within(dialog).getAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveTextContent(/^Starred$/);
    expect(tabs[1]).toHaveTextContent(/^Simulator$/);
    expect(tabs[1]).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByText("4 not installed")).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "Manage harnesses" }),
    ).toBeEnabled();
  });

  it("shows present-but-not-admitted Codex as unavailable without hiding the simulator", async () => {
    hooks.page = null;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          installState: "unavailable",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
        makeHarness({
          id: "pi",
          name: "Pi",
          description: "Later harness",
          installState: "notInstalled",
          bindingId: null,
        }),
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
    await openComposerOptions();

    const harness = screen.getByRole("button", { name: "Harness and model" });
    fireEvent.click(harness);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tabs = within(dialog).getAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveTextContent(/^Starred$/);
    expect(tabs[1]).toHaveTextContent(/^Simulator$/);
    expect(
      within(dialog).getByText("1 harness unavailable · 1 not installed"),
    ).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "Manage harnesses" }),
    ).toBeEnabled();
  });

  it("keeps the available development fallback visible when the selected harness is absent", async () => {
    hooks.page = null;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "pi",
          name: "Pi",
          description: "Later harness",
          installState: "notInstalled",
          bindingId: null,
        }),
        makeHarness({
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          source: "development",
          transport: "legacySimulator",
        }),
      ],
      selectedHarnessId: "removed-harness",
    });

    render(<ChatSurface />);
    await openComposerOptions();

    expect(screen.getByText("No harness")).toBeInTheDocument();
    const harness = screen.getByRole("button", { name: "Harness and model" });
    fireEvent.click(harness);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tabs = within(dialog).getAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveTextContent(/^Starred$/);
    expect(tabs[1]).toHaveTextContent(/^Simulator$/);
    expect(within(dialog).getByText("1 not installed")).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "Manage harnesses" }),
    ).toBeEnabled();
  });

  it("marks the development simulator as test-only without policy claims", async () => {
    useWorkbenchStore.setState({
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

    expect(screen.getByText("Test simulator")).toBeInTheDocument();
    expect(
      await screen.findByText("Development simulator"),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "This test-only harness exercises the workbench without connecting a production agent.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("Phase 0 has started")).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Permission mode" }),
    ).toBeNull();
    expect(screen.queryByText("Codex isn't set up for Sage yet.")).toBeNull();
  });

  it("shows an available ACP binding as ready before a session starts", async () => {
    hooks.page = { ...hooks.page!, turns: [] };
    render(<ChatSurface />);
    await openComposerOptions();

    expect(screen.getByText("Ready")).toBeInTheDocument();
    expect(screen.queryByText("Live")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Read-only");
  });

  it("keeps Ask unavailable for fresh characterised Codex without native approval proof", async () => {
    hooks.page = {
      ...projection(),
      currentSessionId: null,
      sessions: [],
      turns: [],
    };
    useSessionAccessModeStore.setState({
      modes: { "codex-app-server": "readOnly" },
      ready: true,
      error: null,
    });
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
          boundVersion: "0.167.0",
          characterisation: "characterised",
          accessModes: nativeReadOnly,
        }),
      ],
      selectedHarnessId: "codex",
    });

    render(<ChatSurface />);
    await openComposerOptions();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    expect(
      screen.queryByRole("menuitemradio", { name: "Ask each time" }),
    ).toBeNull();
    expect(useSessionAccessModeStore.getState().modes["codex-app-server"]).toBe(
      "readOnly",
    );
  });

  it("shows effective Read-only for saved Ask across observed and pinned Codex", async () => {
    hooks.page = {
      ...projection(),
      currentSessionId: null,
      sessions: [],
      turns: [],
    };
    hooks.actions.submit.mockResolvedValue("applied");
    useSessionAccessModeStore.setState({
      modes: { "codex-app-server": "ask" },
      ready: true,
      error: null,
    });
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex observed",
          accessModes: nativeReadOnly,
          accountModelDiscovery: true,
          boundVersion: "0.167.0",
          characterisation: "characterised",
        }),
        makeHarness({
          id: "pinned-codex",
          name: "Codex pinned",
          accessModes: nativeReadOnly,
          accountModelDiscovery: true,
          boundVersion: "0.145.0",
          characterisation: "characterised",
        }),
      ],
      selectedHarnessId: "codex",
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a")],
      activeTabId: "chat-a",
    });
    render(<ChatSurface />);
    expect(screen.getByText("Read-only")).toBeVisible();

    act(() =>
      useWorkbenchStore.setState({ selectedHarnessId: "pinned-codex" }),
    );
    expect(screen.getByText("Read-only")).toBeVisible();
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Inspect safely" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() =>
      expect(hooks.actions.submit).toHaveBeenCalledWith(
        "Inspect safely",
        [],
        "codex-app-server",
        null,
      ),
    );
    expect(useSessionAccessModeStore.getState().modes["codex-app-server"]).toBe(
      "ask",
    );
  });

  it.each([
    [
      "pinned Codex 0.145",
      {
        id: "codex",
        bindingId: "codex-app-server",
        boundVersion: "0.145.0",
        characterisation: "characterised",
      },
    ],
    [
      "uncharacterised Codex",
      {
        id: "codex",
        bindingId: "codex-app-server",
        boundVersion: "0.167.0",
        characterisation: "uncharacterised",
      },
    ],
    [
      "Claude",
      {
        id: "claude",
        bindingId: "claude-acp",
        boundVersion: "0.167.0",
        characterisation: "characterised",
      },
    ],
    [
      "OpenCode",
      {
        id: "opencode",
        bindingId: "opencode-acp",
        boundVersion: "0.167.0",
        characterisation: "characterised",
      },
    ],
  ] as const)(
    "does not infer access capabilities from a harness identity alone for %s",
    (_label, identity) => {
      hooks.page = {
        ...projection(),
        currentSessionId: null,
        sessions: [],
        turns: [],
      };
      useSessionAccessModeStore.setState({
        modes: { "codex-app-server": "readOnly" },
        ready: true,
        error: null,
      });
      useWorkbenchStore.setState({
        harnesses: [
          {
            name: identity.id,
            description: "ACP",
            installState: "available",
            source: "builtIn",
            accountModelDiscovery: true,
            transport: "acp",
            ...identity,
          },
        ],
        selectedHarnessId: identity.id,
      });

      render(<ChatSurface />);
      expect(
        screen.queryByRole("button", { name: "Access options" }),
      ).toBeNull();
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toBeDisabled();
      expect(
        screen.getByText("Choose a supported access mode before sending."),
      ).toBeVisible();
    },
  );
});
