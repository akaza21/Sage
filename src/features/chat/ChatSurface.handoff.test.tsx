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
import { useCallback, useState } from "react";
import {
  type AgentSessionChrome,
  AgentSessionChromeContext,
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { useAcpProjectionStore } from "./acp/state/acpProjectionStore";
import { useSessionAccessModeStore } from "../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { acpHarnessDesktop } from "../../services/acpHarnessDesktop";
import { settleLazyModules } from "../../test/settleLazyModules";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { HarnessAccountMenu } from "../harness/HarnessSignInStatus";
import { AgentTaskHeader } from "../../shell/agent/AgentTaskHeader";
import { ProjectChatActionMenu } from "../../shell/navigation/ProjectChatActionMenu";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import type * as AcpModule from "./acp";
import type * as ChatSignInRecovery from "./harness-controls/chatSignInRecovery";

beforeAll(async () => {
  await preloadSearchablePicker();
  seedChatWorkbench();
  const { unmount } = render(<ChatSurface chatId="chat-a" />);
  await settleLazyModules();
  unmount();
  useWorkbenchStore.setState(initialState, true);
});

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

/** A Chat alongside its sidebar row action menu, where Hand off lives. */
function HandoffSurface({ chatId }: { chatId: string }) {
  const [chrome, setChrome] = useState<AgentSessionChrome | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const publish = useCallback(
    (_id: string, next: AgentSessionChrome | null) => setChrome(next),
    [],
  );
  const project = useWorkbenchStore((state) => state.project);
  const tab = useWorkbenchStore(
    (state) => state.tabs.find((candidate) => candidate.id === chatId) ?? null,
  );
  return (
    <AgentSessionChromeContext.Provider value={publish}>
      <AgentTaskHeader
        tab={tab}
        chatCount={2}
        snapshot={null}
        sessionChrome={chrome}
      />
      {tab && project ? (
        <ProjectChatActionMenu
          chatId={tab.id}
          chatTitle={tab.title}
          pinned={tab.pinned}
          open={menuOpen}
          disabled={false}
          archiveDisabled={false}
          projectId={project.id}
          onOpenChange={setMenuOpen}
          onRename={() => undefined}
          sessionChrome={chrome}
          triggerLabel={`Chat actions for ${tab.title}`}
        />
      ) : null}
      <ChatSurface chatId={chatId} />
    </AgentSessionChromeContext.Provider>
  );
}

async function openHandoff() {
  fireEvent.click(screen.getByRole("button", { name: /Chat actions for/ }));
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Hand off chat" }),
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

async function expandReadActivity() {
  const disclosure = await waitFor(() => {
    const found = document.querySelector<HTMLDetailsElement>(
      '.acp-tool-rollup[data-activity-kind="read"]',
    );
    if (!found) throw new Error("Expected the read activity disclosure");
    return found;
  });
  const summary = disclosure.querySelector("summary");
  if (!summary) throw new Error("Expected the read activity summary");
  if (!disclosure.open) fireEvent.click(summary);
  // "Explored files" opens to one row per file; open the file's row too.
  const file = await waitFor(() => {
    const found = disclosure.querySelector<HTMLDetailsElement>(
      ".acp-tool-rollup__items .acp-tool-rollup",
    );
    if (!found) throw new Error("Expected the file row");
    return found;
  });
  if (!file.open) fireEvent.click(file.querySelector("summary")!);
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
  it("does not project an active session onto a different selected model or binding", () => {
    hooks.page = {
      ...hooks.page!,
      currentSessionId: "session-a" as never,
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
          modelId: "codex-old",
          capabilities: { closeSession: true },
          revision: "1",
          projectionRevision: "2",
        },
      ],
    } as unknown as AcpChatPage;
    useWorkbenchStore.setState({
      models: [
        { id: "codex-old", name: "Codex old" },
        { id: "codex-new", name: "Codex new" },
      ],
      selectedModelId: "codex-new",
    });
    render(<ChatSurface />);

    expect(screen.getByLabelText("Harness status: Ready")).toBeInTheDocument();
    expect(screen.queryByText("Live")).toBeNull();

    act(() => {
      useWorkbenchStore.setState({
        harnesses: [
          ...useWorkbenchStore.getState().harnesses,
          makeHarness({
            id: "pi",
            name: "Pi",
            description: "Second admitted binding",
            bindingId: "pi-acp",
          }),
        ],
        selectedHarnessId: "pi",
        selectedModelId: "codex-old",
      });
    });

    expect(screen.getByLabelText("Harness status: Ready")).toBeInTheDocument();
    expect(screen.queryByText("Live")).toBeNull();
  });

  it("announces the active Chat failure and exposes the bounded composer", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [
        chatTab("chat-a", { title: "Chat: A", pinned: true, status: "idle" }),
      ],
      activeTabId: "chat-a",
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
      chatError: "Only Chat A failed",
    });
    render(<ChatSurface />);

    expect(screen.getByRole("alert")).toHaveTextContent("Only Chat A failed");
    const field = screen.getByRole("combobox", { name: "Message agent" });
    expect(field).not.toHaveAttribute("maxlength");
    fireEvent.change(field, { target: { value: "\u00e9".repeat(8193) } });
    expect(field).toHaveValue("");
    expect(
      await screen.findByText(
        /^Messages hold up to 16 KB of typed text/,
        {},
        { timeout: 5000 },
      ),
    ).toBeInTheDocument();
  });

  it("previews edits cancels and confirms a bounded unsent Chat Handoff", async () => {
    const handoffChat = vi.fn(async () => true);
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 4,
      nativeTransitionEpoch: 7,
      tabs: [
        chatTab("chat-a", {
          title: "Chat: Architecture",
          pinned: true,
          status: "idle",
        }),
        chatTab("chat-b", {
          title: "Chat: Testing",
          position: 1,
          status: "idle",
        }),
        ...Array.from({ length: 62 }, (_, index) =>
          chatTab({
            id: `handoff-target-${index + 2}`,
            title: `Chat: Indexed target ${index + 2}`,
            position: index + 2,
            status: "idle" as const,
          }),
        ),
      ],
      activeTabId: "chat-a",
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
      messages: [
        {
          id: "message-a",
          sessionId: "session-a",
          sequence: 1,
          role: "user",
          text: "Keep SQLite authoritative.",
          createdAt: 1,
        },
      ],
      composerText: "source-only draft",
      handoffChat,
    });
    pinAgentChatOwner("chat-a");
    render(<HandoffSurface chatId="chat-a" />);

    await openHandoff();
    const trigger = screen.getByRole("button", { name: /Chat actions for/ });
    // The dialog loads in its own lazy chunk on the first Hand off: wait for
    // it rather than race a cold import against findByRole's clock.
    await settleLazyModules();
    const dialog = screen.getByRole("dialog", { name: "Hand off this chat" });
    // Query inside the dialog and name only the options used: a role query
    // by name computes each candidate's name through jsdom's style cascade,
    // across the whole Chat surface or all 63 targets.
    const target = within(dialog).getByRole("button", { name: "Target chat" });
    expect(target).toHaveTextContent("Testing");
    fireEvent.click(target);
    const targetPicker = screen.getByRole("combobox", {
      name: "Target chat",
    });
    const targetListbox = screen.getByRole("listbox", {
      name: "Target chat",
    });
    expect(dialog).toContainElement(targetPicker);
    expect(dialog).toContainElement(targetListbox);
    const targets = within(targetListbox).getAllByRole("option");
    expect(targets).toHaveLength(63);
    expect(targets[0]).toHaveAccessibleName("Testing");
    expect(targets[0]).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByText("Current: Testing")).toBeVisible();
    await waitFor(() => expect(targetPicker).toHaveFocus());
    fireEvent.keyDown(targetPicker, { key: "ArrowDown" });
    fireEvent.keyDown(targetPicker, { key: "ArrowDown" });
    fireEvent.keyDown(targetPicker, { key: "Enter" });
    expect(target).toHaveTextContent("Indexed target 2");
    expect(target).toHaveFocus();
    const preview = within(dialog).getByRole("textbox", {
      name: "Handoff prompt",
    });
    expect((preview as HTMLTextAreaElement).value).toContain(
      'Chat handoff from "Architecture"',
    );
    expect((preview as HTMLTextAreaElement).value).toContain(
      "User: Keep SQLite authoritative.",
    );
    fireEvent.change(preview, { target: { value: "Edited ordinary prompt" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(handoffChat).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().composerText).toBe("source-only draft");
    await waitFor(() => expect(trigger).toHaveFocus());

    await openHandoff();
    act(() => useWorkbenchStore.setState({ projectTransitioning: true }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(handoffChat).not.toHaveBeenCalled();
    act(() => useWorkbenchStore.setState({ projectTransitioning: false }));
    await openHandoff();
    const reopened = screen.getByRole("dialog", { name: "Hand off this chat" });
    fireEvent.click(
      within(reopened).getByRole("button", { name: "Target chat" }),
    );
    const reopenedTargetPicker = screen.getByRole("combobox", {
      name: "Target chat",
    });
    fireEvent.keyDown(reopenedTargetPicker, { key: "ArrowDown" });
    fireEvent.keyDown(reopenedTargetPicker, { key: "ArrowDown" });
    fireEvent.keyDown(reopenedTargetPicker, { key: "Enter" });
    fireEvent.change(
      within(reopened).getByRole("textbox", { name: "Handoff prompt" }),
      { target: { value: "Edited ordinary prompt" } },
    );
    fireEvent.click(
      within(reopened).getByRole("button", { name: "Place in target" }),
    );
    await waitFor(() =>
      expect(handoffChat).toHaveBeenCalledWith({
        projectId: "project-a",
        projectGeneration: 4,
        transitionEpoch: 7,
        sourceChatId: "chat-a",
        targetChatId: "handoff-target-2",
        draft: "Edited ordinary prompt",
      }),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toHaveFocus(),
    );
    expect(hooks.actions.submit).not.toHaveBeenCalled();
  });

  it("includes only primary ACP text in the Chat Handoff preview", async () => {
    const base = projection();
    hooks.page = {
      ...base,
      turns: [
        {
          ...base.turns[0],
          state: "completed",
          terminalAt: 3,
          items: [
            {
              ...itemBase("item-primary-text"),
              kind: "text",
              toolState: null,
              payload: { role: "assistant", text: "Primary response" },
            },
            {
              ...itemBase("item-child-text"),
              origin: "harnessActivity",
              activityId: "activity-child",
              kind: "text",
              toolState: null,
              payload: { role: "assistant", text: "Private child work" },
            },
          ] as unknown as AcpItem[],
        },
      ],
    };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 4,
      nativeTransitionEpoch: 7,
      tabs: [
        chatTab("chat-a", {
          title: "Chat: Architecture",
          pinned: true,
          status: "idle",
        }),
        chatTab("chat-b", {
          title: "Chat: Testing",
          position: 1,
          status: "idle",
        }),
      ],
      activeTabId: "chat-a",
    });
    pinAgentChatOwner("chat-a");
    render(<HandoffSurface chatId="chat-a" />);

    await openHandoff();
    const preview = await screen.findByRole("textbox", {
      name: "Handoff prompt",
    });
    expect((preview as HTMLTextAreaElement).value).toContain(
      "Primary response",
    );
    expect((preview as HTMLTextAreaElement).value).not.toContain(
      "Private child work",
    );
  });

  it("contains modal focus at both boundaries and closes on Escape", async () => {
    setTurnState("completed");
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 4,
      nativeTransitionEpoch: 7,
      tabs: [
        chatTab("chat-a", {
          title: "Chat: Architecture",
          pinned: true,
          status: "idle",
        }),
        chatTab("chat-b", {
          title: "Chat: Testing",
          position: 1,
          status: "idle",
        }),
      ],
      activeTabId: "chat-a",
      messages: [],
    });
    pinAgentChatOwner("chat-a");
    render(<HandoffSurface chatId="chat-a" />);

    await openHandoff();
    const trigger = screen.getByRole("button", { name: /Chat actions for/ });
    const dialog = await screen.findByRole("dialog", {
      name: "Hand off this chat",
    });
    const first = screen.getByRole("button", { name: "Target chat" });
    const last = screen.getByRole("button", { name: "Place in target" });
    fireEvent.click(first);
    const pickerInput = screen.getByRole("combobox", { name: "Target chat" });
    expect(dialog.contains(pickerInput)).toBe(true);
    await waitFor(() => expect(pickerInput).toHaveFocus());
    const forwardTab = createEvent.keyDown(pickerInput, { key: "Tab" });
    fireEvent(pickerInput, forwardTab);
    expect(forwardTab.defaultPrevented).toBe(false);
    expect(screen.queryByRole("combobox", { name: "Target chat" })).toBeNull();
    expect(first).toHaveFocus();
    fireEvent.click(first);
    const reverseInput = screen.getByRole("combobox", { name: "Target chat" });
    await waitFor(() => expect(reverseInput).toHaveFocus());
    const reverseTab = createEvent.keyDown(reverseInput, {
      key: "Tab",
      shiftKey: true,
    });
    fireEvent(reverseInput, reverseTab);
    expect(reverseTab.defaultPrevented).toBe(true);
    expect(screen.queryByRole("combobox", { name: "Target chat" })).toBeNull();
    expect(last).toHaveFocus();
    fireEvent.click(first);
    const escapeInput = screen.getByRole("combobox", { name: "Target chat" });
    await waitFor(() => expect(escapeInput).toHaveFocus());
    fireEvent.keyDown(escapeInput, { key: "Escape" });
    expect(screen.queryByRole("combobox", { name: "Target chat" })).toBeNull();
    expect(dialog).toBeVisible();
    expect(first).toHaveFocus();
    first.focus();
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(last).toHaveFocus();
    fireEvent.keyDown(last, { key: "Tab" });
    expect(first).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(trigger).toHaveFocus());
    await openHandoff();
    fireEvent.click(screen.getByRole("button", { name: "Target chat" }));
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "Target chat" }),
      ).toHaveFocus(),
    );
    act(() => useWorkbenchStore.setState({ projectGeneration: 5 }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(screen.queryByRole("combobox", { name: "Target chat" })).toBeNull();
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it("shows construction failures and restores source focus after failed confirmation", async () => {
    const handoffChat = vi.fn(async () => {
      useWorkbenchStore.setState({ projectTransitioning: true });
      await Promise.resolve();
      useWorkbenchStore.setState({
        projectTransitioning: false,
        error: "Chat Handoff navigation failed",
      });
      return false;
    });
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      projectGeneration: 4,
      nativeTransitionEpoch: 7,
      tabs: [
        chatTab("chat-a", {
          title: "Chat: Architecture",
          pinned: true,
          status: "idle",
        }),
        chatTab("chat-b", {
          title: "Chat: Testing",
          position: 1,
          status: "idle",
        }),
      ],
      activeTabId: "chat-a",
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
      messages: [
        {
          id: "message-a",
          sessionId: "session-a",
          sequence: 1,
          role: "user",
          text: "x".repeat(2049),
          createdAt: 1,
        },
      ],
      handoffChat,
    });
    pinAgentChatOwner("chat-a");
    render(<HandoffSurface chatId="chat-a" />);

    await openHandoff();
    const trigger = screen.getByRole("button", { name: /Chat actions for/ });
    const constructionAlert = screen.getByRole("alert");
    expect(constructionAlert).toHaveTextContent(
      "Chat Handoff message bytes exceed 2048",
    );
    expect(constructionAlert).not.toHaveClass("sr-only");
    expect(screen.queryByRole("dialog")).toBeNull();

    act(() =>
      useWorkbenchStore.setState({
        messages: [],
        error: null,
      }),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "Hand off chat" }));
    fireEvent.click(
      await screen.findByRole("button", { name: "Place in target" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).not.toHaveFocus();
  });

  it("does not leak a Source Control mutation error into the composer", () => {
    useWorkbenchStore.setState({
      repositoryMutationError: {
        resource: { rootId: "root-a", relativePath: "src/main.ts" },
        action: "discard",
        kind: "failed",
        message: "Git index is locked",
      },
      error: null,
    });

    render(<ChatSurface />);

    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText("Git index is locked")).toBeNull();
  });

  it("offers queueing by Enter during a running Turn and keeps Send when Stop is unavailable", () => {
    useWorkbenchStore.setState({ composerText: "Follow up" });
    const { rerender } = render(<ChatSurface />);
    expect(document.querySelector(".message-list")).not.toHaveAttribute(
      "aria-live",
    );
    const composer = screen.getByRole("combobox", { name: "Message agent" });

    expect(composer).toBeEnabled();
    expect(composer).toHaveAccessibleDescription(
      /Enter queues a message while this turn runs\. Shift\+Enter adds a new line\./,
    );
    expect(screen.queryByRole("button", { name: "Queue message" })).toBeNull();
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();

    hooks.actions.cancellableTurnId = "turn-a";
    rerender(<ChatSurface />);
    expect(screen.queryByRole("button", { name: "Queue message" })).toBeNull();
    const cancel = screen.getByRole("button", { name: "Cancel turn" });
    expect(cancel).toBeEnabled();
    expect(composer).toHaveAccessibleDescription(
      /Enter queues a message while this turn runs\. Shift\+Enter adds a new line\./,
    );
    fireEvent.click(cancel);
    expect(hooks.actions.cancel).toHaveBeenCalledWith("turn-a");

    hooks.actions.cancellableTurnId = null;
    setTurnState("cancelling");
    rerender(<ChatSurface />);
    expect(composer).toBeEnabled();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(composer).not.toHaveFocus();
  });

  it("restores focus only after the authoritative Turn becomes terminal", () => {
    useWorkbenchStore.setState({ composerText: "Follow up" });
    const { rerender } = render(<ChatSurface />);
    const composer = screen.getByRole("combobox", { name: "Message agent" });

    hooks.actions.cancellableTurnId = "turn-a";
    rerender(<ChatSurface />);
    hooks.actions.busy = true;
    hooks.actions.cancellableTurnId = null;
    rerender(<ChatSurface />);
    expect(composer).not.toHaveFocus();

    hooks.actions.busy = false;
    setTurnState("cancelling");
    rerender(<ChatSurface />);
    expect(composer).not.toHaveFocus();

    setTurnState("completed");
    rerender(<ChatSurface />);
    expect(composer).toBeEnabled();
    expect(composer).toHaveFocus();
    expect(screen.getByRole("button", { name: "Send message" })).toBeEnabled();
  });

  it("does not steal focus when a background Chat becomes terminal", () => {
    pinAgentChatOwner("chat-foreground");
    const { rerender } = render(<ChatSurface chatId="chat-background" />);
    const foregroundControl = document.createElement("button");
    document.body.append(foregroundControl);
    foregroundControl.focus();

    setTurnState("completed");
    rerender(<ChatSurface chatId="chat-background" />);

    expect(foregroundControl).toHaveFocus();
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).not.toHaveFocus();
  });

  it.each(["diagram", "button", "pane"] as const)(
    "respects deliberate %s focus when activating a background Chat after completion",
    (target) => {
      pinAgentChatOwner("chat-foreground");
      const renderPane = () => (
        <section
          aria-label="Background pane"
          tabIndex={0}
          onFocus={() => pinAgentChatOwner("chat-background")}
        >
          <ChatSurface chatId="chat-background" />
        </section>
      );
      const { rerender } = render(renderPane());
      const figure = document.createElement("figure");
      figure.setAttribute("aria-label", "Overflowing diagram");
      figure.tabIndex = 0;
      const action = document.createElement("button");
      action.type = "button";
      action.textContent = "Diagram action";
      document.querySelector(".chat-surface")!.append(figure, action);
      setTurnState("completed");
      rerender(renderPane());
      const composer = screen.getByRole("combobox", { name: "Message agent" });
      expect(composer).not.toHaveFocus();
      const deliberateTarget =
        target === "diagram"
          ? screen.getByRole("figure", { name: "Overflowing diagram" })
          : target === "button"
            ? screen.getByRole("button", { name: "Diagram action" })
            : screen.getByRole("region", { name: "Background pane" });
      act(() => deliberateTarget.focus());
      expect(target === "pane" ? composer : deliberateTarget).toHaveFocus();
    },
  );

  it("exposes the authoritative session close as a semantic control", () => {
    setTurnState("completed");
    hooks.page = {
      ...hooks.page!,
      currentSessionId: "session-a" as never,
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
          modelId: null,
          capabilities: { closeSession: true },
          revision: "1",
          projectionRevision: "2",
        },
      ],
    } as unknown as AcpChatPage;

    render(<ChatSurface />);
    expect(screen.getByText("Live")).toBeInTheDocument();
    const close = screen.getByRole("button", { name: "Close session" });
    expect(close).toBeEnabled();
    fireEvent.click(close);
    expect(hooks.actions.close).toHaveBeenCalledOnce();
  });

  it("keeps the current closable session available when selected model binding does not match", () => {
    setTurnState("completed");
    hooks.page = {
      ...hooks.page!,
      currentSessionId: "session-a" as never,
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
          modelId: "a-different-model",
          capabilities: { closeSession: true },
          revision: "1",
          projectionRevision: "2",
        },
      ],
    } as unknown as AcpChatPage;

    render(<ChatSurface />);
    fireEvent.click(screen.getByRole("button", { name: "Close session" }));
    expect(hooks.actions.close).toHaveBeenCalledOnce();
  });

  it("keeps ACP prompting disabled until authoritative Chat state loads", () => {
    useWorkbenchStore.setState({ composerText: "Pending draft" });
    hooks.page = null;
    render(<ChatSurface />);

    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.getByLabelText("Message agent")).toBeDisabled();
  });

  it("does not misreport a failed admitted session as a missing local binding", () => {
    hooks.page = {
      ...hooks.page!,
      currentSessionId: "session-a" as never,
      sessions: [
        {
          id: "session-a",
          ordinal: 0,
          runtimeEpoch: "1",
          nextRuntimeEpoch: null,
          state: "failed",
          residency: "cold",
          legacy: false,
          bindingId: "codex-app-server",
          modelId: null,
          capabilities: { prompt: false, closeSession: false },
          revision: "2",
          projectionRevision: "3",
        },
      ],
    } as unknown as AcpChatPage;
    hooks.actions.error = "Codex launch failed safely; retry the session.";

    render(<ChatSurface />);

    expect(screen.getByRole("alert")).toHaveTextContent(
      "Codex launch failed safely; retry the session.",
    );
    expect(screen.queryByText("Codex isn't set up for Sage yet.")).toBeNull();
  });

  it("keeps model selection and prompting disabled while Codex discovery checks", async () => {
    useWorkbenchStore.setState({ composerText: "Pending draft" });
    const selectHarness = vi.fn();
    const selectModel = vi.fn();
    hooks.page = { ...hooks.page!, turns: [] } as AcpChatPage;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "old-harness",
          name: "Unavailable harness",
          description: "Previous binding",
          installState: "unavailable",
          bindingId: "old-acp",
        }),
        makeHarness({
          id: "codex",
          name: "Codex",
          accountModelDiscovery: true,
          accessModes: nativeReadOnly,
        }),
      ],
      selectedHarnessId: "codex",
      harnessDiscoveryPhase: "checking",
      models: [],
      selectedModelId: null,
      selectHarness,
      selectModel,
    });

    render(<ChatSurface />);

    expect(
      screen.queryByText(/Checking the Codex account and available models/),
    ).toBeNull();
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(within(dialog).getByRole("tab", { name: "Codex" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(within(dialog).getByText("1 harness unavailable")).toBeVisible();
    await settleLazyModules();
    expect(
      within(dialog).getByText(
        /Checking the Codex account and available models/,
      ),
    ).toBeVisible();
    expect(within(dialog).queryByRole("option")).toBeNull();
    expect(
      screen.queryByText("Wait for the active turn to finish."),
    ).toBeNull();
    expect(
      screen.queryByText("Select a ready harness to load models."),
    ).toBeNull();
    expect(screen.getByLabelText("Message agent")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Send message" })).toBeDisabled();
    const freshModels = Array.from({ length: 128 }, (_, index) => ({
      id: `fresh-model-${index + 1}`,
      name: `Fresh advertised model ${index + 1}`,
    }));
    act(() => {
      useWorkbenchStore.setState({
        harnessDiscoveryPhase: "ready",
        models: freshModels,
        selectedModelId: "fresh-model-1",
      });
    });
    await settleLazyModules();
    const list = await screen.findByRole("listbox", { name: "Select model" });
    expect(screen.queryByText(/old model/i)).toBeNull();
    // Name only the options the test uses: a role query by name computes the
    // name of all 128 through jsdom's style cascade, seconds under load.
    const options = within(list).getAllByRole("option");
    expect(options).toHaveLength(128);
    const [first, second] = options;
    expect(first).toHaveAccessibleName("Fresh advertised model 1");
    expect(first).toHaveAttribute("aria-selected", "true");
    first!.focus();
    expect(first).toHaveFocus();
    fireEvent.keyDown(first!, { key: "ArrowDown" });
    expect(second).toHaveAccessibleName("Fresh advertised model 2");
    expect(second).toHaveFocus();
    fireEvent.click(second!);
    expect(selectModel).toHaveBeenCalledExactlyOnceWith("fresh-model-2");
  });

  it("annotates an uncharacterised harness without disabling it", async () => {
    const selectHarness = vi.fn();
    hooks.page = { ...hooks.page!, turns: [] } as AcpChatPage;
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
          version: "2.1.270",
          boundVersion: "0.99.0",
          characterisation: "uncharacterised",
        }),
      ],
      selectedHarnessId: "claude-code",
      harnessDiscoveryPhase: "idle",
      models: [],
      selectedModelId: null,
      selectHarness,
    });

    render(<ChatSurface />);

    expect(
      screen.getByLabelText("Harness status available"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tab = within(dialog).getByRole("tab", { name: "Claude Code" });
    expect(tab).toBeEnabled();
    expect(tab).toHaveAttribute("aria-selected", "true");
    expect(await within(dialog).findByText(/hasn't been tested/)).toBeVisible();
  });

  it("keeps a present harness selectable while its version is checking", async () => {
    const selectHarness = vi.fn();
    hooks.page = { ...hooks.page!, turns: [] } as AcpChatPage;
    useWorkbenchStore.setState({
      harnesses: [
        makeHarness({
          id: "codex",
          name: "Codex",
          accessModes: nativeReadOnly,
        }),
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
          versionChecking: true,
        }),
      ],
      selectedHarnessId: "codex",
      harnessDiscoveryPhase: "idle",
      models: [],
      selectedModelId: null,
      selectHarness,
    });

    render(<ChatSurface />);

    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tab = within(dialog).getByRole("tab", { name: "Claude Code" });
    expect(tab).toBeEnabled();
    fireEvent.click(tab);
    expect(selectHarness).toHaveBeenCalledExactlyOnceWith("claude-code");
  });

  it("starts bounded browser sign-in from the account menu while the composer stays quiet", async () => {
    vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockReturnValue(
      new Promise(() => {}),
    );
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Project A", roots: [] },
      harnessDiscoveryPhase: "signInRequired",
      harnessAccountReadStartedAt: ++nativeTime,
      models: [],
      selectedModelId: null,
    });
    render(<ChatSurface />);
    render(<HarnessAccountMenu avatar="W" />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Account: sign-in needed" }),
    );
    expect(screen.queryByText("Codex isn't signed in")).toBeNull();
    expect(
      screen.queryByRole("region", { name: "Composer notices" }),
    ).toBeNull();
    expect(screen.getByLabelText("Message agent")).toBeDisabled();
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "Sign in to Codex" }),
    );
    expect(
      await screen.findByRole("menuitem", { name: "Cancel sign-in to Codex" }),
    ).toBeEnabled();
  });
  it("does not let a stale ACP page mask simulator messages", async () => {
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
      messages: [
        {
          id: "simulator-message",
          sessionId: "simulator-session",
          sequence: 2,
          role: "assistant",
          text: "Visible simulator result",
          createdAt: 2,
        },
      ],
    });

    render(<ChatSurface />);
    expect(
      await screen.findByText("Visible simulator result"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Open file src/main.ts" }),
    ).toBeNull();
  });

  it("routes duplicate-path ACP file and diff actions by canonical ResourceRef", async () => {
    const openFile = vi.fn().mockResolvedValue(undefined);
    const openDiff = vi.fn().mockResolvedValue(undefined);
    useWorkbenchStore.setState({
      project: {
        id: "project-a",
        name: "Project A",
        roots: [
          {
            id: "root-a",
            name: "A",
            ordinal: 0,
            availability: "available",
            message: null,
          },
          {
            id: "root-b",
            name: "B",
            ordinal: 1,
            availability: "available",
            message: null,
          },
        ],
      },
      projectGeneration: 0,
      projectTransitioning: false,
      openFile,
      openDiff,
    });
    acpProjectionStoreFor("chat-a").setState({
      scope: {
        projectId: "project-a",
        projectGeneration: "0",
        chatId: "chat-a",
      } as never,
      page: hooks.page,
    });

    const { rerender } = render(<ChatSurface />);
    await expandReadActivity();
    fireEvent.click(
      await screen.findByRole("button", { name: "Open file src/main.ts" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: /file changed/ }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Open diff B / src/main.ts" }),
    );

    expect(openFile).toHaveBeenCalledWith({
      rootId: "root-a",
      relativePath: "src/main.ts",
    });
    await waitFor(() =>
      expect(openDiff).toHaveBeenCalledWith(
        { rootId: "root-b", relativePath: "src/main.ts" },
        undefined,
        expect.objectContaining({
          projectId: "project-a",
          chatId: "chat-a",
          sessionId: "session-a",
          turnId: "turn-a",
          itemId: "item-diff",
          runtimeEpoch: "1",
          snapshotRevision: "1",
          rootId: "root-b",
          relativePath: "src/main.ts",
          contentDigest: "a".repeat(64),
        }),
      ),
    );

    const refreshed = structuredClone(hooks.page!);
    refreshed.currentSessionId = "session-next" as never;
    refreshed.sessions = [{ id: "session-next", ordinal: 0 }] as never;
    refreshed.turns = refreshed.turns.map(
      (turn) =>
        ({
          ...turn,
          sessionId: "session-next" as never,
          revision: "2" as never,
          items: turn.items.map(
            (item) =>
              ({
                ...item,
                sessionId: "session-next" as never,
                revision: "2" as never,
              }) as AcpItem,
          ),
        }) as typeof turn,
    );
    hooks.page = refreshed;
    acpProjectionStoreFor("chat-a").setState({
      scope: {
        projectId: "project-a",
        projectGeneration: "0",
        chatId: "chat-a",
      } as never,
      page: refreshed,
    });
    rerender(<ChatSurface />);
    await expandReadActivity();
    openFile.mockClear();
    fireEvent.click(
      await screen.findByRole("button", { name: "Open file src/main.ts" }),
    );

    // The click after the session switch must open the file again, not be
    // dropped by a handler bound to the old session.
    await waitFor(() => expect(openFile).toHaveBeenCalledTimes(1));
    expect(openFile).toHaveBeenCalledWith({
      rootId: "root-a",
      relativePath: "src/main.ts",
    });
  });
});
